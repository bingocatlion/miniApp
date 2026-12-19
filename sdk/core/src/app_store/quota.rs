//! Logical Store usage and quota checks shared by the SQLite and IndexedDB transactions.

use std::collections::BTreeMap;

use crate::{app_kv, AppNamespace, SdkError, SdkErrorRecord, SdkResult};

pub(crate) const DEFAULT_STORE_LIMIT_BYTES: u64 = 10 * 1024 * 1024;
pub(crate) const STORE_VALUE_PREFIX: &str = "appkv";
pub(super) const CLOUD_PREFIX: &str = "appkv-cloud::v1";

pub(crate) type StoreWrite = (String, Option<Vec<u8>>);

pub(crate) struct StoreCheckpoint {
    pub(crate) key: String,
    pub(crate) expected: Option<Vec<u8>>,
}

/// Live data and byte limit for one installed application's Store.
#[derive(Debug, PartialEq, Eq)]
pub struct StoreInfo {
    /// Number of unexpired entries.
    pub keys: u64,
    /// Sum of logical UTF-8 key lengths and value payload lengths.
    pub bytes: u64,
    /// Instance-configured limit for this application.
    pub limit_bytes: u64,
}

#[derive(Clone)]
pub(crate) struct StoreQuota {
    local_prefix: String,
    cloud_prefix: String,
    limit_bytes: u64,
}

impl StoreQuota {
    /// Counts the local and account-scoped values stored in the same app database.
    pub(super) fn new(namespace: &AppNamespace, limit_bytes: u64) -> Self {
        Self {
            local_prefix: namespace.kv_prefix(),
            cloud_prefix: format!("{CLOUD_PREFIX}::{}::", namespace.app_id()),
            limit_bytes,
        }
    }

    /// Removes the app and optional account prefixes from a physical key.
    fn logical_key<'a>(&self, key: &'a str) -> Option<&'a str> {
        key.strip_prefix(&self.local_prefix).or_else(|| {
            key.strip_prefix(&self.cloud_prefix)
                .and_then(|rest| rest.split_once("::"))
                .map(|(_, key)| key)
        })
    }

    /// Starts a consistent usage scan, retaining the final mutation for each changed key.
    pub(crate) fn scan<'a>(&'a self, writes: &'a [StoreWrite]) -> UsageScan<'a> {
        UsageScan {
            quota: self,
            now: app_kv::now_ms(),
            writes: writes
                .iter()
                .filter(|(key, _)| self.logical_key(key).is_some())
                .map(|(key, value)| (key.as_str(), value.as_deref()))
                .collect(),
            keys: 0,
            bytes: 0,
            replaced_bytes: 0,
        }
    }
}

pub(crate) struct UsageScan<'a> {
    quota: &'a StoreQuota,
    now: i64,
    writes: BTreeMap<&'a str, Option<&'a [u8]>>,
    keys: u64,
    bytes: u64,
    replaced_bytes: u64,
}

impl UsageScan<'_> {
    /// Deletions and checkpoint-only writes cannot grow the logical Store.
    pub(crate) fn requires_check(&self) -> bool {
        self.writes.values().any(Option::is_some)
    }

    /// Accumulates the current bytes and the subset replaced by the transaction.
    pub(crate) fn observe(&mut self, key: &str, raw: &[u8]) -> SdkResult<()> {
        if let Some(bytes) = self.live_bytes(key, raw)? {
            self.keys += 1;
            self.bytes += bytes;
            if self.writes.contains_key(key) {
                self.replaced_bytes += bytes;
            }
        }
        Ok(())
    }

    /// Returns a snapshot of the committed values observed before any mutations.
    pub(crate) fn info(&self) -> StoreInfo {
        StoreInfo {
            keys: self.keys,
            bytes: self.bytes,
            limit_bytes: self.quota.limit_bytes,
        }
    }

    /// Rejects projected growth past the limit while allowing existing stores to shrink.
    pub(crate) fn check(&self) -> SdkResult<()> {
        let mut projected = self.bytes - self.replaced_bytes;
        for (&key, value) in &self.writes {
            if let Some(value) = value {
                projected += self.live_bytes(key, value)?.unwrap_or_default();
            }
        }
        if projected > self.quota.limit_bytes && projected > self.bytes {
            let mut failure = SdkErrorRecord::from_code(1304);
            failure.details = Some(serde_json::json!({"quota": {
                "name": "store_bytes",
                "limit": self.quota.limit_bytes,
                "used": self.bytes,
            }}));
            return Err(SdkError::Platform(Box::new(failure)));
        }
        Ok(())
    }

    /// Measures a live entry using the existing persisted envelope, skipping metadata and expiry.
    fn live_bytes(&self, key: &str, raw: &[u8]) -> SdkResult<Option<u64>> {
        let Some(key) = self.quota.logical_key(key) else {
            return Ok(None);
        };
        let value = app_kv::decode_envelope(raw)?;
        Ok((!value.expired_at(self.now)).then_some((key.len() + value.payload.len()) as u64))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::{app_kv::AppKvEnvelope, storage::RusqliteSdkStorage};

    /// Independent SQLite connections compete atomically for the same application's remaining bytes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn should_allow_only_one_concurrent_store_write_at_the_last_available_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("store.sqlite3");
        let a = RusqliteSdkStorage::open_with_app_id(&path, 0).unwrap();
        let b = RusqliteSdkStorage::open_with_app_id(&path, 0).unwrap();
        let app = AppNamespace::new(&mp_kernel::ids::PublicIdKind::MiniApp.encode(17)).unwrap();
        let quota = StoreQuota::new(&app, 4);
        let write = |key| {
            let raw =
                app_kv::encode_envelope(&AppKvEnvelope::new(vec![0; 3], None).unwrap()).unwrap();
            vec![(format!("{}{key}", app.kv_prefix()), Some(raw))]
        };

        let (left, right) = tokio::join!(
            a.update_store_rows(None, write("a"), Some(quota.clone())),
            b.update_store_rows(None, write("b"), Some(quota.clone())),
        );

        assert_ne!(left.is_ok(), right.is_ok());
        assert_eq!(left.and(right).unwrap_err().error_code(), 1304);
        let info = a.store_info(quota).await.unwrap();
        assert_eq!((info.keys, info.bytes, info.limit_bytes), (1, 4, 4));
    }
}
