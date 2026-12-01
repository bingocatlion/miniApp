use std::future::Future;
use std::sync::Arc;

use im_protocol::server::OnlineDeviceRegistry;
use mp_im::push::device_presence::online_update_device_ids;
use tracing::warn;

use crate::messaging::repository_manager::RepositoryManager;
use crate::repository::{DatabaseBackend, RepositoryError};
use crate::updates::traits::callbacks::UpdatesCallbackProvider;

const DEFAULT_UNREAD_SCAN_LIMIT: u32 = 512;

/// Backend 侧回调提供者（供 updates 模块按需拉取外部数据）。
pub struct BackendCallbackProvider {
    repository_manager: Arc<RepositoryManager>,
    max_unread_scan_limit: u32,
    online_registry: Option<Arc<OnlineDeviceRegistry>>,
}

impl BackendCallbackProvider {
    /// Creates a repository-backed unread callback with no live connection directory attached.
    pub fn new(repository_manager: Arc<RepositoryManager>) -> Self {
        Self {
            repository_manager,
            max_unread_scan_limit: DEFAULT_UNREAD_SCAN_LIMIT,
            online_registry: None,
        }
    }

    /// Uses the host's Wire2 connection directory for local realtime device targets.
    pub fn with_online_registry(mut self, registry: Arc<OnlineDeviceRegistry>) -> Self {
        self.online_registry = Some(registry);
        self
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
        let Some(registry) = self.online_registry.as_deref() else {
            return Vec::new();
        };
        let mut ids = online_update_device_ids(registry, app_id, user_id)
            .into_iter()
            .collect::<Vec<_>>();
        ids.sort_unstable();
        ids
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

#[cfg(test)]
mod tests {
    use super::supports_sync_unread_count;
    use crate::repository::DatabaseBackend;

    /// A stored device association alone must never qualify for realtime delivery.
    #[cfg(feature = "diesel-backend")]
    #[tokio::test]
    async fn stored_device_without_live_connection_is_not_online() {
        use super::*;
        use crate::messaging::protocol_storage::SharedServerStorage;
        use crate::messaging::repository_manager::RepositoryManagerConfig;
        use crate::repository::DatabaseManager;
        use diesel::r2d2::{ConnectionManager, Pool};
        use im_protocol::server::{
            ConnectionRole, DeviceRecord, InMemoryServerStorage, MessageServer, ServerConfig,
            ServerStorage,
        };
        use im_protocol::wire2::channel::now_us;
        use im_protocol::wire2::control::ClientAuth;
        use im_protocol::wire2::{
            ClientEndpoint, ClientHandshakeConfig, SealingConnection, TransportKind,
        };
        use mp_im::protocol::websocket::WsOutboundConnection;

        let storage = Arc::new(InMemoryServerStorage::new());
        storage
            .store_device_record(DeviceRecord {
                device_id: 1337,
                symmetric_key: vec![0; 32],
                device_info: None,
                user_id: Some(42),
                created_at: chrono::Utc::now().timestamp(),
                expires_at: i64::MAX,
            })
            .await
            .expect("persisted device association");
        let pool = Pool::builder()
            .max_size(1)
            .min_idle(Some(0))
            .build_unchecked(ConnectionManager::new("postgres://127.0.0.1:1/unused"));
        let driver = SharedServerStorage::new(storage);
        let server = MessageServer::new(Arc::new(driver.clone()), ServerConfig::default());
        let manager = RepositoryManager::with_protocol_storage(
            DatabaseManager::with_diesel_pool(pool),
            RepositoryManagerConfig::default(),
            driver,
        );
        let provider = BackendCallbackProvider::new(Arc::new(manager));

        assert_eq!(provider.user_device_ids(9, 42), Vec::<i64>::new());

        let keys = server.key_manager();
        let mut endpoint = keys.endpoint(TransportKind::Wss);
        let client_config = ClientHandshakeConfig {
            server_key: keys.pinned_key().unwrap(),
            app_ref: "fixture-app".into(),
            client_build: "updates-device-callback-test".into(),
            transport: TransportKind::Wss,
            client_static_private: [0x72; 32],
            offer: Default::default(),
            rekey: Default::default(),
        };
        let (mut client, init) =
            ClientEndpoint::connect(client_config, ClientAuth::default()).unwrap();
        let now = now_us();
        let (_, response) = endpoint.on_frame(&init, now).unwrap();
        let (_, finish) = client.on_frame(&response[0]).unwrap();
        endpoint.on_frame(&finish[0], now).unwrap();
        let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
        server
            .register_device_connection(
                27,
                SealingConnection::new(
                    WsOutboundConnection::new("live".into(), None, sender),
                    endpoint.session().unwrap(),
                ),
            )
            .await
            .unwrap();
        server
            .bind_authenticated_connection(
                "live",
                27,
                1,
                42,
                9,
                "auth-session".into(),
                "tenant".into(),
            )
            .unwrap();
        let registry = server.online_registry();
        registry
            .mark_connection_role("live", ConnectionRole::Normal)
            .unwrap();
        let provider = provider.with_online_registry(Arc::clone(registry));

        assert_eq!(provider.user_device_ids(9, 42), vec![27]);
        assert!(provider.user_device_ids(10, 42).is_empty());
    }

    #[test]
    fn mongodb_unread_count_is_not_bridged_through_a_sync_callback() {
        assert!(!supports_sync_unread_count(DatabaseBackend::MongoDB));
        assert!(!supports_sync_unread_count(DatabaseBackend::ScyllaDB));
        assert!(!supports_sync_unread_count(DatabaseBackend::FoundationDB));
        assert!(supports_sync_unread_count(DatabaseBackend::Sqlite));
    }
}
