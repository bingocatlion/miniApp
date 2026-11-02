//! Storage factory for runtime backend selection

use super::backend::StorageBackend;
use super::traits::SdkStorage;
use crate::errors::{Result, SdkError};
#[cfg(feature = "p2p")]
use crate::p2p::{MemoryP2pStorage, P2pMailboxStore};
use std::sync::Arc;

/// Factory for creating storage backends at runtime
pub struct StorageFactory;

impl StorageFactory {
    /// Create SDK storage from backend configuration with explicit app_id scope.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn create_sdk_storage_with_app_id(
        backend: &StorageBackend,
        app_id: i64,
    ) -> Result<Arc<dyn SdkStorage>> {
        let normalized_app_id = app_id.max(0);
        match backend {
            StorageBackend::Rusqlite { path } => {
                let storage =
                    super::rusqlite_impl::RusqliteSdkStorage::new_with_app_id(path, normalized_app_id)
                        .await?;
                Ok(Arc::new(storage))
            }
            StorageBackend::Redb { path } => {
                let storage =
                    super::redb_impl::RedbSdkStorage::new_with_app_id(path, normalized_app_id)?;
                Ok(Arc::new(storage))
            }
            StorageBackend::Memory => {
                let storage = super::memory_impl::MemorySdkStorage::new_with_app_id(normalized_app_id);
                Ok(Arc::new(storage))
            }
            #[allow(unreachable_patterns)]
            _ => Err(SdkError::StorageError(format!(
                "Unsupported native storage backend: {:?}. Supported backends: Rusqlite, Redb, Memory",
                backend
            ))),
        }
    }

    /// Create the SDK-side P2P mailbox storage from the same backend family.
    #[cfg(feature = "p2p")]
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn create_p2p_mailbox_storage_with_app_id(
        backend: &StorageBackend,
        app_id: i64,
    ) -> Result<Arc<dyn P2pMailboxStore>> {
        let normalized_app_id = app_id.max(0);
        match backend {
            StorageBackend::Rusqlite { path } => {
                let storage =
                    super::rusqlite_impl::RusqliteSdkStorage::new_with_app_id(path, normalized_app_id)
                        .await?;
                Ok(Arc::new(storage))
            }
            StorageBackend::Redb { path } => {
                let storage =
                    super::redb_impl::RedbSdkStorage::new_with_app_id(path, normalized_app_id)?;
                Ok(Arc::new(storage))
            }
            StorageBackend::Memory => Ok(Arc::new(MemoryP2pStorage::new(normalized_app_id))),
            #[allow(unreachable_patterns)]
            _ => Err(SdkError::StorageError(format!(
                "Unsupported native P2P mailbox storage backend: {:?}. Supported backends: Rusqlite, Redb, Memory",
                backend
            ))),
        }
    }

    /// Create SDK storage from backend configuration with explicit app_id scope (WASM).
    #[cfg(target_arch = "wasm32")]
    pub async fn create_sdk_storage_with_app_id(
        backend: &StorageBackend,
        app_id: i64,
    ) -> Result<Arc<dyn SdkStorage>> {
        let normalized_app_id = app_id.max(0);
        match backend {
            StorageBackend::IndexedDb { database_name } => {
                let storage = super::indexeddb_impl::IndexedDbSdkStorage::new_with_app_id(
                    database_name,
                    normalized_app_id,
                )
                .await?;
                Ok(Arc::new(storage))
            }
            #[cfg(feature = "sqlite")]
            StorageBackend::SqliteWasm { database_name } => {
                let storage = super::sqlite_wasm_impl::SqliteWasmSdkStorage::new_with_app_id(
                    database_name,
                    normalized_app_id,
                )
                .await?;
                Ok(Arc::new(storage))
            }
            #[cfg(not(feature = "sqlite"))]
            StorageBackend::SqliteWasm { .. } => Err(SdkError::StorageError(
                "SqliteWasm backend requires feature `sqlite`".to_string(),
            )),
            StorageBackend::Memory => {
                let storage = super::memory_impl::MemorySdkStorage::new_with_app_id(normalized_app_id);
                Ok(Arc::new(storage))
            }
            #[allow(unreachable_patterns)]
            _ => Err(SdkError::StorageError(format!(
                "Unsupported wasm storage backend: {:?}. Supported backends: IndexedDb, SqliteWasm, Memory",
                backend
            ))),
        }
    }

    /// Create the SDK-side P2P mailbox storage from the same backend family (WASM).
    #[cfg(feature = "p2p")]
    #[cfg(target_arch = "wasm32")]
    pub async fn create_p2p_mailbox_storage_with_app_id(
        backend: &StorageBackend,
        app_id: i64,
    ) -> Result<Arc<dyn P2pMailboxStore>> {
        let normalized_app_id = app_id.max(0);
        match backend {
            StorageBackend::IndexedDb { database_name } => {
                let storage = super::indexeddb_impl::IndexedDbSdkStorage::new_with_app_id(
                    database_name,
                    normalized_app_id,
                )
                .await?;
                Ok(Arc::new(storage))
            }
            #[cfg(feature = "sqlite")]
            StorageBackend::SqliteWasm { database_name } => {
                let storage = super::sqlite_wasm_impl::SqliteWasmSdkStorage::new_with_app_id(
                    database_name,
                    normalized_app_id,
                )
                .await?;
                Ok(Arc::new(storage))
            }
            #[cfg(not(feature = "sqlite"))]
            StorageBackend::SqliteWasm { .. } => Err(SdkError::StorageError(
                "SqliteWasm P2P mailbox backend requires feature `sqlite`".to_string(),
            )),
            StorageBackend::Memory => Ok(Arc::new(MemoryP2pStorage::new(normalized_app_id))),
            #[allow(unreachable_patterns)]
            _ => Err(SdkError::StorageError(format!(
                "Unsupported wasm P2P mailbox storage backend: {:?}. Supported backends: IndexedDb, SqliteWasm, Memory",
                backend
            ))),
        }
    }

    /// Create SDK storage from backend configuration
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn create_sdk_storage(backend: &StorageBackend) -> Result<Arc<dyn SdkStorage>> {
        Self::create_sdk_storage_with_app_id(backend, 0).await
    }

    /// Create SDK storage from backend configuration (WASM)
    #[cfg(target_arch = "wasm32")]
    pub async fn create_sdk_storage(backend: &StorageBackend) -> Result<Arc<dyn SdkStorage>> {
        Self::create_sdk_storage_with_app_id(backend, 0).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(target_arch = "wasm32"))]
    use tempfile::tempdir;

    #[tokio::test]
    async fn test_create_memory_storage() {
        let backend = StorageBackend::Memory;
        let storage = StorageFactory::create_sdk_storage(&backend).await;
        assert!(storage.is_ok());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_create_rusqlite_storage() {
        let backend = StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        };
        let storage = StorageFactory::create_sdk_storage(&backend).await;
        assert!(storage.is_ok());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_create_redb_storage() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.redb");
        let backend = StorageBackend::Redb {
            path: db_path.to_string_lossy().to_string(),
        };
        let storage = StorageFactory::create_sdk_storage(&backend).await;
        assert!(storage.is_ok());
    }
}
