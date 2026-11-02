//! Updates存储工厂

use super::backend::UpdatesStorageBackend;
use super::storage::{Result, UpdatesStorage};
use crate::errors::SdkError;
use std::sync::Arc;

/// Updates存储工厂
pub struct UpdatesStorageFactory;

impl UpdatesStorageFactory {
    /// 创建Updates存储实例
    #[cfg(not(target_arch = "wasm32"))]
    pub fn create(backend: &UpdatesStorageBackend, app_id: i64) -> Result<Arc<dyn UpdatesStorage>> {
        match backend {
            UpdatesStorageBackend::Rusqlite { path } => {
                let storage =
                    super::native_storage::RusqliteUpdatesStorage::open_with_app_id(path, app_id)?;
                Ok(Arc::new(storage))
            }
            UpdatesStorageBackend::Redb { path } => {
                let storage =
                    super::redb_storage::RedbUpdatesStorage::open_with_app_id(path, app_id)?;
                Ok(Arc::new(storage))
            }
            UpdatesStorageBackend::Memory => {
                let storage = super::native_storage::RusqliteUpdatesStorage::open_with_app_id(
                    ":memory:", app_id,
                )?;
                Ok(Arc::new(storage))
            }
            #[allow(unreachable_patterns)]
            _ => Err(SdkError::StorageError(format!(
                "Unsupported native updates backend: {:?}. Supported backends: Rusqlite, Redb, Memory",
                backend
            ))),
        }
    }

    /// 创建Updates存储实例（WASM）
    #[cfg(target_arch = "wasm32")]
    pub fn create(backend: &UpdatesStorageBackend, app_id: i64) -> Result<Arc<dyn UpdatesStorage>> {
        match backend {
            UpdatesStorageBackend::IndexedDb { database_name } => {
                let storage =
                    super::wasm_storage::WasmUpdatesStorage::open_sync_with_app_id(database_name, app_id)?;
                Ok(Arc::new(storage))
            }
            UpdatesStorageBackend::SqliteWasm { database_name } => {
                let storage =
                    super::wasm_storage::WasmUpdatesStorage::open_sync_with_app_id(database_name, app_id)?;
                Ok(Arc::new(storage))
            }
            UpdatesStorageBackend::Memory => {
                let storage = super::wasm_storage::WasmUpdatesStorage::open_sync_with_app_id(
                    "memory",
                    app_id,
                )?;
                Ok(Arc::new(storage))
            }
            #[allow(unreachable_patterns)]
            _ => Err(SdkError::StorageError(format!(
                "Unsupported wasm updates backend: {:?}. Supported backends: IndexedDb, SqliteWasm, Memory",
                backend
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_arch = "wasm32"))]
    use super::*;
    #[cfg(not(target_arch = "wasm32"))]
    use tempfile::tempdir;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_create_memory_backend_uses_in_memory_sqlite_storage() {
        let storage = UpdatesStorageFactory::create(&UpdatesStorageBackend::Memory, 2026)
            .expect("create updates memory backend");

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");

        runtime.block_on(async {
            let state = crate::updates::types::LocalUpdatesState {
                app_id: 2026,
                pts: 11,
                qts: 22,
                date: 33,
                seq: 44,
            };
            storage
                .save_updates_state(&state)
                .await
                .expect("save updates state");
            let loaded = storage
                .get_updates_state()
                .await
                .expect("load updates state");
            assert_eq!(loaded.pts, 11);
            assert_eq!(loaded.qts, 22);
            assert_eq!(loaded.date, 33);
            assert_eq!(loaded.seq, 44);
            assert_eq!(loaded.app_id, 2026);
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_create_redb_backend_roundtrip_without_eager_sidecar_creation() {
        let dir = tempdir().expect("create tempdir");
        let redb_path = dir.path().join("sdk_data.redb");
        let updates_sidecar_path = format!("{}.updates.sqlite", redb_path.to_string_lossy());

        let storage = UpdatesStorageFactory::create(
            &UpdatesStorageBackend::Redb {
                path: redb_path.to_string_lossy().to_string(),
            },
            2026,
        )
        .expect("create updates storage with redb backend");

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");

        runtime.block_on(async {
            let state = crate::updates::types::LocalUpdatesState {
                app_id: 2026,
                pts: 101,
                qts: 202,
                date: 303,
                seq: 404,
            };
            storage
                .save_updates_state(&state)
                .await
                .expect("save updates state into redb");
            let loaded = storage
                .get_updates_state()
                .await
                .expect("load updates state from redb");
            assert_eq!(loaded.pts, 101);
            assert_eq!(loaded.qts, 202);
            assert_eq!(loaded.date, 303);
            assert_eq!(loaded.seq, 404);
            assert_eq!(loaded.app_id, 2026);
        });

        assert!(
            !std::path::Path::new(updates_sidecar_path.as_str()).exists(),
            "updates sidecar sqlite should not be created eagerly for redb backend"
        );
    }
}
