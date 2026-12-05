use crate::app_namespace::{AppNamespace, APP_KV_PREFIX};
use crate::error::{SdkError, SdkResult};
use crate::storage_manager::StorageManager;
#[cfg(all(feature = "store", feature = "updates"))]
use crate::SdkStorage;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AppKvEnvelope {
    pub(crate) payload: Vec<u8>,
    pub(crate) expires_at_ms: Option<i64>,
    pub(crate) updated_at_ms: i64,
}

impl AppKvEnvelope {
    /// Checks expiry at the operation's reference time.
    pub(crate) fn expired_at(&self, now_ms: i64) -> bool {
        self.expires_at_ms
            .is_some_and(|expires_at| now_ms >= expires_at)
    }
}

/// Uses the clock shared with the platform's other expiration checks.
pub(crate) fn now_ms() -> i64 {
    crate::time::utc_now().timestamp_millis()
}

pub(crate) fn validate_user_key(key: &str) -> SdkResult<()> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err(SdkError::invalid_input("kv key cannot be empty"));
    }
    if trimmed.contains('\0') {
        return Err(SdkError::invalid_input("kv key contains NUL character"));
    }
    Ok(())
}

fn validate_ttl(ttl_secs: u64) -> SdkResult<i64> {
    let ttl_ms_u128 = (ttl_secs as u128) * 1000u128;
    if ttl_ms_u128 > i64::MAX as u128 {
        return Err(SdkError::invalid_input("ttl is too large"));
    }
    Ok(ttl_ms_u128 as i64)
}

pub(crate) fn encode_envelope(envelope: &AppKvEnvelope) -> SdkResult<Vec<u8>> {
    serde_json::to_vec(envelope).map_err(|e| SdkError::storage(format!("encode kv envelope: {e}")))
}

/// Reads the on-disk format shared by Store reads and pagination.
pub(crate) fn decode_envelope(raw: &[u8]) -> SdkResult<AppKvEnvelope> {
    serde_json::from_slice(raw).map_err(|e| SdkError::storage(format!("decode kv envelope: {e}")))
}

async fn load_existing(
    storage: &KvStorage<'_>,
    physical_key: &str,
) -> SdkResult<Option<AppKvEnvelope>> {
    let raw = storage.load(physical_key).await?;
    match raw {
        Some(bytes) => Ok(Some(decode_envelope(&bytes)?)),
        None => Ok(None),
    }
}

enum KvStorage<'a> {
    Manager(&'a dyn StorageManager),
    #[cfg(all(feature = "store", feature = "updates"))]
    Backend(&'a dyn SdkStorage),
}

impl KvStorage<'_> {
    /// Reads the raw envelope from the selected session-data backend.
    async fn load(&self, key: &str) -> SdkResult<Option<Vec<u8>>> {
        match self {
            Self::Manager(storage) => storage.load_session_data(key).await,
            #[cfg(all(feature = "store", feature = "updates"))]
            Self::Backend(storage) => storage.load_session_data(key).await,
        }
        .map_err(SdkError::from)
    }

    /// Writes the unchanged serialization to the selected backend.
    async fn write(&self, key: &str, value: &[u8]) -> SdkResult<()> {
        match self {
            Self::Manager(storage) => storage.store_session_data(key, value).await,
            #[cfg(all(feature = "store", feature = "updates"))]
            Self::Backend(storage) => storage.store_session_data(key, value).await,
        }
        .map_err(SdkError::from)
    }

    /// Removes an envelope by physical key.
    async fn delete(&self, key: &str) -> SdkResult<()> {
        match self {
            Self::Manager(storage) => storage.delete_session_data(key).await,
            #[cfg(all(feature = "store", feature = "updates"))]
            Self::Backend(storage) => storage.delete_session_data(key).await,
        }
        .map_err(SdkError::from)
    }
}

/// A key-value view scoped to a canonical platform app and its instance storage.
pub struct AppKv<'a> {
    storage: KvStorage<'a>,
    prefix: String,
}

impl<'a> AppKv<'a> {
    /// Build an app-specific view over an SDK instance's storage.
    pub fn new(storage: &'a Arc<dyn StorageManager>, namespace: &AppNamespace) -> Self {
        Self {
            storage: KvStorage::Manager(storage.as_ref()),
            prefix: namespace.kv_prefix(),
        }
    }

    /// Reuses the envelope on a platform-bound application's dedicated backend.
    #[cfg(all(feature = "store", feature = "updates"))]
    pub(crate) fn from_backend(storage: &'a dyn SdkStorage, prefix: &str) -> Self {
        Self {
            storage: KvStorage::Backend(storage),
            prefix: prefix.to_owned(),
        }
    }

    /// Preserve the physical keys already written by the numeric-ID SDK.
    fn legacy(storage: &'a Arc<dyn StorageManager>, app_id: i64) -> Self {
        Self {
            storage: KvStorage::Manager(storage.as_ref()),
            prefix: format!("{APP_KV_PREFIX}::{}::", app_id.max(0)),
        }
    }

    /// Validate the user key before combining it with the fixed namespace delimiter.
    fn key(&self, key: &str) -> SdkResult<String> {
        validate_user_key(key)?;
        Ok(format!("{}{key}", self.prefix))
    }

    /// Store a value in the app namespace.
    pub async fn set(&self, key: &str, value: &[u8]) -> SdkResult<()> {
        self.write(key, value, None).await
    }

    /// Store a value in the app namespace with an expiry in seconds.
    pub async fn set_with_ttl(&self, key: &str, value: &[u8], ttl_secs: u64) -> SdkResult<()> {
        self.write(key, value, Some(ttl_secs)).await
    }

    /// Encode the existing on-disk envelope and write it under the scoped key.
    async fn write(&self, key: &str, value: &[u8], ttl_secs: Option<u64>) -> SdkResult<()> {
        let physical_key = self.key(key)?;
        let envelope = AppKvEnvelope::new(value.to_vec(), ttl_secs)?;
        self.storage
            .write(&physical_key, &encode_envelope(&envelope)?)
            .await
    }

    /// Load an unexpired value from the app namespace.
    pub async fn get(&self, key: &str) -> SdkResult<Option<Vec<u8>>> {
        let physical_key = self.key(key)?;
        let Some(envelope) = load_existing(&self.storage, &physical_key).await? else {
            return Ok(None);
        };
        if envelope.expired_at(now_ms()) {
            match &self.storage {
                KvStorage::Manager(_) => self.storage.delete(&physical_key).await?,
                // An independently opened database may have replaced this read before cleanup.
                #[cfg(all(feature = "store", feature = "updates"))]
                KvStorage::Backend(_) => {}
            }
            return Ok(None);
        }
        Ok(Some(envelope.payload))
    }

    /// Update the expiration of an existing value.
    async fn set_ttl(&self, key: &str, ttl_secs: u64) -> SdkResult<()> {
        let physical_key = self.key(key)?;
        let ttl_ms = validate_ttl(ttl_secs)?;
        let Some(mut envelope) = load_existing(&self.storage, &physical_key).await? else {
            return Err(SdkError::not_found("kv key not found"));
        };
        let now = now_ms();
        envelope.expires_at_ms = Some(now.saturating_add(ttl_ms));
        envelope.updated_at_ms = now;
        self.storage
            .write(&physical_key, &encode_envelope(&envelope)?)
            .await
    }

    /// Remove a key from the app namespace.
    pub async fn delete(&self, key: &str) -> SdkResult<()> {
        let physical_key = self.key(key)?;
        self.storage.delete(&physical_key).await
    }
}

impl AppKvEnvelope {
    /// Creates a local envelope with the same absolute expiry used for cloud values.
    pub(crate) fn new(payload: Vec<u8>, ttl_secs: Option<u64>) -> SdkResult<Self> {
        let ttl_ms = ttl_secs.map(validate_ttl).transpose()?;
        let now = now_ms();
        Ok(Self {
            payload,
            expires_at_ms: ttl_ms.map(|ttl| now.saturating_add(ttl)),
            updated_at_ms: now,
        })
    }
}

/// Write a value using the legacy numeric app ID.
pub async fn kv_set(
    storage: &Arc<dyn StorageManager>,
    app_id: i64,
    key: &str,
    value: &[u8],
) -> SdkResult<()> {
    AppKv::legacy(storage, app_id).set(key, value).await
}

/// Write an expiring value using the legacy numeric app ID.
pub async fn kv_set_with_ttl(
    storage: &Arc<dyn StorageManager>,
    app_id: i64,
    key: &str,
    value: &[u8],
    ttl_secs: u64,
) -> SdkResult<()> {
    AppKv::legacy(storage, app_id)
        .set_with_ttl(key, value, ttl_secs)
        .await
}

/// Load a value using the legacy numeric app ID.
pub async fn kv_get(
    storage: &Arc<dyn StorageManager>,
    app_id: i64,
    key: &str,
) -> SdkResult<Option<Vec<u8>>> {
    AppKv::legacy(storage, app_id).get(key).await
}

/// Change an expiration using the legacy numeric app ID.
pub async fn kv_set_ttl(
    storage: &Arc<dyn StorageManager>,
    app_id: i64,
    key: &str,
    ttl_secs: u64,
) -> SdkResult<()> {
    AppKv::legacy(storage, app_id).set_ttl(key, ttl_secs).await
}

/// Delete a value using the legacy numeric app ID.
pub async fn kv_delete(storage: &Arc<dyn StorageManager>, app_id: i64, key: &str) -> SdkResult<()> {
    AppKv::legacy(storage, app_id).delete(key).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage_manager::{InMemoryStorageManager, StorageConfig};

    fn test_storage() -> Arc<dyn StorageManager> {
        Arc::new(InMemoryStorageManager::new(StorageConfig::default()))
    }

    #[tokio::test]
    async fn kv_roundtrip_set_get_delete() {
        let storage = test_storage();
        kv_set(&storage, 1, "k", b"v").await.unwrap();
        assert_eq!(kv_get(&storage, 1, "k").await.unwrap(), Some(b"v".to_vec()));
        kv_delete(&storage, 1, "k").await.unwrap();
        assert_eq!(kv_get(&storage, 1, "k").await.unwrap(), None);
    }

    #[tokio::test]
    async fn kv_ttl_expiry_lazy_delete() {
        let storage = test_storage();
        kv_set_with_ttl(&storage, 1, "ttl-k", b"ttl-v", 0)
            .await
            .unwrap();
        assert_eq!(kv_get(&storage, 1, "ttl-k").await.unwrap(), None);
    }

    #[tokio::test]
    async fn kv_set_ttl_requires_existing_key() {
        let storage = test_storage();
        let err = kv_set_ttl(&storage, 1, "missing", 1).await.unwrap_err();
        assert!(matches!(
            err,
            SdkError {
                diagnostic: crate::SdkErrorKind::NotFound(_),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn kv_app_id_isolation() {
        let storage = test_storage();
        kv_set(&storage, 10, "same-key", b"a").await.unwrap();
        kv_set(&storage, 20, "same-key", b"b").await.unwrap();
        assert_eq!(
            kv_get(&storage, 10, "same-key").await.unwrap(),
            Some(b"a".to_vec())
        );
        assert_eq!(
            kv_get(&storage, 20, "same-key").await.unwrap(),
            Some(b"b".to_vec())
        );
    }

    /// Both app and environment scopes preserve the same-key value independently.
    #[tokio::test]
    async fn should_isolate_canonical_app_keys_without_changing_legacy_storage() {
        let first = test_storage();
        let second = test_storage();
        let app_a = AppNamespace::new("mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ").unwrap();
        let app_b = AppNamespace::new("mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZY").unwrap();
        let first_a = AppKv::new(&first, &app_a);
        let first_b = AppKv::new(&first, &app_b);
        let second_a = AppKv::new(&second, &app_a);
        let key = "shared::key";

        kv_set(&first, 1, key, b"legacy").await.unwrap();
        let legacy_record = first
            .load_session_data("appkv::v1::1::shared::key")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(decode_envelope(&legacy_record).unwrap().payload, b"legacy");
        first_a.set(key, b"first-a").await.unwrap();
        first_b.set(key, b"first-b").await.unwrap();
        second_a.set(key, b"second-a").await.unwrap();
        assert_eq!(
            first_a.get(key).await.unwrap().as_deref(),
            Some(b"first-a".as_slice())
        );
        assert_eq!(
            first_b.get(key).await.unwrap().as_deref(),
            Some(b"first-b".as_slice())
        );
        assert_eq!(
            second_a.get(key).await.unwrap().as_deref(),
            Some(b"second-a".as_slice())
        );
        assert_eq!(
            kv_get(&first, 1, key).await.unwrap().as_deref(),
            Some(b"legacy".as_slice())
        );
        first_a.delete(key).await.unwrap();
        assert!(first_a.get(key).await.unwrap().is_none());
        assert!(first_b.get(key).await.unwrap().is_some());
        assert!(second_a.get(key).await.unwrap().is_some());
        first_a.set_with_ttl(key, b"expired", 0).await.unwrap();
        assert!(first_a.get(key).await.unwrap().is_none());
        assert!(first_b.get(key).await.unwrap().is_some());
        assert!(second_a.get(key).await.unwrap().is_some());
    }
}
