//! Actix WebSocket transport shared by standalone and platform-hosted Wire2 gateways.

use super::{registry::Wire2Socket, ConnectionMetadata, SocketCleanup, SocketLifetime};
use crate::protocol::connection::{
    Wire2TransportEvent, CLOSE_AFTER_CREDENTIAL_REJECTION, CLOSE_AFTER_PLATFORM_REVOCATION,
};
use actix::{Actor, ActorContext, AsyncContext, Handler, Recipient, StreamHandler};
use actix_web_actors::ws;
use async_trait::async_trait;
use im_protocol::wire2::WireReason;
use std::{sync::Arc, time::Duration};
use tokio::sync::{mpsc, Mutex, RwLock};
use tracing::{error, info, warn};

/// Connection handles for the gateway's protocol and lifecycle hooks.
#[derive(Clone)]
pub struct Wire2WebSocketLink {
    /// Unique identifier shared with the online registry.
    pub connection_id: String,
    /// Peer, authorization and message-routing metadata.
    pub metadata: Arc<RwLock<ConnectionMetadata>>,
    /// Serialized Wire2 channel and registry state.
    pub state: Arc<Mutex<Wire2Socket>>,
}

/// Control and output messages accepted by the shared WebSocket actor.
#[derive(actix::Message)]
#[rtype(result = "()")]
pub enum Wire2SocketOutput {
    /// Noise handshake reply or an already sealed record.
    Frame(Vec<u8>),
    /// Fatal handshake or frame violation.
    Fatal(WireReason),
    /// Outcome of a credential check.
    Authentication(bool),
    /// Policy close after earlier frames in the writer queue.
    PolicyClose(&'static str),
}

impl From<Wire2TransportEvent> for Wire2SocketOutput {
    /// Converts protocol events to messages on the WebSocket actor's own mailbox.
    fn from(event: Wire2TransportEvent) -> Self {
        match event {
            Wire2TransportEvent::HandshakeRejected(frame) => Self::Frame(frame),
            Wire2TransportEvent::Close(reason) => Self::Fatal(reason),
            Wire2TransportEvent::Authentication { authenticated } => {
                Self::Authentication(authenticated)
            }
        }
    }
}

/// Transport metrics emitted once per event at the WebSocket boundary.
pub enum Wire2SocketMetric {
    /// An authenticated socket became active.
    Open,
    /// An active socket closed.
    Close(&'static str),
    /// A WebSocket frame crossed the transport boundary.
    Frame(&'static str, &'static str, usize),
    /// A credential or text-frame rejection was reported.
    AuthFailure(&'static str),
}

/// Supplies service-specific Wire2 processing and disconnect cleanup.
#[async_trait]
pub trait Wire2WebSocketHost: Send + Sync + 'static {
    /// Returns the executor and tracker that outlive the HTTP workers.
    fn cleanup(&self) -> &SocketCleanup;

    /// Registers transport controls before accepting client binary input.
    fn started(&self, _link: &Wire2WebSocketLink, _outbound: &mpsc::UnboundedSender<Vec<u8>>) {}

    /// Removes transport controls before scheduling asynchronous cleanup.
    fn stopping(&self, _link: &Wire2WebSocketLink) {}

    /// Reports an event to the caller's transport metrics.
    fn observe(&self, _metric: Wire2SocketMetric) {}

    /// Reports whether the legacy output queue recognizes the platform revocation marker.
    fn uses_platform_revocation_marker(&self) -> bool {
        true
    }

    /// Handles one serialized binary WebSocket input.
    async fn input(
        &self,
        link: &Wire2WebSocketLink,
        data: &[u8],
        outbound: &mpsc::UnboundedSender<Vec<u8>>,
        output: &Recipient<Wire2SocketOutput>,
    );

    /// Removes the socket from the registry and persists its resume state.
    async fn disconnected(&self, link: &Wire2WebSocketLink);
}

/// Owns WebSocket framing, heartbeat and connection shutdown for a Wire2 socket.
pub struct Wire2WebSocket<H: Wire2WebSocketHost> {
    host: Arc<H>,
    link: Wire2WebSocketLink,
    outbound: mpsc::UnboundedSender<Vec<u8>>,
    pending_output: Option<mpsc::UnboundedReceiver<Vec<u8>>>,
    message_lock: Arc<Mutex<()>>,
    lifetime: Option<SocketLifetime>,
    heartbeat_interval: Duration,
    timeout: Duration,
    authenticated_metric_open: bool,
    close_metric_recorded: bool,
}

impl<H: Wire2WebSocketHost> Wire2WebSocket<H> {
    /// Creates a socket actor for the supplied gateway hooks.
    pub fn new(
        remote_addr: Option<String>,
        heartbeat_interval: Duration,
        timeout: Duration,
        host: Arc<H>,
    ) -> Self {
        let metadata = ConnectionMetadata::new(remote_addr);
        let (outbound, pending_output) = mpsc::unbounded_channel();
        Self {
            host,
            link: Wire2WebSocketLink {
                connection_id: metadata.connection_id.clone(),
                metadata: Arc::new(RwLock::new(metadata)),
                state: Arc::new(Mutex::new(Wire2Socket::default())),
            },
            outbound,
            pending_output: Some(pending_output),
            message_lock: Arc::new(Mutex::new(())),
            lifetime: None,
            heartbeat_interval,
            timeout,
            authenticated_metric_open: false,
            close_metric_recorded: false,
        }
    }

    /// Supplies the hooks used by a caller that adds its own actor messages.
    pub fn host(&self) -> &H {
        &self.host
    }

    /// Returns the ID assigned when the socket was accepted.
    pub fn connection_id(&self) -> &str {
        &self.link.connection_id
    }

    /// Exposes the transport metadata to adapters that initialize the accepted connection.
    pub fn metadata(&self) -> &Arc<RwLock<ConnectionMetadata>> {
        &self.link.metadata
    }

    /// Installs the channels provided by an existing connection adapter before actor startup.
    pub fn replace_channels(
        &mut self,
        outbound: mpsc::UnboundedSender<Vec<u8>>,
        pending_output: mpsc::UnboundedReceiver<Vec<u8>>,
    ) {
        self.outbound = outbound;
        self.pending_output = Some(pending_output);
    }

    /// Starts the transport inside the shared actor or a compatibility actor.
    pub fn start_in<A>(&mut self, ctx: &mut ws::WebsocketContext<A>)
    where
        A: Actor<Context = ws::WebsocketContext<A>> + Handler<Wire2SocketOutput>,
    {
        self.lifetime = Some(self.host.cleanup().track());
        let connection_id = self.link.connection_id.clone();
        info!(connection_id, "WebSocket connection established");
        let metadata = self.link.metadata.clone();
        let timeout = self.timeout;
        ctx.run_interval(self.heartbeat_interval, move |_, ctx| {
            if metadata
                .try_read()
                .is_ok_and(|meta| meta.is_timed_out(timeout))
            {
                warn!(connection_id, "WebSocket connection timed out");
                ctx.close(Some(ws::CloseReason {
                    code: ws::CloseCode::Error,
                    description: Some("timeout".into()),
                }));
                ctx.stop();
            } else {
                ctx.ping(b"");
            }
        });
        self.host.started(&self.link, &self.outbound);
        if let Some(mut queue) = self.pending_output.take() {
            let recipient = ctx.address().recipient();
            let platform_revocation = self.host.uses_platform_revocation_marker();
            tokio::spawn(async move {
                while let Some(data) = queue.recv().await {
                    let output = if data.is_empty() {
                        Wire2SocketOutput::PolicyClose("admin_disconnect")
                    } else if data == CLOSE_AFTER_CREDENTIAL_REJECTION {
                        Wire2SocketOutput::PolicyClose("credentials_rejected")
                    } else if platform_revocation && data == CLOSE_AFTER_PLATFORM_REVOCATION {
                        Wire2SocketOutput::PolicyClose("SESSION_REVOKED")
                    } else {
                        Wire2SocketOutput::Frame(data)
                    };
                    recipient.do_send(output);
                }
            });
        }
    }

    /// Schedules disconnect processing on the gateway runtime.
    pub fn stop(&mut self) {
        self.host.stopping(&self.link);
        info!(
            connection_id = self.link.connection_id,
            "WebSocket connection closed"
        );
        self.record_close("client_close");
        let host = self.host.clone();
        let link = self.link.clone();
        self.host
            .cleanup()
            .finish(self.lifetime.take(), async move {
                host.disconnected(&link).await;
            });
    }

    /// Handles an inbound frame on the same actor context that writes output.
    pub fn on_input<A>(
        &mut self,
        msg: Result<ws::Message, ws::ProtocolError>,
        ctx: &mut ws::WebsocketContext<A>,
    ) where
        A: Actor<Context = ws::WebsocketContext<A>> + Handler<Wire2SocketOutput>,
    {
        match msg {
            Ok(ws::Message::Ping(data)) => {
                self.frame("in", "ping", data.len());
                ctx.pong(&data);
                self.frame("out", "pong", data.len());
                self.update_activity();
            }
            Ok(ws::Message::Pong(data)) => {
                self.frame("in", "pong", data.len());
                self.update_activity();
            }
            Ok(ws::Message::Text(text)) => {
                self.frame("in", "text", text.len());
                warn!(
                    connection_id = self.link.connection_id,
                    bytes = text.len(),
                    "ws text frame rejected (wire2 binary only)"
                );
                self.host
                    .observe(Wire2SocketMetric::AuthFailure("text_frame_rejected"));
                ctx.notify(Wire2SocketOutput::Fatal(WireReason::WireUnexpectedFrame));
            }
            Ok(ws::Message::Binary(data)) => {
                self.frame("in", "binary", data.len());
                let link = self.link.clone();
                let host = self.host.clone();
                let outbound = self.outbound.clone();
                let message_lock = self.message_lock.clone();
                let output = ctx.address().recipient();
                tokio::spawn(async move {
                    let _guard = message_lock.lock().await;
                    host.input(&link, &data, &outbound, &output).await;
                    link.metadata.write().await.update_activity();
                });
            }
            Ok(ws::Message::Close(reason)) => {
                info!(
                    connection_id = self.link.connection_id,
                    ?reason,
                    "WebSocket closed by client"
                );
                self.frame("in", "close", 0);
                self.record_close(reason.as_ref().map_or(
                    "client_close",
                    |reason| match reason.code {
                        ws::CloseCode::Normal => "normal",
                        ws::CloseCode::Policy | ws::CloseCode::Protocol => "protocol_error",
                        ws::CloseCode::Error => "transport_error",
                        _ => "client_close",
                    },
                ));
                ctx.stop();
            }
            Ok(ws::Message::Continuation(_)) => self.frame("in", "other", 0),
            Ok(ws::Message::Nop) => {}
            Err(error) => {
                error!(connection_id = self.link.connection_id, %error, "WebSocket protocol error");
                self.record_close("protocol_error");
                ctx.stop();
            }
        }
    }

    /// Writes already ordered frames and maps Wire2 control events to WebSocket behavior.
    pub fn on_output<A>(&mut self, output: Wire2SocketOutput, ctx: &mut ws::WebsocketContext<A>)
    where
        A: Actor<Context = ws::WebsocketContext<A>>,
    {
        match output {
            Wire2SocketOutput::Frame(frame) => {
                self.frame("out", "binary", frame.len());
                ctx.binary(frame);
            }
            Wire2SocketOutput::Fatal(reason) => {
                let code = match reason {
                    WireReason::WireFrameTooLarge | WireReason::MsgTooLarge => ws::CloseCode::Size,
                    WireReason::SessionAuthTimeout | WireReason::SessionRevoked => {
                        ws::CloseCode::Policy
                    }
                    _ => ws::CloseCode::Protocol,
                };
                ctx.close(Some(ws::CloseReason {
                    code,
                    description: Some(reason.name().to_owned()),
                }));
                self.frame("out", "close", 0);
                self.record_close("protocol_error");
                ctx.stop();
            }
            Wire2SocketOutput::Authentication(true) => {
                if !self.authenticated_metric_open {
                    self.authenticated_metric_open = true;
                    self.host.observe(Wire2SocketMetric::Open);
                }
            }
            Wire2SocketOutput::Authentication(false) => self
                .host
                .observe(Wire2SocketMetric::AuthFailure("auth_failed")),
            Wire2SocketOutput::PolicyClose(description) => {
                ctx.close(Some(ws::CloseReason {
                    code: ws::CloseCode::Policy,
                    description: Some(description.into()),
                }));
                self.frame("out", "close", 0);
                self.record_close("client_close");
                ctx.stop();
            }
        }
    }

    /// Records activity without blocking the actor on metadata updates.
    fn update_activity(&self) {
        let metadata = self.link.metadata.clone();
        tokio::spawn(async move {
            metadata.write().await.update_activity();
        });
    }

    /// Forwards frame metadata without observing frame contents.
    fn frame(&self, direction: &'static str, kind: &'static str, bytes: usize) {
        self.host
            .observe(Wire2SocketMetric::Frame(direction, kind, bytes));
    }

    /// Counts a close once, and only for connections counted as open.
    fn record_close(&mut self, reason: &'static str) {
        if !self.close_metric_recorded && self.authenticated_metric_open {
            self.close_metric_recorded = true;
            self.host.observe(Wire2SocketMetric::Close(reason));
        }
    }
}

impl<H: Wire2WebSocketHost> Actor for Wire2WebSocket<H> {
    type Context = ws::WebsocketContext<Self>;

    fn started(&mut self, ctx: &mut Self::Context) {
        self.start_in(ctx);
    }

    fn stopped(&mut self, _: &mut Self::Context) {
        self.stop();
    }
}

impl<H: Wire2WebSocketHost> StreamHandler<Result<ws::Message, ws::ProtocolError>>
    for Wire2WebSocket<H>
{
    fn handle(&mut self, msg: Result<ws::Message, ws::ProtocolError>, ctx: &mut Self::Context) {
        self.on_input(msg, ctx);
    }
}

impl<H: Wire2WebSocketHost> Handler<Wire2SocketOutput> for Wire2WebSocket<H> {
    type Result = ();

    fn handle(&mut self, output: Wire2SocketOutput, ctx: &mut Self::Context) {
        self.on_output(output, ctx);
    }
}

#[cfg(test)]
mod tests;
