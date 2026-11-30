//! Connects a Wire2 WebSocket link to its message server and host hooks.

use super::actor::{Wire2SocketOutput, Wire2WebSocketLink};
use super::registry::{self, Wire2Socket, Wire2SocketBinding};
#[cfg(feature = "postgres")]
use crate::envelope::{
    activity::{record_connection_activity, ConnectionActivity},
    rpc::PgPool,
};
use crate::protocol::connection::{Wire2ConnectionHost, Wire2TransportEvent};
use crate::protocol::rpc::{Wire2RpcDispatcher, Wire2RpcObserver};
use actix::Recipient;
use async_trait::async_trait;
use im_protocol::server::session_auth::{AuthenticatedIdentity, Wire2SessionAuth};
use im_protocol::server::{ConnectionRole, MessageServer, ServerStorage};
#[cfg(feature = "postgres")]
use im_protocol::wire2::control::MESSAGE_ENVELOPE_V2;
use im_protocol::wire2::resume::ResumeGate;
use im_protocol::wire2::{ServerEndpoint, SessionHandle, TransportKind, WireMessage};
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock};
use uuid::Uuid;

/// Registration details available to the host after installing the verified push sink.
pub struct Wire2SocketRegistration {
    /// Account used by the protocol registry after any host mapping.
    pub protocol_user_id: i64,
    /// Authorization from the verified credential or resume snapshot.
    pub auth_session_id: Uuid,
    /// Initial connection role selected by the protocol or restored gate.
    pub role: ConnectionRole,
    /// Whether a redeemed token restored the connection gate.
    pub resumed: bool,
}

/// Supplies the message server, session authority and host-specific lifecycle behavior.
#[async_trait]
pub trait Wire2SocketRuntime: Wire2RpcObserver {
    /// Storage behind the gateway's message server.
    type Storage: ServerStorage + 'static;

    /// Returns the message server that owns the online registry.
    fn message_server(&self) -> &RwLock<MessageServer<Self::Storage>>;

    /// Returns the current credential and resume authority.
    fn session_auth(&self) -> Arc<Wire2SessionAuth>;

    /// Reports whether credential rejection must close the connection.
    fn requires_platform_credentials(&self) -> bool;

    /// Returns the methods that this gateway retires before application dispatch.
    fn unavailable_methods(&self) -> &'static [u32];

    /// Enables v2 activity writes using the gateway's restricted PostgreSQL pool.
    #[cfg(feature = "postgres")]
    fn envelope_activity_pool(&self) -> Option<&PgPool> {
        None
    }

    /// Resolves the protocol account for a verified identity.
    fn protocol_user_id(&self, identity: &AuthenticatedIdentity) -> i64 {
        identity.user_id
    }

    /// Applies host-side lifecycle effects after registration succeeds.
    async fn authenticated(
        &self,
        _link: &Wire2WebSocketLink,
        _identity: &AuthenticatedIdentity,
        _registration: Wire2SocketRegistration,
    ) {
    }
}

impl Wire2WebSocketLink {
    /// Serializes a binary frame through the gateway's handshake, bind and dispatch path.
    pub async fn receive(
        &self,
        frame: &[u8],
        outbound: &mpsc::UnboundedSender<Vec<u8>>,
        output: &Recipient<Wire2SocketOutput>,
        runtime: &impl Wire2SocketRuntime,
    ) {
        let mut state = self.state.lock().await;
        let Wire2Socket { channel, binding } = &mut *state;
        let mut connection = SocketConnection {
            link: self,
            outbound,
            output,
            runtime,
            binding,
        };
        channel
            .receive(&self.connection_id, frame, outbound, &mut connection)
            .await;
    }

    /// Removes the socket from the online registry and persists its resume state.
    pub async fn detach<S: ServerStorage>(
        &self,
        server: &RwLock<MessageServer<S>>,
        session_auth: impl FnOnce() -> Arc<Wire2SessionAuth>,
    ) -> bool {
        let state = self.state.lock().await;
        registry::detach(server, &self.connection_id, &state.channel, session_auth).await
    }
}

/// Adapts one WebSocket link to the transport-independent Wire2 connection.
struct SocketConnection<'a, R> {
    link: &'a Wire2WebSocketLink,
    outbound: &'a mpsc::UnboundedSender<Vec<u8>>,
    output: &'a Recipient<Wire2SocketOutput>,
    runtime: &'a R,
    binding: &'a mut Wire2SocketBinding,
}

#[async_trait]
impl<R: Wire2SocketRuntime> Wire2ConnectionHost for SocketConnection<'_, R> {
    /// Selects a Noise endpoint for the current server key and WebSocket transport.
    async fn endpoint(&self) -> ServerEndpoint {
        self.runtime
            .message_server()
            .read()
            .await
            .key_manager()
            .endpoint(TransportKind::Wss)
    }

    /// Reads the session authority configured by the host.
    fn session_auth(&self) -> Arc<Wire2SessionAuth> {
        self.runtime.session_auth()
    }

    /// Passes the host's credential policy to the protocol state machine.
    fn requires_platform_credentials(&self) -> bool {
        self.runtime.requires_platform_credentials()
    }

    /// Passes the host's retired method list to the protocol state machine.
    fn unavailable_methods(&self) -> &'static [u32] {
        self.runtime.unavailable_methods()
    }

    /// Registers the provisional device before the first credential check.
    async fn register_pending(&mut self, device_id: i64, session: &SessionHandle) {
        if let Err(error) = registry::register_pending(
            self.runtime.message_server(),
            &self.link.metadata,
            &self.link.connection_id,
            self.outbound,
            device_id,
            session,
        )
        .await
        {
            tracing::warn!(connection_id = self.link.connection_id, %error, "wire2 pending connection registration failed");
        }
    }

    /// Binds a verified identity and notifies the host after the push sink is ready.
    async fn install_identity(
        &mut self,
        identity: &AuthenticatedIdentity,
        session: &SessionHandle,
        resume_gate: Option<ResumeGate>,
    ) -> Result<(), String> {
        let protocol_user_id = self.runtime.protocol_user_id(identity);
        let auth_session_id = self
            .link
            .metadata
            .write()
            .await
            .authenticate_wire2(identity, protocol_user_id)?;
        let role = self
            .binding
            .bind(
                self.runtime.message_server(),
                &self.link.metadata,
                self.outbound,
                session,
                resume_gate,
            )
            .await?;
        #[cfg(feature = "postgres")]
        if let (true, Some(pool)) = (
            session.has_capability(MESSAGE_ENVELOPE_V2),
            self.runtime.envelope_activity_pool(),
        ) {
            let context = self
                .runtime
                .message_server()
                .read()
                .await
                .online_registry()
                .get_connection_context(&self.link.connection_id);
            if let Some(context) = context {
                record_connection_activity(pool, &context, ConnectionActivity::Authenticated).await;
            }
        }
        self.runtime
            .authenticated(
                self.link,
                identity,
                Wire2SocketRegistration {
                    protocol_user_id,
                    auth_session_id,
                    role,
                    resumed: resume_gate.is_some(),
                },
            )
            .await;
        Ok(())
    }

    /// Dispatches a decrypted request with the link's verified runtime identity.
    async fn dispatch(
        &self,
        message: WireMessage,
        session: &SessionHandle,
        identity: Option<&AuthenticatedIdentity>,
    ) {
        let runtime_ids = self.link.metadata.read().await.protocol_runtime_ids();
        let dispatcher = Wire2RpcDispatcher::new(
            self.runtime.message_server(),
            &self.link.connection_id,
            self.outbound,
        );
        #[cfg(feature = "postgres")]
        let dispatcher = dispatcher.with_envelope_activity(self.runtime.envelope_activity_pool());
        dispatcher
            .dispatch(message, session, identity, runtime_ids, self.runtime)
            .await;
    }

    /// Sends transport control events to the socket actor.
    fn notify(&self, event: Wire2TransportEvent) {
        self.output.do_send(event.into());
    }
}
