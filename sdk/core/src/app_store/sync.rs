//! Durable batches and version reconciliation for an account-bound Store.

use std::collections::BTreeMap;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use mp_contract::{
    OpenStoreSyncPullResponse, OpenStoreSyncPushRequest, OpenStoreSyncPushRequestItems,
    OpenStoreSyncPushResponse,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{
    quota::{StoreCheckpoint, StoreQuota, StoreWrite},
    StoreAccess, StoreBackend, StoreClient, SyncReport, SYNC_SCOPE,
};
use crate::{
    app_kv::{decode_envelope, encode_envelope, now_ms, validate_user_key, AppKvEnvelope},
    app_token::decode_envelope as decode_reply,
    SdkError, SdkResult, SdkStorage,
};

const BATCH_LIMIT: usize = 100;
const MAX_VALUE_BYTES: usize = 64 * 1024;
const MAX_KEY_BYTES: usize = 1_024;
const MAX_REPLY_BYTES: usize = 8 * 1024 * 1024;
const MAX_CONSECUTIVE_CONFLICTS: usize = 8;
const CONFLICT_PREFIX: &str = "__conflict::";
const CONFLICT_TTL: i64 = 7 * 24 * 60 * 60 * 1_000;

#[derive(Default, Serialize, Deserialize)]
struct State {
    cursor: i64,
    versions: BTreeMap<String, i64>,
    dirty: BTreeMap<String, Uuid>,
    batch: Option<Batch>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Batch {
    id: Uuid,
    request: OpenStoreSyncPushRequest,
    generations: BTreeMap<String, Uuid>,
}

struct Checkpoint {
    key: String,
    original: Option<Vec<u8>>,
    state: State,
}

impl Checkpoint {
    /// Reads the account's last committed cursor and unfinished work.
    async fn load(store: &StoreBackend, prefix: &str) -> SdkResult<Self> {
        let key = format!("storesync::v1::{prefix}");
        let original = store.load_session_data(&key).await?;
        let state = original
            .as_deref()
            .map(serde_json::from_slice)
            .transpose()
            .map_err(|_| storage_error())?
            .unwrap_or_default();
        Ok(Self {
            key,
            original,
            state,
        })
    }

    /// Commits the checkpoint and associated rows in one conditional storage transaction.
    async fn commit(
        self,
        store: &StoreBackend,
        mut writes: Vec<StoreWrite>,
        quota: Option<StoreQuota>,
    ) -> SdkResult<()> {
        let state = serde_json::to_vec(&self.state).map_err(|_| storage_error())?;
        writes.push((self.key.clone(), Some(state)));
        let checkpoint = StoreCheckpoint {
            key: self.key,
            expected: self.original,
        };
        if !store
            .update_store_rows(Some(checkpoint), writes, quota)
            .await?
        {
            return Err(SdkError::StorageError(
                "cloud Store changed during the transaction".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "format", deny_unknown_fields)]
enum WireValue {
    #[serde(rename = "mp-store-v1")]
    Bytes {
        payload: String,
        expires_at_ms: Option<i64>,
        updated_at_ms: i64,
    },
}

/// Serializes bytes with absolute expiry and enforces the negotiated Open Store value limit.
fn encode_wire(value: &AppKvEnvelope) -> SdkResult<Value> {
    let value = serde_json::to_value(WireValue::Bytes {
        payload: STANDARD.encode(&value.payload),
        expires_at_ms: value.expires_at_ms,
        updated_at_ms: value.updated_at_ms,
    })
    .map_err(|_| storage_error())?;
    if serde_json::to_vec(&value)
        .map_err(|_| storage_error())?
        .len()
        > MAX_VALUE_BYTES
    {
        return Err(SdkError::invalid_input(
            "cloud Store value exceeds 64 KiB on the wire",
        ));
    }
    Ok(value)
}

/// Imports an SDK envelope or ordinary JSON written by a direct Open API client.
fn decode_wire(value: Value) -> SdkResult<AppKvEnvelope> {
    if value.get("format").and_then(Value::as_str) != Some("mp-store-v1") {
        let bytes = serde_json::to_vec(&value).map_err(|_| invalid_reply())?;
        return AppKvEnvelope::new(bytes, None);
    }
    let WireValue::Bytes {
        payload,
        expires_at_ms,
        updated_at_ms,
    } = serde_json::from_value(value).map_err(|_| invalid_reply())?;
    Ok(AppKvEnvelope {
        payload: STANDARD.decode(payload).map_err(|_| invalid_reply())?,
        expires_at_ms,
        updated_at_ms,
    })
}

/// Persists a new account-local value and its mutation generation atomically.
pub(super) async fn local_set(
    store: &StoreBackend,
    prefix: &str,
    key: String,
    value: Vec<u8>,
    ttl: Option<u64>,
    quota: StoreQuota,
) -> SdkResult<()> {
    validate_cloud_key(&key)?;
    if key.starts_with(CONFLICT_PREFIX) {
        return Err(SdkError::invalid_input(
            "cloud Store conflict keys are reserved",
        ));
    }
    let value = AppKvEnvelope::new(value, ttl)?;
    encode_wire(&value)?;
    let mut checkpoint = Checkpoint::load(store, prefix).await?;
    checkpoint.state.dirty.insert(key.clone(), Uuid::now_v7());
    checkpoint
        .commit(
            store,
            vec![(format!("{prefix}{key}"), Some(encode_envelope(&value)?))],
            Some(quota),
        )
        .await
}

/// Deletes a local value and records its tombstone, except for local conflict copies.
pub(super) async fn local_delete(store: &StoreBackend, prefix: &str, key: String) -> SdkResult<()> {
    let conflict = key.starts_with(CONFLICT_PREFIX);
    if conflict {
        validate_user_key(&key)?;
    } else {
        validate_cloud_key(&key)?;
    }
    let mut checkpoint = Checkpoint::load(store, prefix).await?;
    if !conflict {
        checkpoint.state.dirty.insert(key.clone(), Uuid::now_v7());
    }
    checkpoint
        .commit(store, vec![(format!("{prefix}{key}"), None)], None)
        .await
}

/// Clears loaded keys and records their deletions in one transaction.
pub(super) async fn local_clear(store: &StoreBackend, prefix: &str) -> SdkResult<u64> {
    let mut checkpoint = Checkpoint::load(store, prefix).await?;
    let mut after = None;
    let mut writes = Vec::new();
    loop {
        let rows = store
            .scan_store_rows(prefix, after.as_deref(), BATCH_LIMIT as u32)
            .await?;
        let exhausted = rows.len() < BATCH_LIMIT;
        for (physical, _) in rows {
            let key = physical.strip_prefix(prefix).ok_or_else(storage_error)?;
            if !key.starts_with(CONFLICT_PREFIX) {
                checkpoint
                    .state
                    .dirty
                    .insert(key.to_owned(), Uuid::now_v7());
            }
            after = Some(physical.clone());
            writes.push((physical, None));
        }
        if exhausted {
            break;
        }
    }
    let removed = writes.len() as u64;
    checkpoint.commit(store, writes, None).await?;
    Ok(removed)
}

/// Freezes both the bytes and request ID before sending a new batch.
async fn next_batch(store: &StoreBackend, prefix: &str) -> SdkResult<Option<Batch>> {
    let mut checkpoint = Checkpoint::load(store, prefix).await?;
    if checkpoint.state.batch.is_some() || checkpoint.state.dirty.is_empty() {
        return Ok(checkpoint.state.batch);
    }
    let now = now_ms();
    let mut batch = Batch {
        id: Uuid::now_v7(),
        request: OpenStoreSyncPushRequest { items: Vec::new() },
        generations: BTreeMap::new(),
    };
    for (key, &generation) in checkpoint.state.dirty.iter().take(BATCH_LIMIT) {
        let raw = store.load_session_data(&format!("{prefix}{key}")).await?;
        let value = raw
            .as_deref()
            .map(decode_envelope)
            .transpose()?
            .filter(|value| !value.expired_at(now));
        let value = value
            .as_ref()
            .map(encode_wire)
            .transpose()?
            .unwrap_or(Value::Null);
        let base_version = checkpoint.state.versions.get(key).copied().unwrap_or(0);
        batch.request.items.push(OpenStoreSyncPushRequestItems {
            key: key.clone(),
            base_version,
            value,
        });
        batch.generations.insert(key.clone(), generation);
    }
    checkpoint.state.batch = Some(batch.clone());
    checkpoint.commit(store, Vec::new(), None).await?;
    Ok(Some(batch))
}

/// Applies one push receipt, preserving any local edit made while it was in flight.
async fn acknowledge(
    store: &StoreBackend,
    prefix: &str,
    id: Uuid,
    reply: OpenStoreSyncPushResponse,
    quota: StoreQuota,
) -> SdkResult<(u64, u64)> {
    let mut checkpoint = Checkpoint::load(store, prefix).await?;
    let Some(batch) = checkpoint.state.batch.take().filter(|batch| batch.id == id) else {
        return Ok((0, 0));
    };
    let mut outstanding: BTreeMap<_, _> = batch
        .request
        .items
        .into_iter()
        .map(|item| (item.key, item.base_version))
        .collect();
    let pushed = reply.applied.len() as u64;
    let conflicts = reply.conflicts.len() as u64;
    let mut writes = Vec::new();
    for item in reply.applied {
        let base = outstanding.remove(&item.key).ok_or_else(invalid_reply)?;
        if item.version <= base {
            return Err(invalid_reply());
        }
        checkpoint
            .state
            .versions
            .insert(item.key.clone(), item.version);
        if checkpoint.state.dirty.get(&item.key) == batch.generations.get(&item.key) {
            checkpoint.state.dirty.remove(&item.key);
        }
    }
    for item in reply.conflicts {
        let base = outstanding.remove(&item.key).ok_or_else(invalid_reply)?;
        if item.server_version <= base {
            return Err(invalid_reply());
        }
        checkpoint
            .state
            .versions
            .insert(item.key.clone(), item.server_version);
        if !item.server_value.is_null() {
            let mut lost = decode_wire(item.server_value)?;
            lost.expires_at_ms = Some(now_ms().saturating_add(CONFLICT_TTL));
            writes.push((
                format!("{prefix}{CONFLICT_PREFIX}{}", item.key),
                Some(encode_envelope(&lost)?),
            ));
        }
    }
    if !outstanding.is_empty() {
        return Err(invalid_reply());
    }
    checkpoint.commit(store, writes, Some(quota)).await?;
    Ok((pushed, conflicts))
}

/// Imports a page without replacing dirty local edits or moving a cursor backwards.
async fn apply_page(
    store: &StoreBackend,
    prefix: &str,
    since: i64,
    page: OpenStoreSyncPullResponse,
    quota: StoreQuota,
) -> SdkResult<u64> {
    let mut checkpoint = Checkpoint::load(store, prefix).await?;
    if checkpoint.state.cursor != since {
        return Ok(0);
    }
    if page.items.len() > BATCH_LIMIT {
        return Err(invalid_reply());
    }
    let mut cursor = since;
    let mut writes = Vec::new();
    for item in page.items {
        if item.version <= cursor || item.deleted != item.value.is_null() {
            return Err(invalid_reply());
        }
        cursor = item.version;
        validate_cloud_key(&item.key)?;
        if item.key.starts_with(CONFLICT_PREFIX)
            || checkpoint.state.dirty.contains_key(&item.key)
            || checkpoint
                .state
                .versions
                .get(&item.key)
                .is_some_and(|version| *version >= item.version)
        {
            continue;
        }
        let bytes = if item.deleted {
            None
        } else {
            Some(encode_envelope(&decode_wire(item.value)?)?)
        };
        writes.push((format!("{prefix}{}", item.key), bytes));
        checkpoint.state.versions.insert(item.key, item.version);
    }
    if cursor != page.next_since || (page.has_more && cursor == since) {
        return Err(invalid_reply());
    }
    let pulled = writes.len() as u64;
    checkpoint.state.cursor = cursor;
    checkpoint.commit(store, writes, Some(quota)).await?;
    Ok(pulled)
}

impl StoreClient {
    /// Flushes the durable queue before pulling the latest changes from the authorized issuer.
    pub(super) async fn synchronize(&self, prefix: &str) -> SdkResult<SyncReport> {
        let mut report = SyncReport::default();
        let mut stalled = 0;
        loop {
            let scope = prefix.to_owned();
            let Some(batch) = self
                .execute(StoreAccess::Write, move |store| {
                    Box::pin(async move { next_batch(store, &scope).await })
                })
                .await?
            else {
                break;
            };
            let request_id = batch.id.to_string();
            let body =
                Zeroizing::new(serde_json::to_vec(&batch.request).map_err(|_| storage_error())?);
            let response = self
                .session
                .with_app_access(
                    &[SYNC_SCOPE],
                    "/v1/open/store:push",
                    None,
                    |sdk, url, bearer| {
                        let body = body.clone();
                        let request_id = request_id.as_str();
                        async move {
                            let headers = [
                                ("authorization", bearer.as_str()),
                                ("content-type", "application/json"),
                                ("x-request-id", request_id),
                            ];
                            let reply = sdk
                                .auth()
                                .post_with_limit(
                                    url,
                                    &headers,
                                    body,
                                    Some(MAX_REPLY_BYTES),
                                    #[cfg(not(target_arch = "wasm32"))]
                                    sdk.runtime(),
                                )
                                .await?;
                            decode_reply(reply.status, &reply.body)
                        }
                    },
                )
                .await?;
            let scope = prefix.to_owned();
            let quota = self.quota.clone();
            let (pushed, conflicts) = self
                .execute(StoreAccess::Write, move |store| {
                    Box::pin(
                        async move { acknowledge(store, &scope, batch.id, response, quota).await },
                    )
                })
                .await?;
            report.pushed += pushed;
            report.conflicts += conflicts;
            stalled = if pushed == 0 && conflicts > 0 {
                stalled + 1
            } else {
                0
            };
            if stalled >= MAX_CONSECUTIVE_CONFLICTS {
                return Err(SdkError::api_failure(
                    3900,
                    "cloud Store continued to change during conflict retries".into(),
                ));
            }
        }

        loop {
            let scope = prefix.to_owned();
            let since = self
                .execute(StoreAccess::Read, move |store| {
                    Box::pin(async move { Ok(Checkpoint::load(store, &scope).await?.state.cursor) })
                })
                .await?;
            let query = format!("since={since}");
            let page: OpenStoreSyncPullResponse = self
                .session
                .with_app_access(
                    &[SYNC_SCOPE],
                    "/v1/open/store",
                    Some(&query),
                    |sdk, url, bearer| async move {
                        let reply = sdk
                            .auth()
                            .get_with_limit(
                                url,
                                &[("authorization", bearer.as_str())],
                                MAX_REPLY_BYTES,
                                #[cfg(not(target_arch = "wasm32"))]
                                sdk.runtime(),
                            )
                            .await?;
                        decode_reply(reply.status, &reply.body)
                    },
                )
                .await?;
            let has_more = page.has_more;
            let scope = prefix.to_owned();
            let quota = self.quota.clone();
            report.pulled += self
                .execute(StoreAccess::Write, move |store| {
                    Box::pin(async move { apply_page(store, &scope, since, page, quota).await })
                })
                .await?;
            if !has_more {
                break;
            }
        }
        tracing::debug!(
            pushed = report.pushed,
            pulled = report.pulled,
            conflicts = report.conflicts,
            "cloud Store synchronized"
        );
        Ok(report)
    }
}

/// Validates the key under the Open Store wire bound.
fn validate_cloud_key(key: &str) -> SdkResult<()> {
    validate_user_key(key)?;
    if key.len() > MAX_KEY_BYTES {
        return Err(SdkError::invalid_input(
            "cloud Store key exceeds 1024 bytes",
        ));
    }
    Ok(())
}

/// Reports storage failures without including Store data or account identifiers.
fn storage_error() -> SdkError {
    SdkError::StorageError("invalid cloud Store checkpoint".into())
}

/// Reports an inconsistent issuer reply without exposing its data.
fn invalid_reply() -> SdkError {
    crate::app_token::invalid_receipt()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::AppNamespace;
    use serde_json::json;

    /// A rejected pull can be replayed at the original cursor after local space is freed.
    #[tokio::test]
    async fn should_retry_a_rejected_quota_page_without_advancing_its_checkpoint() {
        let temp = tempfile::tempdir().unwrap();
        let storage = StoreBackend::open_with_app_id(temp.path().join("app.sqlite3"), 0).unwrap();
        let app = AppNamespace::new(&mp_kernel::ids::PublicIdKind::MiniApp.encode(17)).unwrap();
        let prefix = format!(
            "{}::{}::account::",
            super::super::CLOUD_PREFIX,
            app.app_id()
        );
        let quota = StoreQuota::new(&app, 9);
        local_set(
            &storage,
            &prefix,
            "local".into(),
            vec![1; 4],
            None,
            quota.clone(),
        )
        .await
        .unwrap();
        let page = || {
            serde_json::from_value(json!({
                "items": [
                    {"key": "a", "value": 1, "deleted": false, "version": 1},
                    {"key": "b", "value": 2, "deleted": false, "version": 2},
                ],
                "next_since": 2,
                "has_more": false,
            }))
            .unwrap()
        };

        let failure = apply_page(&storage, &prefix, 0, page(), quota.clone())
            .await
            .unwrap_err();
        assert_eq!(failure.error_code(), 1304);
        assert_eq!(
            Checkpoint::load(&storage, &prefix)
                .await
                .unwrap()
                .state
                .cursor,
            0
        );
        assert!(storage
            .load_session_data(&format!("{prefix}a"))
            .await
            .unwrap()
            .is_none());

        local_delete(&storage, &prefix, "local".into())
            .await
            .unwrap();
        assert_eq!(
            apply_page(&storage, &prefix, 0, page(), quota)
                .await
                .unwrap(),
            2
        );
        assert_eq!(
            Checkpoint::load(&storage, &prefix)
                .await
                .unwrap()
                .state
                .cursor,
            2
        );
    }
}
