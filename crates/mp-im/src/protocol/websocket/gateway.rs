//! Standalone Wire2 WebSocket gateway assembly.

use super::actor::{Wire2SocketOutput, Wire2WebSocket, Wire2WebSocketHost, Wire2WebSocketLink};
use super::keyset::serve_current_key_set;
#[cfg(feature = "postgres")]
use super::platform_revocation::{PlatformRevocations, PlatformSocket, PlatformSockets};
use super::runtime::Wire2SocketRuntime;
use super::SocketCleanup;
#[cfg(feature = "postgres")]
use crate::protocol::platform_auth::PlatformSessionAuthenticator;
use crate::protocol::rpc::Wire2RpcObserver;
use actix::Recipient;
use actix_web::{web, Error, HttpRequest, HttpResponse};
use async_trait::async_trait;
use im_protocol::server::session_auth::Wire2SessionAuth;
use im_protocol::server::{MessageServer, ServerStorage};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    runtime::Handle,
    sync::{mpsc, RwLock},
};

#[cfg(feature = "postgres")]
mod envelope;
#[cfg(feature = "postgres")]
mod peer_revocation;
#[cfg(all(feature = "postgres", feature = "redis-cache"))]
mod redis_envelope;
#[cfg(all(feature = "postgres", feature = "redis-cache"))]
pub use redis_envelope::RedisEnvelopeRelay;

/// Transport and authentication behavior for the gateway's sockets.
pub struct Wire2WebSocketConfig {
    /// Heartbeat interval for idle sockets.
    pub heartbeat_interval: Duration,
    /// Maximum period without inbound activity.
    pub connection_timeout: Duration,
    /// Close after an AUTH_REQUIRED response from the configured platform authority.
    pub platform_credentials_only: bool,
    /// Retired RPCs to reject before dispatch.
    pub unavailable_methods: &'static [u32],
}

impl Default for Wire2WebSocketConfig {
    /// Uses the existing IM WebSocket heartbeat and timeout.
    fn default() -> Self {
        Self {
            heartbeat_interval: Duration::from_secs(30),
            connection_timeout: Duration::from_secs(60),
            platform_credentials_only: false,
            unavailable_methods: crate::protocol::RETIRED_UPSTREAM_METHODS,
        }
    }
}

/// Serves Wire2 connections using an injected message server and session authority.
pub struct Wire2WebSocketGateway<S: ServerStorage + 'static> {
    server: RwLock<MessageServer<S>>,
    auth: Arc<Wire2SessionAuth>,
    cleanup: SocketCleanup,
    config: Wire2WebSocketConfig,
    signed_keyset: Option<String>,
    accepting_connections: AtomicBool,
    #[cfg(feature = "postgres")]
    envelope_pool: Option<crate::envelope::rpc::PgPool>,
    #[cfg(feature = "postgres")]
    durable_offline_dispatch: bool,
    #[cfg(feature = "postgres")]
    platform_sockets: Arc<PlatformSockets>,
}

impl<S: ServerStorage + 'static> Wire2WebSocketGateway<S> {
    /// Binds the completed RPC registry and authority to a gateway runtime.
    pub fn new(
        server: MessageServer<S>,
        auth: Arc<Wire2SessionAuth>,
        runtime: Handle,
        config: Wire2WebSocketConfig,
    ) -> Self {
        Self {
            server: RwLock::new(server),
            auth,
            cleanup: SocketCleanup::new(runtime),
            config,
            signed_keyset: None,
            accepting_connections: AtomicBool::new(true),
            #[cfg(feature = "postgres")]
            envelope_pool: None,
            #[cfg(feature = "postgres")]
            durable_offline_dispatch: false,
            #[cfg(feature = "postgres")]
            platform_sockets: Arc::new(PlatformSockets::default()),
        }
    }

    /// Publishes a supplied offline-signed document or its file path.
    pub fn with_signed_keyset(mut self, source: String) -> Self {
        self.signed_keyset = Some(source);
        self
    }

    /// Mounts the WebSocket and signed key-set routes using this gateway as Actix data.
    pub fn configure(cfg: &mut web::ServiceConfig) {
        cfg.route("/ws/integrated", web::get().to(Self::upgrade))
            .route("/v2/wire/keyset", web::get().to(Self::keyset));
    }

    /// Publishes the signed keys for the same key manager used by the Noise endpoint.
    async fn keyset(request: HttpRequest, gateway: web::Data<Self>) -> HttpResponse {
        let server = gateway.server.read().await;
        serve_current_key_set(
            &request,
            server.key_manager(),
            gateway.signed_keyset.as_deref(),
        )
    }

    /// Upgrades the deployed Wire2 route using the gateway's registered service and timeouts.
    async fn upgrade(
        request: HttpRequest,
        payload: web::Payload,
        gateway: web::Data<Self>,
    ) -> Result<HttpResponse, Error> {
        let gateway = gateway.into_inner();
        if !gateway.is_accepting_connections() {
            return Ok(HttpResponse::ServiceUnavailable().finish());
        }
        super::upgrade(&request, payload, |peer| {
            Wire2WebSocket::new(
                peer,
                gateway.config.heartbeat_interval,
                gateway.config.connection_timeout,
                gateway,
            )
        })
    }

    /// Reports whether this gateway accepts new WebSocket upgrades.
    pub fn is_accepting_connections(&self) -> bool {
        self.accepting_connections.load(Ordering::Acquire)
    }

    /// Rejects further upgrades while keeping established sockets attached.
    pub fn stop_accepting_connections(&self) {
        self.accepting_connections.store(false, Ordering::Release);
    }

    /// Accesses the message server for online routing and readiness checks.
    pub fn message_server(&self) -> &RwLock<MessageServer<S>> {
        &self.server
    }

    /// Starts online checks for a platform-credentials-only gateway. Await the handle's shutdown before draining sockets.
    #[cfg(feature = "postgres")]
    pub fn start_platform_revocations(
        &self,
        authority: PlatformSessionAuthenticator,
        #[cfg(feature = "redis-cache")] cache: Option<mp_infra::cache::CacheClient>,
    ) -> PlatformRevocations {
        PlatformRevocations::start(
            self.platform_sockets.clone(),
            authority,
            None,
            #[cfg(feature = "redis-cache")]
            cache,
        )
    }

    /// Waits for detached sockets after stopping the HTTP listener.
    pub async fn drain(&self, timeout: Duration) -> bool {
        self.cleanup.drain(timeout).await
    }
}

#[async_trait]
impl<S: ServerStorage + 'static> Wire2WebSocketHost for Wire2WebSocketGateway<S> {
    fn cleanup(&self) -> &SocketCleanup {
        &self.cleanup
    }

    #[cfg(feature = "postgres")]
    fn started(&self, link: &Wire2WebSocketLink, outbound: &mpsc::UnboundedSender<Vec<u8>>) {
        if self.config.platform_credentials_only {
            self.platform_sockets.lock().insert(
                link.connection_id.clone(),
                PlatformSocket::new(link, &self.auth, outbound),
            );
        }
    }

    #[cfg(feature = "postgres")]
    fn stopping(&self, link: &Wire2WebSocketLink) {
        self.platform_sockets.lock().remove(&link.connection_id);
    }

    async fn input(
        &self,
        link: &Wire2WebSocketLink,
        frame: &[u8],
        outbound: &mpsc::UnboundedSender<Vec<u8>>,
        output: &Recipient<Wire2SocketOutput>,
    ) {
        link.receive(frame, outbound, output, self).await;
    }

    async fn disconnected(&self, link: &Wire2WebSocketLink) {
        link.detach(&self.server, || self.auth.clone()).await;
    }
}

impl<S: ServerStorage + 'static> Wire2RpcObserver for Wire2WebSocketGateway<S> {}

#[async_trait]
impl<S: ServerStorage + 'static> Wire2SocketRuntime for Wire2WebSocketGateway<S> {
    type Storage = S;

    /// Provides the standalone gateway's protocol registry.
    fn message_server(&self) -> &RwLock<MessageServer<S>> {
        &self.server
    }

    /// Provides the standalone gateway's session authority.
    fn session_auth(&self) -> Arc<Wire2SessionAuth> {
        self.auth.clone()
    }

    /// Reads the deployment's platform-credential policy.
    fn requires_platform_credentials(&self) -> bool {
        self.config.platform_credentials_only
    }

    /// Reads the deployment's retired method list.
    fn unavailable_methods(&self) -> &'static [u32] {
        self.config.unavailable_methods
    }

    /// Supplies the envelope serving pool to the common lifecycle path.
    #[cfg(feature = "postgres")]
    fn envelope_activity_pool(&self) -> Option<&crate::envelope::rpc::PgPool> {
        self.envelope_pool.as_ref()
    }
}

#[cfg(test)]
mod tests;
