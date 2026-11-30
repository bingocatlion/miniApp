#![allow(dead_code)]

//! Protocol Server Implementation
//!
//! This module implements the ProtocolServer struct that integrates im-protocol
//! with the existing Actix Web backend messaging infrastructure.
//!
//! Requirements:
//! - 1.1: Backend messaging module initialization with im-protocol functionality
//! - 1.2: Client authentication using im-protocol's authentication mechanisms
//! - 1.3: Message processing using im-protocol's decryption and routing capabilities
//! - 1.4: Message routing using im-protocol's routing logic
//! - 1.5: Compatibility with existing Actix Web infrastructure

use actix_web::web;
#[cfg(any(test, all(feature = "diesel-backend", feature = "scylla-backend")))]
use im_protocol::server::rpc::RpcHandler;
use mp_im::protocol::websocket::SocketCleanup;
use mp_im::push::endpoint_outbox::{
    configured_poll_interval, DeviceTokenEndpointOutboxDispatcher as SharedEndpointOutboxDispatcher,
};
use mp_im::routing::rpc_registry::GatewayDispatchHandler;
use mp_im::PeriodicTask;

#[cfg(feature = "diesel-backend")]
use crate::db::DbPool;

const PROTOCOL_SYSTEM_USER_ID: i64 = 1;
const PROTOCOL_USER_MIN_ID: i64 = crate::messaging::protocol_id_allocator::USER_MIN_ID;
const PROTOCOL_USER_MAX_ID: i64 = crate::messaging::protocol_id_allocator::USER_MAX_ID;

/// Local app scope of this server (`server.default_app_id`, defaults to 1).
fn local_app_id_from_config() -> i64 {
    crate::config::get_default_app_id()
}

/// Optional P2P runtime wiring (handlers, call-state cleanup worker); compiled only with feature `p2p`.
#[cfg(feature = "im")]
mod p2p_runtime;
#[cfg(feature = "diesel-backend")]
mod platform_revocation;
#[cfg(all(test, feature = "im"))]
use p2p_runtime::{p2p_call_cleanup_local_app_ids, P2pCallCleanupAppScopeResolver};

fn normalize_protocol_app_id(app_id: i64) -> i64 {
    if app_id > 0 {
        app_id
    } else {
        local_app_id_from_config()
    }
}

use im_protocol::{
    server::{MessageServer, ServerConfig},
    ProtocolError, ProtocolResult,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::messaging::auth_handlers::{register_account_security_handlers, register_auth_handlers};
use crate::messaging::chat_handlers::register_chat_handlers;
use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::device_token_handlers::register_public_device_token_handlers;
use crate::messaging::file_gateway_handlers::register_file_handlers;
use crate::messaging::gateway::audit::TracingAuditSink;
use crate::messaging::gateway::rate_limiter::RateLimitConfig;
use crate::messaging::gateway::{
    method_registry::{MethodMeta, MethodRegistry},
    GatewayAuditLogger, RateLimiter,
};
use crate::messaging::init_connection_handler::{
    production_nested_method_policies, InitConnectionHandler,
};
use crate::messaging::message_ops_handlers::register_message_op_handlers_with_manager;
use crate::messaging::messages_received_queue_handler::{
    register_messages_msgs_ack_handler, register_messages_received_queue_handler,
};
use crate::messaging::messages_stub_handlers::register_messages_unsupported_handlers;
use crate::messaging::misc_stub_handlers::register_misc_unsupported_handlers_except;
use crate::messaging::performance::{MessageDeliveryOptimizer, OptimizationConfig};
use crate::messaging::protocol_storage::{
    build_protocol_storage, ProtocolStorageConfig, SharedServerStorage,
};
use crate::messaging::push_bridge::ConnectionManagerPushBridge;
use crate::messaging::update_state::{
    ChannelStateSnapshot, UpdateStateManager, UpdateStateSnapshot,
};
use crate::messaging::updates_handlers::{
    UpdatesGetChannelDifferenceHandler, UpdatesGetDifferenceHandler, UpdatesGetStateHandler,
};
use crate::messaging::upload_compat_handlers::register_upload_compat_handlers;
use crate::monitoring::{SharedSystemMetrics, SystemMetrics};
#[cfg(feature = "im")]
use crate::p2p::call::P2pCallCleanupStats;
use crate::repository::chat_channel_entities::NewAdminLogEventEntity;
use crate::repository::chat_channel_traits::*;
#[cfg(feature = "scylla-backend")]
use crate::repository::scylla_impl::ScyllaAuthorizationPolicyRepository;
use crate::repository::traits::{PagedResult, Pagination};
use crate::repository::UserRepository;
use crate::repository::{
    AuthSessionOutboxRepository, AuthorizationPolicyEventOutboxRepository,
    AuthorizationPolicyExpiryRepository, DatabaseBackend, DatabaseManager,
    ModerationReportOutboxRepository, RepositoryError,
};
use crate::security::{SecurityIsolationConfig, SecurityIsolationManager, SecurityViolation};
use crate::services::account_security::AccountSecurityService;
use crate::services::device_token_envelope::{
    DeviceTokenEnvelopeKeyProvider, UnavailableDeviceTokenEnvelopeKeyProvider,
};
use crate::services::file::FileService;
use crate::services::message_auth::MessageAuthService;
#[cfg(feature = "scylla-backend")]
use crate::services::ScyllaAuthorizationPolicyRepairDispatcher;
use crate::services::{
    AuthService, AuthSessionOutboxDispatcher, AuthorizationPolicyEventOutboxDispatcher,
    AuthorizationPolicyExpiryDispatcher, DeviceTokenEndpointOutboxDispatcher,
    ModerationReportOutboxDispatcher,
};
use crate::updates::config::UpdatesConfig;
use crate::updates::event_bus::dead_letter_replay_worker::{
    DeadLetterReplayRuntimeConfig, DeadLetterReplayWorker, DeadLetterReplayWorkerConfig,
};
use crate::updates::manager::UpdatesManager;
use crate::updates::push::{
    build_external_push_providers_from_env, ExternalPushRetryRuntimeConfig,
    ExternalPushRetryWorkerConfig, ExternalPushRuntimeHandle, ExternalPushRuntimeParts,
    ExternalPushRuntimeStartResult, ExternalPushTokenResolver,
};
#[cfg(feature = "diesel-backend")]
use crate::updates::push::{credential_source::HostScopedPushProvider, provider::CredentialSource};
use crate::updates::traits::push_delivery::PushDeliveryBridge;
#[cfg(feature = "redis-cache")]
use mp_im::push::redis_cluster;

/// Only backends with a native durable auth-session outbox may run recovery.
/// Other backends keep the fail-closed repository until their native path exists.
fn supports_auth_session_outbox_recovery(backend: DatabaseBackend) -> bool {
    matches!(
        backend,
        DatabaseBackend::Diesel
            | DatabaseBackend::MySql
            | DatabaseBackend::Sqlite
            | DatabaseBackend::MongoDB
            | DatabaseBackend::ScyllaDB
            | DatabaseBackend::FoundationDB
    )
}

/// Only backends with a native atomic report-and-intent transaction may recover
/// moderation-report delivery. Other backends remain fail-closed until their
/// native outbox implementations exist.
fn supports_moderation_report_outbox_recovery(backend: DatabaseBackend) -> bool {
    matches!(
        backend,
        DatabaseBackend::Diesel
            | DatabaseBackend::MySql
            | DatabaseBackend::Sqlite
            | DatabaseBackend::MongoDB
            | DatabaseBackend::ScyllaDB
            | DatabaseBackend::FoundationDB
    )
}

use crate::updates::traits::callbacks::SharedUpdatesCallbackProvider;
#[cfg(test)]
use crate::updates::traits::event_bus::UpdatesEventConsumer;

struct InMemoryAdminLog {
    next_id: std::sync::atomic::AtomicI64,
    events: RwLock<Vec<crate::repository::chat_channel_entities::AdminLogEventEntity>>,
}

impl InMemoryAdminLog {
    fn new() -> Self {
        Self {
            next_id: std::sync::atomic::AtomicI64::new(1),
            events: RwLock::new(Vec::new()),
        }
    }
}

#[async_trait::async_trait]
impl AdminLogRepository for InMemoryAdminLog {
    async fn create(
        &self,
        event: NewAdminLogEventEntity,
    ) -> Result<crate::repository::chat_channel_entities::AdminLogEventEntity, RepositoryError>
    {
        let id = self
            .next_id
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

        let entity = crate::repository::chat_channel_entities::AdminLogEventEntity {
            id,
            peer_id: event.peer_id,
            peer_type: event.peer_type,
            admin_id: event.admin_id,
            action: event.action,
            action_data: event.action_data,
            created_at: chrono::Utc::now(),
        };

        let mut events = self.events.write().await;
        events.push(entity.clone());
        Ok(entity)
    }
    async fn list_by_peer(
        &self,
        peer_id: i64,
        peer_type: &str,
        pagination: Pagination,
    ) -> Result<
        PagedResult<crate::repository::chat_channel_entities::AdminLogEventEntity>,
        RepositoryError,
    > {
        let events = self.events.read().await;
        let mut items: Vec<_> = events
            .iter()
            .filter(|event| event.peer_id == peer_id && event.peer_type == peer_type)
            .cloned()
            .collect();

        let total = items.len() as i64;
        let page = if pagination.page == 0 {
            1
        } else {
            pagination.page
        };
        let page_size = if pagination.page_size == 0 {
            20
        } else {
            pagination.page_size
        };
        let start = ((page - 1) * page_size) as usize;
        if start >= items.len() {
            items.clear();
        } else {
            items = items
                .into_iter()
                .skip(start)
                .take(page_size as usize)
                .collect();
        }

        Ok(PagedResult {
            items,
            total,
            page,
            page_size,
        })
    }
}

#[cfg(feature = "diesel-backend")]
/// Records protocol presence in the migrated table using the tenant bound to the host.
async fn upsert_protocol_device_profile(
    pool: DbPool,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    status: &'static str,
    authenticated_tenant: Option<Uuid>,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        use crate::repository::{diesel_impl::TenantTx, RepositoryError};
        use diesel::prelude::*;
        use diesel::sql_types::{BigInt, Text, Uuid as SqlUuid};

        let mut conn = pool.get().map_err(|err| err.to_string())?;
        let capabilities = serde_json::json!({
            "source": "im_protocol_device_lifecycle",
            "app_id": app_id,
            "device_id": device_id,
            "lifecycle_status": status,
            "device_model": format!("device-{device_id}"),
            "system_version": std::env::consts::ARCH,
            "app_version": env!("CARGO_PKG_VERSION"),
        })
        .to_string();
        TenantTx::run_for_app(&mut conn, app_id, |tx, tenant_id| {
            if authenticated_tenant.is_some_and(|authenticated| authenticated != tenant_id) {
                return Err(RepositoryError::Validation(
                    "protocol device tenant does not match the host binding".into(),
                ));
            }
            // Authenticated Wire2 users can come from the host user map. Older callers still
            // require a legacy user in the same tenant.
            if authenticated_tenant.is_none() {
                use crate::schema::users;

                let legacy_user = users::table
                    .filter(users::id.eq(user_id))
                    .filter(users::tenant_id.eq(tenant_id));
                if !diesel::select(diesel::dsl::exists(legacy_user)).get_result::<bool>(tx)? {
                    return Ok(());
                }
            }
            let written = diesel::sql_query(
                "INSERT INTO ab_im.admin_user_devices AS device
                    (app_id, user_id, tenant_id, device_id, platform, status, capabilities)
                 VALUES ($1, $2, $3, $4, 'im-protocol', 'active', $6)
                 ON CONFLICT (app_id, user_id, device_id) DO UPDATE SET
                    platform = EXCLUDED.platform,
                    status = CASE WHEN $5 = 'online' OR device.revoked_at IS NULL THEN 'active' ELSE 'revoked' END,
                    last_seen_at = NOW(),
                    capabilities = EXCLUDED.capabilities,
                    revoked_at = CASE WHEN $5 = 'online' THEN NULL ELSE device.revoked_at END,
                    updated_at = NOW()
                 WHERE device.tenant_id = EXCLUDED.tenant_id",
            )
            .bind::<BigInt, _>(app_id)
            .bind::<BigInt, _>(user_id)
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<BigInt, _>(device_id)
            .bind::<Text, _>(status)
            .bind::<Text, _>(capabilities)
            .execute(tx)?;
            debug!(app_id, user_id, device_id, status, written, "protocol device presence stored");
            Ok(())
        })
        .map_err(|err| err.to_string())
    })
    .await
    .map_err(|err| err.to_string())?
}

/// Uses PostgreSQL for negotiated envelope operations and retains native legacy handlers.
#[cfg(all(feature = "diesel-backend", feature = "scylla-backend"))]
struct ScyllaEnvelopeRpc {
    legacy: Box<dyn RpcHandler>,
    envelope: Box<dyn RpcHandler>,
}

#[cfg(all(feature = "diesel-backend", feature = "scylla-backend"))]
impl ScyllaEnvelopeRpc {
    /// Recognizes explicit history coordinates and private dialogs in a negotiated V2 request.
    fn selects_envelope(&self, params: &[u8]) -> ProtocolResult<bool> {
        use crate::messaging::message_ops_handlers::selects_canonical_read_receipt;
        use im_protocol::protocol::{
            input_dialog_peer, input_peer, ApiMethodId, MessagesGetPeerDialogsRequest,
        };
        use mp_im::routing::history::selects_canonical_history;

        /// Decodes enough of the request to choose an existing RPC handler.
        fn decode<M: prost::Message + Default>(params: &[u8]) -> ProtocolResult<M> {
            M::decode(params).map_err(|error| ProtocolError::DecodingError(error.to_string()))
        }

        match ApiMethodId::try_from(self.envelope.method_id()) {
            Ok(ApiMethodId::ApiMessagesGetdialogs) => Ok(true),
            Ok(ApiMethodId::ApiMessagesGethistory) => {
                Ok(selects_canonical_history(&decode(params)?))
            }
            Ok(ApiMethodId::ApiMessagesReadhistory) => {
                Ok(selects_canonical_read_receipt(&decode(params)?))
            }
            Ok(ApiMethodId::ApiMessagesGetpeerdialogs) => {
                let request: MessagesGetPeerDialogsRequest = decode(params)?;
                Ok(request.session_ref.is_some()
                    || !request.peers.iter().any(|peer| {
                        let Some(input_dialog_peer::Kind::InputDialogPeer(dialog)) = &peer.kind
                        else {
                            return false;
                        };
                        matches!(
                            dialog.peer.as_ref().and_then(|input| input.kind.as_ref()),
                            Some(
                                input_peer::Kind::InputPeerChat(_)
                                    | input_peer::Kind::InputPeerExtendedChat(_)
                                    | input_peer::Kind::InputPeerChannel(_)
                                    | input_peer::Kind::InputPeerExtendedChannel(_)
                                    | input_peer::Kind::InputPeerChannelFromMessage(_)
                            )
                        )
                    }))
            }
            _ => Ok(false),
        }
    }
}

#[cfg(all(feature = "diesel-backend", feature = "scylla-backend"))]
impl RpcHandler for ScyllaEnvelopeRpc {
    /// Dispatches the request using the protocol and coordinates selected by the caller.
    fn handle(&self, context: &im_protocol::RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        if context.message_envelope_v2() && self.selects_envelope(params)? {
            self.envelope.handle(context, params)
        } else {
            self.legacy.handle(context, params)
        }
    }

    /// Preserves the registered method number.
    fn method_id(&self) -> i32 {
        self.legacy.method_id()
    }

    /// Preserves the compatibility RPC deadline.
    fn timeout(&self) -> std::time::Duration {
        self.legacy.timeout()
    }
}

/// Configuration for the ProtocolServer
#[derive(Debug, Clone)]
pub struct ProtocolServerConfig {
    /// Maximum number of devices per user (None = unlimited)
    pub max_devices_per_user: Option<usize>,

    /// Session key time-to-live duration
    pub session_key_ttl: Duration,

    /// Server bind address for protocol connections
    pub bind_address: String,

    /// Server port for protocol connections
    pub port: u16,

    /// Enable debug logging for protocol operations
    pub debug_logging: bool,

    /// Optional KV store path for updates state persistence
    pub updates_state_store_path: Option<String>,

    /// Host scopes permitted to negotiate message envelope v2 on this node.
    pub wire2_envelope_hosts: Vec<super::wire2_auth::Wire2EnvelopeHost>,
    /// Platform credential authority, installed before any wire connection is accepted.
    #[cfg(feature = "diesel-backend")]
    pub platform_session_authenticator:
        Option<Arc<super::wire2_auth::PlatformSessionAuthenticator>>,
}

impl Default for ProtocolServerConfig {
    fn default() -> Self {
        Self {
            max_devices_per_user: Some(10), // Default limit of 10 devices per user
            session_key_ttl: Duration::from_secs(24 * 3600), // 24 hours
            bind_address: "127.0.0.1".to_string(),
            port: 8081, // Different from main HTTP server port
            debug_logging: false,
            updates_state_store_path: None,
            wire2_envelope_hosts: Vec::new(),
            #[cfg(feature = "diesel-backend")]
            platform_session_authenticator: None,
        }
    }
}

/// Main protocol server that integrates im-protocol with Actix Web backend
///
/// The ProtocolServer provides:
/// - Server lifecycle management (start, stop, graceful shutdown)
/// - Integration with existing Actix Web application state
/// - Bridge between im-protocol and existing messaging infrastructure
/// - Device authentication and session management
/// - Message routing and delivery coordination
///
/// # Thread Safety
/// This structure is thread-safe and designed to be shared across the application
/// using Arc<ProtocolServer>.
///
/// # Example
/// ```rust
/// use mp_server::messaging::protocol_server::{ProtocolServer, ProtocolServerConfig};
/// use std::sync::Arc;
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let config = ProtocolServerConfig::default();
/// let mut server = ProtocolServer::new(config).await?;
///
/// // Initialize the server
/// server.initialize().await?;
///
/// // Start the server (this would run in background)
/// // server.start().await?;
/// # Ok(())
/// # }
/// ```
pub struct ProtocolServer {
    /// Configuration for the protocol server
    config: ProtocolServerConfig,

    /// The underlying im-protocol MessageServer
    message_server: Arc<RwLock<MessageServer<SharedServerStorage>>>,
    /// Tracks each socket through its detached cleanup on the gateway runtime.
    socket_cleanup: SocketCleanup,
    #[cfg(feature = "diesel-backend")]
    platform_sockets: Arc<platform_revocation::PlatformSockets>,
    #[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
    platform_revocation_cache: parking_lot::RwLock<Option<mp_infra::cache::CacheClient>>,
    #[cfg(feature = "diesel-backend")]
    platform_revocation_tasks: parking_lot::Mutex<Option<platform_revocation::PlatformRevocations>>,

    /// Redis namespace and identity for forwarding push to peers in this cluster.
    #[cfg(feature = "redis-cache")]
    redis_cluster_push: parking_lot::RwLock<Option<redis_cluster::RedisPushConfig>>,
    #[cfg(feature = "redis-cache")]
    redis_push_tasks: parking_lot::Mutex<Option<Arc<redis_cluster::RedisPushTasks>>>,
    p2p_call_relay: Arc<p2p_runtime::GatewayCallRelay>,

    /// Shared protocol storage (used by gateway handlers that require durable key-value state)
    storage: Arc<SharedServerStorage>,

    /// Connection manager for integration with existing messaging
    connection_manager: Option<Arc<ConnectionManager>>,

    /// Message authentication service for permission checking
    message_auth_service: Option<Arc<MessageAuthService>>,

    /// Shared authorization service for protocol login, refresh, and WebSocket validation.
    auth_service: Option<Arc<AuthService>>,

    /// wire2 session authentication (msg3 / wire.Authenticate / resume tokens) shared by this node's sockets.
    wire2_gateway: crate::messaging::wire2_auth::Wire2Gateway,

    /// Production Account Security service sharing the Updates policy cache.
    account_security_service: Option<Arc<AccountSecurityService>>,

    /// Durable logout delivery worker, created only after native outbox wiring
    /// succeeds and started with the protocol lifecycle.
    auth_session_outbox_dispatcher: Option<Arc<AuthSessionOutboxDispatcher>>,
    auth_session_outbox_worker_started: Arc<parking_lot::Mutex<bool>>,

    /// Durable authorization-policy change event worker.
    authorization_policy_event_outbox_dispatcher:
        Option<Arc<AuthorizationPolicyEventOutboxDispatcher>>,
    authorization_policy_event_outbox_worker_started: Arc<parking_lot::Mutex<bool>>,

    /// Durable natural authorization-policy expiry worker.
    authorization_policy_expiry_dispatcher: Option<Arc<AuthorizationPolicyExpiryDispatcher>>,
    authorization_policy_expiry_worker_started: Arc<parking_lot::Mutex<bool>>,

    /// Scylla-only durable policy repair worker (ADR-0022 O-5). It preserves fail-closed
    /// policy reads until interrupted cross-partition repairs resume.
    #[cfg(feature = "scylla-backend")]
    scylla_authorization_policy_repair_dispatcher:
        Option<Arc<ScyllaAuthorizationPolicyRepairDispatcher>>,
    #[cfg(feature = "scylla-backend")]
    scylla_authorization_policy_repair_worker_started: Arc<parking_lot::Mutex<bool>>,

    /// Native durable moderation event worker. Public report RPCs remain
    /// catalogued fail-closed until their full business acceptance exists.
    moderation_report_outbox_dispatcher: Option<Arc<ModerationReportOutboxDispatcher>>,
    moderation_report_outbox_worker_started: Arc<parking_lot::Mutex<bool>>,

    /// Durable device-token endpoint invalidation worker.
    device_token_endpoint_outbox_dispatcher:
        Option<Arc<SharedEndpointOutboxDispatcher<RepositoryError>>>,
    device_token_key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,

    /// Native scoped token resolver for external push delivery.
    external_push_token_resolver: Option<Arc<dyn ExternalPushTokenResolver>>,
    /// Host credential source shared by live delivery and durable retries.
    #[cfg(feature = "diesel-backend")]
    host_push_credentials: parking_lot::RwLock<Option<Arc<dyn CredentialSource>>>,

    /// SQL device profile writer for admin/user device lifecycle read model
    #[cfg(feature = "diesel-backend")]
    device_profile_pool: Option<DbPool>,

    /// Security isolation manager for secure memory handling
    security_isolation: Arc<SecurityIsolationManager>,

    /// Performance optimizer for message delivery
    performance_optimizer: Arc<MessageDeliveryOptimizer>,

    /// Updates manager facade（统一 updates 读写入口）
    updates_manager: Arc<UpdatesManager>,

    /// Gateway method registry (rate limit + audit + routing)
    gateway_registry: Option<Arc<MethodRegistry>>,

    /// Whether platform setup and the default RPC handlers have been installed.
    ///
    /// `RpcServer::register_handler` replaces an existing method handler. Keep
    /// initialization idempotent so lifecycle retries cannot replace active
    /// updates handlers.
    default_handlers_registered: bool,

    /// Shared system metrics handle for runtime update instrumentation injection
    system_metrics: SharedSystemMetrics,

    /// P2P call cleanup and node-local revocation delivery tasks (feature `im`).
    #[cfg(feature = "im")]
    p2p_runtime_tasks: Arc<parking_lot::Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    #[cfg(feature = "im")]
    p2p_call_cleanup_stats: Arc<parking_lot::RwLock<P2pCallCleanupStats>>,
    /// 外部 push retry worker 句柄；必须持有到服务关闭，避免后台任务失控。
    external_push_retry_handle: parking_lot::Mutex<Option<Arc<ExternalPushRuntimeHandle>>>,
    /// Owned dead-letter replay task for this start cycle.
    dead_letter_replay_task: parking_lot::Mutex<Option<Arc<PeriodicTask>>>,
    /// Owned Updates cleanup task for this start cycle.
    updates_cleanup_task: parking_lot::Mutex<Option<Arc<PeriodicTask>>>,
    /// 测试注入的外部 push runtime 依赖，避免服务器生命周期测试依赖真实 provider/env/SQL。
    #[cfg(test)]
    external_push_runtime_parts_for_test: Arc<parking_lot::Mutex<Option<ExternalPushRuntimeParts>>>,

    /// Serializes startup and shutdown and owns this cycle's periodic workers.
    periodic_tasks: tokio::sync::Mutex<Vec<PeriodicTask>>,

    /// Server state tracking
    is_running: RwLock<bool>,

    /// Shutdown signal sender
    shutdown_tx: Option<tokio::sync::broadcast::Sender<()>>,
}

impl ProtocolServer {
    /// Creates a new ProtocolServer with the given configuration
    ///
    /// # Arguments
    /// * `config` - Server configuration including ports, limits, and timeouts
    ///
    /// # Returns
    /// * `Ok(ProtocolServer)` - Successfully created server
    /// * `Err(ProtocolError)` - Failed to create server
    ///
    /// # Requirements
    /// Validates: Requirements 1.1
    pub async fn new(config: ProtocolServerConfig) -> ProtocolResult<Self> {
        info!("Creating ProtocolServer with config: {:?}", config);

        // Create storage backend for im-protocol (persistent by default)
        let storage = Arc::new(build_protocol_storage(&ProtocolStorageConfig::from_env())?);
        Self::new_with_storage(config, storage).await
    }

    /// Creates a new ProtocolServer with caller-provided protocol storage.
    ///
    /// This avoids opening the same storage backend multiple times in one process
    /// (for example redb single-process lock conflicts).
    pub async fn new_with_storage(
        config: ProtocolServerConfig,
        storage: Arc<SharedServerStorage>,
    ) -> ProtocolResult<Self> {
        info!("Creating ProtocolServer with config: {:?}", config);
        let socket_cleanup_runtime = tokio::runtime::Handle::try_current().map_err(|_| {
            ProtocolError::InternalError("protocol server requires a Tokio runtime".into())
        })?;

        // Create im-protocol server configuration
        let server_config = ServerConfig {
            max_devices_per_user: config.max_devices_per_user,
            session_key_ttl: config.session_key_ttl,
        };

        // Create the underlying MessageServer
        let message_server = MessageServer::new(storage.clone(), server_config);
        let mut wire2_gateway = super::wire2_auth::Wire2Gateway::default();
        #[cfg(feature = "diesel-backend")]
        let platform_pool = {
            wire2_gateway.platform = config.platform_session_authenticator.clone();
            wire2_gateway
                .platform
                .as_ref()
                .map(|authority| authority.postgres_pool().clone())
        };
        #[cfg(all(feature = "im", feature = "diesel-backend"))]
        if let Some(pool) = &platform_pool {
            wire2_gateway.set_resume_pool(pool.clone());
        }
        wire2_gateway
            .install_envelope_policy(&config.wire2_envelope_hosts, message_server.key_manager())?;
        let message_server = Arc::new(RwLock::new(message_server));

        // Create security isolation manager
        let security_config = SecurityIsolationConfig::default();
        let security_isolation = Arc::new(SecurityIsolationManager::new(security_config));

        // Create performance optimizer
        let optimization_config = OptimizationConfig::default();
        let performance_optimizer = Arc::new(MessageDeliveryOptimizer::new(optimization_config));

        // Legacy updates state store (in-memory baseline, optional persistence)
        // Wrapped immediately into UpdatesManager to keep runtime on unified entrypoint.
        let legacy_updates_state = if let Some(path) = &config.updates_state_store_path {
            {
                warn!(
                    "updates_state_store_path is set but kv-store features are disabled: {}",
                    path
                );
                Arc::new(UpdateStateManager::new())
            }
        } else {
            Arc::new(UpdateStateManager::new())
        };
        let updates_config = UpdatesConfig::from_env();
        let updates_manager = Arc::new(UpdatesManager::with_config(
            legacy_updates_state,
            updates_config,
        ));
        let updates_startup_diagnostic = updates_manager.config().startup_diagnostic();
        let basu_pending_events = updates_manager
            .basu_event_bus()
            .map(|bus| bus.pending_len())
            .unwrap_or(0);
        info!(
            resolved_config = ?updates_manager.config(),
            "Resolved updates manager config from environment"
        );
        info!(
            selection = ?updates_manager.backend_selection(),
            memory_storage_instantiated = updates_manager.has_memory_storage(),
            basu_instantiated = updates_manager.basu_event_bus().is_some(),
            basu_pending_events,
            "Prepared updates backend selection from config"
        );
        info!(
            event_bus_backend = ?updates_startup_diagnostic.event_bus_backend,
            cross_node_online_push_available = updates_startup_diagnostic.cross_node_online_push_available,
            push_topic = %updates_startup_diagnostic.push_topic,
            device_topic = %updates_startup_diagnostic.device_topic,
            push_consumer_group = %updates_startup_diagnostic.push_consumer_group,
            write_topic = %updates_startup_diagnostic.write_topic,
            write_consumer_group = %updates_startup_diagnostic.write_consumer_group,
            "Resolved updates event bus startup contract"
        );
        if let Some(warning) = updates_startup_diagnostic.warning {
            warn!("{}", warning);
        }

        // Create shutdown channel
        let (shutdown_tx, _) = tokio::sync::broadcast::channel(1);

        Ok(Self {
            #[cfg(feature = "diesel-backend")]
            platform_sockets: Arc::new(platform_revocation::PlatformSockets::default()),
            #[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
            platform_revocation_cache: parking_lot::RwLock::new(None),
            #[cfg(feature = "diesel-backend")]
            platform_revocation_tasks: parking_lot::Mutex::new(None),
            config,
            p2p_call_relay: Arc::new(p2p_runtime::GatewayCallRelay::new(message_server.clone())),
            message_server,
            socket_cleanup: SocketCleanup::new(socket_cleanup_runtime),
            storage,
            connection_manager: None,
            message_auth_service: None,
            auth_service: None,
            wire2_gateway,
            account_security_service: None,
            auth_session_outbox_dispatcher: None,
            auth_session_outbox_worker_started: Arc::new(parking_lot::Mutex::new(false)),
            authorization_policy_event_outbox_dispatcher: None,
            authorization_policy_event_outbox_worker_started: Arc::new(parking_lot::Mutex::new(
                false,
            )),
            authorization_policy_expiry_dispatcher: None,
            authorization_policy_expiry_worker_started: Arc::new(parking_lot::Mutex::new(false)),
            #[cfg(feature = "scylla-backend")]
            scylla_authorization_policy_repair_dispatcher: None,
            #[cfg(feature = "scylla-backend")]
            scylla_authorization_policy_repair_worker_started: Arc::new(parking_lot::Mutex::new(
                false,
            )),
            moderation_report_outbox_dispatcher: None,
            moderation_report_outbox_worker_started: Arc::new(parking_lot::Mutex::new(false)),
            device_token_endpoint_outbox_dispatcher: None,
            device_token_key_provider: Arc::new(UnavailableDeviceTokenEnvelopeKeyProvider),
            external_push_token_resolver: None,
            #[cfg(feature = "diesel-backend")]
            host_push_credentials: parking_lot::RwLock::new(None),
            #[cfg(feature = "diesel-backend")]
            device_profile_pool: platform_pool,
            security_isolation,
            performance_optimizer,
            updates_manager,
            #[cfg(feature = "redis-cache")]
            redis_cluster_push: parking_lot::RwLock::new(None),
            #[cfg(feature = "redis-cache")]
            redis_push_tasks: parking_lot::Mutex::new(None),
            gateway_registry: None,
            default_handlers_registered: false,
            system_metrics: Arc::new(parking_lot::RwLock::new(None)),
            #[cfg(feature = "im")]
            p2p_runtime_tasks: Arc::new(parking_lot::Mutex::new(Vec::new())),
            #[cfg(feature = "im")]
            p2p_call_cleanup_stats: Arc::new(parking_lot::RwLock::new(
                P2pCallCleanupStats::default(),
            )),
            external_push_retry_handle: parking_lot::Mutex::new(None),
            dead_letter_replay_task: parking_lot::Mutex::new(None),
            updates_cleanup_task: parking_lot::Mutex::new(None),
            #[cfg(test)]
            external_push_runtime_parts_for_test: Arc::new(parking_lot::Mutex::new(None)),
            periodic_tasks: tokio::sync::Mutex::new(Vec::new()),
            is_running: RwLock::new(false),
            shutdown_tx: Some(shutdown_tx),
        })
    }

    /// Returns the gateway's socket lifecycle to the HTTP actor.
    pub(super) fn socket_cleanup(&self) -> &SocketCleanup {
        &self.socket_cleanup
    }

    /// Waits for started sockets and their cleanup after the HTTP listener has stopped.
    pub async fn drain_socket_cleanup(&self, timeout: std::time::Duration) -> bool {
        self.socket_cleanup.drain(timeout).await
    }

    /// Initializes the protocol server with platform-specific functionality
    ///
    /// This method must be called before starting the server. It performs:
    /// - Platform-specific initialization for im-protocol
    /// - Registration of default RPC handlers
    /// - Validation of server configuration
    ///
    /// # Returns
    /// * `Ok(())` - Initialization successful
    /// * `Err(ProtocolError)` - Initialization failed
    ///
    /// # Requirements
    /// Validates: Requirements 1.1
    pub async fn initialize(&mut self) -> ProtocolResult<()> {
        if self.default_handlers_registered {
            debug!("ProtocolServer is already initialized; preserving active RPC handlers");
            return Ok(());
        }

        info!("Initializing ProtocolServer");

        // Initialize platform-specific functionality
        {
            let mut server = self.message_server.write().await;
            server.initialize_platform().await?;
        }

        // Register default RPC handlers
        self.register_default_handlers().await?;
        self.default_handlers_registered = true;

        info!("ProtocolServer initialization complete");
        Ok(())
    }

    /// Registers default RPC handlers for common messaging operations
    ///
    /// This method sets up handlers for:
    /// - Updates state (getState / getDifference / getChannelDifference)
    /// - Chat group management (create / addUser / deleteUser / editTitle / editAbout / editAdmin / delete)
    async fn register_default_handlers(&mut self) -> ProtocolResult<()> {
        debug!("Registering default RPC handlers");

        {
            let mut server = self.message_server.write().await;
            let rpc_server = server.rpc_server_mut();

            // ── Updates handlers (直接注册到 RpcServer) ──
            let get_state = UpdatesGetStateHandler::new(self.updates_manager.clone());
            #[cfg(feature = "diesel-backend")]
            let get_state = match self.device_profile_pool.clone() {
                Some(pool) => get_state.with_envelope_pool(pool),
                None => get_state,
            };
            rpc_server.register_handler(Box::new(get_state));
            let get_difference = UpdatesGetDifferenceHandler::new(self.updates_manager.clone());
            #[cfg(feature = "diesel-backend")]
            let get_difference = match self.device_profile_pool.clone() {
                Some(pool) => get_difference.with_envelope_pool(pool),
                None => get_difference,
            };
            rpc_server.register_handler(Box::new(get_difference));
            rpc_server.register_handler(Box::new(UpdatesGetChannelDifferenceHandler::new(
                self.updates_manager.clone(),
            )));
            // wire2 server-stream methods (RESPONSE items + END_STREAM)
            crate::messaging::wire2_streams::register_stream_handlers(rpc_server);

            debug!(
                "Registered {} RPC handlers (updates)",
                rpc_server.handler_count()
            );
        }

        Ok(())
    }

    /// 初始化网关层并注册消息和会话处理器
    ///
    /// 需要在外部注入 Repository trait objects 后调用。
    /// handler 注册到 MethodRegistry（附带频控/审计），
    /// 然后从 MethodRegistry 取出 handler 注册到 RpcServer。
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub async fn register_gateway_handlers(
        &mut self,
        db_manager: Arc<DatabaseManager>,
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        message_repo: Arc<dyn crate::repository::traits::MessageRepository>,
        contact_repo: Arc<dyn ContactRepository>,
        dialog_repo: Arc<dyn crate::repository::dialog_repository::DialogRepository>,
        user_repo: Arc<dyn UserRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        file_service: Arc<RwLock<FileService>>,
    ) -> ProtocolResult<()> {
        self.ensure_gateway_registration_is_new()?;

        debug!("Registering gateway handlers (chat + message-ops + file)");

        let rate_limiter = Arc::new(RateLimiter::from_env(RateLimitConfig::default()));
        let mut audit_logger = GatewayAuditLogger::new();
        audit_logger.add_sink(Arc::new(TracingAuditSink));
        let audit_logger = Arc::new(audit_logger);
        let mut registry = MethodRegistry::new(rate_limiter, audit_logger);
        let admin_log: Arc<dyn AdminLogRepository + Send + Sync> =
            Arc::new(InMemoryAdminLog::new());

        register_chat_handlers(
            &mut registry,
            Arc::clone(&chat_repo),
            Arc::clone(&chat_participant_repo),
        );

        let connection_manager = self
            .connection_manager
            .as_ref()
            .ok_or_else(|| {
                ProtocolError::InternalError("connection_manager not integrated".to_string())
            })?
            .clone();
        let refresh_sessions = db_manager.auth_refresh_session_repository();
        let auth_session_outbox = db_manager.auth_session_outbox_repository();
        let device_token_cleanup = if cfg!(feature = "im") {
            db_manager.device_token_endpoint_repository().ok()
        } else {
            None
        };
        if supports_auth_session_outbox_recovery(db_manager.backend()) {
            let mut dispatcher = AuthSessionOutboxDispatcher::new(
                Arc::clone(&auth_session_outbox),
                Arc::clone(&self.updates_manager),
            );
            if let Some(endpoints) = &device_token_cleanup {
                dispatcher = dispatcher.with_device_token_logout_cleanup(
                    Arc::clone(endpoints),
                    Arc::clone(&refresh_sessions),
                );
            }
            self.auth_session_outbox_dispatcher = Some(Arc::new(dispatcher));
        }
        if let Some(repository) = db_manager.authorization_policy_event_outbox_repository() {
            self.set_authorization_policy_event_outbox_repository(repository);
        }
        #[cfg(feature = "scylla-backend")]
        if let Some(repository) = db_manager.scylla_authorization_policy_repair_repository() {
            self.set_scylla_authorization_policy_repair_repository(repository);
        }
        if let Some(repository) = db_manager.authorization_policy_expiry_repository() {
            self.set_authorization_policy_expiry_repository(repository);
        }
        let moderation_report_outbox = db_manager.moderation_report_outbox_repository();
        if supports_moderation_report_outbox_recovery(db_manager.backend()) {
            let repository = moderation_report_outbox.clone().ok_or_else(|| {
                ProtocolError::InternalError(
                    "native moderation report transactional outbox is unavailable".to_string(),
                )
            })?;
            self.moderation_report_outbox_dispatcher =
                Some(Arc::new(ModerationReportOutboxDispatcher::new(
                    repository,
                    Arc::clone(&self.updates_manager),
                )));
        }
        let mut auth_service = AuthService::new()
            .with_user_repository(Arc::clone(&user_repo))
            .with_refresh_session_repository(Arc::clone(&refresh_sessions))
            .with_authorization_policy_repository(db_manager.authorization_policy_repository())
            .with_auth_session_outbox_repository(Arc::clone(&auth_session_outbox));
        if let Some(endpoints) = device_token_cleanup {
            auth_service = auth_service.with_device_token_endpoint_cleanup(endpoints);
        }
        let auth_service = Arc::new(auth_service);
        self.auth_service = Some(Arc::clone(&auth_service));
        let account_security_service = Arc::new(
            self.build_account_security_service(db_manager.authorization_policy_repository()),
        );
        self.account_security_service = Some(Arc::clone(&account_security_service));
        register_auth_handlers(&mut registry, Arc::clone(&auth_service));
        register_account_security_handlers(
            &mut registry,
            account_security_service,
            db_manager.tenant_app_mapping_repository(),
        );
        let msg_op_entries = register_message_op_handlers_with_manager(
            admin_log,
            self.updates_manager.clone(),
            message_repo,
            chat_repo,
            chat_participant_repo,
            channel_repo,
            channel_participant_repo,
            Arc::clone(&connection_manager),
            contact_repo,
            Arc::clone(&user_repo),
            Arc::clone(&dialog_repo),
            db_manager.tenant_app_mapping_repository(),
        );
        #[cfg(all(feature = "diesel-backend", feature = "scylla-backend"))]
        let mut envelope_handlers = self
            .envelope_activity_pool()
            .filter(|_| db_manager.backend() == DatabaseBackend::ScyllaDB)
            .map(|pool| {
                let updates = self.updates_manager.clone();
                let receipt =
                    mp_im::envelope::rpc::read_receipt_handler(pool.clone(), move |update| {
                        updates.publish_pts_push(update)
                    });
                mp_im::envelope::rpc::read_handlers(pool.clone())
                    .into_iter()
                    .chain(std::iter::once(receipt))
                    .map(|handler| (handler.method_id(), handler))
                    .collect::<std::collections::BTreeMap<_, _>>()
            })
            .unwrap_or_default();
        for (meta, handler) in msg_op_entries {
            #[cfg(all(feature = "diesel-backend", feature = "scylla-backend"))]
            let handler = match envelope_handlers.remove(&meta.method_id) {
                Some(envelope) => Box::new(ScyllaEnvelopeRpc {
                    legacy: handler,
                    envelope,
                }),
                None => handler,
            };
            registry.register_catalogued("message_ops_handlers", meta, handler);
        }
        register_messages_received_queue_handler(&mut registry, self.updates_manager.clone());
        register_messages_msgs_ack_handler(&mut registry, self.updates_manager.clone());
        crate::messaging::dh_config_handlers::register_dh_config_handlers(
            &mut registry,
            db_manager.tenant_app_mapping_repository(),
        );
        #[cfg(feature = "diesel-backend")]
        match self
            .envelope_activity_pool()
            .or_else(|| db_manager.diesel_pool())
        {
            Some(pool) => {
                crate::messaging::messages_stub_handlers::register_messages_with_envelope_runtime(
                    &mut registry,
                    pool.clone(),
                    self.updates_manager.clone(),
                )
            }
            None => register_messages_unsupported_handlers(&mut registry),
        }
        #[cfg(not(feature = "diesel-backend"))]
        register_messages_unsupported_handlers(&mut registry);
        #[cfg(feature = "diesel-backend")]
        let platform_push_owners = self.wire2_gateway.platform.as_ref().map(|authority| {
            use mp_im::push::token_rpc::{DevicePushOwnerAuthority, PlatformPushOwnerAuthority};
            Arc::new(PlatformPushOwnerAuthority::new(authority.shared()))
                as Arc<dyn DevicePushOwnerAuthority>
        });
        #[cfg(not(feature = "diesel-backend"))]
        let platform_push_owners = None;
        let device_token_method_ids = register_public_device_token_handlers(
            &mut registry,
            &db_manager,
            self.device_token_key_provider.clone(),
            platform_push_owners,
        )?;
        register_misc_unsupported_handlers_except(&mut registry, device_token_method_ids);

        register_file_handlers(
            &mut registry,
            Arc::clone(&file_service),
            Arc::clone(&connection_manager),
            Arc::clone(&user_repo),
        );
        register_upload_compat_handlers(
            &mut registry,
            file_service,
            Arc::clone(&connection_manager),
            user_repo,
        );

        #[cfg(feature = "im")]
        self.register_p2p_handlers(&mut registry, &db_manager, connection_manager)?;

        let init_connection_repository = db_manager
            .device_profile_repository()
            .map_err(|error| ProtocolError::InternalError(error.to_string()))?;
        let (init_connection_handler, init_connection_registry_binding) =
            InitConnectionHandler::new_deferred(
                init_connection_repository,
                production_nested_method_policies(),
                "backend",
                Vec::new(),
            );
        registry.register_catalogued(
            "init_connection_handler",
            MethodMeta {
                method_id: im_protocol::protocol::ApiMethodId::ApiInitconnection as i32,
                name: "initConnection".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(init_connection_handler),
        );

        registry.validate_manifest_factory_coverage();
        let method_ids = registry.method_ids();
        let registry = Arc::new(registry);
        InitConnectionHandler::bind_registry(&init_connection_registry_binding, &registry);
        {
            let mut server = self.message_server.write().await;
            let rpc_server = server.rpc_server_mut();
            for method_id in method_ids {
                rpc_server.register_handler(Box::new(GatewayDispatchHandler::new(
                    method_id,
                    registry.clone(),
                    Duration::from_secs(10),
                )));
            }
            debug!(
                "Gateway handlers injected into RpcServer, total handlers={}",
                rpc_server.handler_count()
            );
        }

        info!("Gateway registry initialized with chat + message-ops + file handlers");
        self.gateway_registry = Some(registry);

        Ok(())
    }

    /// Rejects a second gateway registration before it can replace RPC dispatchers.
    ///
    /// `RpcServer::register_handler` replaces handlers for an existing method ID.
    /// Re-registering the gateway would therefore silently swap the shared registry
    /// while requests are in flight.
    fn ensure_gateway_registration_is_new(&self) -> ProtocolResult<()> {
        if self.gateway_registry.is_some() {
            return Err(ProtocolError::InternalError(
                "gateway handlers are already registered".to_string(),
            ));
        }
        Ok(())
    }

    /// 获取网关注册表的引用（用于外部通过网关调度请求）
    pub fn gateway_registry(&self) -> Option<Arc<MethodRegistry>> {
        self.gateway_registry.clone()
    }

    /// Local app scope of this server instance.
    pub(crate) fn resolved_local_app_id(&self) -> i64 {
        local_app_id_from_config()
    }

    /// Integrates with existing Actix Web application state
    ///
    /// This method connects the ProtocolServer with existing backend services:
    /// - Connection manager for WebSocket integration
    /// - Message authentication service for permission checking
    /// - Other application services as needed
    ///
    /// # Arguments
    /// * `connection_manager` - Existing connection manager
    /// * `message_auth_service` - Message authentication service
    ///
    /// # Requirements
    /// Validates: Requirements 1.5
    pub fn integrate_with_actix_state(
        &mut self,
        connection_manager: Arc<ConnectionManager>,
        message_auth_service: Arc<MessageAuthService>,
    ) {
        info!("Integrating ProtocolServer with Actix Web application state");

        self.connection_manager = Some(connection_manager);
        self.message_auth_service = Some(message_auth_service);

        debug!("Integration with Actix Web state complete");
    }

    /// Injects the authorization service used for WebSocket access-token validation.
    ///
    /// Gateway registration normally supplies this service together with the
    /// durable authorization-session repository. Alternate assembly paths
    /// must inject the same dependency instead of falling back to a weaker
    /// credential-only check.
    pub fn set_auth_service(&mut self, auth_service: Arc<AuthService>) {
        self.auth_service = Some(auth_service);
    }

    /// Wire2 session orchestrator using the node's configured credential authority.
    pub fn wire2_session_auth(&self) -> Arc<im_protocol::server::session_auth::Wire2SessionAuth> {
        self.wire2_gateway.session_auth(self.auth_service.clone())
    }

    /// Reports whether this gateway requires platform IM credentials.
    pub(super) fn requires_platform_wire2_credentials(&self) -> bool {
        #[cfg(feature = "diesel-backend")]
        return self.wire2_gateway.platform.is_some();
        #[cfg(not(feature = "diesel-backend"))]
        false
    }

    /// Build Account Security with the node-local cache owned by UpdatesManager.
    pub fn build_account_security_service(
        &self,
        repository: Arc<dyn crate::repository::AuthorizationPolicyRepository>,
    ) -> AccountSecurityService {
        AccountSecurityService::new(repository)
            .with_policy_cache(self.updates_manager.authorization_policy_cache())
    }

    /// Return the production-wired Account Security service, if gateway setup ran.
    pub fn account_security_service(&self) -> Option<Arc<AccountSecurityService>> {
        self.account_security_service.clone()
    }

    /// Configures the native authorization-session outbox dispatcher before startup.
    ///
    /// Runtime composition normally selects this repository through
    /// `DatabaseManager`. Test and alternate assembly paths must inject the same
    /// durable abstraction rather than replacing recovery with an in-memory worker.
    pub fn set_auth_session_outbox_repository(
        &mut self,
        repository: Arc<dyn AuthSessionOutboxRepository>,
    ) {
        self.auth_session_outbox_dispatcher = Some(Arc::new(AuthSessionOutboxDispatcher::new(
            repository,
            Arc::clone(&self.updates_manager),
        )));
    }

    /// Configures the durable authorization-policy event dispatcher before startup.
    pub fn set_authorization_policy_event_outbox_repository(
        &mut self,
        repository: Arc<dyn AuthorizationPolicyEventOutboxRepository>,
    ) {
        let updates_manager = Arc::clone(&self.updates_manager);
        let publisher: Arc<dyn crate::services::AuthorizationPolicyEventPublisher> =
            updates_manager;
        self.authorization_policy_event_outbox_dispatcher = Some(Arc::new(
            AuthorizationPolicyEventOutboxDispatcher::new(repository, publisher),
        ));
        if let Some(metrics) = self.system_metrics.read().clone() {
            if let Some(dispatcher) = &self.authorization_policy_event_outbox_dispatcher {
                dispatcher.set_system_metrics(metrics);
            }
        }
    }

    /// Configures the native natural-expiry dispatcher before server startup.
    pub fn set_authorization_policy_expiry_repository(
        &mut self,
        repository: Arc<dyn AuthorizationPolicyExpiryRepository>,
    ) {
        let lease_owner = im_protocol::server::configured_cluster_node_label()
            .unwrap_or_else(|| format!("authorization-policy-expiry:{}", std::process::id()));
        self.authorization_policy_expiry_dispatcher = Some(Arc::new(
            AuthorizationPolicyExpiryDispatcher::new(repository, lease_owner),
        ));
    }

    /// Configures the Scylla authorization-policy repair worker before server startup (ADR-0022 O-5).
    ///
    /// Runtime composition calls this when `DATABASE_BACKEND=scylla`; the worker drains the durable
    /// repair queue so interrupted cross-partition policy writes resume after a restart.
    #[cfg(feature = "scylla-backend")]
    pub fn set_scylla_authorization_policy_repair_repository(
        &mut self,
        repository: Arc<ScyllaAuthorizationPolicyRepository>,
    ) {
        debug!("Scylla authorization-policy repair dispatcher configured");
        self.scylla_authorization_policy_repair_dispatcher = Some(Arc::new(
            ScyllaAuthorizationPolicyRepairDispatcher::new(repository),
        ));
    }

    /// Whether the Scylla authorization-policy repair worker is running (diagnostics; ADR-0022 O-5).
    #[cfg(feature = "scylla-backend")]
    pub fn scylla_authorization_policy_repair_worker_started(&self) -> bool {
        *self
            .scylla_authorization_policy_repair_worker_started
            .lock()
    }

    /// Configures the native moderation-report dispatcher before server startup.
    ///
    /// Runtime composition owns repository selection; this method intentionally
    /// accepts only the native repository abstraction used by the dispatcher.
    pub fn set_moderation_report_outbox_repository(
        &mut self,
        repository: Arc<dyn ModerationReportOutboxRepository>,
    ) {
        self.moderation_report_outbox_dispatcher = Some(Arc::new(
            ModerationReportOutboxDispatcher::new(repository, Arc::clone(&self.updates_manager)),
        ));
    }

    /// Builds the recovery worker with the authority that authenticates this gateway.
    pub fn device_token_registration_recovery(
        &self,
        endpoints: Arc<dyn crate::repository::DeviceTokenEndpointRepository>,
        sessions: Arc<dyn crate::repository::AuthRefreshSessionRepository>,
        publisher: Result<
            Option<Arc<dyn crate::services::DeviceTokenEndpointInvalidationPublisher>>,
            String,
        >,
    ) -> DeviceTokenEndpointOutboxDispatcher {
        let recovery = DeviceTokenEndpointOutboxDispatcher::new_for_registration_recovery(
            endpoints, sessions, publisher,
        );
        #[cfg(feature = "diesel-backend")]
        if let Some(platform) = &self.wire2_gateway.platform {
            return recovery.with_platform_owners(platform.clone());
        }
        recovery
    }

    /// Configure the durable device-token endpoint invalidation worker.
    pub fn set_device_token_endpoint_outbox_dispatcher(
        &mut self,
        dispatcher: DeviceTokenEndpointOutboxDispatcher,
    ) {
        self.device_token_endpoint_outbox_dispatcher = Some(Arc::new(dispatcher.into_shared()));
    }

    /// Sets the protected key provider used by the catalogued device-token RPCs.
    pub fn set_device_token_key_provider(
        &mut self,
        key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
    ) {
        self.device_token_key_provider = key_provider;
    }

    /// 注入 updates 外部数据回调（unread/device_ids 等）。
    pub fn set_updates_callback_provider(&self, provider: SharedUpdatesCallbackProvider) {
        self.updates_manager.set_callback_provider(provider);
    }

    /// Inject the native repository resolver used by push consumer and retry runtime.
    pub fn set_external_push_token_resolver(
        &mut self,
        resolver: Arc<dyn ExternalPushTokenResolver>,
    ) {
        self.external_push_token_resolver = Some(resolver);
    }

    /// Installs scoped host credentials before the delivery runtime starts.
    #[cfg(feature = "diesel-backend")]
    pub fn set_host_push_credentials(&self, source: Arc<dyn CredentialSource>) {
        *self.host_push_credentials.write() = Some(source);
    }

    /// 注入 updates 系统监控指标。
    pub fn set_updates_system_metrics(&self, system_metrics: Arc<SystemMetrics>) {
        self.updates_manager
            .set_system_metrics(Arc::clone(&system_metrics));
        #[cfg(feature = "scylla-backend")]
        if let Some(dispatcher) = &self.scylla_authorization_policy_repair_dispatcher {
            dispatcher.set_system_metrics(Arc::clone(&system_metrics));
        }
        if let Some(dispatcher) = &self.authorization_policy_event_outbox_dispatcher {
            dispatcher.set_system_metrics(Arc::clone(&system_metrics));
        }
        if let Some(dispatcher) = &self.auth_session_outbox_dispatcher {
            dispatcher.set_system_metrics(Arc::clone(&system_metrics));
        }
        #[cfg(feature = "im")]
        system_metrics.set_p2p_call_cleanup_stats(&self.p2p_call_cleanup_stats.read());
        if let Some(registry) = &self.gateway_registry {
            registry.set_system_metrics(Arc::clone(&system_metrics));
        }
        *self.system_metrics.write() = Some(system_metrics);
    }

    /// Configures the IM PostgreSQL pool for device profiles, envelope sync and shared resume.
    #[cfg(feature = "diesel-backend")]
    pub fn set_device_profile_pool(&mut self, pool: DbPool) {
        #[cfg(feature = "im")]
        self.wire2_gateway.set_resume_pool(pool.clone());
        self.device_profile_pool = Some(pool);
    }

    /// Shares the restricted pool with the common Wire2 connection lifecycle.
    #[cfg(feature = "diesel-backend")]
    pub(super) fn envelope_activity_pool(&self) -> Option<&DbPool> {
        self.device_profile_pool.as_ref()
    }

    /// 返回 updates 管理器引用，供只读诊断控制面使用。
    pub fn updates_manager(&self) -> &Arc<UpdatesManager> {
        &self.updates_manager
    }

    /// Configures the cluster push transport before the protocol server starts.
    #[cfg(feature = "redis-cache")]
    pub fn set_redis_cluster_push(
        &self,
        node_id: u64,
        cache: mp_infra::cache::CacheClient,
        registry: crate::cluster::SharedClusterRegistry,
    ) {
        *self.redis_cluster_push.write() = Some(redis_cluster::RedisPushConfig {
            node_id,
            cache,
            registry,
            routing: if self.updates_manager.uses_nats_event_bus() {
                redis_cluster::PeerPushRouting::Nats(self.updates_manager.nats_subscription_group())
            } else {
                redis_cluster::PeerPushRouting::Redis
            },
        });
    }

    #[cfg(test)]
    fn external_push_retry_handle_is_some_for_test(&self) -> bool {
        self.external_push_retry_handle.lock().is_some()
    }

    #[cfg(test)]
    fn dead_letter_replay_handle_is_some_for_test(&self) -> bool {
        self.dead_letter_replay_task.lock().is_some()
    }

    #[cfg(test)]
    fn updates_cleanup_handle_is_some_for_test(&self) -> bool {
        self.updates_cleanup_task.lock().is_some()
    }

    #[cfg(test)]
    fn moderation_report_outbox_worker_is_started_for_test(&self) -> bool {
        *self.moderation_report_outbox_worker_started.lock()
    }

    #[cfg(test)]
    fn authorization_policy_event_outbox_worker_is_started_for_test(&self) -> bool {
        *self.authorization_policy_event_outbox_worker_started.lock()
    }

    #[cfg(test)]
    fn authorization_policy_expiry_worker_is_started_for_test(&self) -> bool {
        *self.authorization_policy_expiry_worker_started.lock()
    }

    #[cfg(test)]
    fn set_external_push_runtime_parts_for_test(
        &self,
        providers: Vec<Arc<dyn crate::updates::push::ExternalPushProvider>>,
        token_resolver: Arc<dyn crate::updates::push::ExternalPushTokenResolver>,
        failure_store: Arc<dyn crate::updates::push::ExternalPushFailureStore>,
    ) {
        *self.external_push_runtime_parts_for_test.lock() = Some(ExternalPushRuntimeParts::new(
            providers,
            token_resolver,
            failure_store,
        ));
    }

    /// 发布设备上线事件（app_id 由当前 protocol server 自动解析）。
    pub fn publish_device_online_event(&self, user_id: i64, device_id: i64) {
        let app_id = self.resolved_local_app_id();
        self.publish_device_online_event_for_app(app_id, user_id, device_id);
    }

    /// 发布设备上线事件（使用连接上下文中的 app_id，缺失时回退本地默认 app）。
    pub fn publish_device_online_event_for_app(&self, app_id: i64, user_id: i64, device_id: i64) {
        self.publish_device_online_event_with_tenant(app_id, user_id, device_id, None);
    }

    /// Publishes online presence with the tenant verified by the connection's credential.
    pub(super) fn publish_device_online_event_with_tenant(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        tenant_id: Option<Uuid>,
    ) {
        let app_id = normalize_protocol_app_id(app_id);
        self.record_protocol_device_lifecycle(app_id, user_id, device_id, "online", tenant_id);
        self.updates_manager
            .publish_device_online_for_app(app_id, user_id, device_id);
    }

    /// 发布设备离线事件（app_id 由当前 protocol server 自动解析）。
    pub fn publish_device_offline_event(&self, user_id: i64, device_id: i64) {
        let app_id = self.resolved_local_app_id();
        self.publish_device_offline_event_for_app(app_id, user_id, device_id);
    }

    /// 发布设备离线事件（使用连接上下文中的 app_id，缺失时回退本地默认 app）。
    pub fn publish_device_offline_event_for_app(&self, app_id: i64, user_id: i64, device_id: i64) {
        self.publish_device_offline_event_with_tenant(app_id, user_id, device_id, None);
    }

    /// Publishes offline presence using the tenant captured at connection authentication.
    pub(super) fn publish_device_offline_event_with_tenant(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        tenant_id: Option<Uuid>,
    ) {
        let app_id = normalize_protocol_app_id(app_id);
        self.record_protocol_device_lifecycle(app_id, user_id, device_id, "offline", tenant_id);
        self.updates_manager
            .publish_device_offline_for_app(app_id, user_id, device_id);
    }

    /// 发布设备登出事件（app_id 由当前 protocol server 自动解析）。
    pub fn publish_device_logout_event(&self, user_id: i64, device_id: i64) {
        let app_id = self.resolved_local_app_id();
        self.publish_device_logout_event_for_app(app_id, user_id, device_id);
    }

    /// 发布设备登出事件（使用连接上下文中的 app_id，缺失时回退本地默认 app）。
    pub fn publish_device_logout_event_for_app(&self, app_id: i64, user_id: i64, device_id: i64) {
        let app_id = normalize_protocol_app_id(app_id);
        self.record_protocol_device_lifecycle(app_id, user_id, device_id, "logged_out", None);
        self.updates_manager
            .publish_device_logout_for_app(app_id, user_id, device_id);
    }

    /// 发布管理端用户连接断开事件，供集群内各节点关闭本地 WebSocket。
    pub fn publish_admin_disconnect_user_connections_event(
        &self,
        user_id: i64,
        request_id: String,
        origin_node_id: Option<String>,
    ) {
        self.updates_manager
            .publish_admin_disconnect_user_connections_for_app(
                self.resolved_local_app_id(),
                user_id,
                request_id,
                origin_node_id,
            );
    }

    #[cfg(feature = "diesel-backend")]
    /// Writes presence outside the WebSocket actor without holding its metadata or send locks.
    fn record_protocol_device_lifecycle(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        status: &'static str,
        tenant_id: Option<Uuid>,
    ) {
        if app_id <= 0 || user_id <= 0 || device_id <= 0 {
            return;
        }
        let Some(pool) = self.device_profile_pool.clone() else {
            return;
        };
        tokio::spawn(async move {
            if let Err(err) =
                upsert_protocol_device_profile(pool, app_id, user_id, device_id, status, tenant_id)
                    .await
            {
                warn!(
                    "record protocol device lifecycle failed: app_id={}, user_id={}, device_id={}, status={}, error={}",
                    app_id, user_id, device_id, status, err
                );
            }
        });
    }

    #[cfg(not(feature = "diesel-backend"))]
    /// Leaves persistence disabled when the server has no PostgreSQL backend.
    fn record_protocol_device_lifecycle(
        &self,
        _app_id: i64,
        _user_id: i64,
        _device_id: i64,
        _status: &'static str,
        _tenant_id: Option<Uuid>,
    ) {
    }

    #[cfg(test)]
    pub fn poll_updates_events_for_test(
        &self,
        limit: usize,
    ) -> Vec<crate::updates::types::UpdatesEvent> {
        self.updates_manager
            .basu_event_bus()
            .map(|bus| bus.poll_batch(limit).unwrap_or_default())
            .unwrap_or_default()
    }

    /// Starts the protocol server
    ///
    /// This method begins the server lifecycle:
    /// - Marks the server as running
    /// - Starts background tasks for connection handling
    /// - Begins listening for incoming connections
    /// - Sets up graceful shutdown handling
    ///
    /// # Returns
    /// * `Ok(())` - Server started successfully
    /// * `Err(ProtocolError)` - Failed to start server
    ///
    /// # Requirements
    /// Validates: Requirements 1.1
    pub async fn start(&mut self) -> ProtocolResult<()> {
        self.start_shared().await
    }

    /// Starts the protocol server through a shared reference.
    ///
    /// Integrated service owns `ProtocolServer` behind `Arc`, so startup must use
    /// the server's internal locks instead of requiring `&mut self`.
    pub async fn start_shared(&self) -> ProtocolResult<()> {
        let mut periodic_tasks = self.periodic_tasks.lock().await;
        info!(
            "Starting ProtocolServer on {}:{}",
            self.config.bind_address, self.config.port
        );

        if *self.is_running.read().await {
            return Err(ProtocolError::InternalError(
                "Server is already running".to_string(),
            ));
        }
        #[cfg(all(feature = "im", feature = "diesel-backend"))]
        let activity = match self.device_profile_pool.clone() {
            Some(pool) => Some((
                pool,
                self.message_server.read().await.online_registry().clone(),
            )),
            None => None,
        };
        let mut running = self.is_running.write().await;
        #[cfg(all(feature = "im", feature = "diesel-backend"))]
        if let Some((pool, registry)) = activity {
            periodic_tasks.push(mp_im::envelope::activity::spawn_online_envelope_activity(
                pool, registry,
            ));
        }
        self.start_background_tasks(&mut periodic_tasks);
        *running = true;

        info!("ProtocolServer started successfully");
        Ok(())
    }

    /// Starts host adapters for the current protocol lifecycle.
    fn start_background_tasks(&self, periodic_tasks: &mut Vec<PeriodicTask>) {
        debug!("Starting background tasks");

        let external_push_runtime_parts = self.build_external_push_runtime_parts();

        if self.config.debug_logging {
            let message_server = Arc::clone(&self.message_server);
            periodic_tasks.push(PeriodicTask::spawn(
                "connection-monitor",
                Duration::from_secs(30),
                move || {
                    let message_server = Arc::clone(&message_server);
                    async move {
                        let server = message_server.read().await;
                        debug!(
                            "Server stats: {} devices, {} users online",
                            server.online_device_count(),
                            server.online_user_count(),
                        );
                    }
                },
            ));
        }

        let bridge = self.start_push_delivery();
        // Start event bus consumer task
        if let Some(consumer) = self.updates_manager.build_event_consumer() {
            let mut consumer = consumer.with_push_delivery(bridge.clone());
            if let Some(connection_manager) = &self.connection_manager {
                consumer = consumer.with_connection_manager(Arc::clone(connection_manager));
            }
            if let Some(parts) = &external_push_runtime_parts {
                consumer = consumer
                    .with_external_push(parts.consumer_providers(), parts.consumer_token_resolver())
                    .with_external_push_failure_store(parts.consumer_failure_store());
                #[cfg(feature = "diesel-backend")]
                if let Some(pool) = self.device_profile_pool.clone() {
                    consumer = consumer.with_plain_dm_push_pool(pool);
                }
            }
            let system_metrics = self.system_metrics.read().clone();
            if let Some(metrics) = &system_metrics {
                consumer = consumer.with_metrics(Arc::clone(metrics));
            }

            let updates_config = self.updates_manager.config();
            let consumer =
                Arc::new(consumer.with_total_shards(updates_config.cluster_total_shards));
            let batch_size = updates_config.consumer_batch_size;
            let poll_interval = Duration::from_millis(updates_config.consumer_poll_interval_ms);
            periodic_tasks.push(PeriodicTask::spawn(
                "updates-consumer",
                poll_interval,
                move || {
                    let consumer = Arc::clone(&consumer);
                    let system_metrics = system_metrics.clone();
                    async move {
                        let processed = consumer.consume_once_async(batch_size).await;
                        if processed > 0 {
                            debug!("Event bus consumer processed {} events", processed);
                        }
                        if let Some(metrics) = system_metrics {
                            metrics.set_updates_event_bus_dead_letter_queue_size(
                                consumer.dead_letter_count(),
                            );
                        }
                    }
                },
            ));
        } else {
            debug!("No event bus available, skipping event bus consumer task");
        }

        self.start_external_push_retry_worker(external_push_runtime_parts, bridge);
        self.start_dead_letter_replay_worker();
        self.start_updates_cleanup_coordinator();
        self.start_auth_session_outbox_dispatcher();
        self.start_authorization_policy_event_outbox_dispatcher();
        self.start_authorization_policy_expiry_dispatcher();
        #[cfg(feature = "scylla-backend")]
        self.start_scylla_authorization_policy_repair_dispatcher();
        self.start_moderation_report_outbox_dispatcher();
        if let Some(dispatcher) = self.device_token_endpoint_outbox_dispatcher.clone() {
            periodic_tasks.push(dispatcher.spawn_managed(configured_poll_interval(), 64));
            info!("device-token endpoint outbox dispatcher started");
        }
        #[cfg(feature = "diesel-backend")]
        self.start_platform_revocations();

        debug!("Background tasks started");
    }

    /// Installs a local bridge and optional Redis peer forwarding for this start cycle.
    fn start_push_delivery(&self) -> Arc<dyn PushDeliveryBridge> {
        let local = Arc::new(ConnectionManagerPushBridge::new_with_updates_manager(
            Arc::clone(&self.message_server),
            Arc::clone(&self.updates_manager),
        ));
        #[cfg(feature = "redis-cache")]
        if let Some(config) = self.redis_cluster_push.read().clone() {
            let (bridge, tasks) = redis_cluster::attach(config, local, self.p2p_call_relay.local());
            self.p2p_call_relay.set_cluster(Some(bridge.clone()));
            *self.redis_push_tasks.lock() = Some(Arc::new(tasks));
            return bridge;
        }
        local
    }

    fn start_auth_session_outbox_dispatcher(&self) {
        let Some(dispatcher) = self.auth_session_outbox_dispatcher.clone() else {
            return;
        };
        let Some(shutdown_rx) = self.shutdown_tx.as_ref().map(|tx| tx.subscribe()) else {
            warn!("auth-session outbox dispatcher skipped: shutdown channel unavailable");
            return;
        };
        let mut started = self.auth_session_outbox_worker_started.lock();
        if *started {
            return;
        }
        *started = true;
        drop(started);

        let poll_interval = std::env::var("AUTH_SESSION_OUTBOX_POLL_INTERVAL_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .map(Duration::from_millis)
            .unwrap_or_else(|| Duration::from_secs(1));
        tokio::spawn(async move {
            dispatcher
                .run_until_shutdown(shutdown_rx, poll_interval, 64)
                .await;
            debug!("authorization-session outbox dispatcher stopped");
        });
        info!("authorization-session outbox dispatcher started");
    }

    fn start_authorization_policy_event_outbox_dispatcher(&self) {
        let Some(dispatcher) = self.authorization_policy_event_outbox_dispatcher.clone() else {
            return;
        };
        let Some(shutdown_rx) = self.shutdown_tx.as_ref().map(|tx| tx.subscribe()) else {
            warn!("authorization-policy event outbox dispatcher skipped: shutdown channel unavailable");
            return;
        };
        let mut started = self.authorization_policy_event_outbox_worker_started.lock();
        if *started {
            return;
        }
        *started = true;
        drop(started);

        let poll_interval = std::env::var("AUTHORIZATION_POLICY_EVENT_OUTBOX_POLL_INTERVAL_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .map(Duration::from_millis)
            .unwrap_or_else(|| Duration::from_secs(1));
        tokio::spawn(async move {
            dispatcher
                .run_until_shutdown(shutdown_rx, poll_interval, 64)
                .await;
            debug!("authorization-policy event outbox dispatcher stopped");
        });
        info!("authorization-policy event outbox dispatcher started");
    }

    fn start_authorization_policy_expiry_dispatcher(&self) {
        let Some(dispatcher) = self.authorization_policy_expiry_dispatcher.clone() else {
            return;
        };
        let Some(shutdown_rx) = self.shutdown_tx.as_ref().map(|tx| tx.subscribe()) else {
            warn!("authorization-policy expiry dispatcher skipped: shutdown channel unavailable");
            return;
        };
        let mut started = self.authorization_policy_expiry_worker_started.lock();
        if *started {
            return;
        }
        *started = true;
        drop(started);

        let poll_interval = std::env::var("AUTHORIZATION_POLICY_EXPIRY_POLL_INTERVAL_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .map(Duration::from_millis)
            .unwrap_or_else(|| Duration::from_secs(1));
        tokio::spawn(async move {
            dispatcher
                .run_until_shutdown(shutdown_rx, poll_interval, 64)
                .await;
            debug!("authorization-policy expiry dispatcher stopped");
        });
        info!("authorization-policy expiry dispatcher started");
    }

    /// Spawn the Scylla authorization-policy repair worker once (ADR-0022 O-5).
    #[cfg(feature = "scylla-backend")]
    fn start_scylla_authorization_policy_repair_dispatcher(&self) {
        let Some(dispatcher) = self.scylla_authorization_policy_repair_dispatcher.clone() else {
            return;
        };
        let Some(shutdown_rx) = self.shutdown_tx.as_ref().map(|tx| tx.subscribe()) else {
            warn!("Scylla authorization-policy repair dispatcher skipped: shutdown channel unavailable");
            return;
        };
        let mut started = self
            .scylla_authorization_policy_repair_worker_started
            .lock();
        if *started {
            return;
        }
        *started = true;
        drop(started);

        let poll_interval = std::env::var("SCYLLA_AUTHORIZATION_POLICY_REPAIR_POLL_INTERVAL_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .map(Duration::from_millis)
            .unwrap_or_else(|| Duration::from_secs(1));
        tokio::spawn(async move {
            dispatcher
                .run_until_shutdown(shutdown_rx, poll_interval, 64)
                .await;
            debug!("Scylla authorization-policy repair dispatcher stopped");
        });
        info!("Scylla authorization-policy repair dispatcher started");
    }

    fn start_moderation_report_outbox_dispatcher(&self) {
        let Some(dispatcher) = self.moderation_report_outbox_dispatcher.clone() else {
            return;
        };
        let Some(shutdown_rx) = self.shutdown_tx.as_ref().map(|tx| tx.subscribe()) else {
            warn!("moderation-report outbox dispatcher skipped: shutdown channel unavailable");
            return;
        };
        let mut started = self.moderation_report_outbox_worker_started.lock();
        if *started {
            return;
        }
        *started = true;
        drop(started);

        let poll_interval = std::env::var("MODERATION_REPORT_OUTBOX_POLL_INTERVAL_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .map(Duration::from_millis)
            .unwrap_or_else(|| Duration::from_secs(1));
        tokio::spawn(async move {
            dispatcher
                .run_until_shutdown(shutdown_rx, poll_interval, 64)
                .await;
            debug!("moderation-report outbox dispatcher stopped");
        });
        info!("moderation-report outbox dispatcher started");
    }

    fn build_external_push_runtime_parts(&self) -> Option<ExternalPushRuntimeParts> {
        #[cfg(test)]
        if let Some(parts) = self.external_push_runtime_parts_for_test.lock().clone() {
            return Some(parts);
        }

        // `RepositoryExternalPushTokenResolver` is injected during service
        // integration from the active DatabaseManager. Never reconstruct a
        // SQL cache here: this path must remain native-backend scoped.
        let providers = build_external_push_providers_from_env();
        #[cfg(feature = "diesel-backend")]
        let providers = match self.host_push_credentials.read().clone() {
            Some(source) => {
                use crate::repository::DevicePushProvider;
                use crate::updates::push::SharedExternalPushProvider;

                [
                    DevicePushProvider::Fcm,
                    DevicePushProvider::Apns,
                    DevicePushProvider::Harmony,
                ]
                .into_iter()
                .map(|kind| {
                    let legacy = providers
                        .iter()
                        .find(|candidate| candidate.name() == kind.as_str())
                        .cloned();
                    Arc::new(HostScopedPushProvider::new(kind, source.clone(), legacy))
                        as SharedExternalPushProvider
                })
                .collect()
            }
            None => providers,
        };
        let failure_store = self.updates_manager.external_push_failure_store();

        let token_resolver: Option<Arc<dyn ExternalPushTokenResolver>> =
            self.external_push_token_resolver.clone();

        match (failure_store, token_resolver) {
            (Some(failure_store), Some(token_resolver)) => Some(ExternalPushRuntimeParts::new(
                providers,
                token_resolver,
                failure_store,
            )),
            (None, _) => {
                info!(
                    "external push retry runtime parts unavailable: reason=missing_failure_store"
                );
                None
            }
            (_, None) => {
                info!(
                    "external push retry runtime parts unavailable: reason=missing_token_resolver"
                );
                None
            }
        }
    }

    fn start_external_push_retry_worker(
        &self,
        parts: Option<ExternalPushRuntimeParts>,
        bridge: Arc<dyn PushDeliveryBridge>,
    ) {
        if self.external_push_retry_handle.lock().is_some() {
            warn!("external push retry worker already started; skipping duplicate start");
            return;
        }

        let metrics: Option<Arc<dyn crate::updates::push::ExternalPushRetryMetricsSink>> =
            self.system_metrics.read().clone().map(|metrics| {
                let sink: Arc<dyn crate::updates::push::ExternalPushRetryMetricsSink> = metrics;
                sink
            });
        let result = match parts {
            Some(parts) => {
                let worker = parts.worker_parts().with_push_delivery(bridge);
                #[cfg(feature = "diesel-backend")]
                let worker = worker.with_plain_dm_push_pool(self.device_profile_pool.clone());
                worker.start_retry_worker_with_metrics(
                    ExternalPushRetryRuntimeConfig::from_env(),
                    ExternalPushRetryWorkerConfig::from_env(),
                    metrics,
                )
            }
            None => crate::updates::push::ExternalPushRuntimeWorkerParts::missing()
                .start_retry_worker(
                    ExternalPushRetryRuntimeConfig::from_env(),
                    ExternalPushRetryWorkerConfig::from_env(),
                ),
        };

        match result {
            ExternalPushRuntimeStartResult::Started(handle) => {
                *self.external_push_retry_handle.lock() = Some(Arc::new(handle));
                info!("external push retry worker started");
            }
            ExternalPushRuntimeStartResult::Skipped(reason) => {
                info!(
                    "external push retry worker not started: reason={:?}",
                    reason
                );
            }
        }
    }

    fn start_dead_letter_replay_worker(&self) {
        if self.dead_letter_replay_task.lock().is_some() {
            warn!("dead letter replay worker already started; skipping duplicate start");
            return;
        }

        let runtime_config = DeadLetterReplayRuntimeConfig::from_env();
        let worker_config = DeadLetterReplayWorkerConfig::from_env();
        if !runtime_config.enabled {
            info!("dead letter replay worker not started: reason=disabled");
            return;
        }

        let Some(backend) = self.updates_manager.trait_bundle() else {
            info!("dead letter replay worker not started: reason=missing_trait_bundle");
            return;
        };
        let Some(event_producer) = self.updates_manager.event_bus_producer() else {
            info!("dead letter replay worker not started: reason=missing_event_producer");
            return;
        };

        let worker = Arc::new(DeadLetterReplayWorker::new_with_runtime_parts(
            crate::updates::event_bus::global_dead_letter_store(),
            backend,
            Some(event_producer),
            worker_config,
            None,
        ));
        let task = worker.spawn_managed(runtime_config.interval);
        *self.dead_letter_replay_task.lock() = Some(Arc::new(task));
        info!("dead letter replay worker started");
    }

    fn start_updates_cleanup_coordinator(&self) {
        if self.updates_cleanup_task.lock().is_some() {
            warn!("updates cleanup coordinator already started; skipping duplicate start");
            return;
        }
        let Some(coordinator) = self.updates_manager.build_cleanup_coordinator() else {
            info!("updates cleanup coordinator not started: reason=disabled_or_missing_backend");
            return;
        };
        *self.updates_cleanup_task.lock() = Some(Arc::new(coordinator.spawn_managed()));
        info!("updates cleanup coordinator started");
    }

    /// Stops the protocol server gracefully
    ///
    /// This method performs graceful shutdown:
    /// - Stops accepting new connections
    /// - Allows existing connections to complete
    /// - Cleans up resources
    /// - Marks server as stopped
    ///
    /// # Returns
    /// * `Ok(())` - Server stopped successfully
    /// * `Err(ProtocolError)` - Error during shutdown
    pub async fn stop(&mut self) -> ProtocolResult<()> {
        self.request_shutdown().await
    }

    /// 通过共享引用请求关闭（适用于 Arc<ProtocolServer> 场景）。
    ///
    /// 发送关闭信号、标记 is_running=false 并清理安全内存。
    pub async fn request_shutdown(&self) -> ProtocolResult<()> {
        let mut periodic_tasks = self.periodic_tasks.lock().await;
        info!("Stopping ProtocolServer gracefully");

        // Check if running
        {
            let running = self.is_running.read().await;
            if !*running {
                warn!("Server is not running");
                return Ok(());
            }
        }

        // Send shutdown signal
        if let Some(ref tx) = self.shutdown_tx {
            let _ = tx.send(());
        }
        for task in &*periodic_tasks {
            task.request_stop();
        }
        *self.auth_session_outbox_worker_started.lock() = false;
        *self.authorization_policy_event_outbox_worker_started.lock() = false;
        *self.authorization_policy_expiry_worker_started.lock() = false;
        #[cfg(feature = "scylla-backend")]
        {
            *self
                .scylla_authorization_policy_repair_worker_started
                .lock() = false;
        }
        *self.moderation_report_outbox_worker_started.lock() = false;
        let retry_worker = self.external_push_retry_handle.lock().clone();
        if let Some(handle) = &retry_worker {
            handle.shutdown();
        }
        let maintenance_slots = [&self.dead_letter_replay_task, &self.updates_cleanup_task];
        let maintenance = maintenance_slots.map(|slot| slot.lock().clone());
        for task in maintenance.iter().flatten() {
            task.request_stop();
        }
        // Finish the batch while its push bridge and connection registry are still active.
        for task in &*periodic_tasks {
            task.shutdown().await;
        }
        periodic_tasks.clear();
        if let Some(handle) = retry_worker {
            // Keep the same worker available if the shutdown waiter is cancelled.
            handle.drain().await;
            self.external_push_retry_handle.lock().take();
        }
        for (slot, task) in maintenance_slots.into_iter().zip(maintenance) {
            if let Some(task) = task {
                task.shutdown().await;
                slot.lock().take();
            }
        }
        #[cfg(feature = "redis-cache")]
        {
            self.p2p_call_relay.set_cluster(None);
            let tasks = self.redis_push_tasks.lock().clone();
            if let Some(tasks) = tasks {
                tasks.shutdown().await;
                let mut current = self.redis_push_tasks.lock();
                if current
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &tasks))
                {
                    current.take();
                }
            }
        }
        #[cfg(feature = "diesel-backend")]
        self.stop_platform_revocations();
        #[cfg(feature = "im")]
        self.drain_p2p_runtime_tasks().await;

        // Mark as stopped
        {
            let mut running = self.is_running.write().await;
            *running = false;
        }

        // Perform cleanup
        self.cleanup().await?;

        info!("ProtocolServer stopped successfully");
        Ok(())
    }

    /// Store message content securely in isolated memory
    ///
    /// This method ensures that unencrypted message content is stored in secure memory
    /// that will be automatically zeroed when no longer needed.
    ///
    /// # Arguments
    /// * `content` - The unencrypted message content to store securely
    /// * `session_id` - Session identifier for audit logging
    /// * `device_id` - Device identifier for audit logging
    ///
    /// # Returns
    /// * `Ok(Uuid)` - Unique identifier for the stored secure memory
    /// * `Err(ProtocolError)` - If secure storage fails
    ///
    /// # Requirements
    /// Validates: Requirements 5.5
    pub async fn store_secure_content(
        &self,
        content: Vec<u8>,
        session_id: Option<i64>,
        device_id: Option<String>,
    ) -> ProtocolResult<uuid::Uuid> {
        // Validate that content is not empty
        if content.is_empty() {
            self.security_isolation
                .log_violation(
                    SecurityViolation::UnauthorizedPlaintextAccess {
                        context: "Attempted to store empty content".to_string(),
                        timestamp: std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs(),
                    },
                    session_id,
                    device_id.clone(),
                    None,
                )
                .await;

            return Err(ProtocolError::InternalError(
                "Cannot store empty content in secure memory".to_string(),
            ));
        }

        // Store in secure memory
        match self.security_isolation.store_secure(content).await {
            Ok(id) => {
                debug!("Stored secure content with ID: {}", id);
                Ok(id)
            }
            Err(e) => {
                self.security_isolation
                    .log_violation(
                        SecurityViolation::MemoryCleanupFailure {
                            reason: format!("Failed to store secure content: {}", e),
                            timestamp: std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs(),
                        },
                        session_id,
                        device_id,
                        None,
                    )
                    .await;

                Err(ProtocolError::InternalError(format!(
                    "Failed to store secure content: {}",
                    e
                )))
            }
        }
    }

    /// Retrieve message content from secure memory
    ///
    /// This method provides controlled access to unencrypted content stored in secure memory.
    /// Access is logged for security auditing.
    ///
    /// # Arguments
    /// * `content_id` - Unique identifier of the secure memory container
    /// * `session_id` - Session identifier for audit logging
    /// * `device_id` - Device identifier for audit logging
    ///
    /// # Returns
    /// * `Ok(Vec<u8>)` - The unencrypted message content
    /// * `Err(ProtocolError)` - If retrieval fails or content not found
    ///
    /// # Requirements
    /// Validates: Requirements 5.5
    pub async fn get_secure_content(
        &self,
        content_id: uuid::Uuid,
        session_id: Option<i64>,
        device_id: Option<String>,
    ) -> ProtocolResult<Vec<u8>> {
        match self.security_isolation.get_secure(content_id).await {
            Ok(content) => {
                debug!("Retrieved secure content with ID: {}", content_id);
                Ok(content)
            }
            Err(e) => {
                self.security_isolation
                    .log_violation(
                        SecurityViolation::UnauthorizedPlaintextAccess {
                            context: format!(
                                "Failed to retrieve secure content {}: {}",
                                content_id, e
                            ),
                            timestamp: std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs(),
                        },
                        session_id,
                        device_id,
                        None,
                    )
                    .await;

                Err(ProtocolError::InternalError(format!(
                    "Failed to retrieve secure content: {}",
                    e
                )))
            }
        }
    }

    /// Mark secure content for cleanup
    ///
    /// This method marks secure memory for cleanup, ensuring it will be zeroed
    /// in the next cleanup cycle.
    ///
    /// # Arguments
    /// * `content_id` - Unique identifier of the secure memory container
    /// * `session_id` - Session identifier for audit logging
    /// * `device_id` - Device identifier for audit logging
    ///
    /// # Requirements
    /// Validates: Requirements 5.5
    pub async fn cleanup_secure_content(
        &self,
        content_id: uuid::Uuid,
        session_id: Option<i64>,
        device_id: Option<String>,
    ) -> ProtocolResult<()> {
        match self.security_isolation.mark_for_cleanup(content_id).await {
            Ok(()) => {
                debug!("Marked secure content {} for cleanup", content_id);
                Ok(())
            }
            Err(e) => {
                self.security_isolation
                    .log_violation(
                        SecurityViolation::MemoryCleanupFailure {
                            reason: format!(
                                "Failed to mark content {} for cleanup: {}",
                                content_id, e
                            ),
                            timestamp: std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs(),
                        },
                        session_id,
                        device_id,
                        None,
                    )
                    .await;

                Err(ProtocolError::InternalError(format!(
                    "Failed to mark secure content for cleanup: {}",
                    e
                )))
            }
        }
    }

    /// Get security isolation statistics
    ///
    /// Returns current statistics about secure memory usage and security violations.
    ///
    /// # Returns
    /// * Security memory statistics including container count and audit entries
    pub async fn get_security_stats(&self) -> crate::security::SecurityMemoryStats {
        self.security_isolation.get_memory_stats().await
    }

    /// Get recent security violations
    ///
    /// Returns recent security violations for monitoring and auditing purposes.
    ///
    /// # Arguments
    /// * `limit` - Maximum number of violations to return
    ///
    /// # Returns
    /// * Vector of recent security audit entries
    pub async fn get_security_violations(
        &self,
        limit: usize,
    ) -> Vec<crate::security::SecurityAuditEntry> {
        self.security_isolation.get_recent_violations(limit).await
    }

    /// Add a connection to the performance optimizer
    ///
    /// This method registers a connection with the performance optimizer for
    /// load balancing and connection pooling.
    ///
    /// # Arguments
    /// * `user_id` - User ID for the connection
    /// * `device_id` - Optional device identifier
    ///
    /// # Returns
    /// * Connection ID for tracking
    ///
    /// # Requirements
    /// Validates: Requirements 6.1
    pub async fn add_optimized_connection(
        &self,
        user_id: Uuid,
        device_id: Option<String>,
    ) -> uuid::Uuid {
        let protocol_user_id = self
            .connection_manager
            .as_ref()
            .and_then(|manager| manager.get_protocol_user_id(&user_id))
            .unwrap_or_else(|| Self::derive_protocol_user_id(user_id));
        self.performance_optimizer
            .add_connection(protocol_user_id, device_id)
            .await
    }

    /// Remove a connection from the performance optimizer
    ///
    /// # Arguments
    /// * `connection_id` - Connection ID to remove
    ///
    /// # Returns
    /// * True if connection was found and removed
    pub async fn remove_optimized_connection(&self, connection_id: uuid::Uuid) -> bool {
        self.performance_optimizer
            .remove_connection(connection_id)
            .await
    }

    /// Deliver a message with performance optimization
    ///
    /// This method uses the performance optimizer to deliver messages with
    /// sub-100ms latency targets through connection pooling and load balancing.
    ///
    /// # Arguments
    /// * `message` - Message to deliver
    /// * `target` - Target for message delivery
    ///
    /// # Returns
    /// * Delivery result with timing information
    ///
    /// # Requirements
    /// Validates: Requirements 6.1
    pub async fn deliver_message_optimized(
        &self,
        message: &crate::messaging::models::Message,
        target: &crate::messaging::models::MessageTarget,
    ) -> Result<
        crate::messaging::performance::DeliveryResult,
        crate::messaging::performance::DeliveryError,
    > {
        self.performance_optimizer
            .deliver_message_optimized(message, target)
            .await
    }

    /// Get current performance metrics
    ///
    /// Returns detailed performance metrics including delivery times,
    /// success rates, and connection statistics.
    ///
    /// # Returns
    /// * Current delivery metrics
    pub async fn get_performance_metrics(&self) -> crate::messaging::performance::DeliveryMetrics {
        self.performance_optimizer.get_performance_metrics().await
    }

    /// Get performance status
    ///
    /// Returns whether the system is meeting performance targets for
    /// sub-100ms message delivery.
    ///
    /// # Returns
    /// * Performance status with target compliance information
    pub async fn get_performance_status(&self) -> crate::messaging::performance::PerformanceStatus {
        self.performance_optimizer.get_performance_status().await
    }

    /// Performs cleanup operations during shutdown
    async fn cleanup(&self) -> ProtocolResult<()> {
        debug!("Performing server cleanup");

        // Clean up secure memory
        match self.security_isolation.cleanup().await {
            Ok(count) => {
                if count > 0 {
                    info!(
                        "Cleaned up {} secure memory containers during shutdown",
                        count
                    );
                }
            }
            Err(e) => {
                warn!("Failed to cleanup secure memory during shutdown: {}", e);
            }
        }

        // Clean up any other resources, close connections, etc.
        // In a full implementation, this would:
        // - Close all active connections
        // - Save any pending data
        // - Release system resources

        debug!("Server cleanup complete");
        Ok(())
    }

    /// Checks if the server is currently running
    pub async fn is_running(&self) -> bool {
        let running = self.is_running.read().await;
        *running
    }

    /// Gets the server configuration
    pub fn config(&self) -> &ProtocolServerConfig {
        &self.config
    }

    /// Gets a reference to the underlying MessageServer
    ///
    /// This allows access to im-protocol functionality for advanced use cases
    pub fn message_server(&self) -> &Arc<RwLock<MessageServer<SharedServerStorage>>> {
        &self.message_server
    }

    /// Gets server statistics
    ///
    /// # Returns
    /// A tuple of (online_devices, online_users)
    pub async fn get_stats(&self) -> (usize, usize) {
        let server = self.message_server.read().await;
        (server.online_device_count(), server.online_user_count())
    }

    /// Handles a client authentication request
    ///
    /// This method integrates im-protocol authentication with existing
    /// backend authentication systems.
    ///
    /// # Arguments
    /// * `device_id` - The device identifier
    /// * `user_credentials` - User authentication credentials
    ///
    /// # Returns
    /// * `Ok(bool)` - Authentication result (true = success, false = failure)
    /// * `Err(ProtocolError)` - Authentication error
    ///
    /// # Requirements
    /// Validates: Requirements 1.2
    pub async fn authenticate_client(
        &self,
        device_id: i64,
        user_credentials: &str, // In a real implementation, this would be a proper credentials struct
    ) -> ProtocolResult<bool> {
        debug!("Authenticating client device_id={}", device_id);

        // In a full implementation, this would:
        // 1. Validate user credentials against the database
        // 2. Check device authorization
        // 3. Update device context with user information
        // 4. Integrate with existing MessageAuthService

        if let Some(ref _auth_service) = self.message_auth_service {
            // Use existing authentication service
            // For now, we'll simulate authentication
            debug!("Using existing MessageAuthService for authentication");
        }

        // Simulate successful authentication for now
        // In a real implementation, this would perform actual credential validation
        let authenticated = !user_credentials.is_empty();

        if authenticated {
            // Update device context with user information
            let _server = self.message_server.read().await;
            // In a real implementation, we would extract user_id from credentials
            // and call server.handle_user_login(device_id, user_id).await?;
            debug!("Client authentication successful for device {}", device_id);
        } else {
            warn!("Client authentication failed for device {}", device_id);
        }

        Ok(authenticated)
    }

    /// Authenticates websocket control-plane payload and extracts runtime identity.
    ///
    /// Payload format:
    /// - `token` (string, required): bearer/token-like credential
    /// - `device_id` (i64, required): must equal the signed token claim
    /// - `session_id` (i64, required): must equal the signed token claim
    /// - `user_id` (i64, required): backend/protocol user identifier
    /// - `app_id` (i64, required): must equal the signed token claim
    pub async fn authenticate_ws_payload(
        &self,
        token: &str,
        device_id: i64,
        session_id: i64,
        user_id: i64,
        app_id: i64,
    ) -> ProtocolResult<Option<crate::services::auth::Claims>> {
        if token.trim().is_empty()
            || device_id <= 0
            || session_id <= 0
            || user_id <= 0
            || app_id <= 0
        {
            return Ok(None);
        }

        let Some(auth_service) = &self.auth_service else {
            warn!("ws authentication attempted before gateway auth service initialization");
            return Ok(None);
        };
        let claims = match auth_service.validate_active_access_token(token).await {
            Ok(claims) => claims,
            Err(crate::errors::ErrorCode::ServiceUnavailable) => {
                return Err(ProtocolError::RpcError {
                    code: 503,
                    message: "AUTH_SESSION_SERVICE_UNAVAILABLE".to_string(),
                });
            }
            Err(err) => {
                debug!("ws token validation failed: {:?}", err);
                return Ok(None);
            }
        };

        let claimed_user_id = match claims.sub.parse::<i64>() {
            Ok(value) => value,
            Err(_) => return Ok(None),
        };

        if claimed_user_id != user_id
            || claims.device_id != device_id
            || claims.protocol_session_id != session_id
            || claims.app_id != app_id
        {
            return Ok(None);
        }

        Ok(Some(claims))
    }

    pub fn derive_protocol_user_id(user_id: Uuid) -> i64 {
        let bytes = user_id.as_bytes();
        if bytes.iter().all(|value| *value == 0) {
            return PROTOCOL_SYSTEM_USER_ID;
        }
        // Stable FNV-1a hash over full UUID bytes, then map into legacy fallback range.
        // Normal path should use ProtocolIdAllocator persistent mapping.
        let mut hash = 0xcbf29ce484222325u64;
        for byte in bytes {
            hash ^= *byte as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        let max = PROTOCOL_USER_MAX_ID as u64;
        let min = PROTOCOL_USER_MIN_ID as u64;
        let mapped = (hash % (max - min + 1)) + min;
        mapped as i64
    }

    /// Stateless processing of a single "encrypted message" is retired with the ECDH/AES-IGE layer (ADR-0019):
    /// wire2 records can only be opened by the per-connection Noise session owned by the WebSocket handler
    /// (`connection_adapter::handle_wire2_binary`). This entry point therefore fails closed for every input.
    ///
    /// # Returns
    /// * `Err(ProtocolError::Wire(WIRE_UNEXPECTED_FRAME))` - always
    pub async fn process_message(
        &self,
        encrypted_message: &[u8],
        device_id: i64,
        session_id: i64,
        connection_id: String,
    ) -> ProtocolResult<Vec<u8>> {
        warn!(
            "process_message rejected (stateless legacy path retired): device_id={} session_id={} connection_id={} size={}",
            device_id,
            session_id,
            connection_id,
            encrypted_message.len()
        );
        Err(ProtocolError::Wire(im_protocol::wire2::WireError::new(
            im_protocol::wire2::WireReason::WireUnexpectedFrame,
            "stateless message processing is retired; frames are opened by the connection's wire2 session",
        )))
    }

    /// Broadcasts a message to multiple users using im-protocol routing
    ///
    /// # Arguments
    /// * `user_ids` - List of target user identifiers
    /// * `message_content` - Message content to broadcast
    ///
    /// # Returns
    /// * `Ok(usize)` - Number of users successfully reached
    /// * `Err(ProtocolError)` - Broadcast error
    ///
    /// # Requirements
    /// Validates: Requirements 1.4
    pub async fn broadcast_message(
        &self,
        user_ids: &[i64],
        message_content: &str,
    ) -> ProtocolResult<usize> {
        debug!("Broadcasting message to {} users", user_ids.len());

        let server = self.message_server.read().await;
        let mut successful_broadcasts = 0;
        let app_id = self.resolved_local_app_id();

        for &user_id in user_ids {
            // Build Updates with seq for push (UpdateNewMessage + UpdatesCtor)
            let state = self.updates_manager.next_user_state(user_id);
            let (updates, update, pts) = build_updates_for_push(user_id, message_content, state)?;

            if let Some(update) = update {
                self.updates_manager
                    .record_user_update_for_app_device(app_id, user_id, 0, pts, state.seq, update);
            }

            match server.broadcast_update_to_user(user_id, updates).await {
                Ok(device_count) => {
                    debug!(
                        "Broadcast to user {} reached {} devices",
                        user_id, device_count
                    );
                    if device_count > 0 {
                        successful_broadcasts += 1;
                    }
                }
                Err(e) => {
                    warn!("Failed to broadcast to user {}: {}", user_id, e);
                }
            }
        }

        info!(
            "Broadcast complete: {}/{} users reached",
            successful_broadcasts,
            user_ids.len()
        );
        Ok(successful_broadcasts)
    }

    /// Records a routed notice once and preserves its scope and update positions for delivery.
    pub(crate) fn prepare_routed_user_delivery(
        &self,
        protocol_user_id: i64,
        message_content: &str,
    ) -> ProtocolResult<mp_im::routing::router::PreparedUserDelivery> {
        let app_id = self.resolved_local_app_id();
        let state = self
            .updates_manager
            .try_next_user_state_for_app(app_id, protocol_user_id)
            .map_err(|error| ProtocolError::InternalError(error.to_string()))?;
        let (updates, update, pts) =
            build_updates_for_push(protocol_user_id, message_content, state)?;
        if let Some(update) = update {
            self.updates_manager.record_user_update_for_app_device(
                app_id,
                protocol_user_id,
                0,
                pts,
                state.seq,
                update,
            );
        }

        Ok(mp_im::routing::router::PreparedUserDelivery {
            app_id,
            protocol_user_id,
            updates,
        })
    }

    /// Broadcasts a channel message to multiple users using channel PTS
    pub async fn broadcast_channel_message(
        &self,
        channel_id: i64,
        user_ids: &[i64],
        message_content: &str,
    ) -> ProtocolResult<usize> {
        self.broadcast_channel_message_for_app(
            self.resolved_local_app_id(),
            channel_id,
            user_ids,
            message_content,
        )
        .await
    }

    pub async fn broadcast_channel_message_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_ids: &[i64],
        message_content: &str,
    ) -> ProtocolResult<usize> {
        if app_id <= 0 || channel_id <= 0 {
            return Err(ProtocolError::InternalError(
                "app_id and channel_id must be positive".to_string(),
            ));
        }
        debug!(
            "Broadcasting channel {} message to {} users",
            channel_id,
            user_ids.len()
        );

        let server = self.message_server.read().await;
        let mut successful_broadcasts = 0;
        let channel_state = self
            .updates_manager
            .next_channel_state_for_app(app_id, channel_id);
        let (updates, update, pts) =
            build_channel_updates_for_push(app_id, channel_id, message_content, channel_state)?;

        if let Some(update) = update {
            self.updates_manager
                .record_channel_update_for_app_device(app_id, channel_id, 0, pts, 0, update);
        }

        for &user_id in user_ids {
            match server
                .broadcast_update_to_user_for_app(user_id, app_id, updates.clone())
                .await
            {
                Ok(device_count) => {
                    if device_count > 0 {
                        successful_broadcasts += 1;
                    }
                }
                Err(e) => {
                    warn!(
                        "Failed to broadcast channel {} update to user {}: {}",
                        channel_id, user_id, e
                    );
                }
            }
        }

        Ok(successful_broadcasts)
    }
}

/// Trait for integrating ProtocolServer with Actix Web application data
pub trait ProtocolServerIntegration {
    /// Configures the ProtocolServer as Actix Web application data
    fn configure_protocol_server(self, server: Arc<ProtocolServer>) -> Self;
}

impl ProtocolServerIntegration for web::ServiceConfig {
    fn configure_protocol_server(mut self, server: Arc<ProtocolServer>) -> Self {
        self.app_data(web::Data::new(server));
        self
    }
}

fn build_updates_for_push(
    user_id: i64,
    content: &str,
    state: UpdateStateSnapshot,
) -> ProtocolResult<(
    im_protocol::protocol::UkUpdates,
    Option<im_protocol::protocol::UkUpdate>,
    i64,
)> {
    use im_protocol::protocol::{
        peer, uk_message, uk_update, uk_updates, MessageZymixCtor, Peer, PeerUserCtor, UkMessage,
        UkUpdate, UpdateNewMessageCtor, UpdatesCtor,
    };

    let peer = Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id,
            app_id: None,
        })),
    };

    let message_id = clamp_i64_to_i32(state.pts);
    let date = clamp_i64_to_i32(state.date);

    let message = MessageZymixCtor {
        id: message_id,
        from_id: None,
        peer_id: Some(peer),
        date,
        payload: content.to_string(),
    };

    let uk_message = UkMessage {
        kind: Some(uk_message::Kind::MessageZymix(message)),
    };

    let update = UpdateNewMessageCtor {
        message: Some(uk_message),
        pts: message_id,
        pts_count: 1,
    };

    let uk_update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewMessage(update)),
    };

    let updates = UpdatesCtor {
        updates: vec![uk_update.clone()],
        users: Vec::new(),
        chats: Vec::new(),
        date,
        seq: clamp_i64_to_i32(state.seq),
    };

    let updates = im_protocol::protocol::UkUpdates {
        kind: Some(uk_updates::Kind::Updates(updates)),
    };

    Ok((updates, Some(uk_update), state.pts))
}

fn build_channel_updates_for_push(
    app_id: i64,
    channel_id: i64,
    content: &str,
    state: ChannelStateSnapshot,
) -> ProtocolResult<(
    im_protocol::protocol::UkUpdates,
    Option<im_protocol::protocol::UkUpdate>,
    i64,
)> {
    use im_protocol::protocol::{
        peer, uk_message, uk_update, uk_updates, MessageZymixCtor, Peer, PeerChannelCtor,
        UkMessage, UkUpdate, UpdateNewChannelMessageCtor, UpdatesCtor,
    };

    let peer = Peer {
        kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
            channel_id,
            app_id: Some(app_id),
        })),
    };

    let message_id = clamp_i64_to_i32(state.pts);
    let date = clamp_i64_to_i32(state.date);

    let message = MessageZymixCtor {
        id: message_id,
        from_id: None,
        peer_id: Some(peer),
        date,
        payload: content.to_string(),
    };

    let uk_message = UkMessage {
        kind: Some(uk_message::Kind::MessageZymix(message)),
    };

    let update = UpdateNewChannelMessageCtor {
        message: Some(uk_message),
        pts: message_id,
        pts_count: 1,
    };

    let uk_update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewChannelMessage(update)),
    };

    let updates = UpdatesCtor {
        updates: vec![uk_update.clone()],
        users: Vec::new(),
        chats: Vec::new(),
        date,
        seq: 0,
    };

    let updates = im_protocol::protocol::UkUpdates {
        kind: Some(uk_updates::Kind::Updates(updates)),
    };

    Ok((updates, Some(uk_update), state.pts))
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

// Test-only: std Mutex guards serialize env/fixture state for the whole async test body by design.
#[allow(clippy::await_holding_lock)]
#[cfg(test)]
#[allow(unused_imports)]
mod tests {
    use super::*;
    use crate::messaging::gateway::method_registry::MethodMeta;
    #[cfg(feature = "im")]
    use crate::p2p::call::{MemoryP2pCallStateStore, P2pCallStateRecord, P2pCallStateStore};
    #[cfg(feature = "im")]
    use crate::repository::traits::TenantAppMappingRepository;
    use crate::repository::{AuthSessionScope, AuthorizationPolicyRepository};
    use crate::services::account_security::AccountSecurityService;
    use crate::updates::push::{
        test_resolved_device_push_token, ExternalPushFailureRecord, ExternalPushFailureStatus,
        ExternalPushFailureStore, ExternalPushProvider, InMemoryExternalPushFailureStore,
        InMemoryExternalPushTokenResolver, PushPayload, PushResult,
    };
    use crate::updates::traits::event_bus::UpdatesEventConsumer;
    use crate::updates::types::{PushType, UpdatesEvent};
    use im_protocol::protocol::{
        P2pCallDeviceTarget, P2pDevicePeer, P2pEndpointInfo, P2pRouteValue,
    };
    use im_protocol::server::rpc::{RpcCancellationToken, RpcHandlerFuture};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};
    use tokio::time::timeout;

    #[cfg(feature = "im")]
    struct MockTenantAppMappingRepository {
        app_ids: Vec<i64>,
    }

    #[cfg(feature = "im")]
    #[async_trait::async_trait]
    impl TenantAppMappingRepository for MockTenantAppMappingRepository {
        async fn list(
            &self,
            _filter: crate::repository::TenantAppMappingFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<crate::repository::TenantAppMappingEntity>, RepositoryError>
        {
            Ok(PagedResult::new(Vec::new(), 0, &pagination))
        }

        async fn upsert(
            &self,
            _tenant_id: Uuid,
            _app_id: i64,
            _label: Option<String>,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn delete(&self, _tenant_id: Uuid, _app_id: i64) -> Result<usize, RepositoryError> {
            Ok(0)
        }

        async fn list_negative_app_ids(&self) -> Result<Vec<i64>, RepositoryError> {
            Ok(self
                .app_ids
                .iter()
                .copied()
                .filter(|app_id| *app_id < 0)
                .collect())
        }
    }

    fn protocol_server_test_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        match LOCK.get_or_init(|| Mutex::new(())).lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    struct AsyncGatewayTestHandler;

    impl RpcHandler for AsyncGatewayTestHandler {
        fn handle(
            &self,
            _context: &im_protocol::rpc_context::RpcContext,
            _params: &[u8],
        ) -> ProtocolResult<Vec<u8>> {
            panic!("async gateway dispatch must not call the synchronous handler")
        }

        fn supports_async_dispatch(&self) -> bool {
            true
        }

        fn handle_async<'a>(
            &'a self,
            _context: &'a im_protocol::rpc_context::RpcContext,
            params: &'a [u8],
            _cancellation: RpcCancellationToken,
        ) -> RpcHandlerFuture<'a> {
            Box::pin(async move { Ok(params.to_vec()) })
        }

        fn method_id(&self) -> i32 {
            987_654
        }

        fn timeout(&self) -> Duration {
            Duration::from_secs(5)
        }
    }

    #[tokio::test]
    async fn gateway_dispatch_handler_forwards_opt_in_async_dispatch() {
        // given
        let rate_limiter = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let audit_logger = Arc::new(GatewayAuditLogger::new());
        let mut registry = MethodRegistry::new(rate_limiter, audit_logger);
        registry.register(
            MethodMeta {
                method_id: 987_654,
                name: "test.gatewayAsync".to_string(),
                mutating: false,
                requires_auth: false,
                revoke_time_limit: None,
            },
            Box::new(AsyncGatewayTestHandler),
        );
        let dispatch =
            GatewayDispatchHandler::new(987_654, Arc::new(registry), Duration::from_secs(10));
        let context = im_protocol::rpc_context::RpcContext::builder()
            .connection_id("async-gateway-test".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(42))
            .request_id(1)
            .method_id(987_654)
            .timestamp(0)
            .build();

        // when
        let result = dispatch
            .handle_async(&context, b"async-gateway", RpcCancellationToken::default())
            .await;

        // then
        assert!(dispatch.supports_async_dispatch());
        assert_eq!(
            result.expect("async payload should be delegated"),
            b"async-gateway"
        );
    }

    #[tokio::test]
    async fn websocket_auth_reports_session_store_unavailable_as_recoverable_503() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let mut server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .expect("create protocol server");
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 42,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };
        let auth_service = Arc::new(AuthService::new());
        let access_token = auth_service
            .generate_access_token(&scope)
            .expect("generate valid scoped access token");
        server.set_auth_service(auth_service);

        let error = server
            .authenticate_ws_payload(
                &access_token,
                scope.device_id,
                scope.protocol_session_id,
                scope.user_id,
                scope.app_id,
            )
            .await
            .expect_err("unavailable session repository must not become an auth failure");

        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 503, message }
                if message == "AUTH_SESSION_SERVICE_UNAVAILABLE"
        ));
    }

    #[tokio::test]
    async fn protocol_server_rejects_duplicate_gateway_registration_before_injection() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let mut server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .expect("create protocol server");
        let rate_limiter = Arc::new(RateLimiter::from_env(RateLimitConfig::default()));
        let audit_logger = Arc::new(GatewayAuditLogger::new());

        server.gateway_registry = Some(Arc::new(MethodRegistry::new(rate_limiter, audit_logger)));

        let error = server
            .ensure_gateway_registration_is_new()
            .expect_err("existing gateway registry must prevent replacement");

        assert!(matches!(
            error,
            ProtocolError::InternalError(message) if message == "gateway handlers are already registered"
        ));
    }

    #[tokio::test]
    async fn production_account_security_service_shares_updates_policy_cache() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .expect("create protocol server");
        let repository: Arc<dyn AuthorizationPolicyRepository> =
            Arc::new(crate::repository::traits::UnavailableAuthorizationPolicyRepository);

        let service = server.build_account_security_service(repository);
        let expected_cache = server.updates_manager().authorization_policy_cache();

        assert!(
            Arc::ptr_eq(
                &service
                    .policy_cache()
                    .expect("production service must have a policy cache"),
                &expected_cache,
            ),
            "AccountSecurityService must use the UpdatesManager cache instance"
        );
    }

    #[cfg(feature = "im")]
    fn p2p_call_cleanup_test_target(
        call_id: &str,
        app_id: i64,
        account_id: i64,
        device_id: i64,
    ) -> P2pCallDeviceTarget {
        P2pCallDeviceTarget {
            call_id: call_id.to_string(),
            peer: Some(P2pDevicePeer {
                app_id,
                account_id,
                device_id,
                endpoint: Some(P2pEndpointInfo {
                    endpoint_id: format!("endpoint-{device_id}"),
                    endpoint_ticket: format!("ticket-{device_id}"),
                    relay_url: "https://relay.example/p2p".to_string(),
                    direct_addrs: vec!["127.0.0.1:12345".to_string()],
                    updated_at: 1,
                    web_relay_only: false,
                }),
                device_name: format!("device-{device_id}"),
                platform: "ios".to_string(),
                same_user: false,
            }),
            route: P2pRouteValue::P2pRouteMailbox as i32,
        }
    }

    #[derive(Debug)]
    struct StaticExternalPushProvider {
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl ExternalPushProvider for StaticExternalPushProvider {
        fn name(&self) -> &str {
            "fcm"
        }

        async fn send(&self, _device_token: &str, _payload: &PushPayload) -> PushResult {
            self.calls.fetch_add(1, Ordering::Relaxed);
            PushResult::Sent
        }

        fn is_available(&self) -> bool {
            true
        }
    }

    #[derive(Debug, Default)]
    struct BlockingExternalPushProvider {
        started: tokio::sync::Notify,
        release: tokio::sync::Notify,
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl ExternalPushProvider for BlockingExternalPushProvider {
        /// Identifies the vendor used by the test's recorded device token.
        fn name(&self) -> &str {
            "fcm"
        }

        /// Holds a claimed retry until the test allows it to finish.
        async fn send(&self, _device_token: &str, _payload: &PushPayload) -> PushResult {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.started.notify_one();
            self.release.notified().await;
            PushResult::Sent
        }

        /// The test vendor is always configured.
        fn is_available(&self) -> bool {
            true
        }
    }

    fn external_push_retry_pending_record(next_retry_at: i64) -> ExternalPushFailureRecord {
        let mut record = ExternalPushFailureRecord::terminal(
            9,
            42,
            vec![7],
            Some(7),
            PushType::DeviceSeqUpdate,
            "fcm",
            "event-7",
            1_700_000_000,
            "provider_unavailable",
        );
        record.status = ExternalPushFailureStatus::Pending;
        record.next_retry_at = Some(next_retry_at);
        record.next_retry_at_or_status = format!("pending:{next_retry_at}");
        record
    }

    struct EnvVarGuard {
        key: String,
        old: Option<String>,
    }

    impl EnvVarGuard {
        fn set(key: &str, value: Option<&str>) -> Self {
            let old = std::env::var(key).ok();
            match value {
                Some(v) => {
                    unsafe { std::env::set_var(key, v) };
                }
                None => {
                    unsafe { std::env::remove_var(key) };
                }
            }
            Self {
                key: key.to_string(),
                old,
            }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            if let Some(old_value) = self.old.as_deref() {
                unsafe { std::env::set_var(self.key.as_str(), old_value) };
            } else {
                unsafe { std::env::remove_var(self.key.as_str()) };
            }
        }
    }

    #[tokio::test]
    async fn test_protocol_server_creation() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let config = ProtocolServerConfig::default();
        let server = ProtocolServer::new(config).await;
        assert!(server.is_ok());
    }

    #[tokio::test]
    async fn test_protocol_server_initialization() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let config = ProtocolServerConfig::default();
        let mut server = ProtocolServer::new(config).await.unwrap();

        let result = server.initialize().await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn protocol_server_reinitialization_preserves_default_rpc_handlers() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let mut server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .expect("create protocol server");

        server.initialize().await.expect("first initialization");
        let handler_count_after_first_initialization = server
            .message_server()
            .read()
            .await
            .rpc_server()
            .handler_count();

        server
            .initialize()
            .await
            .expect("repeated initialization is a no-op");
        let handler_count_after_retry = server
            .message_server()
            .read()
            .await
            .rpc_server()
            .handler_count();

        assert!(server.default_handlers_registered);
        assert_eq!(
            handler_count_after_retry, handler_count_after_first_initialization,
            "initialization retry must not replace registered RPC handlers"
        );
    }

    #[tokio::test]
    async fn test_protocol_server_lifecycle() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let config = ProtocolServerConfig::default();
        let mut server = ProtocolServer::new(config).await.unwrap();

        // Initialize
        server.initialize().await.unwrap();

        // Check initial state
        assert!(!server.is_running().await);

        // Start server
        server.start().await.unwrap();
        assert!(server.is_running().await);

        // Stop server
        server.stop().await.unwrap();
        assert!(!server.is_running().await);
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_protocol_server_shutdown_drains_p2p_runtime_tasks() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let config = ProtocolServerConfig::default();
        let mut server = ProtocolServer::new(config).await.unwrap();
        server.initialize().await.unwrap();
        server.start().await.unwrap();
        let mut shutdown_rx = server.shutdown_tx.as_ref().unwrap().subscribe();
        let cleanup_task = tokio::spawn(async move {
            let _ = shutdown_rx.recv().await;
        });
        server.p2p_runtime_tasks.lock().push(cleanup_task);

        server.request_shutdown().await.unwrap();

        assert!(!server.is_running().await);
        assert!(server.p2p_runtime_tasks.lock().is_empty());
    }

    #[tokio::test]
    async fn protocol_server_keeps_external_push_retry_handle_until_shutdown() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let _retry_enabled = EnvVarGuard::set("EXTERNAL_PUSH_RETRY_WORKER_ENABLED", Some("true"));
        let _retry_interval =
            EnvVarGuard::set("EXTERNAL_PUSH_RETRY_WORKER_INTERVAL_SECONDS", Some("1"));

        let failure_store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        failure_store
            .save_failure(external_push_retry_pending_record(0))
            .unwrap();
        let token_resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
        token_resolver.insert(test_resolved_device_push_token(
            9,
            42,
            7,
            crate::repository::DevicePushProvider::Fcm,
            "token-7",
        ));
        let provider = Arc::new(StaticExternalPushProvider {
            calls: AtomicUsize::new(0),
        });

        let mut server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .unwrap();
        server.set_external_push_runtime_parts_for_test(
            vec![provider.clone()],
            token_resolver,
            failure_store,
        );
        server.start().await.unwrap();

        tokio::time::sleep(Duration::from_millis(1_200)).await;
        assert!(server.external_push_retry_handle_is_some_for_test());
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);

        server.request_shutdown().await.unwrap();

        assert!(!server.external_push_retry_handle_is_some_for_test());
    }

    /// A stopped gateway finishes its current retry without claiming the next due record.
    #[tokio::test(start_paused = true)]
    async fn protocol_server_shutdown_waits_for_claimed_external_push_retry() {
        let _guard = protocol_server_test_lock();
        let _storage = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let _enabled = EnvVarGuard::set("EXTERNAL_PUSH_RETRY_WORKER_ENABLED", Some("true"));
        let _interval = EnvVarGuard::set("EXTERNAL_PUSH_RETRY_WORKER_INTERVAL_SECONDS", Some("1"));
        let _batch = EnvVarGuard::set("EXTERNAL_PUSH_RETRY_WORKER_BATCH_SIZE", Some("2"));
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        for event_id in ["first-retry", "second-retry"] {
            store
                .enqueue_retry(
                    external_push_retry_pending_record(0).schedule_retry(event_id.into(), 0),
                )
                .unwrap();
        }
        let resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
        resolver.insert(test_resolved_device_push_token(
            9,
            42,
            7,
            crate::repository::DevicePushProvider::Fcm,
            "token-7",
        ));
        let provider = Arc::new(BlockingExternalPushProvider::default());
        let server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .unwrap();
        server.set_external_push_runtime_parts_for_test(
            vec![provider.clone()],
            resolver,
            store.clone(),
        );
        server.start_shared().await.unwrap();
        timeout(Duration::from_secs(2), provider.started.notified())
            .await
            .expect("retry reaches the provider");

        for _ in 0..2 {
            assert!(
                timeout(Duration::from_secs(1), server.request_shutdown())
                    .await
                    .is_err(),
                "gateway returned before the claimed retry settled"
            );
            assert!(server.external_push_retry_handle_is_some_for_test());
        }
        provider.release.notify_one();
        timeout(Duration::from_secs(1), server.request_shutdown())
            .await
            .expect("shutdown completes after the provider returns")
            .unwrap();

        let records = store.list_failures(2).unwrap();
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
        assert!(records
            .iter()
            .any(|record| record.status == ExternalPushFailureStatus::Succeeded));
        assert!(records.iter().any(|record| {
            record.status == ExternalPushFailureStatus::Pending && record.attempt_count == 0
        }));
        assert!(!server.external_push_retry_handle_is_some_for_test());
    }

    #[tokio::test]
    async fn protocol_server_does_not_fake_external_push_retry_start_without_parts() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let _retry_enabled = EnvVarGuard::set("EXTERNAL_PUSH_RETRY_WORKER_ENABLED", Some("true"));

        let mut server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .unwrap();

        server.start().await.unwrap();

        assert!(!server.external_push_retry_handle_is_some_for_test());

        server.request_shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn protocol_server_keeps_dead_letter_replay_handle_until_shutdown() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let _updates_backend = EnvVarGuard::set("UPDATES_STORAGE_BACKEND", Some("memory"));
        let _replay_enabled = EnvVarGuard::set("DEAD_LETTER_REPLAY_WORKER_ENABLED", Some("true"));
        let _replay_interval =
            EnvVarGuard::set("DEAD_LETTER_REPLAY_WORKER_INTERVAL_SECONDS", Some("1"));
        let _allowed_types = EnvVarGuard::set("DEAD_LETTER_REPLAY_ALLOWED_TYPES", Some("WritePts"));

        let server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .unwrap();
        server.start_shared().await.unwrap();

        assert!(server.dead_letter_replay_handle_is_some_for_test());

        server.request_shutdown().await.unwrap();

        assert!(!server.dead_letter_replay_handle_is_some_for_test());
    }

    #[tokio::test]
    async fn protocol_server_leaves_dead_letter_replay_disabled_by_default() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let _updates_backend = EnvVarGuard::set("UPDATES_STORAGE_BACKEND", Some("memory"));
        let _replay_enabled = EnvVarGuard::set("DEAD_LETTER_REPLAY_WORKER_ENABLED", None);

        let server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .unwrap();
        server.start_shared().await.unwrap();

        assert!(!server.dead_letter_replay_handle_is_some_for_test());

        server.request_shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn protocol_server_starts_updates_cleanup_coordinator_when_enabled() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let _updates_backend = EnvVarGuard::set("UPDATES_STORAGE_BACKEND", Some("memory"));
        let _cleanup_enabled = EnvVarGuard::set("UPDATES_CLEANUP_ENABLED", Some("true"));
        let _cleanup_poll = EnvVarGuard::set("UPDATES_CLEANUP_POLL_INTERVAL_SECONDS", Some("1"));

        let server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .unwrap();
        server.start_shared().await.unwrap();

        assert!(server.updates_cleanup_handle_is_some_for_test());

        server.request_shutdown().await.unwrap();

        assert!(!server.updates_cleanup_handle_is_some_for_test());
    }

    #[tokio::test]
    async fn protocol_server_start_shared_refuses_duplicate_external_push_retry_worker() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let _retry_enabled = EnvVarGuard::set("EXTERNAL_PUSH_RETRY_WORKER_ENABLED", Some("true"));
        let _retry_interval =
            EnvVarGuard::set("EXTERNAL_PUSH_RETRY_WORKER_INTERVAL_SECONDS", Some("1"));

        let failure_store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        failure_store
            .save_failure(external_push_retry_pending_record(0))
            .unwrap();
        let token_resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
        token_resolver.insert(test_resolved_device_push_token(
            9,
            42,
            7,
            crate::repository::DevicePushProvider::Fcm,
            "token-7",
        ));
        let provider = Arc::new(StaticExternalPushProvider {
            calls: AtomicUsize::new(0),
        });

        let server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .unwrap();
        server.set_external_push_runtime_parts_for_test(
            vec![provider.clone()],
            token_resolver,
            failure_store,
        );
        server.start_shared().await.unwrap();
        let duplicate_start = server.start_shared().await;

        assert!(duplicate_start.is_err());
        tokio::time::sleep(Duration::from_millis(1_200)).await;
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);

        server.request_shutdown().await.unwrap();
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_p2p_call_cleanup_requires_explicit_app_ids_when_configured() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let _cleanup_enabled = EnvVarGuard::set("P2P_CALL_CLEANUP_ENABLED", Some("true"));
        let _require_explicit =
            EnvVarGuard::set("P2P_CALL_CLEANUP_REQUIRE_EXPLICIT_APP_IDS", Some("true"));
        let _app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_APP_IDS", None);
        let _tenant_app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_TENANT_APP_IDS", None);
        let local_app_id = 600;
        let server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .unwrap();

        server.register_p2p_call_cleanup_worker(MemoryP2pCallStateStore::default(), local_app_id);

        assert!(server.p2p_runtime_tasks.lock().is_empty());
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_p2p_call_cleanup_require_explicit_ignores_tenant_local_scope() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let _cleanup_enabled = EnvVarGuard::set("P2P_CALL_CLEANUP_ENABLED", Some("true"));
        let _require_explicit =
            EnvVarGuard::set("P2P_CALL_CLEANUP_REQUIRE_EXPLICIT_APP_IDS", Some("true"));
        let _app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_APP_IDS", None);
        let _tenant_app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_TENANT_APP_IDS", Some("-10"));
        let local_app_id = 600;
        let server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .unwrap();

        server.register_p2p_call_cleanup_worker(MemoryP2pCallStateStore::default(), local_app_id);

        assert!(server.p2p_runtime_tasks.lock().is_empty());
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_p2p_call_cleanup_explicit_app_ids_override_local_scope() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let _cleanup_enabled = EnvVarGuard::set("P2P_CALL_CLEANUP_ENABLED", Some("true"));
        let _require_explicit =
            EnvVarGuard::set("P2P_CALL_CLEANUP_REQUIRE_EXPLICIT_APP_IDS", Some("true"));
        let _app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_APP_IDS", Some("601"));
        let _tenant_app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_TENANT_APP_IDS", None);
        let _retention = EnvVarGuard::set("P2P_CALL_CLEANUP_RETENTION_MS", Some("1"));
        let _interval = EnvVarGuard::set("P2P_CALL_CLEANUP_INTERVAL_MS", Some("5"));
        let local_app_id = 600;
        let store = MemoryP2pCallStateStore::default();
        for (app_id, call_id) in [
            (600, "explicit-scope-local-app"),
            (601, "explicit-scope-configured-app"),
        ] {
            store
                .upsert_call_state(P2pCallStateRecord {
                    call_id: call_id.to_string(),
                    app_id,
                    caller_account_id: 20,
                    caller_device_id: 2001,
                    targets: vec![p2p_call_cleanup_test_target(call_id, app_id, 21, 2002)],
                    state: "ended".to_string(),
                    updated_at: 1,
                })
                .await
                .unwrap();
        }
        let mut server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .unwrap();
        server.initialize().await.unwrap();
        server.start().await.unwrap();

        server.register_p2p_call_cleanup_worker(store.clone(), local_app_id);
        tokio::time::timeout(Duration::from_millis(200), async {
            loop {
                if store
                    .get_call_state(601, "explicit-scope-configured-app")
                    .await
                    .unwrap()
                    .is_none()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("explicit app cleanup should run");
        server.request_shutdown().await.unwrap();

        assert!(store
            .get_call_state(600, "explicit-scope-local-app")
            .await
            .unwrap()
            .is_some());
        assert!(store
            .get_call_state(601, "explicit-scope-configured-app")
            .await
            .unwrap()
            .is_none());
        assert!(server.p2p_runtime_tasks.lock().is_empty());
    }

    #[cfg(feature = "im")]
    #[test]
    fn test_p2p_call_cleanup_local_app_ids_keep_only_positive_local_scope() {
        assert_eq!(p2p_call_cleanup_local_app_ids(600), vec![600]);
        assert!(p2p_call_cleanup_local_app_ids(0).is_empty());
        assert!(p2p_call_cleanup_local_app_ids(-5).is_empty());
    }

    #[cfg(feature = "im")]
    #[test]
    fn test_p2p_call_cleanup_scope_resolver_uses_local_scope_by_default() {
        let _guard = protocol_server_test_lock();
        let _app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_APP_IDS", None);
        let _tenant_app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_TENANT_APP_IDS", None);
        let local_app_id = 600;
        let resolver = P2pCallCleanupAppScopeResolver::local_only(local_app_id);

        assert_eq!(resolver.resolve(), vec![600]);
    }

    #[cfg(feature = "im")]
    #[test]
    fn test_p2p_call_cleanup_scope_resolver_explicit_env_overrides_local_scope() {
        let _guard = protocol_server_test_lock();
        let _app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_APP_IDS", Some("800, 0, 801, 800"));
        let _tenant_app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_TENANT_APP_IDS", None);
        let local_app_id = 600;
        let resolver = P2pCallCleanupAppScopeResolver::local_only(local_app_id);

        assert_eq!(resolver.resolve(), vec![800, 801]);
    }

    #[cfg(feature = "im")]
    #[test]
    fn test_p2p_call_cleanup_scope_resolver_combines_tenant_local_and_local_app_scope() {
        let _guard = protocol_server_test_lock();
        let _app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_APP_IDS", None);
        let _tenant_app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_TENANT_APP_IDS", None);
        let local_app_id = 600;
        let resolver = P2pCallCleanupAppScopeResolver::with_tenant_local_app_source(
            local_app_id,
            Arc::new(|| vec![-10, -11, -10, 0, 600]),
        );

        assert_eq!(resolver.resolve(), vec![-10, -11, 600]);
    }

    #[cfg(feature = "im")]
    #[test]
    fn test_p2p_call_cleanup_scope_resolver_explicit_env_overrides_tenant_local_scope() {
        let _guard = protocol_server_test_lock();
        let _app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_APP_IDS", Some("-12, 0, 601"));
        let _tenant_app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_TENANT_APP_IDS", None);
        let local_app_id = 600;
        let resolver = P2pCallCleanupAppScopeResolver::with_tenant_local_app_source(
            local_app_id,
            Arc::new(|| vec![-10, -11]),
        );

        assert_eq!(resolver.resolve(), vec![-12, 601]);
    }

    #[cfg(feature = "im")]
    #[test]
    fn test_p2p_call_cleanup_scope_resolver_reads_tenant_local_scope_from_env() {
        let _guard = protocol_server_test_lock();
        let _app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_APP_IDS", None);
        let _tenant_app_ids = EnvVarGuard::set(
            "P2P_CALL_CLEANUP_TENANT_APP_IDS",
            Some("-10, 0, 600, -11, -10"),
        );
        let local_app_id = 600;
        let resolver = P2pCallCleanupAppScopeResolver::local_only(local_app_id);

        assert_eq!(resolver.resolve(), vec![-10, -11, 600]);
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_p2p_call_cleanup_scope_resolver_async_matches_tenant_local_scope() {
        let _guard = protocol_server_test_lock();
        let _app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_APP_IDS", None);
        let _tenant_app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_TENANT_APP_IDS", Some("-10"));
        let local_app_id = 600;
        let resolver = P2pCallCleanupAppScopeResolver::with_tenant_local_app_source(
            local_app_id,
            Arc::new(|| vec![-11, 0, 600]),
        );

        assert_eq!(resolver.resolve_async().await, vec![-10, -11, 600]);
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_p2p_call_cleanup_scope_resolver_reads_tenant_apps_from_repository() {
        let _guard = protocol_server_test_lock();
        let _app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_APP_IDS", None);
        let _tenant_app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_TENANT_APP_IDS", None);
        let local_app_id = 600;
        let resolver = P2pCallCleanupAppScopeResolver::with_tenant_app_mapping_repository(
            local_app_id,
            Arc::new(MockTenantAppMappingRepository {
                app_ids: vec![-10, -11, -10, 0, 600],
            }),
        );

        assert_eq!(resolver.resolve_async().await, vec![-10, -11, 600]);
    }

    #[tokio::test]
    async fn test_protocol_server_stats() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let config = ProtocolServerConfig::default();
        let mut server = ProtocolServer::new(config).await.unwrap();
        server.initialize().await.unwrap();

        let (devices, users) = server.get_stats().await;
        assert_eq!(devices, 0);
        assert_eq!(users, 0);
    }

    #[tokio::test]
    async fn test_client_authentication() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let config = ProtocolServerConfig::default();
        let mut server = ProtocolServer::new(config).await.unwrap();
        server.initialize().await.unwrap();

        // Test successful authentication
        let result = server.authenticate_client(12345, "valid_credentials").await;
        assert!(result.is_ok());
        assert!(result.unwrap());

        // Test failed authentication
        let result = server.authenticate_client(12345, "").await;
        assert!(result.is_ok());
        assert!(!result.unwrap());
    }

    #[tokio::test]
    async fn test_broadcast_message() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let config = ProtocolServerConfig::default();
        let mut server = ProtocolServer::new(config).await.unwrap();
        server.initialize().await.unwrap();

        let user_ids = vec![1, 2, 3];
        let result = server.broadcast_message(&user_ids, "Test message").await;
        assert!(result.is_ok());
        // Should be 0 since no users are actually online
        assert_eq!(result.unwrap(), 0);
    }

    #[tokio::test]
    async fn test_broadcast_message_records_non_zero_app_id_when_basu_enabled() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        let config = ProtocolServerConfig::default();
        let mut server = ProtocolServer::new(config).await.unwrap();
        server.initialize().await.unwrap();

        let user_ids = vec![11, 12];
        server
            .broadcast_message(&user_ids, "app-id-metadata")
            .await
            .unwrap();

        if let Some(bus) = server.updates_manager.basu_event_bus() {
            let events = bus.poll_batch(64).unwrap_or_default();
            let mut write_pts_count = 0_usize;
            for event in events {
                if let UpdatesEvent::WritePts(message) = event {
                    write_pts_count += 1;
                    assert!(message.app_id > 0);
                }
            }
            assert!(write_pts_count >= user_ids.len());
        }
    }

    #[tokio::test]
    async fn test_integration_with_actix_state() {
        let _guard = protocol_server_test_lock();
        let _storage_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
        use casbin::CoreApi;

        let config = ProtocolServerConfig::default();
        let mut server = ProtocolServer::new(config).await.unwrap();

        // Create mock services
        let connection_manager = Arc::new(ConnectionManager::new());
        let enforcer = Arc::new(
            casbin::Enforcer::new(
                casbin::DefaultModel::from_str(
                    r#"
                    [request_definition]
                    r = sub, obj, act

                    [policy_definition]
                    p = sub, obj, act

                    [policy_effect]
                    e = some(where (p.eft == allow))

                    [matchers]
                    m = r.sub == p.sub && r.obj == p.obj && r.act == p.act
                "#,
                )
                .await
                .unwrap(),
                casbin::MemoryAdapter::default(),
            )
            .await
            .unwrap(),
        );
        let message_auth_service = Arc::new(MessageAuthService::new(enforcer));

        // Test integration
        server.integrate_with_actix_state(connection_manager, message_auth_service);

        // Verify integration was successful
        assert!(server.connection_manager.is_some());
        assert!(server.message_auth_service.is_some());
    }
}
#[cfg(test)]
mod auth_session_outbox_backend_tests {
    use super::*;

    #[test]
    fn native_backends_start_durable_auth_session_outbox_recovery() {
        assert!(supports_auth_session_outbox_recovery(
            DatabaseBackend::Diesel
        ));
        assert!(supports_auth_session_outbox_recovery(
            DatabaseBackend::MySql
        ));
        assert!(supports_auth_session_outbox_recovery(
            DatabaseBackend::Sqlite
        ));
        assert!(supports_auth_session_outbox_recovery(
            DatabaseBackend::MongoDB
        ));
        assert!(supports_auth_session_outbox_recovery(
            DatabaseBackend::ScyllaDB
        ));
        assert!(supports_auth_session_outbox_recovery(
            DatabaseBackend::FoundationDB
        ));
    }

    #[test]
    fn native_backends_start_moderation_report_outbox_recovery() {
        assert!(supports_moderation_report_outbox_recovery(
            DatabaseBackend::Diesel
        ));
        assert!(supports_moderation_report_outbox_recovery(
            DatabaseBackend::MySql
        ));
        assert!(supports_moderation_report_outbox_recovery(
            DatabaseBackend::Sqlite
        ));
        assert!(supports_moderation_report_outbox_recovery(
            DatabaseBackend::MongoDB
        ));
        assert!(supports_moderation_report_outbox_recovery(
            DatabaseBackend::ScyllaDB
        ));
        assert!(supports_moderation_report_outbox_recovery(
            DatabaseBackend::FoundationDB
        ));
    }
}
