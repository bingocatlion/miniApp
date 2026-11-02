use crate::error::{SdkError, SdkResult};
use crate::storage_manager::StorageManager;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const APP_KV_PREFIX: &str = "appkv::v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AppKvEnvelope {
    payload: Vec<u8>,
    expires_at_ms: Option<i64>,
    updated_at_ms: i64,
}

fn now_ms() -> i64 {
    crate::time::utc_now().timestamp_millis()
}

fn validate_user_key(key: &str) -> SdkResult<()> {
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

fn scoped_key(app_id: i64, key: &str) -> String {
    format!("{}::{}::{}", APP_KV_PREFIX, app_id.max(0), key)
}

fn encode_envelope(envelope: &AppKvEnvelope) -> SdkResult<Vec<u8>> {
    serde_json::to_vec(envelope).map_err(|e| SdkError::storage(format!("encode kv envelope: {e}")))
}

fn decode_envelope(raw: &[u8]) -> SdkResult<AppKvEnvelope> {
    serde_json::from_slice(raw).map_err(|e| SdkError::storage(format!("decode kv envelope: {e}")))
}

async fn load_existing(
    storage: &Arc<dyn StorageManager>,
    physical_key: &str,
) -> SdkResult<Option<AppKvEnvelope>> {
    let raw = storage
        .load_session_data(physical_key)
        .await
        .map_err(SdkError::from)?;
    match raw {
        Some(bytes) => Ok(Some(decode_envelope(&bytes)?)),
        None => Ok(None),
    }
}

pub async fn kv_set(
    storage: &Arc<dyn StorageManager>,
    app_id: i64,
    key: &str,
    value: &[u8],
) -> SdkResult<()> {
    validate_user_key(key)?;
    let physical_key = scoped_key(app_id, key);
    let envelope = AppKvEnvelope {
        payload: value.to_vec(),
        expires_at_ms: None,
        updated_at_ms: now_ms(),
    };
    storage
        .store_session_data(&physical_key, &encode_envelope(&envelope)?)
        .await
        .map_err(SdkError::from)
}

pub async fn kv_set_with_ttl(
    storage: &Arc<dyn StorageManager>,
    app_id: i64,
    key: &str,
    value: &[u8],
    ttl_secs: u64,
) -> SdkResult<()> {
    validate_user_key(key)?;
    let ttl_ms = validate_ttl(ttl_secs)?;
    let now = now_ms();
    let physical_key = scoped_key(app_id, key);
    let envelope = AppKvEnvelope {
        payload: value.to_vec(),
        expires_at_ms: Some(now.saturating_add(ttl_ms)),
        updated_at_ms: now,
    };
    storage
        .store_session_data(&physical_key, &encode_envelope(&envelope)?)
        .await
        .map_err(SdkError::from)
}

pub async fn kv_get(
    storage: &Arc<dyn StorageManager>,
    app_id: i64,
    key: &str,
) -> SdkResult<Option<Vec<u8>>> {
    validate_user_key(key)?;
    let physical_key = scoped_key(app_id, key);
    let envelope = load_existing(storage, &physical_key).await?;
    let Some(envelope) = envelope else {
        return Ok(None);
    };

    if let Some(expires_at_ms) = envelope.expires_at_ms {
        if now_ms() >= expires_at_ms {
            storage
                .delete_session_data(&physical_key)
                .await
                .map_err(SdkError::from)?;
            return Ok(None);
        }
    }
    Ok(Some(envelope.payload))
}

pub async fn kv_set_ttl(
    storage: &Arc<dyn StorageManager>,
    app_id: i64,
    key: &str,
    ttl_secs: u64,
) -> SdkResult<()> {
    validate_user_key(key)?;
    let ttl_ms = validate_ttl(ttl_secs)?;
    let physical_key = scoped_key(app_id, key);
    let existing = load_existing(storage, &physical_key).await?;
    let Some(mut envelope) = existing else {
        return Err(SdkError::not_found("kv key not found"));
    };
    let now = now_ms();
    envelope.expires_at_ms = Some(now.saturating_add(ttl_ms));
    envelope.updated_at_ms = now;
    storage
        .store_session_data(&physical_key, &encode_envelope(&envelope)?)
        .await
        .map_err(SdkError::from)
}

pub async fn kv_delete(storage: &Arc<dyn StorageManager>, app_id: i64, key: &str) -> SdkResult<()> {
    validate_user_key(key)?;
    let physical_key = scoped_key(app_id, key);
    storage
        .delete_session_data(&physical_key)
        .await
        .map_err(SdkError::from)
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
        assert!(matches!(err, SdkError::NotFound(_)));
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
}
