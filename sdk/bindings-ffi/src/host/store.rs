use mp_sdk_core::app_store::{KvPage, StoreClient as CoreStore, StoreInfo, SyncReport};

use crate::{error::FfiResult, runtime::InstanceRuntime};

/// Key-value storage authorized by an application binding and its launch ticket.
pub struct StoreClient {
    core: CoreStore,
    runtime: InstanceRuntime,
}

impl StoreClient {
    /// Wraps the Store that the core authorized for the current application.
    pub(super) fn new(core: CoreStore, runtime: InstanceRuntime) -> Self {
        Self { core, runtime }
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

    /// Returns the current application's live Store usage and limit.
    pub async fn info(&self) -> FfiResult<StoreInfo> {
        Ok(self.core.info().await?)
    }

    /// Synchronizes this app account's Store and returns the committed change counts.
    pub async fn sync(&self) -> FfiResult<SyncReport> {
        let core = self.core.clone();
        Ok(self
            .runtime
            .run_local(move || async move { core.sync().await })
            .await??)
    }
}
