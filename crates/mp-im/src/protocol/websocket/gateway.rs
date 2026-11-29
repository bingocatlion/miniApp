//! Standalone Wire2 WebSocket gateway assembly.

use super::actor::{Wire2SocketOutput, Wire2WebSocket, Wire2WebSocketHost, Wire2WebSocketLink};
use super::keyset::serve_current_key_set;
#[cfg(feature = "postgres")]
use super::platform_revocation::{PlatformRevocations, PlatformSocket, PlatformSockets};
use super::registry::{self, Wire2Socket, Wire2SocketBinding};
use super::SocketCleanup;
use crate::protocol::connection::{Wire2ConnectionHost, Wire2TransportEvent};
#[cfg(feature = "postgres")]
use crate::protocol::platform_auth::PlatformSessionAuthenticator;
use crate::protocol::rpc::Wire2RpcDispatcher;
use actix::Recipient;
use actix_web::{web, Error, HttpRequest, HttpResponse};
use async_trait::async_trait;
use im_protocol::server::session_auth::{AuthenticatedIdentity, Wire2SessionAuth};
use im_protocol::server::{MessageServer, ServerStorage};
use im_protocol::wire2::resume::ResumeGate;
use im_protocol::wire2::{ServerEndpoint, SessionHandle, TransportKind, WireMessage};
use std::{sync::Arc, time::Duration};
use tokio::{
    runtime::Handle,
    sync::{mpsc, RwLock},
};
use tracing::warn;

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
    #[cfg(feature = "postgres")]
    envelope_pool: Option<crate::envelope::rpc::PgPool>,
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
            #[cfg(feature = "postgres")]
            envelope_pool: None,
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
        super::upgrade(&request, payload, |peer| {
            Wire2WebSocket::new(
                peer,
                gateway.config.heartbeat_interval,
                gateway.config.connection_timeout,
                gateway,
            )
        })
    }

    /// Accesses the message server for online routing and readiness checks.
    pub fn message_server(&self) -> &RwLock<MessageServer<S>> {
        &self.server
    }

    /// Starts online checks for a platform-credentials-only gateway. Hold the result while serving.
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
                PlatformSocket::new(link, outbound),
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
        let mut state = link.state.lock().await;
        let Wire2Socket { channel, binding } = &mut *state;
        let mut connection = GatewayConnection {
            gateway: self,
            link,
            outbound,
            output,
            binding,
        };
        channel
            .receive(&link.connection_id, frame, outbound, &mut connection)
            .await;
    }

    async fn disconnected(&self, link: &Wire2WebSocketLink) {
        let state = link.state.lock().await;
        registry::detach(&self.server, &link.connection_id, &state.channel, || {
            self.auth.clone()
        })
        .await;
    }
}

/// Connects the Wire2 state machine to the independent gateway's online registry and dispatch.
struct GatewayConnection<'a, S: ServerStorage + 'static> {
    gateway: &'a Wire2WebSocketGateway<S>,
    link: &'a Wire2WebSocketLink,
    outbound: &'a mpsc::UnboundedSender<Vec<u8>>,
    output: &'a Recipient<Wire2SocketOutput>,
    binding: &'a mut Wire2SocketBinding,
}

#[async_trait]
impl<S: ServerStorage + 'static> Wire2ConnectionHost for GatewayConnection<'_, S> {
    async fn endpoint(&self) -> ServerEndpoint {
        self.gateway
            .server
            .read()
            .await
            .key_manager()
            .endpoint(TransportKind::Wss)
    }

    fn session_auth(&self) -> Arc<Wire2SessionAuth> {
        self.gateway.auth.clone()
    }

    fn requires_platform_credentials(&self) -> bool {
        self.gateway.config.platform_credentials_only
    }

    fn unavailable_methods(&self) -> &'static [u32] {
        self.gateway.config.unavailable_methods
    }

    async fn register_pending(&mut self, device_id: i64, session: &SessionHandle) {
        if let Err(error) = registry::register_pending(
            &self.gateway.server,
            &self.link.metadata,
            &self.link.connection_id,
            self.outbound,
            device_id,
            session,
        )
        .await
        {
            warn!(connection_id = self.link.connection_id, %error, "wire2 pending connection registration failed");
        }
    }

    async fn install_identity(
        &mut self,
        identity: &AuthenticatedIdentity,
        session: &SessionHandle,
        resume_gate: Option<ResumeGate>,
    ) -> Result<(), String> {
        self.link
            .metadata
            .write()
            .await
            .authenticate_wire2(identity, identity.user_id)?;
        self.binding
            .bind(
                &self.gateway.server,
                &self.link.metadata,
                self.outbound,
                session,
                resume_gate,
            )
            .await?;
        #[cfg(feature = "postgres")]
        self.observe_authentication().await;
        Ok(())
    }

    async fn dispatch(
        &self,
        message: WireMessage,
        session: &SessionHandle,
        identity: Option<&AuthenticatedIdentity>,
    ) {
        let runtime_ids = self.link.metadata.read().await.protocol_runtime_ids();
        #[cfg(feature = "postgres")]
        let observer = self;
        #[cfg(not(feature = "postgres"))]
        let observer = &();
        Wire2RpcDispatcher::new(
            &self.gateway.server,
            &self.link.connection_id,
            self.outbound,
        )
        .dispatch(message, session, identity, runtime_ids, observer)
        .await;
    }

    fn notify(&self, event: Wire2TransportEvent) {
        self.output.do_send(event.into());
    }
}

#[cfg(test)]
mod tests;
