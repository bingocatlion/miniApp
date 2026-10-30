use std::future::Future;
use std::sync::Arc;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::server::ServerStorage;
use tracing::warn;

use crate::messaging::repository_manager::RepositoryManager;
use crate::repository::{DatabaseBackend, RepositoryError};
use crate::updates::traits::callbacks::UpdatesCallbackProvider;

const DEFAULT_UNREAD_SCAN_LIMIT: u32 = 512;

/// Backend 侧回调提供者（供 updates 模块按需拉取外部数据）。
pub struct BackendCallbackProvider {
    repository_manager: Arc<RepositoryManager>,
    max_unread_scan_limit: u32,
}

impl BackendCallbackProvider {
    pub fn new(repository_manager: Arc<RepositoryManager>) -> Self {
        Self {
            repository_manager,
            max_unread_scan_limit: DEFAULT_UNREAD_SCAN_LIMIT,
        }
    }

    fn clamp_i64_to_i32(value: i64) -> i32 {
        if value > i32::MAX as i64 {
            i32::MAX
        } else if value < i32::MIN as i64 {
            i32::MIN
        } else {
            value as i32
        }
    }
}

impl UpdatesCallbackProvider for BackendCallbackProvider {
    fn unread_count(&self, app_id: i64, user_id: i64) -> i32 {
        let backend = self.repository_manager.database_manager().backend();
        if !supports_sync_unread_count(backend) {
            warn!(
                target: "updates.callback_provider",
                app_id,
                user_id,
                backend = backend.metric_label(),
                "unread count is unavailable through the synchronous updates callback; fallback to 0"
            );
            return 0;
        }

        let message_repo = self
            .repository_manager
            .database_manager()
            .message_repository();
        let target_user_id = user_id.to_string();
        match block_on_repository(message_repo.find_latest_by_target_for_app(
            app_id,
            "user",
            target_user_id.as_str(),
            self.max_unread_scan_limit,
        )) {
            Ok(messages) => Self::clamp_i64_to_i32(messages.len() as i64),
            Err(err) => {
                warn!(
                    target: "updates.callback_provider",
                    app_id,
                    user_id,
                    error = %err,
                    "failed to resolve unread count, fallback to 0"
                );
                0
            }
        }
    }

    fn user_device_ids(&self, app_id: i64, user_id: i64) -> Vec<i64> {
        let storage = Arc::clone(self.repository_manager.protocol_storage());
        match block_on_protocol(storage.get_all_device_records()) {
            Ok(records) => {
                let mut device_ids: Vec<i64> = records
                    .into_iter()
                    .filter_map(|record| {
                        if record.user_id == Some(user_id) {
                            Some(record.device_id)
                        } else {
                            None
                        }
                    })
                    .collect();
                device_ids.sort_unstable();
                device_ids.dedup();
                device_ids
            }
            Err(err) => {
                warn!(
                    target: "updates.callback_provider",
                    app_id,
                    user_id,
                    error = %err,
                    "failed to resolve user device ids, fallback to empty list"
                );
                Vec::new()
            }
        }
    }
}

/// Async-native database clients cannot safely be driven through this synchronous callback.
///
/// The updates callback contract is synchronous. Creating a second Tokio runtime for an async
/// driver while already executing inside Tokio can indefinitely block its I/O. Keep this
/// fail-closed until the callback contract becomes async.
fn supports_sync_unread_count(backend: DatabaseBackend) -> bool {
    matches!(
        backend,
        DatabaseBackend::Diesel | DatabaseBackend::MySql | DatabaseBackend::Sqlite
    )
}

fn block_on_repository<F, T>(future: F) -> Result<T, RepositoryError>
where
    F: Future<Output = Result<T, RepositoryError>> + Send,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| RepositoryError::Internal(format!("runtime build failed: {}", e)))?;
        runtime.block_on(future)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(RepositoryError::Internal(
                "repo runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

fn block_on_protocol<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = ProtocolResult<T>> + Send,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| ProtocolError::InternalError(format!("runtime build failed: {}", e)))?;
        runtime.block_on(future)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(ProtocolError::InternalError(
                "protocol runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

#[cfg(test)]
mod tests {
    use super::supports_sync_unread_count;
    use crate::repository::DatabaseBackend;

    #[test]
    fn mongodb_unread_count_is_not_bridged_through_a_sync_callback() {
        assert!(!supports_sync_unread_count(DatabaseBackend::MongoDB));
        assert!(!supports_sync_unread_count(DatabaseBackend::ScyllaDB));
        assert!(!supports_sync_unread_count(DatabaseBackend::FoundationDB));
        assert!(supports_sync_unread_count(DatabaseBackend::Sqlite));
    }
}
