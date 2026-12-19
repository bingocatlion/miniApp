//! Independently deployed Wire2 gateway over the shared IM runtime.

use actix_web::{web, App, HttpResponse, HttpServer};
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::sql_types::Bool;
use diesel::{PgConnection, QueryableByName, RunQueryDsl};
use im_protocol::server::{
    configured_cluster_node_label, InMemoryServerStorage, MessageServer, ServerConfig,
    ServerKeyManager,
};
use mp_im::cluster::ClusterRuntime;
use mp_im::envelope::rpc::PgPool;
use mp_im::p2p::call::cleanup_scope::P2pCallCleanupScopes;
use mp_im::p2p::call::{
    postgres::DieselP2pCallStateStore, P2pCallCleanupService, P2pCallCleanupWorker,
    P2pCallCleanupWorkerConfig, P2pCallIceServerConfig, P2pCallService,
};
use mp_im::p2p::mailbox::{postgres::DieselP2pMailboxStore, P2pMailboxService};
use mp_im::p2p::peer::postgres::register_postgres_peer_handlers;
use mp_im::p2p::peer_certificate::postgres::PostgresPeerRegistrationAuthority;
use mp_im::p2p::peer_revocation::run_host_scans;
use mp_im::p2p::rpc::p2p_call_device_key_handlers::register_postgres_call_device_key_handlers;
use mp_im::p2p::rpc::p2p_call_handlers::register_p2p_call_handlers_with_authority;
use mp_im::p2p::rpc::p2p_mailbox_handlers::register_p2p_mailbox_handlers;
use mp_im::protocol::attachment_file::{AttachmentFileHost, AttachmentS3Config};
use mp_im::protocol::platform_auth::PlatformSessionAuthenticator;
use mp_im::protocol::user_profile::postgres::PostgresUsersGetFullUserHandler;
use mp_im::protocol::websocket::{
    gateway::{RedisEnvelopeRelay, Wire2WebSocketConfig, Wire2WebSocketGateway},
    keyset::{resolve_key_set_document, SIGNED_KEYSET_ENV},
};
use mp_im::protocol::{
    parse_wire2_envelope_hosts, PostgresResumeStore, Wire2EnvelopeHost, Wire2Gateway,
    WIRE2_ENVELOPE_HOSTS_ENV,
};
use mp_im::push::credential_source::PostgresCredentialSource;
use mp_im::push::endpoint_outbox::{configured_poll_interval, DeviceTokenEndpointOutboxDispatcher};
use mp_im::push::plain_dm;
use mp_im::push::plain_dm_dispatch::PlainDmPushDispatcher;
use mp_im::push::plain_dm_retry::PlainDmRetryWorker;
use mp_im::push::postgres_endpoints::PostgresDeviceTokenEndpoints;
use mp_im::push::retry_config::{ExternalPushRetryRuntimeConfig, ExternalPushRetryWorkerConfig};
use mp_im::push::token_envelope::configured_device_token_envelope_key_provider;
use mp_im::push::token_rpc::register_postgres_device_token_handlers;
use mp_im::push::web_push::{self, registry::WebPushSubscriptionCipher, WebPushTransport};
use mp_im::routing::rate_limiter::{RateLimitConfig, RateLimiter};
use mp_im::updates::config::{EventBusBackend, UpdatesConfig};
use mp_im::updates::{
    backends::diesel_unified_backend::DieselUpdatesBackend, types::UpdateMessage,
};
use mp_infra::cache::{CacheClient, CacheKeyspace};
use mp_kernel::clock::SystemClock;
use mp_kernel::kms::vault::VaultTransit;
use mp_kernel::kms::{KmsEnvelope, LocalKmsEnvelope};
use serde_json::json;
use std::env;
use std::fs::File;
use std::future::Future;
use std::io::{self, BufReader, Read};
use std::process::ExitCode;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use zeroize::Zeroizing;

#[path = "mp-im-gateway/metrics.rs"]
mod metrics;
#[path = "mp-im-gateway/rpc_policy.rs"]
mod rpc_policy;

type Gateway = Wire2WebSocketGateway<InMemoryServerStorage>;
type PushWrapping = Option<(Arc<dyn KmsEnvelope>, String)>;
const OFFLINE_PUSH_QUEUE_CAPACITY: usize = 256;
const SHUTDOWN_DRAIN_WINDOW: Duration = Duration::from_secs(5);

struct Settings {
    database: String,
    cache: CacheClient,
    secret: Zeroizing<[u8; 32]>,
    keys: ServerKeyManager,
    signed_keyset: String,
    hosts: Vec<Wire2EnvelopeHost>,
    bind_host: String,
    bind_port: u16,
    node_id: u64,
    tls: Option<rustls::ServerConfig>,
    updates: UpdatesConfig,
    push_wrapping: PushWrapping,
    attachment_storage: Option<AttachmentS3Config>,
    attachment_direct_upload: bool,
}

impl Settings {
    /// Validates explicit credential sources and transport settings before accessing the database.
    fn from_env() -> io::Result<Self> {
        let secret = load_signing_key()?;
        let hosts = parse_wire2_envelope_hosts(&required(WIRE2_ENVELOPE_HOSTS_ENV)?)?;
        if hosts.is_empty() {
            return Err(invalid(format!(
                "{WIRE2_ENVELOPE_HOSTS_ENV} must contain a host"
            )));
        }
        let keys = ServerKeyManager::from_env()
            .map_err(|_| invalid("MP_WIRE2_SERVER_STATIC_KEYS is invalid"))?
            .ok_or_else(|| invalid("MP_WIRE2_SERVER_STATIC_KEYS must be configured"))?;
        let signed_keyset = required(SIGNED_KEYSET_ENV)?;
        resolve_key_set_document(&keys, Some(&signed_keyset), None)
            .map_err(|_| invalid("MP_WIRE2_SIGNED_KEYSET must contain the active Wire2 key"))?;
        let node_id = configured_cluster_node_label()
            .and_then(|label| label.parse::<u64>().ok())
            .filter(|id| (1..(1 << 53)).contains(id))
            .ok_or_else(|| invalid("configure UPDATES_CLUSTER_NODE_ID or MP_IM_POD_UID"))?;
        let bind_port = env::var("SERVER_PORT")
            .unwrap_or_else(|_| "8081".into())
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| invalid("SERVER_PORT must be a positive TCP port"))?;
        let keyspace =
            CacheKeyspace::from_env().map_err(|_| invalid("invalid Redis deployment keyspace"))?;
        let cache = CacheClient::open(&required("REDIS_URL")?, keyspace)
            .map_err(|_| invalid("REDIS_URL is invalid"))?;
        let attachment_storage = attachment_storage_from_env()?;
        let attachment_direct_upload =
            attachment_direct_upload_from_env(attachment_storage.is_some())?;
        Ok(Self {
            database: required("DATABASE_URL")?,
            cache,
            secret,
            keys,
            signed_keyset,
            hosts,
            bind_host: env::var("SERVER_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
            bind_port,
            node_id,
            tls: load_tls()?,
            updates: UpdatesConfig::from_env(),
            push_wrapping: push_wrapping_from_env()?,
            attachment_storage,
            attachment_direct_upload,
        })
    }

    /// Selects local settlement only where endpoint events do not require a broker acknowledgement.
    fn uses_local_endpoint_outbox(&self) -> bool {
        self.updates.event_bus.backend == EventBusBackend::Basu
    }
}

/// Reports invalid settings without rendering configured values.
fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

/// Reads one required setting by name.
fn required(name: &'static str) -> io::Result<String> {
    env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| invalid(format!("{name} must be configured")))
}

/// Loads the explicitly provisioned private S3 endpoint and credentials together.
fn attachment_storage_from_env() -> io::Result<Option<AttachmentS3Config>> {
    if [
        "IM_ATTACHMENT_S3_ENDPOINT",
        "IM_ATTACHMENT_S3_BUCKET",
        "IM_ATTACHMENT_S3_REGION",
        "IM_ATTACHMENT_S3_ACCESS_KEY",
        "IM_ATTACHMENT_S3_SECRET_KEY",
    ]
    .iter()
    .all(|name| env::var_os(name).is_none())
    {
        return Ok(None);
    }
    Ok(Some(AttachmentS3Config {
        endpoint: required("IM_ATTACHMENT_S3_ENDPOINT")?,
        bucket: required("IM_ATTACHMENT_S3_BUCKET")?,
        region: required("IM_ATTACHMENT_S3_REGION")?,
        access_key: required("IM_ATTACHMENT_S3_ACCESS_KEY")?,
        secret_key: required("IM_ATTACHMENT_S3_SECRET_KEY")?,
    }))
}

/// Direct browser PUT requires an explicitly enabled, configured private object store.
fn attachment_direct_upload_from_env(has_attachment_storage: bool) -> io::Result<bool> {
    let flag = env::var_os("IM_ATTACHMENT_S3_DIRECT_UPLOAD");
    match flag.as_ref().map(|value| value.to_str()) {
        None | Some(Some("false" | "0")) => Ok(false),
        Some(Some("true" | "1")) if has_attachment_storage => Ok(true),
        Some(Some("true" | "1")) => Err(invalid(
            "IM_ATTACHMENT_S3_DIRECT_UPLOAD requires configured attachment S3 storage",
        )),
        _ => Err(invalid(
            "IM_ATTACHMENT_S3_DIRECT_UPLOAD must be true or false",
        )),
    }
}

/// Opens the same wrapping provider used to write the host's push credentials.
fn push_wrapping_from_env() -> io::Result<PushWrapping> {
    let Some(reference) = env::var("KMS_PUSH_CREDENTIAL_WRAP_REF")
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        return Ok(None);
    };
    let mode = env::var("RUN_MODE").unwrap_or_default();
    let provider: Arc<dyn KmsEnvelope> = match required("KMS_BACKEND")?.as_str() {
        "local" => Arc::new(
            LocalKmsEnvelope::from_file(
                &mode,
                std::path::Path::new(&required("KMS_LOCAL_KEY_FILE")?),
            )
            .map_err(|error| invalid(error.to_string()))?,
        ),
        "vault" => {
            let token = Zeroizing::new(required("KMS_VAULT_TOKEN")?);
            Arc::new(
                VaultTransit::new(
                    &mode,
                    &required("KMS_VAULT_ADDR")?,
                    &token,
                    env::var("KMS_VAULT_MOUNT").ok().as_deref(),
                    env::var("KMS_VAULT_NAMESPACE").ok().as_deref(),
                    env::var_os("KMS_VAULT_CA_FILE")
                        .as_deref()
                        .map(std::path::Path::new),
                )
                .map_err(|error| invalid(error.to_string()))?,
            )
        }
        _ => return Err(invalid("unsupported KMS_BACKEND for IM push wrapping")),
    };
    Ok(Some((provider, reference)))
}

/// Reads the same 32-byte signing secret provisioned to the platform Auth issuer.
fn load_signing_key() -> io::Result<Zeroizing<[u8; 32]>> {
    let mut key = Zeroizing::new(Vec::with_capacity(33));
    File::open(required("IM_JWT_KEY_FILE")?)
        .and_then(|file| file.take(33).read_to_end(&mut key))
        .map_err(|_| invalid("IM_JWT_KEY_FILE is unreadable"))?;
    let bytes = key
        .as_slice()
        .try_into()
        .map_err(|_| invalid("IM_JWT_KEY_FILE must contain exactly 32 bytes"))?;
    Ok(Zeroizing::new(bytes))
}

/// Uses the standard TLS file settings when the gateway terminates WSS itself.
fn load_tls() -> io::Result<Option<rustls::ServerConfig>> {
    match env::var("APP_TLS_ENABLED").as_deref() {
        Ok("true" | "1") => {}
        Ok("false" | "0") | Err(env::VarError::NotPresent) => return Ok(None),
        _ => return Err(invalid("APP_TLS_ENABLED must be true or false")),
    }
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut certificate = BufReader::new(
        File::open(required("TLS_CERT_PATH")?)
            .map_err(|_| invalid("TLS_CERT_PATH is unreadable"))?,
    );
    let chain = rustls_pemfile::certs(&mut certificate)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| invalid("TLS_CERT_PATH must contain a valid PEM certificate chain"))?;
    let mut private = BufReader::new(
        File::open(required("TLS_KEY_PATH")?).map_err(|_| invalid("TLS_KEY_PATH is unreadable"))?,
    );
    let key = rustls_pemfile::private_key(&mut private)
        .ok()
        .flatten()
        .ok_or_else(|| invalid("TLS_KEY_PATH must contain a PEM private key"))?;
    let config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|_| invalid("TLS certificate and key do not match"))?;
    Ok(Some(config))
}

#[derive(QueryableByName)]
struct DatabaseReady {
    #[diesel(sql_type = Bool)]
    serving: bool,
    #[diesel(sql_type = Bool)]
    worker: bool,
}

/// Confirms PTS access and the transaction-local worker grant for the gateway login.
fn database_readiness(conn: &mut PgConnection) -> Option<DatabaseReady> {
    diesel::sql_query(
        "SELECT coalesce(current_user = 'ab_im_app'
            AND to_regclass('pts_counters') = to_regclass('ab_im.pts_counters')
            AND to_regclass('pts_messages') = to_regclass('ab_im.pts_messages')
            AND has_table_privilege('ab_im.pts_counters', 'SELECT')
            AND has_table_privilege('ab_im.pts_counters', 'INSERT')
            AND has_table_privilege('ab_im.pts_counters', 'UPDATE')
            AND has_table_privilege('ab_im.pts_messages', 'SELECT')
            AND has_table_privilege('ab_im.pts_messages', 'INSERT'), false) AS serving,
            pg_has_role(session_user, 'ab_im_worker', 'SET') AS worker",
    )
    .get_result::<DatabaseReady>(conn)
    .ok()
}

/// Builds the restricted serving pool and validates every configured application mapping.
fn open_pool(database: String, hosts: &[Wire2EnvelopeHost]) -> io::Result<PgPool> {
    let pool = Pool::builder()
        .max_size(8)
        .min_idle(Some(1))
        .connection_timeout(Duration::from_secs(2))
        .build(ConnectionManager::new(database))
        .map_err(|_| invalid("IM database pool unavailable"))?;
    let mut conn = pool
        .get()
        .map_err(|_| invalid("IM database pool unavailable"))?;
    let Some(probe) = database_readiness(&mut conn).filter(|probe| probe.serving) else {
        return Err(invalid(
            "IM database requires ab_im_app, ab_im in search_path and PTS table access",
        ));
    };
    if !probe.worker {
        return Err(invalid(
            "IM database login must be able to SET ROLE ab_im_worker",
        ));
    }
    for host in hosts {
        let resolved = mp_im::tenancy::resolve_app_tenant(&mut conn, host.app_id)
            .map_err(|_| invalid("IM host mapping unavailable"))?;
        if resolved != Some(host.tenant_id) {
            return Err(invalid("IM host mapping must match its PostgreSQL tenant"));
        }
    }
    Ok(pool)
}

struct Health {
    pool: PgPool,
    relay: RedisEnvelopeRelay,
}

/// Checks whether the listener is alive.
async fn live() -> HttpResponse {
    HttpResponse::Ok().json(json!({"status": "alive"}))
}

/// Preserves the readiness shape used by IM deployment probes and reports Redis degradation.
async fn ready(health: web::Data<Health>, gateway: web::Data<Gateway>) -> HttpResponse {
    let ready = if gateway.is_accepting_connections() {
        let pool = health.pool.clone();
        let probe = tokio::task::spawn_blocking(move || {
            pool.get().is_ok_and(|mut conn| {
                database_readiness(&mut conn).is_some_and(|probe| probe.serving && probe.worker)
            })
        });
        matches!(
            tokio::time::timeout(Duration::from_secs(2), probe).await,
            Ok(Ok(true))
        ) && gateway.is_accepting_connections()
    } else {
        false
    };
    let redis = health.relay.is_subscribed();
    let status = match (ready, redis) {
        (true, true) => "ready",
        (true, false) => "degraded",
        (false, _) => "not_ready",
    };
    let mut response = if ready {
        HttpResponse::Ok()
    } else {
        HttpResponse::ServiceUnavailable()
    };
    response.json(json!({
        "status": status,
        "checks": {
            "im": {"status": if ready { "ok" } else { "down" }},
            "redis": {"status": if redis { "ok" } else { "degraded" }}
        }
    }))
}

/// Installs signal handlers and advertises the drain before Actix closes its listeners.
fn shutdown_signal(gateway: Arc<Gateway>) -> io::Result<impl Future<Output = ()> + Send> {
    #[cfg(unix)]
    use actix_web::rt::signal::unix::{signal, SignalKind};
    #[cfg(unix)]
    let (mut terminate, mut interrupt, mut quit) = (
        signal(SignalKind::terminate())?,
        signal(SignalKind::interrupt())?,
        signal(SignalKind::quit())?,
    );
    Ok(async move {
        #[cfg(unix)]
        tokio::select! {
            _ = terminate.recv() => {},
            _ = interrupt.recv() => {},
            _ = quit.recv() => {},
        }
        #[cfg(not(unix))]
        if let Err(error) = actix_web::rt::signal::ctrl_c().await {
            tracing::error!(%error, "IM gateway could not listen for the shutdown signal");
        }
        gateway.stop_accepting_connections();
        tracing::info!(
            drain_seconds = SHUTDOWN_DRAIN_WINDOW.as_secs(),
            "IM gateway draining connections"
        );
        tokio::time::sleep(SHUTDOWN_DRAIN_WINDOW).await;
    })
}

/// Assembles the runtime, binds the listener and removes this node on graceful shutdown.
async fn serve(
    settings: Settings,
    pool: PgPool,
    attachments: Option<Arc<AttachmentFileHost>>,
) -> io::Result<()> {
    let local_endpoint_outbox = settings.uses_local_endpoint_outbox();
    let web_push = load_browser_push(&settings, pool.clone())?;
    let mut auth = Wire2Gateway::default();
    auth.install_envelope_policy(&settings.hosts, &settings.keys)
        .map_err(|_| invalid("invalid IM Wire2 host policy"))?;
    auth.set_shared_resume(Arc::new(PostgresResumeStore::new(pool.clone())));
    let authority =
        PlatformSessionAuthenticator::new(pool.clone(), &settings.secret, chrono::Utc::now);
    let envelope_keys = configured_device_token_envelope_key_provider();
    let auth = auth.session_auth(|policy| Arc::new(authority.with_application_policy(policy)));
    let mut server = MessageServer::with_key_manager(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
        settings.keys,
    );
    register_postgres_device_token_handlers(
        server.rpc_server_mut(),
        pool.clone(),
        authority.clone(),
        Arc::clone(&envelope_keys),
    );
    register_postgres_peer_handlers(server.rpc_server_mut(), pool.clone(), Arc::new(SystemClock))
        .map_err(|_| io::Error::other("IM peer registry startup failed"))?;
    register_postgres_call_device_key_handlers(
        server.rpc_server_mut(),
        pool.clone(),
        Arc::new(SystemClock),
    );
    let mailbox = DieselP2pMailboxStore::new(pool.clone())
        .map_err(|_| io::Error::other("IM mailbox startup failed"))?;
    let mailbox_service = Arc::new(P2pMailboxService::new(mailbox.clone()));
    let calls = DieselP2pCallStateStore::new(pool.clone())
        .map_err(|_| io::Error::other("IM call state startup failed"))?;
    let rpc = server.rpc_server_mut();
    register_p2p_mailbox_handlers(
        |_, handler| rpc.register_handler(handler),
        || 0,
        mailbox_service.clone(),
    );
    let updates = settings.updates;
    let (push_tx, push_events) = tokio::sync::mpsc::channel(OFFLINE_PUSH_QUEUE_CAPACITY);
    let (gateway, relay) = Gateway::new(
        server,
        auth,
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig {
            platform_credentials_only: true,
            ..Default::default()
        },
    )
    .with_signed_keyset(settings.signed_keyset)
    .with_redis_envelope_observer(
        pool.clone(),
        updates.clone(),
        |_| Ok(()),
        settings.cache.clone(),
        settings.node_id,
        move |message: &UpdateMessage| {
            if plain_dm::incoming(&message.update, message.user_id, message.pts).is_some()
                && push_tx.try_send(message.clone()).is_err()
            {
                tracing::warn!(
                    app_id = message.app_id,
                    pts = message.pts,
                    "IM offline push queue unavailable"
                );
            }
        },
    );
    let rpc_limiter = Arc::new(RateLimiter::from_env(RateLimitConfig::default()));
    let presence = relay.device_presence();
    let presence_registry = Arc::new(OnceLock::new());
    {
        let mut server = gateway.message_server().write().await;
        let rpc = server.rpc_server_mut();
        register_p2p_call_handlers_with_authority(
            |_, handler| rpc.register_handler(handler),
            || 0,
            Arc::new(
                P2pCallService::with_state_store(
                    mailbox_service,
                    P2pCallIceServerConfig::from_env(),
                    calls.clone(),
                )
                .with_relay(relay.call_relay()),
            ),
            Some(Arc::new(PostgresPeerRegistrationAuthority::new(
                pool.clone(),
                Arc::new(SystemClock),
            ))),
        );
        rpc.register_handler(relay.typing_handler(pool.clone()));
        rpc.register_handler(Box::new(PostgresUsersGetFullUserHandler::new(
            pool.clone(),
            presence.clone(),
            presence_registry.clone(),
        )));
        rpc_policy::install(
            rpc,
            rpc_limiter.clone(),
            pool.clone(),
            &settings.hosts,
            attachments.clone(),
            settings.attachment_direct_upload,
        )?;
    }
    let health = web::Data::new(Health {
        pool: pool.clone(),
        relay,
    });
    let app_health = health.clone();
    let app_gateway = web::Data::from(gateway.clone());
    let push_metrics = web::Data::new(metrics::PushCredentialMetrics::default());
    let app_push_metrics = push_metrics.clone();
    let browser_delivery = web_push.as_ref().map(|state| state.delivery());
    let shutdown = shutdown_signal(gateway.clone())?;
    let server = HttpServer::new(move || {
        let app = App::new()
            .app_data(app_gateway.clone())
            .app_data(app_health.clone())
            .app_data(app_push_metrics.clone())
            .route("/api/v1/health/live", web::get().to(live))
            .route("/api/v1/health/ready", web::get().to(ready))
            .route("/metrics", web::get().to(metrics::scrape))
            .configure(Gateway::configure)
            .configure(web_push::http::configure);
        if let Some(state) = &web_push {
            app.app_data(state.clone())
        } else {
            app
        }
    })
    .shutdown_signal(shutdown)
    // The drain window gives existing sockets time to finish before this final HTTP grace period.
    .shutdown_timeout(1);
    let bind = (settings.bind_host.as_str(), settings.bind_port);
    let address = format!(
        "{}://{}:{}",
        if settings.tls.is_some() {
            "https"
        } else {
            "http"
        },
        bind.0,
        bind.1
    );
    let server = match settings.tls {
        Some(tls) => server.bind_rustls_0_23(bind, tls)?,
        None => server.bind(bind)?,
    };
    let node_id = settings.node_id;
    let cluster = move || {
        ClusterRuntime::start(
            node_id,
            address,
            updates.cluster_total_shards.max(1) as u32,
            updates.heartbeat_interval_seconds,
            updates.heartbeat_timeout_multiplier,
        )
    };
    let (runtime, revocations) = mp_im::start(Some(cluster), async |_| {
        Ok(gateway.start_platform_revocations(authority.clone(), Some(settings.cache)))
    })
    .await?;
    let protocol_lifecycle = mp_im::ProtocolLifecycle::default();
    protocol_lifecycle
        .start(async || {
            let mut tasks = Vec::new();
            if tracing::enabled!(target: "mp_im::gateway_telemetry", tracing::Level::DEBUG) {
                let gateway = gateway.clone();
                tasks.push(mp_im::PeriodicTask::spawn(
                    "IM device registry telemetry",
                    Duration::from_secs(1),
                    move || {
                        let gateway = gateway.clone();
                        async move {
                            let registered_devices =
                                gateway.message_server().read().await.online_device_count();
                            tracing::debug!(
                                target: "mp_im::gateway_telemetry",
                                registered_devices,
                                "IM device registry snapshot"
                            );
                        }
                    },
                ));
            }
            tasks.push(mp_im::PeriodicTask::spawn(
                "RPC limit window cleanup",
                Duration::from_secs(60),
                move || {
                    let limiter = rpc_limiter.clone();
                    async move { limiter.cleanup_expired() }
                },
            ));
            Ok(tasks)
        })
        .await
        .map_err(io::Error::other)?;
    let cluster = runtime.cluster().expect("standalone IM uses a cluster");
    presence_registry
        .set(cluster.registry.clone())
        .map_err(|_| io::Error::other("IM profile presence registry already bound"))?;
    let (worker_shutdown, _) = tokio::sync::broadcast::channel(1);
    let mailbox_hosts = settings
        .hosts
        .iter()
        .map(|host| (host.tenant_id, host.app_id))
        .collect();
    let mailbox_shutdown = worker_shutdown.subscribe();
    let mut background = vec![(
        "mailbox expiry",
        tokio::spawn(async move {
            mailbox
                .run_expiry_until_shutdown(mailbox_hosts, mailbox_shutdown)
                .await;
        }),
    )];
    if let Some(maintenance) = gateway.start_online_envelope_activity().await {
        let mut shutdown = worker_shutdown.subscribe();
        background.push((
            "online envelope activity",
            tokio::spawn(async move {
                let _ = shutdown.recv().await;
                maintenance.shutdown().await;
            }),
        ));
    }
    let hosts = settings
        .hosts
        .iter()
        .map(|host| (host.app_id, host.tenant_id))
        .collect::<std::collections::BTreeMap<_, _>>();
    if let Some(attachments) = attachments {
        background.push((
            "attachment expiry",
            tokio::spawn(
                attachments.run_expiry_until_shutdown(hosts.clone(), worker_shutdown.subscribe()),
            ),
        ));
    }
    background.push((
        "peer revocation scan",
        tokio::spawn(run_host_scans(
            pool.clone(),
            hosts.clone(),
            worker_shutdown.subscribe(),
        )),
    ));
    let delivery_gateway = gateway.clone();
    let delivery_pool = pool.clone();
    let delivery_hosts = hosts.clone();
    let shutdown = worker_shutdown.subscribe();
    background.push((
        "peer revocation delivery",
        tokio::spawn(async move {
            delivery_gateway
                .run_peer_revocation_delivery(delivery_pool, delivery_hosts, shutdown)
                .await;
        }),
    ));
    if let Ok(call_cleanup_config) = P2pCallCleanupScopes::from_env().active_from_env(
        || hosts.keys().copied().collect(),
        |app| hosts.contains_key(app),
    ) {
        let cleanup = P2pCallCleanupWorker::new(
            P2pCallCleanupService::new(calls.with_cleanup_hosts(hosts)),
            call_cleanup_config,
        );
        let shutdown = worker_shutdown.subscribe();
        background.push((
            "call state expiry",
            tokio::spawn(async move {
                let interval = P2pCallCleanupWorkerConfig::interval_from_env();
                if let Err(error) = cleanup
                    .run_until_shutdown(interval, shutdown, |stats| {
                        if let Some(error) = stats.last_error {
                            tracing::warn!(%error, "IM call state expiry unavailable");
                        }
                    })
                    .await
                {
                    tracing::warn!(%error, "IM call state expiry stopped");
                }
            }),
        ));
    }
    {
        // Locally committed envelopes use this gateway's Redis relay in every endpoint outbox mode.
        let seq_ttl =
            Duration::from_secs((updates.seq_cache_ttl_hours.max(1) as u64).saturating_mul(3600));
        let failures = Arc::new(DieselUpdatesBackend::new(pool.clone(), seq_ttl));
        let dispatcher = Arc::new(
            PlainDmPushDispatcher::new(
                pool.clone(),
                envelope_keys,
                Arc::new(PostgresCredentialSource::new(
                    pool.clone(),
                    settings.push_wrapping,
                )),
                failures.clone(),
                authority.clone(),
                presence,
                cluster.registry.clone(),
            )
            .with_browser_push(browser_delivery)
            .with_credential_rejection_observer(move |provider| {
                push_metrics.record_rejection(provider);
            }),
        );
        let retry_settings = ExternalPushRetryRuntimeConfig::from_env();
        if retry_settings.enabled {
            let worker = PlainDmRetryWorker::new(
                failures,
                dispatcher.clone(),
                settings
                    .hosts
                    .iter()
                    .map(|host| (host.tenant_id, host.app_id))
                    .collect(),
                ExternalPushRetryWorkerConfig::from_env(),
            );
            let shutdown = worker_shutdown.subscribe();
            background.push((
                "offline push retry",
                tokio::spawn(async move {
                    worker
                        .run_until_shutdown(shutdown, retry_settings.interval)
                        .await;
                }),
            ));
        }
        let shutdown = worker_shutdown.subscribe();
        background.push((
            "offline push delivery",
            tokio::spawn(async move {
                dispatcher.run_until_shutdown(push_events, shutdown).await;
            }),
        ));
    }
    if local_endpoint_outbox {
        let hosts = settings
            .hosts
            .iter()
            .map(|host| (host.tenant_id, host.app_id))
            .collect();
        let repository = PostgresDeviceTokenEndpoints::new(pool).with_outbox_hosts(hosts);
        let dispatcher = DeviceTokenEndpointOutboxDispatcher::new(
            Arc::new(repository),
            Ok(None),
            node_id.to_string(),
        )
        .with_owner_activity(Arc::new(authority.clone()));
        let shutdown = worker_shutdown.subscribe();
        background.push((
            "endpoint outbox",
            tokio::spawn(async move {
                dispatcher
                    .run_until_shutdown(shutdown, configured_poll_interval(), 64)
                    .await;
            }),
        ));
    } else {
        tracing::info!("IM endpoint outbox uses the configured broker dispatcher");
    }
    tracing::info!(node_id, port = settings.bind_port, "IM gateway listening");
    let result = server.run().await;
    mp_im::stop(&runtime, async {
        protocol_lifecycle.stop(|| (), async |()| {
            drop(worker_shutdown);
            tracing::debug!(target: "mp_im::gateway_telemetry", "IM background stop requested");
            revocations.shutdown().await;
            if !gateway.drain(Duration::from_secs(5)).await {
                tracing::warn!(node_id, "IM connection cleanup deadline elapsed");
            }
            let shutdown_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            for (worker, mut task) in background {
                match tokio::time::timeout_at(shutdown_deadline, &mut task).await {
                    Err(_) => {
                        task.abort();
                        tracing::warn!(worker, "IM worker shutdown deadline elapsed");
                    }
                    Ok(Err(error)) => tracing::warn!(worker, %error, "IM worker task failed"),
                    Ok(Ok(())) => {}
                }
            }
            Ok(())
        }).await.map_err(io::Error::other)
    })
    .await?;
    drop(health);
    result
}

/// Loads optional Web Push credentials without exposing them in configuration errors or logs.
fn load_browser_push(
    settings: &Settings,
    pool: PgPool,
) -> io::Result<Option<web::Data<web_push::http::WebPushHttp>>> {
    const VAPID: &str = "IM_WEB_PUSH_VAPID_KEY_FILE";
    const STORAGE: &str = "IM_WEB_PUSH_STORAGE_KEY_FILE";
    const SUBJECT: &str = "IM_WEB_PUSH_SUBJECT";
    const ORIGINS: &str = "IM_WEB_PUSH_ORIGINS";
    if [VAPID, STORAGE, SUBJECT, ORIGINS]
        .iter()
        .all(|name| env::var_os(name).is_none())
    {
        return Ok(None);
    }
    let loopback = settings.bind_host == "localhost"
        || settings
            .bind_host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if settings.tls.is_none() && !loopback {
        return Err(invalid(
            "browser push requires TLS on a non-loopback listener",
        ));
    }
    let vapid_key = read_browser_push_key(VAPID, 1024)?;
    let storage_key = read_browser_push_key(STORAGE, 32)?;
    let storage_key: &[u8; 32] = storage_key
        .as_slice()
        .try_into()
        .map_err(|_| invalid("IM_WEB_PUSH_STORAGE_KEY_FILE must contain exactly 32 bytes"))?;
    let origins = required(ORIGINS)?;
    let origins: Vec<_> = origins.split(',').map(str::trim).collect();
    let mut transport = WebPushTransport::new(&vapid_key, &required(SUBJECT)?, &origins)
        .map_err(|_| invalid("invalid Web Push transport settings"))?;
    const CA: &str = "IM_WEB_PUSH_CA_FILE";
    if env::var_os(CA).is_some() {
        let ca = read_browser_push_key(CA, 65_536)?;
        transport = transport
            .with_root_certificate(&ca)
            .map_err(|_| invalid("invalid Web Push provider certificate"))?;
    }
    Ok(Some(web::Data::new(web_push::http::WebPushHttp::new(
        pool,
        settings.hosts.clone(),
        transport,
        WebPushSubscriptionCipher::new(storage_key),
    ))))
}

/// Limits protected key reads and scrubs the temporary key bytes after configuration.
fn read_browser_push_key(name: &'static str, limit: u64) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut key = Zeroizing::new(Vec::new());
    File::open(required(name)?)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut key))
        .map_err(|_| invalid(format!("{name} is unreadable")))?;
    if key.len() as u64 > limit {
        return Err(invalid(format!("{name} exceeds the expected key size")));
    }
    Ok(key)
}

/// Runs the read-only migration gate before the Actix runtime and listener start.
fn main() -> ExitCode {
    let _ = tracing_subscriber::fmt()
        .with_ansi(env::var_os("NO_COLOR").is_none())
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(io::stderr)
        .try_init();
    let mut settings = match Settings::from_env() {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("IM gateway startup: {error}");
            return ExitCode::from(2);
        }
    };
    if let Err(error) = mp_migrations::runner::assert_serving_role(&settings.database)
        .and_then(|_| mp_migrations::runner::assert_no_pending(&settings.database))
    {
        eprintln!("IM gateway startup: PostgreSQL role or migration gate failed");
        return ExitCode::from(error.exit_code() as u8);
    }
    let pool = match open_pool(settings.database.clone(), &settings.hosts) {
        Ok(pool) => pool,
        Err(error) => {
            eprintln!("IM gateway startup: {error}");
            return ExitCode::FAILURE;
        }
    };
    let attachments = match settings
        .attachment_storage
        .take()
        .map(|config| AttachmentFileHost::new(pool.clone(), config))
        .transpose()
    {
        Ok(host) => host.map(Arc::new),
        Err(error) => {
            eprintln!("IM gateway attachment storage: {error}");
            return ExitCode::from(2);
        }
    };
    if let Err(error) = actix_web::rt::System::new().block_on(serve(settings, pool, attachments)) {
        eprintln!("IM gateway runtime: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
