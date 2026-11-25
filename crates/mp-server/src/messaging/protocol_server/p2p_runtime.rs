//! Optional P2P runtime wiring for [`ProtocolServer`] (cargo feature `p2p`, OFF by default).
//!
//! User decision 2026-10-27: P2P is kept but disabled by default. With the feature off this module,
//! the `p2p.*` RPC handlers, the P2P call-state cleanup worker and its metrics are not compiled,
//! registered or configured. See docs/verification/migration/fed-notes.md.

use std::sync::Arc;
use std::time::Duration;

use im_protocol::{ProtocolError, ProtocolResult};
use tracing::{debug, info, warn};

use super::ProtocolServer;
use crate::messaging::gateway::method_registry::MethodRegistry;
use crate::messaging::p2p_call_handlers::register_p2p_call_handlers;
use crate::messaging::p2p_mailbox_handlers::register_p2p_mailbox_handlers;
use crate::messaging::p2p_peer_handlers::register_p2p_peer_handlers;
#[cfg(feature = "diesel-backend")]
use crate::p2p::call::DieselP2pCallStateStore;
use crate::p2p::call::{
    P2pCallCleanupService, P2pCallCleanupWorker, P2pCallCleanupWorkerConfig,
    P2pCallIceServerConfig, P2pCallService, P2pCallStateStore,
};
#[cfg(feature = "diesel-backend")]
use crate::p2p::mailbox::DieselP2pMailboxStore;
use crate::p2p::mailbox::{MemoryP2pMailboxStore, P2pMailboxService};
#[cfg(feature = "diesel-backend")]
use crate::p2p::peer::DieselP2pPeerStore;
use crate::p2p::peer::{MemoryP2pPeerStore, P2pPeerService};
#[cfg(feature = "diesel-backend")]
use crate::p2p::peer_certificate::PostgresPeerRegistrationAuthority;
use crate::repository::traits::TenantAppMappingRepository;
use crate::repository::{DatabaseBackend, DatabaseManager};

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
                    let service = Arc::new(P2pMailboxService::new(store));
                    register_p2p_mailbox_handlers(registry, Arc::clone(&service));
                    register_p2p_call_handlers(
                        registry,
                        Arc::new(P2pCallService::with_state_store(
                            service,
                            P2pCallIceServerConfig::from_env(),
                            call_state_store,
                        )),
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
        let cleanup_enabled = std::env::var("P2P_CALL_CLEANUP_ENABLED")
            .ok()
            .and_then(|value| value.parse::<bool>().ok())
            .unwrap_or(true);
        if !cleanup_enabled {
            debug!("P2P call cleanup worker disabled by P2P_CALL_CLEANUP_ENABLED=false");
            return;
        }

        let require_explicit_app_ids = std::env::var("P2P_CALL_CLEANUP_REQUIRE_EXPLICIT_APP_IDS")
            .ok()
            .and_then(|value| value.parse::<bool>().ok())
            .unwrap_or(false);
        if require_explicit_app_ids && !P2pCallCleanupWorkerConfig::has_explicit_app_ids_env() {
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

        let interval_duration = std::env::var("P2P_CALL_CLEANUP_INTERVAL_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .map(Duration::from_millis)
            .unwrap_or_else(|| Duration::from_secs(60));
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
        self.p2p_call_cleanup_tasks.lock().push(handle);
        info!(
            app_ids = ?config.app_ids,
            retention_ms = config.retention_ms,
            interval_ms = interval_duration.as_millis(),
            "P2P call cleanup worker started"
        );
    }

    pub(super) async fn drain_p2p_call_cleanup_tasks(&self) {
        let handles = {
            let mut tasks = self.p2p_call_cleanup_tasks.lock();
            std::mem::take(&mut *tasks)
        };
        for handle in handles {
            match tokio::time::timeout(Duration::from_secs(5), handle).await {
                Ok(Ok(())) => {}
                Ok(Err(err)) => warn!("P2P call cleanup worker join failed: {}", err),
                Err(_) => warn!("P2P call cleanup worker did not stop before timeout"),
            }
        }
    }
}
