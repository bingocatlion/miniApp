use mp_sdk_core::app_store::{KvPage, StoreClient as CoreStore};

use crate::error::FfiResult;

/// Local key-value storage authorized by an application binding and its launch ticket.
pub struct StoreClient {
    core: CoreStore,
}

impl StoreClient {
    /// Wraps the Store that the core authorized for the current application.
    pub(super) fn new(core: CoreStore) -> Self {
        Self { core }
    }

    /// Reads the bytes for an unexpired key, if present.
    pub async fn get(&self, key: String) -> FfiResult<Option<Vec<u8>>> {
        Ok(self.core.get(&key).await?)
    }

    /// Persists bytes under a key, with an optional TTL in seconds.
    pub async fn set(&self, key: String, value: Vec<u8>, ttl_secs: Option<u64>) -> FfiResult<()> {
        Ok(self.core.set(&key, value, ttl_secs).await?)
    }

    /// Removes a key from the current application's Store.
    pub async fn delete(&self, key: String) -> FfiResult<()> {
        Ok(self.core.delete(&key).await?)
    }

    /// Lists live entries by literal prefix and resumes using the returned cursor.
    pub async fn query(
        &self,
        prefix: String,
        limit: u32,
        cursor: Option<String>,
    ) -> FfiResult<KvPage> {
        Ok(self.core.query(&prefix, limit, cursor.as_deref()).await?)
    }

    /// Removes all Store records belonging to the authorized application and returns their count.
    pub async fn clear(&self) -> FfiResult<u64> {
        Ok(self.core.clear().await?)
    }
}
