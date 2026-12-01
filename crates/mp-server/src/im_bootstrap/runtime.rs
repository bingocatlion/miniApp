//! Embedded IM gateway assembly using the platform's repository and file adapters.

use std::env;
use std::sync::Arc;

use actix_web::web;
use mp_im::protocol::{parse_wire2_envelope_hosts, Wire2EnvelopeHost, WIRE2_ENVELOPE_HOSTS_ENV};
use tokio::sync::RwLock;

use crate::cluster::ClusterRuntime;
use crate::messaging::connection_adapter::ConnectionAdapterConfig;
use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::integration::{configure_integrated_messaging, IntegratedMessagingService};
use crate::messaging::message_router::MessageRouterConfig;
use crate::messaging::permission_integrator::{PermissionIntegrator, PermissionIntegratorConfig};
use crate::messaging::protocol_server::ProtocolServerConfig;
use crate::messaging::repository_manager::{RepositoryManager, RepositoryManagerConfig};
use crate::monitoring::SystemMetrics;
use crate::repository::DatabaseManager;
use crate::services::message_auth::MessageAuthService;
use crate::services::user::UserIdAllocator;
use crate::services::FileService;

/// Converts the compatibility host's optional environment setting into a Wire2 policy list.
fn optional_wire2_hosts(
    value: Result<String, env::VarError>,
) -> std::io::Result<Vec<Wire2EnvelopeHost>> {
    match value {
        Ok(raw) => parse_wire2_envelope_hosts(&raw),
        Err(env::VarError::NotPresent) => Ok(Vec::new()),
        Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{WIRE2_ENVELOPE_HOSTS_ENV} must be Unicode"),
        )),
    }
}

/// Resolves the PostgreSQL authority for a platform IM gateway.
#[cfg(feature = "diesel-backend")]
pub(super) fn platform_authority_pool(
    repository_pool: Option<&crate::db::DbPool>,
) -> std::io::Result<crate::db::DbPool> {
    if let Some(pool) = repository_pool {
        return Ok(pool.clone());
    }
    crate::db::establish_connection_pool().map_err(std::io::Error::other)
}

/// IM services shared with the HTTP app and the shutdown sequence.
pub struct ImRuntime {
    pub connection_manager: Arc<ConnectionManager>,
    pub msg_auth_service: Arc<MessageAuthService>,
    pub integrated_messaging: Arc<IntegratedMessagingService>,
    lifecycle: mp_im::Runtime,
}

/// Protocol user-id allocator for `UserService` (former `main.rs` 411–438).
pub async fn user_id_allocator(db_manager: &DatabaseManager) -> Option<Arc<dyn UserIdAllocator>> {
    match crate::messaging::protocol_id_allocator::ProtocolIdAllocator::from_database_manager(
        db_manager,
    ) {
        Ok(allocator) => {
            let allocator = Arc::new(allocator);
            if let Err(err) = allocator
                .ensure_schema(crate::config::get_default_app_id())
                .await
            {
                log::warn!("Failed to ensure user id allocator schema: {}", err);
            }
            Some(allocator)
        }
        Err(err) => {
            log::warn!(
                "User id allocator disabled for current backend, fallback to timestamp id: {}",
                err
            );
            None
        }
    }
}

/// Assembles platform services, then starts the shared IM lifecycle.
pub async fn bootstrap_im(
    db_manager: DatabaseManager,
    host: &str,
    port: u16,
    system_metrics: Arc<SystemMetrics>,
    file_service: Arc<RwLock<FileService>>,
    #[cfg(feature = "diesel-backend")] platform_session_authenticator: Option<
        Arc<crate::messaging::wire2_auth::PlatformSessionAuthenticator>,
    >,
    #[cfg(feature = "diesel-backend")] push_credentials: Option<
        Arc<dyn crate::updates::push::provider::CredentialSource>,
    >,
) -> std::io::Result<ImRuntime> {
    let wire2_envelope_hosts = optional_wire2_hosts(env::var(WIRE2_ENVELOPE_HOSTS_ENV))?;
    #[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
    let platform_auth = platform_session_authenticator.is_some();
    let updates_config = crate::updates::config::UpdatesConfig::from_env();
    let connection_manager = Arc::new(ConnectionManager::new_with_metrics(system_metrics.clone()));

    // 消息域权限服务：基于业务仓储与连接订阅关系，不依赖 Casbin
    let msg_auth_service = Arc::new(MessageAuthService::from_domain_context(
        db_manager.user_repository(),
        db_manager.chat_participant_repository(),
        db_manager.channel_participant_repository(),
        connection_manager.clone(),
    ));

    // Initialize integrated messaging service
    let protocol_config = ProtocolServerConfig {
        max_devices_per_user: Some(10),
        session_key_ttl: std::time::Duration::from_secs(24 * 3600), // 24 hours
        bind_address: env::var("PROTOCOL_SERVER_HOST").unwrap_or_else(|_| "127.0.0.1".to_string()),
        port: env::var("PROTOCOL_SERVER_PORT")
            .unwrap_or_else(|_| "8081".to_string())
            .parse()
            .unwrap_or(8081),
        debug_logging: env::var("PROTOCOL_DEBUG")
            .unwrap_or_else(|_| "false".to_string())
            .parse()
            .unwrap_or(false),
        updates_state_store_path: env::var("UPDATES_STATE_STORE_PATH").ok(),
        wire2_envelope_hosts,
        #[cfg(feature = "diesel-backend")]
        platform_session_authenticator,
    };

    let router_config = MessageRouterConfig::default();
    let connection_config = ConnectionAdapterConfig::default();

    // Create permission integrator
    let permission_integrator = Arc::new(
        PermissionIntegrator::new(
            PermissionIntegratorConfig::default(),
            msg_auth_service.clone(),
        )
        .await
        .expect("Failed to create permission integrator"),
    );

    // Create repository manager
    let repository_manager = Arc::new(
        RepositoryManager::new(db_manager, RepositoryManagerConfig::default())
            .await
            .expect("Failed to create repository manager"),
    );

    // Create integrated messaging service
    let integrated_messaging = Arc::new(
        IntegratedMessagingService::new(
            protocol_config,
            router_config,
            connection_config,
            connection_manager.clone(),
            msg_auth_service.clone(),
            permission_integrator,
            repository_manager,
            file_service,
        )
        .await
        .expect("Failed to create integrated messaging service"),
    );
    integrated_messaging
        .protocol_server()
        .set_updates_system_metrics(system_metrics);
    #[cfg(feature = "diesel-backend")]
    if let Some(source) = push_credentials {
        integrated_messaging
            .protocol_server()
            .set_host_push_credentials(source);
    }
    let nats_needs_shared_presence = cfg!(feature = "redis-cache")
        && integrated_messaging
            .protocol_server()
            .updates_manager()
            .uses_nats_event_bus();
    let address = format!("http://{host}:{port}");
    let cluster = (updates_config.cluster_total_shards > 1 || nats_needs_shared_presence)
        .then_some(move || {
            #[cfg(feature = "redis-cache")]
            let runtime = ClusterRuntime::start_configured(
                updates_config.cluster_node_id,
                address,
                updates_config.cluster_total_shards as u32,
                updates_config.heartbeat_interval_seconds,
                updates_config.heartbeat_timeout_multiplier,
                crate::config::redis_cache_keyspace,
            );
            #[cfg(not(feature = "redis-cache"))]
            let runtime = ClusterRuntime::start_local(
                updates_config.cluster_node_id,
                address,
                updates_config.cluster_total_shards as u32,
                updates_config.heartbeat_interval_seconds,
                updates_config.heartbeat_timeout_multiplier,
            );
            runtime
        });

    let (lifecycle, ()) = mp_im::start(cluster, async |cluster| {
        if let Some(cluster) = &cluster {
            log::info!(
                "Cluster runtime enabled: node_id={} total_shards={}",
                cluster.local_node_id,
                updates_config.cluster_total_shards
            );
        }

        #[cfg(feature = "redis-cache")]
        if let Some(cache) = im_redis_cache() {
            let server = integrated_messaging.protocol_server();
            #[cfg(feature = "diesel-backend")]
            if platform_auth {
                server.set_platform_revocation_cache(cache.clone());
            }
            if let Some(cluster) = &cluster {
                server.set_redis_cluster_push(
                    cluster.local_node_id,
                    cache,
                    cluster.registry.clone(),
                );
            }
        } else if cluster.is_some() {
            log::warn!("IM cluster push Redis configuration is unavailable");
        }

        integrated_messaging.start().await.map_err(|error| {
            log::error!("Failed to start integrated messaging service: {error}");
            std::io::Error::other("IM protocol startup failed")
        })
    })
    .await?;

    Ok(ImRuntime {
        connection_manager,
        msg_auth_service,
        integrated_messaging,
        lifecycle,
    })
}

/// Opens the shared Redis namespace for IM notifications, presence and peer delivery.
#[cfg(feature = "redis-cache")]
fn im_redis_cache() -> Option<mp_infra::cache::CacheClient> {
    use mp_infra::{cache::CacheClient, redis_runtime::RedisConfig};

    crate::config::redis_cache_keyspace()
        .ok()
        .zip(RedisConfig::from_platform_env().ok())
        .and_then(|(keys, topology)| CacheClient::from_topology(topology, keys).ok())
}

/// IM HTTP / WebSocket routes (former `main.rs` 781–783).
pub fn configure_routes(cfg: &mut web::ServiceConfig) {
    cfg.configure(configure_integrated_messaging)
        // WebSocket 路由
        .service(crate::api::messages::send_message);
}

impl ImRuntime {
    /// Returns shared cluster state for the platform's HTTP handlers.
    pub fn cluster(&self) -> Option<&Arc<ClusterRuntime>> {
        self.lifecycle.cluster()
    }

    /// Lets the protocol executor finish socket detachments after Actix drains its workers.
    pub async fn drain_socket_cleanup(&self) {
        let protocol = self.integrated_messaging.protocol_server();
        if !protocol
            .drain_socket_cleanup(std::time::Duration::from_secs(5))
            .await
        {
            log::warn!("IM socket cleanup exceeded the shutdown deadline");
        }
    }

    /// IM part of the graceful shutdown (former `main.rs` 862–870).
    pub async fn shutdown(&self) {
        let stop_protocol = async {
            log::info!("Shutting down integrated messaging service...");
            self.integrated_messaging
                .stop()
                .await
                .map_err(|error| std::io::Error::other(error.to_string()))
        };
        if let Err(error) = mp_im::stop(&self.lifecycle, stop_protocol).await {
            log::error!("Error stopping IM services: {error}");
        }
    }
}

#[cfg(all(test, feature = "diesel-backend", feature = "scylla-backend"))]
mod tests {
    use diesel::{sql_types::Integer, QueryableByName, RunQueryDsl};

    /// A backend with no PostgreSQL repository pool can still check platform authority.
    #[test]
    #[ignore = "requires a disposable PostgreSQL DATABASE_URL and MP_LIB_TESTS_USE_DB=1"]
    fn should_open_platform_authority_pool_without_a_postgres_repository() {
        #[derive(QueryableByName)]
        struct Probe {
            #[diesel(sql_type = Integer)]
            answer: i32,
        }

        let pool = super::platform_authority_pool(None).expect("platform authority pool");
        let mut conn = pool.get().unwrap();
        let probe: Probe = diesel::sql_query("SELECT 1 AS answer")
            .get_result(&mut conn)
            .unwrap();
        assert_eq!(probe.answer, 1);
        let primary = diesel::r2d2::Pool::builder()
            .max_size(1)
            .build(diesel::r2d2::ConnectionManager::new(
                std::env::var("DATABASE_URL").unwrap(),
            ))
            .unwrap();
        let checked_out = primary.get().unwrap();
        let reused = super::platform_authority_pool(Some(&primary)).unwrap();
        assert!(
            reused.try_get().is_none(),
            "the one connection is checked out"
        );
        drop(checked_out);
        assert!(reused.try_get().is_some(), "the shared connection is idle");
    }
}

#[cfg(test)]
mod envelope_config_tests {
    use super::*;

    /// The compatibility process can omit the allowlist to continue serving legacy Wire2.
    #[test]
    fn should_allow_an_omitted_compatibility_host_list() {
        assert!(optional_wire2_hosts(Err(env::VarError::NotPresent))
            .unwrap()
            .is_empty());
        assert!(optional_wire2_hosts(Ok("[]".into())).unwrap().is_empty());
    }

    /// The bootstrap receives an ordinary configuration error instead of panicking.
    #[test]
    fn should_return_invalid_input_for_a_malformed_host_list() {
        let error = optional_wire2_hosts(Ok("[bad host]".into())).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains(WIRE2_ENVELOPE_HOSTS_ENV));
        assert!(!error.to_string().contains("bad host"));
    }
}
