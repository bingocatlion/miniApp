//! Optional P2P runtime wiring for [`ProtocolServer`] (cargo feature `p2p`, OFF by default).
//!
//! User decision 2026-10-27: P2P is kept but disabled by default. With the feature off this module,
//! the `p2p.*` RPC handlers, the P2P call-state cleanup worker and its metrics are not compiled,
//! registered or configured. See docs/verification/migration/fed-notes.md.

use std::sync::Arc;
use std::time::Duration;

use im_protocol::server::{MessageServer, ServerStorage};
use im_protocol::{ProtocolError, ProtocolResult};
use tracing::{debug, info, warn};

use super::ProtocolServer;
use crate::messaging::p2p_call_handlers::register_p2p_call_handlers;
#[cfg(feature = "diesel-backend")]
use crate::messaging::p2p_call_handlers::register_p2p_call_handlers_with_authority;
use crate::messaging::p2p_mailbox_handlers::register_p2p_mailbox_handlers;
use crate::messaging::p2p_peer_handlers::register_p2p_peer_handlers;
use crate::messaging::{
    connection_manager::ConnectionManager, gateway::method_registry::MethodRegistry,
};
#[cfg(feature = "diesel-backend")]
use crate::p2p::call::DieselP2pCallStateStore;
use crate::p2p::call::{
    P2pCallCleanupService, P2pCallCleanupWorker, P2pCallCleanupWorkerConfig,
    P2pCallIceServerConfig, P2pCallRelay, P2pCallService, P2pCallStateStore,
};
#[cfg(feature = "diesel-backend")]
use crate::p2p::mailbox::DieselP2pMailboxStore;
use crate::p2p::mailbox::{MemoryP2pMailboxStore, P2pMailboxService};
#[cfg(feature = "diesel-backend")]
use crate::p2p::peer::DieselP2pPeerStore;
use crate::p2p::peer::{MemoryP2pPeerStore, P2pPeerService};
#[cfg(feature = "diesel-backend")]
use crate::p2p::peer_certificate::PostgresPeerRegistrationAuthority;
#[cfg(feature = "diesel-backend")]
use crate::p2p::peer_revocation::{
    recent_revocations_for_app, P2pPeerRevocationEvent, DELIVERY_BATCH_LIMIT,
};
use crate::repository::traits::TenantAppMappingRepository;
use crate::repository::{DatabaseBackend, DatabaseManager};

/// Routes P2P signaling through the active Wire2 connections of this gateway.
struct LocalCallRelay<S: ServerStorage>(Arc<tokio::sync::RwLock<MessageServer<S>>>);

impl<S: ServerStorage> LocalCallRelay<S> {
    /// Returns only authenticated, ready connections under the canonical app binding.
    fn connection_ids(
        server: &MessageServer<S>,
        app_id: i64,
        account_id: i64,
        device_id: i64,
    ) -> impl Iterator<Item = String> {
        server
            .online_registry()
            .normal_connections_for_device(device_id)
            .into_iter()
            .filter(move |connection| {
                connection.app_id == Some(app_id)
                    && connection.user_id == Some(account_id)
                    && connection.tenant_id.is_some()
                    && connection.auth_session_id.is_some()
            })
            .map(|connection| connection.connection_id)
    }
}

#[async_trait::async_trait]
impl<S: ServerStorage + 'static> P2pCallRelay for LocalCallRelay<S> {
    async fn is_online(&self, app_id: i64, account_id: i64, device_id: i64) -> bool {
        let server = self.0.read().await;
        Self::connection_ids(&server, app_id, account_id, device_id)
            .next()
            .is_some()
    }

    async fn send(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        expires_at: i64,
        update: im_protocol::protocol::uk_update::Kind,
    ) -> bool {
        use im_protocol::protocol::{uk_updates, UkUpdate, UkUpdates, UpdateShortCtor};

        let server = self.0.read().await;
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::UpdateShort(UpdateShortCtor {
                update: Some(UkUpdate { kind: Some(update) }),
                date: i32::try_from(chrono::Utc::now().timestamp()).unwrap_or(i32::MAX),
            })),
        };
        let mut delivered = false;
        for connection_id in Self::connection_ids(&server, app_id, account_id, device_id) {
            let remaining = expires_at.saturating_sub(chrono::Utc::now().timestamp_millis());
            if remaining <= 0 {
                break;
            }
            delivered |= matches!(
                tokio::time::timeout(
                    Duration::from_millis(remaining as u64),
                    server.send_update_to_connection(account_id, &connection_id, updates.clone()),
                )
                .await,
                Ok(Ok(()))
            );
        }
        debug!(app_id, delivered, "p2p call update routed to device");
        delivered
    }
}

/// Keeps handlers linked to the active relay through gateway startup and shutdown.
pub(super) struct GatewayCallRelay {
    local: Arc<dyn P2pCallRelay>,
    #[cfg(feature = "redis-cache")]
    cluster: parking_lot::RwLock<Option<Arc<dyn P2pCallRelay>>>,
}

impl GatewayCallRelay {
    /// Builds the local relay before RPC registration or cluster startup.
    pub(super) fn new(
        server: Arc<
            tokio::sync::RwLock<
                MessageServer<crate::messaging::protocol_storage::SharedServerStorage>,
            >,
        >,
    ) -> Self {
        Self {
            local: Arc::new(LocalCallRelay(server)),
            #[cfg(feature = "redis-cache")]
            cluster: parking_lot::RwLock::new(None),
        }
    }

    /// Provides the local-only destination for cluster subscribers.
    #[cfg(feature = "redis-cache")]
    pub(super) fn local(&self) -> Arc<dyn P2pCallRelay> {
        self.local.clone()
    }

    /// Changes the active transport with the existing Redis push lifecycle.
    #[cfg(feature = "redis-cache")]
    pub(super) fn set_cluster(&self, cluster: Option<Arc<dyn P2pCallRelay>>) {
        *self.cluster.write() = cluster;
    }

    /// Clones the active relay before touching any async dependencies.
    fn active(&self) -> Arc<dyn P2pCallRelay> {
        #[cfg(feature = "redis-cache")]
        if let Some(cluster) = self.cluster.read().clone() {
            return cluster;
        }
        self.local.clone()
    }
}

#[async_trait::async_trait]
impl P2pCallRelay for GatewayCallRelay {
    async fn is_online(&self, app_id: i64, account_id: i64, device_id: i64) -> bool {
        self.active().is_online(app_id, account_id, device_id).await
    }

    async fn send(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        expires_at: i64,
        update: im_protocol::protocol::uk_update::Kind,
    ) -> bool {
        self.active()
            .send(app_id, account_id, device_id, expires_at, update)
            .await
    }
}

/// Delivers a peer revocation using connection-level app isolation.
#[cfg(feature = "diesel-backend")]
async fn deliver_peer_revocation<S: ServerStorage>(
    server: &MessageServer<S>,
    recipients: Vec<i64>,
    event: &P2pPeerRevocationEvent,
) -> usize {
    let mut delivered = 0;
    for user in recipients {
        match server
            .broadcast_update_to_user_for_app(user, event.app_id, event.update_for(user))
            .await
        {
            Ok(count) => delivered += count,
            Err(_) => debug!(
                app_id = event.app_id,
                "peer revocation recipient could not be reached"
            ),
        }
    }
    delivered
}

/// Positive local app scope swept by the P2P call cleanup worker (empty when unset).
pub(super) fn p2p_call_cleanup_local_app_ids(local_app_id: i64) -> Vec<i64> {
    if local_app_id > 0 {
        vec![local_app_id]
    } else {
        Vec::new()
    }
}

/// Return negative tenant-local app ids configured through `P2P_CALL_CLEANUP_TENANT_APP_IDS`.
pub(super) fn p2p_call_cleanup_tenant_app_ids_from_env() -> Vec<i64> {
    let app_ids = std::env::var("P2P_CALL_CLEANUP_TENANT_APP_IDS")
        .ok()
        .into_iter()
        .flat_map(|values| {
            values
                .split(',')
                .map(str::trim)
                .filter_map(|value| value.parse::<i64>().ok())
                .filter(|app_id| *app_id < 0)
                .collect::<Vec<_>>()
        });

    P2pCallCleanupWorkerConfig::dedupe_nonzero_app_ids(app_ids)
}

#[derive(Clone)]
pub(super) struct P2pCallCleanupAppScopeResolver {
    local_app_id: i64,
    tenant_local_app_source: Option<Arc<dyn Fn() -> Vec<i64> + Send + Sync>>,
    tenant_app_mapping_repository: Option<Arc<dyn TenantAppMappingRepository>>,
}

impl P2pCallCleanupAppScopeResolver {
    pub(super) fn local_only(local_app_id: i64) -> Self {
        Self {
            local_app_id,
            tenant_local_app_source: None,
            tenant_app_mapping_repository: None,
        }
    }

    pub(super) fn with_tenant_app_mapping_repository(
        local_app_id: i64,
        tenant_app_mapping_repository: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            local_app_id,
            tenant_local_app_source: None,
            tenant_app_mapping_repository: Some(tenant_app_mapping_repository),
        }
    }

    #[cfg(test)]
    pub(super) fn with_tenant_local_app_source(
        local_app_id: i64,
        tenant_local_app_source: Arc<dyn Fn() -> Vec<i64> + Send + Sync>,
    ) -> Self {
        Self {
            local_app_id,
            tenant_local_app_source: Some(tenant_local_app_source),
            tenant_app_mapping_repository: None,
        }
    }

    pub(super) fn resolve(&self) -> Vec<i64> {
        let explicit_app_ids = P2pCallCleanupWorkerConfig::explicit_app_ids_from_env();
        if !explicit_app_ids.is_empty() {
            return explicit_app_ids;
        }

        let mut app_ids = p2p_call_cleanup_tenant_app_ids_from_env();
        if let Some(source) = &self.tenant_local_app_source {
            app_ids.extend(source().into_iter().filter(|app_id| *app_id < 0));
        }
        app_ids.extend(p2p_call_cleanup_local_app_ids(self.local_app_id));

        P2pCallCleanupWorkerConfig::dedupe_nonzero_app_ids(app_ids)
    }

    pub(super) async fn resolve_async(&self) -> Vec<i64> {
        let explicit_app_ids = P2pCallCleanupWorkerConfig::explicit_app_ids_from_env();
        if !explicit_app_ids.is_empty() {
            return explicit_app_ids;
        }

        let mut app_ids = p2p_call_cleanup_tenant_app_ids_from_env();
        if let Some(source) = &self.tenant_local_app_source {
            app_ids.extend(source().into_iter().filter(|app_id| *app_id < 0));
        }
        if let Some(repository) = &self.tenant_app_mapping_repository {
            match repository.list_negative_app_ids().await {
                Ok(repository_app_ids) => app_ids.extend(repository_app_ids),
                Err(err) => {
                    warn!(
                        "P2P call cleanup tenant app repository source unavailable: {}",
                        err
                    );
                }
            }
        }
        app_ids.extend(p2p_call_cleanup_local_app_ids(self.local_app_id));

        P2pCallCleanupWorkerConfig::dedupe_nonzero_app_ids(app_ids)
    }
}

impl ProtocolServer {
    /// Registers the `p2p.peer.*`, `p2p.mailbox.*` and `p2p.call.*` handlers and the call-state cleanup
    /// worker for the active storage backend (SQL stores when a diesel pool exists, memory otherwise).
    pub(super) fn register_p2p_handlers(
        &self,
        registry: &mut MethodRegistry,
        db_manager: &DatabaseManager,
        _connection_manager: Arc<ConnectionManager>,
    ) -> ProtocolResult<()> {
        debug!(backend = ?db_manager.backend(), "registering optional P2P handlers");
        match db_manager.backend() {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel | DatabaseBackend::MySql | DatabaseBackend::Sqlite => {
                if let Some(pool) = db_manager.diesel_pool().cloned() {
                    let authority = PostgresPeerRegistrationAuthority::new(
                        pool.clone(),
                        Arc::new(crate::worker::SystemClock),
                    );
                    let store = DieselP2pPeerStore::new(pool)
                        .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
                    register_p2p_peer_handlers(
                        registry,
                        Arc::new(P2pPeerService::new(store)),
                        Some(Arc::new(authority)),
                    );
                } else {
                    warn!("P2P peer SQL pool unavailable; using non-persistent memory store");
                    register_p2p_peer_handlers(
                        registry,
                        Arc::new(P2pPeerService::new(MemoryP2pPeerStore::default())),
                        None,
                    );
                }
            }
            _ => {
                warn!(
                        "P2P peer persistent store is not implemented for {:?}; using non-persistent memory store",
                        db_manager.backend()
                    );
                register_p2p_peer_handlers(
                    registry,
                    Arc::new(P2pPeerService::new(MemoryP2pPeerStore::default())),
                    None,
                );
            }
        }

        match db_manager.backend() {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel | DatabaseBackend::MySql | DatabaseBackend::Sqlite => {
                if let Some(pool) = db_manager.diesel_pool().cloned() {
                    let store = DieselP2pMailboxStore::new(pool.clone())
                        .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
                    let call_state_store = DieselP2pCallStateStore::new(pool.clone())
                        .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
                    self.register_p2p_call_cleanup_worker_with_scope_resolver(
                        call_state_store.clone(),
                        P2pCallCleanupAppScopeResolver::with_tenant_app_mapping_repository(
                            self.resolved_local_app_id(),
                            db_manager.tenant_app_mapping_repository(),
                        ),
                    );
                    let authority = Arc::new(PostgresPeerRegistrationAuthority::new(
                        pool.clone(),
                        Arc::new(crate::worker::SystemClock),
                    ));
                    self.register_p2p_peer_revocation_delivery(pool, _connection_manager);
                    let service = Arc::new(P2pMailboxService::new(store));
                    register_p2p_mailbox_handlers(registry, Arc::clone(&service));
                    register_p2p_call_handlers_with_authority(
                        registry,
                        Arc::new(
                            P2pCallService::with_state_store(
                                service,
                                P2pCallIceServerConfig::from_env(),
                                call_state_store,
                            )
                            .with_relay(self.p2p_call_relay.clone()),
                        ),
                        Some(authority),
                    );
                } else {
                    warn!("P2P mailbox SQL pool unavailable; using non-persistent memory store");
                    let service =
                        Arc::new(P2pMailboxService::new(MemoryP2pMailboxStore::default()));
                    register_p2p_mailbox_handlers(registry, Arc::clone(&service));
                    register_p2p_call_handlers(
                        registry,
                        Arc::new(P2pCallService::new(
                            service,
                            P2pCallIceServerConfig::from_env(),
                        )),
                    );
                }
            }
            // Keep the fail-closed memory fallback for partial feature builds. When every
            // native backend is compiled, the preceding arms are exhaustive.
            _ => {
                warn!(
                        "P2P mailbox persistent store is not implemented for {:?}; using non-persistent memory store",
                        db_manager.backend()
                    );
                let service = Arc::new(P2pMailboxService::new(MemoryP2pMailboxStore::default()));
                register_p2p_mailbox_handlers(registry, Arc::clone(&service));
                register_p2p_call_handlers(
                    registry,
                    Arc::new(P2pCallService::new(
                        service,
                        P2pCallIceServerConfig::from_env(),
                    )),
                );
            }
        }
        Ok(())
    }

    /// Polls committed peer revocations for apps connected on this protocol node.
    #[cfg(feature = "diesel-backend")]
    fn register_p2p_peer_revocation_delivery(
        &self,
        pool: crate::db::DbPool,
        connections: Arc<ConnectionManager>,
    ) {
        use std::collections::HashMap;

        let Some(mut shutdown) = self.shutdown_tx.as_ref().map(|tx| tx.subscribe()) else {
            return;
        };
        let server = Arc::clone(&self.message_server);
        let task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut cursors = HashMap::<i64, i64>::new();
            loop {
                tokio::select! {
                    _ = shutdown.recv() => break,
                    _ = interval.tick() => {}
                }
                let apps = connections.connected_app_ids();
                cursors.retain(|app_id, _| apps.contains(app_id));
                let mut pending = false;
                for app_id in apps {
                    let cursor = cursors.entry(app_id).or_default();
                    let result = tokio::select! {
                        _ = shutdown.recv() => return,
                        result = recent_revocations_for_app(&pool, app_id, *cursor) => result,
                    };
                    let events = match result {
                        Ok(events) => events,
                        Err(_) => {
                            warn!(
                                app_id,
                                "peer revocation delivery could not read the app stream"
                            );
                            continue;
                        }
                    };
                    pending |= events.len() == DELIVERY_BATCH_LIMIT;
                    for event in events {
                        let recipients = connections.get_connected_user_ids_for_app(app_id);
                        let delivered = tokio::select! {
                            _ = shutdown.recv() => return,
                            delivered = async {
                                let server = server.read().await;
                                deliver_peer_revocation(&server, recipients, &event).await
                            } => delivered,
                        };
                        *cursor = event.id;
                        debug!(
                            app_id,
                            event_id = event.id,
                            delivered,
                            "peer revocation delivered to local connections"
                        );
                    }
                }
                if pending {
                    interval.reset_immediately();
                }
            }
        });
        self.p2p_runtime_tasks.lock().push(task);
    }

    pub(super) fn register_p2p_call_cleanup_worker<C>(&self, store: C, local_app_id: i64)
    where
        C: P2pCallStateStore,
    {
        self.register_p2p_call_cleanup_worker_with_scope_resolver(
            store,
            P2pCallCleanupAppScopeResolver::local_only(local_app_id),
        );
    }

    pub(super) fn register_p2p_call_cleanup_worker_with_scope_resolver<C>(
        &self,
        store: C,
        scope_resolver: P2pCallCleanupAppScopeResolver,
    ) where
        C: P2pCallStateStore,
    {
        if !P2pCallCleanupWorkerConfig::enabled_from_env() {
            debug!("P2P call cleanup worker disabled by P2P_CALL_CLEANUP_ENABLED=false");
            return;
        }

        if P2pCallCleanupWorkerConfig::requires_explicit_app_ids_from_env()
            && !P2pCallCleanupWorkerConfig::has_explicit_app_ids_env()
        {
            warn!(
                "P2P call cleanup worker skipped: P2P_CALL_CLEANUP_REQUIRE_EXPLICIT_APP_IDS=true but P2P_CALL_CLEANUP_APP_IDS has no non-zero app_id"
            );
            return;
        }

        let config =
            P2pCallCleanupWorkerConfig::from_env_with_default_app_ids(scope_resolver.resolve());
        if config.app_ids.is_empty() {
            warn!("P2P call cleanup worker skipped: no non-zero app_id configured");
            return;
        }

        let interval_duration = P2pCallCleanupWorkerConfig::interval_from_env();
        let worker = P2pCallCleanupWorker::new(P2pCallCleanupService::new(store), config.clone());
        let Some(shutdown_rx) = self.shutdown_tx.as_ref().map(|tx| tx.subscribe()) else {
            warn!("P2P call cleanup worker skipped: shutdown channel unavailable");
            return;
        };
        let system_metrics = Arc::clone(&self.system_metrics);
        let cleanup_stats = Arc::clone(&self.p2p_call_cleanup_stats);
        let handle = tokio::spawn(async move {
            let result = worker
                .run_until_shutdown_with_app_ids_async(
                    interval_duration,
                    shutdown_rx,
                    move || {
                        let scope_resolver = scope_resolver.clone();
                        async move { scope_resolver.resolve_async().await }
                    },
                    move |stats| {
                        *cleanup_stats.write() = stats.clone();
                        if let Some(metrics) = system_metrics.read().clone() {
                            metrics.set_p2p_call_cleanup_stats(&stats);
                        }
                    },
                )
                .await;
            if let Err(err) = result {
                warn!("P2P call cleanup worker stopped with error: {}", err);
            }
        });
        self.p2p_runtime_tasks.lock().push(handle);
        info!(
            app_ids = ?config.app_ids,
            retention_ms = config.retention_ms,
            interval_ms = interval_duration.as_millis(),
            "P2P call cleanup worker started"
        );
    }

    pub(super) async fn drain_p2p_runtime_tasks(&self) {
        let handles = {
            let mut tasks = self.p2p_runtime_tasks.lock();
            std::mem::take(&mut *tasks)
        };
        for handle in handles {
            match tokio::time::timeout(Duration::from_secs(5), handle).await {
                Ok(Ok(())) => {}
                Ok(Err(err)) => warn!("P2P runtime task join failed: {}", err),
                Err(_) => warn!("P2P runtime task did not stop before timeout"),
            }
        }
    }
}

#[cfg(all(test, feature = "diesel-backend"))]
mod tests {
    use super::*;
    use im_protocol::{
        protocol::{uk_update, uk_updates},
        server::{
            ConnectionContext, ConnectionRole, DeviceContext, InMemoryServerStorage, ServerConfig,
        },
        transport::Connection,
        wire2::{channel::SecureSink, uk},
    };
    use tokio::sync::mpsc;

    struct CapturedPush {
        id: String,
        frames: mpsc::UnboundedSender<Vec<u8>>,
    }

    #[async_trait::async_trait]
    impl Connection for CapturedPush {
        /// Records the outbound production Wire2 frame.
        async fn send(&mut self, data: &[u8]) -> ProtocolResult<()> {
            self.frames
                .send(data.to_vec())
                .map_err(|_| ProtocolError::InternalError("fixture receiver closed".into()))
        }

        /// The capture sink is used only for server output.
        async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
            Err(ProtocolError::InternalError(
                "fixture has no incoming frames".into(),
            ))
        }

        /// Releases the test transport.
        async fn close(&mut self) -> ProtocolResult<()> {
            Ok(())
        }

        /// Indicates whether the test receiver is available.
        fn is_connected(&self) -> bool {
            !self.frames.is_closed()
        }

        /// Identifies the precise socket bound to one app.
        fn connection_id(&self) -> String {
            self.id.clone()
        }

        /// The fixture has no network address.
        fn remote_addr(&self) -> Option<String> {
            None
        }
    }

    impl SecureSink for CapturedPush {}

    /// Registers one authenticated connection in the runtime's real wire registry.
    fn connect(
        server: &MessageServer<InMemoryServerStorage>,
        id: &str,
        app_id: i64,
        role: ConnectionRole,
    ) -> mpsc::UnboundedReceiver<Vec<u8>> {
        let (frames, receiver) = mpsc::unbounded_channel();
        let device = DeviceContext::new(
            800,
            CapturedPush {
                id: id.into(),
                frames,
            },
        );
        server.online_registry().register_connection_context(
            ConnectionContext::from_device_context(id.into(), 1, role, &device),
        );
        server
            .bind_authenticated_connection(
                id,
                800,
                1,
                502,
                app_id,
                "fixture-auth".into(),
                "fixture-tenant".into(),
            )
            .unwrap();
        receiver
    }

    /// Sends one real PUSH and avoids crossing apps even for the same user and device.
    #[tokio::test]
    async fn p2p_peer_revocation_reaches_only_matching_app_connections() {
        let server = MessageServer::new(
            Arc::new(InMemoryServerStorage::new()),
            ServerConfig::default(),
        );
        let mut same_app = connect(&server, "same-app", 401, ConnectionRole::Normal);
        let mut other_app = connect(&server, "other-app", 402, ConnectionRole::Normal);
        let mut file_only = connect(&server, "file-only", 401, ConnectionRole::FileTransferOnly);
        let event = P2pPeerRevocationEvent {
            id: 10,
            app_id: 401,
            account_id: 501,
            device_id: 601,
            date: 1800000000,
        };
        assert_eq!(deliver_peer_revocation(&server, vec![502], &event).await, 1);
        let frame = same_app.try_recv().unwrap();
        assert!(other_app.try_recv().is_err());
        assert!(file_only.try_recv().is_err());
        let updates = uk::decode_push(&uk::decode_serialized_push(&frame).unwrap()).unwrap();
        let Some(uk_updates::Kind::UpdateShort(update)) = updates.kind else {
            panic!("expected a short peer update");
        };
        let Some(uk_update::Kind::UpdateP2pPeerExpired(upd)) = update.update.unwrap().kind else {
            panic!("expected a peer expiry frame");
        };
        assert_eq!(upd.peer.unwrap().device_id, 601);
        assert_eq!(upd.reason, "device_revoked");
    }
}
