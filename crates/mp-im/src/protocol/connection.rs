//! Inbound Wire2 connection handling shared by gateways.

use std::sync::Arc;

use async_trait::async_trait;
use im_protocol::server::session_auth::{AuthenticatedIdentity, ChannelFacts, Wire2SessionAuth};
use im_protocol::wire2::auth::{self, WIRE_AUTHENTICATE_METHOD_ID};
use im_protocol::wire2::channel::now_us;
use im_protocol::wire2::control::{error_code, session_state, SessionState, Status};
use im_protocol::wire2::resume::ResumeGate;
use im_protocol::wire2::{
    Fields, ServerEndpoint, ServerEvent, SessionHandle, WireMessage, WireReason,
};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

/// Writer marker ordered after the credential rejection response.
pub const CLOSE_AFTER_CREDENTIAL_REJECTION: [u8; 1] = [0];
/// Writer marker ordered after `SESSION(REVOKED)`.
pub const CLOSE_AFTER_PLATFORM_REVOCATION: [u8; 1] = [1];

/// Transport notifications produced during inbound frame processing.
pub enum Wire2TransportEvent {
    /// Plaintext response for a rejected Noise handshake.
    HandshakeRejected(Vec<u8>),
    /// A fatal protocol failure requires the transport to close the socket.
    Close(WireReason),
    /// The initial credential was rejected or the identity was bound successfully.
    Authentication { authenticated: bool },
}

/// Gateway operations invoked at the protocol admission and dispatch boundaries.
#[async_trait]
pub trait Wire2ConnectionHost: Send + Sync {
    /// Creates a transport-bound endpoint from the gateway's Noise keys.
    async fn endpoint(&self) -> ServerEndpoint;

    /// Obtains the gateway's shared credential and resume authority.
    fn session_auth(&self) -> Arc<Wire2SessionAuth>;

    /// Returns whether rejected platform credentials close the connection after the reply.
    fn requires_platform_credentials(&self) -> bool;

    /// Lists the gateway's retired upstream methods.
    fn unavailable_methods(&self) -> &'static [u32];

    /// Admits a handshake-complete socket for the pre-authentication RPC allowlist.
    async fn register_pending(&mut self, device_id: i64, session: &SessionHandle);

    /// Installs a verified identity, push sink and optional recovered connection role.
    async fn install_identity(
        &mut self,
        identity: &AuthenticatedIdentity,
        session: &SessionHandle,
        resume_gate: Option<ResumeGate>,
    ) -> Result<(), String>;

    /// Dispatches an application message with the current verified identity.
    async fn dispatch(
        &self,
        message: WireMessage,
        session: &SessionHandle,
        identity: Option<&AuthenticatedIdentity>,
    );

    /// Reports a transport-level notification to the socket owner.
    fn notify(&self, event: Wire2TransportEvent);
}

/// Connection-local Noise and authenticated Wire2 state.
#[derive(Default)]
pub struct Wire2Connection {
    endpoint: Option<ServerEndpoint>,
    session: Option<SessionHandle>,
    identity: Option<AuthenticatedIdentity>,
    revoked: bool,
    client_static: [u8; 32],
    app_ref: String,
}

impl Wire2Connection {
    /// Returns the established Noise channel, if it has not been revoked.
    pub fn session(&self) -> Option<&SessionHandle> {
        self.session.as_ref()
    }

    /// Returns the identity of the most recent accepted credential.
    pub fn identity(&self) -> Option<&AuthenticatedIdentity> {
        self.identity.as_ref()
    }

    /// Opens one inbound frame and queues encrypted responses in nonce order.
    pub async fn receive(
        &mut self,
        connection_id: &str,
        frame: &[u8],
        outbound: &mpsc::UnboundedSender<Vec<u8>>,
        host: &mut impl Wire2ConnectionHost,
    ) {
        if self.revoked {
            return;
        }
        if self.endpoint.is_none() {
            self.endpoint = Some(host.endpoint().await);
        }
        let send_lock = self.session.as_ref().map(|s| Arc::clone(&s.send_lock));
        let order = match &send_lock {
            Some(lock) => Some(lock.lock().await),
            None => None,
        };
        let step = self
            .endpoint
            .as_mut()
            .expect("endpoint initialized")
            .on_frame(frame, now_us());
        let (event, frames) = match step {
            Ok(step) => step,
            Err(failure) => {
                drop(order);
                warn!(connection_id, reason = %failure.error.reason, bytes = frame.len(), "wire2 connection closed");
                if let Some(reject) = failure.reject_frame {
                    host.notify(Wire2TransportEvent::HandshakeRejected(reject));
                }
                host.notify(Wire2TransportEvent::Close(failure.error.reason));
                return;
            }
        };
        enqueue_frames(outbound, frames);
        drop(order);

        match event {
            ServerEvent::Offered { prologue, .. } => {
                debug!(connection_id, client_build = %prologue.client_build, "wire2 HS_INIT accepted");
            }
            ServerEvent::Established {
                session,
                device_id,
                client_static,
                auth,
                app_ref,
            } => {
                info!(
                    connection_id,
                    device_id,
                    credentials = !auth.access_token.is_empty() || !auth.resume_token.is_empty(),
                    "wire2 session established"
                );
                session.set_unavailable_methods(host.unavailable_methods());
                self.session = Some(session.clone());
                self.client_static = client_static;
                self.app_ref = app_ref;
                host.register_pending(device_id, &session).await;

                let step = {
                    // SESSION and replay come before binding an application push sink.
                    let _order = session.send_lock.lock().await;
                    match host
                        .session_auth()
                        .on_established(self.facts(connection_id), &auth, &session)
                        .await
                    {
                        Ok(mut step) => {
                            enqueue_frames(outbound, std::mem::take(&mut step.frames));
                            step
                        }
                        Err(error) => {
                            warn!(connection_id, %error, "wire2 SESSION not sealed");
                            host.notify(Wire2TransportEvent::Close(error.reason));
                            return;
                        }
                    }
                };
                if let Some(rejection) = &step.rejection {
                    info!(connection_id, reason = %rejection.safe_message, "wire2 msg3 credential not accepted");
                    host.notify(Wire2TransportEvent::Authentication {
                        authenticated: false,
                    });
                    if rejection.code == error_code::AUTH_REQUIRED
                        && host.requires_platform_credentials()
                    {
                        self.session = None;
                        let _ = outbound.send(CLOSE_AFTER_CREDENTIAL_REJECTION.to_vec());
                        return;
                    }
                }
                if let Some(identity) = step.identity {
                    self.bind(connection_id, &session, identity, step.resume_gate, host)
                        .await;
                }
            }
            ServerEvent::Messages(messages) => {
                let Some(session) = self.session.clone() else {
                    return;
                };
                for message in messages {
                    if let Fields::Request {
                        request_id,
                        method_id: WIRE_AUTHENTICATE_METHOD_ID,
                        ..
                    } = message.fields
                    {
                        self.authenticate(
                            connection_id,
                            request_id,
                            &message,
                            &session,
                            outbound,
                            host,
                        )
                        .await;
                    } else {
                        host.dispatch(message, &session, self.identity.as_ref())
                            .await;
                    }
                }
            }
        }
    }

    /// Rechecks the identity under the send lock before queuing a terminal state and closure.
    pub async fn revoke(
        &mut self,
        connection_id: &str,
        expected: &AuthenticatedIdentity,
        auth: &Wire2SessionAuth,
        outbound: &mpsc::UnboundedSender<Vec<u8>>,
    ) -> bool {
        if self.identity.as_ref() != Some(expected) {
            return false;
        }
        let Some(session) = self.session.clone() else {
            return false;
        };
        let Ok(_order) =
            tokio::time::timeout(std::time::Duration::from_secs(1), session.send_lock.lock()).await
        else {
            return false;
        };
        self.revoked = true;
        self.session = None;
        self.identity = None;
        auth.discard_resume_attachment(connection_id);
        let message = auth::session_message(
            session_state::REVOKED,
            &SessionState {
                device_ref: auth::device_ref(expected.device_id),
                reason: Some(Status {
                    code: error_code::AUTH_REQUIRED,
                    safe_message: WireReason::SessionRevoked.name().to_owned(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        if let Ok(frames) = session.seal(&message) {
            enqueue_frames(outbound, frames);
        }
        let _ = outbound.send(CLOSE_AFTER_PLATFORM_REVOCATION.to_vec());
        true
    }

    /// Binds each credential check to the Noise key and application from this connection.
    fn facts<'a>(&'a self, connection_id: &'a str) -> ChannelFacts<'a> {
        ChannelFacts {
            connection_id,
            client_static: &self.client_static,
            app_ref: &self.app_ref,
        }
    }

    /// Installs the identity through the gateway, then admits it for subsequent requests.
    async fn bind(
        &mut self,
        connection_id: &str,
        session: &SessionHandle,
        identity: AuthenticatedIdentity,
        resume_gate: Option<ResumeGate>,
        host: &mut impl Wire2ConnectionHost,
    ) {
        if let Err(error) = host.install_identity(&identity, session, resume_gate).await {
            warn!(connection_id, %error, "wire2 secure binding failed");
            host.notify(Wire2TransportEvent::Close(WireReason::SessionRevoked));
        } else {
            self.identity = Some(identity);
            host.notify(Wire2TransportEvent::Authentication {
                authenticated: true,
            });
        }
    }

    /// Handles deferred authentication and credential renewal with the same session authority.
    async fn authenticate(
        &mut self,
        connection_id: &str,
        request_id: u64,
        message: &WireMessage,
        session: &SessionHandle,
        outbound: &mpsc::UnboundedSender<Vec<u8>>,
        host: &mut impl Wire2ConnectionHost,
    ) {
        let order = session.send_lock.lock().await;
        let request = match auth::decode_authenticate_request(message) {
            Ok((_, request)) => request,
            Err(error) => {
                let reply = im_protocol::wire2::session::request_error(
                    request_id,
                    WIRE_AUTHENTICATE_METHOD_ID,
                    error.reason,
                    0,
                );
                if let Ok(frames) = session.seal(&reply) {
                    enqueue_frames(outbound, frames);
                }
                return;
            }
        };
        let step = match host
            .session_auth()
            .on_authenticate_request(
                self.facts(connection_id),
                request_id,
                &request,
                self.identity.as_ref(),
                session,
            )
            .await
        {
            Ok(step) => step,
            Err(error) => {
                warn!(connection_id, %error, "wire.Authenticate reply not sealed");
                host.notify(Wire2TransportEvent::Close(error.reason));
                return;
            }
        };
        enqueue_frames(outbound, step.frames);
        drop(order);
        if let Some(identity) = step.identity {
            if self.identity.is_none() {
                self.bind(connection_id, session, identity, step.resume_gate, host)
                    .await;
            } else if identity.platform_binding.is_some() {
                self.identity = Some(identity);
            }
        }
    }
}

/// Queues sealed frames while the caller holds the session send lock.
fn enqueue_frames(outbound: &mpsc::UnboundedSender<Vec<u8>>, frames: Vec<Vec<u8>>) {
    for frame in frames {
        let _ = outbound.send(frame);
    }
}

#[cfg(test)]
mod tests;
