use mp_sdk_core::app_store::StoreClient as CoreStore;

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
}
