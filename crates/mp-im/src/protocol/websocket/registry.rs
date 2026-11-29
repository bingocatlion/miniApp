//! Online registry and resume lifecycle for a Wire2 WebSocket.

use super::{
    ConnectionMetadata, WsOutboundConnection, AUTHENTICATED_FALLBACK_DEVICE_ID, CLIENT_SESSION_ID,
};
use crate::protocol::connection::Wire2Connection;
use im_protocol::server::session_auth::Wire2SessionAuth;
use im_protocol::server::{ConnectionRole, MessageServer, ServerStorage};
use im_protocol::wire2::control::MESSAGE_ENVELOPE_V2;
use im_protocol::wire2::resume::ResumeGate;
use im_protocol::wire2::{SealingConnection, SessionHandle};
use im_protocol::ProtocolResult;
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock};
use tracing::{debug, info, warn};

/// Per-socket protocol and registration state protected by the same connection lock.
#[derive(Default)]
pub struct Wire2Socket {
    /// Noise, identity and resume state of the socket.
    pub channel: Wire2Connection,
    /// The verified push sink installed by the socket owner.
    pub binding: Wire2SocketBinding,
}

/// Registers a provisional Noise device for the pre-authentication RPC allowlist.
pub async fn register_pending<S: ServerStorage>(
    server: &RwLock<MessageServer<S>>,
    metadata: &RwLock<ConnectionMetadata>,
    connection_id: &str,
    outbound: &mpsc::UnboundedSender<Vec<u8>>,
    device_id: i64,
    session: &SessionHandle,
) -> ProtocolResult<()> {
    {
        let mut meta = metadata.write().await;
        meta.device_id = Some(device_id);
        meta.session_id = Some(CLIENT_SESSION_ID);
    }
    server
        .read()
        .await
        .register_device_connection(
            device_id,
            SealingConnection::new(
                WsOutboundConnection::new(connection_id.to_owned(), None, outbound.clone()),
                session.clone(),
            ),
        )
        .await
}

/// Tracks whether this connection already has a verified push sink.
#[derive(Default)]
pub struct Wire2SocketBinding {
    registered: bool,
}

impl Wire2SocketBinding {
    /// Installs the verified device sink, authorization scope and redeemed delivery gate.
    pub async fn bind<S: ServerStorage>(
        &mut self,
        server: &RwLock<MessageServer<S>>,
        metadata: &RwLock<ConnectionMetadata>,
        outbound: &mpsc::UnboundedSender<Vec<u8>>,
        session: &SessionHandle,
        resume_gate: Option<ResumeGate>,
    ) -> Result<ConnectionRole, String> {
        let role = if let Some(gate) = resume_gate {
            ConnectionRole::from(gate)
        } else if session.has_capability(MESSAGE_ENVELOPE_V2) {
            ConnectionRole::Pending
        } else {
            ConnectionRole::Normal
        };
        if self.registered {
            return Ok(role);
        }
        let (connection_id, device_id, session_id, user_id, app_id, authorization, tenant) = {
            let meta = metadata.read().await;
            if !meta.is_authenticated {
                return Ok(role);
            }
            (
                meta.connection_id.clone(),
                meta.device_id.unwrap_or(AUTHENTICATED_FALLBACK_DEVICE_ID),
                meta.session_id.unwrap_or(CLIENT_SESSION_ID),
                meta.protocol_user_id.unwrap_or_default(),
                meta.app_id.unwrap_or_default(),
                meta.auth_session_id.clone().unwrap_or_default(),
                meta.tenant_id.clone().unwrap_or_default(),
            )
        };
        let server = server.read().await;
        let sink = SealingConnection::new(
            WsOutboundConnection::new(connection_id.clone(), None, outbound.clone()),
            session.clone(),
        );
        server
            .register_device_connection(device_id, sink)
            .await
            .map_err(|error| format!("failed to register wire2 push sink: {error}"))?;
        if resume_gate.is_none()
            && role != ConnectionRole::Pending
            && server
                .online_registry()
                .mark_connection_role(&connection_id, role)
                .is_err()
        {
            warn!(
                connection_id,
                "wire2 push sink registered but connection role could not be set"
            );
        }
        server
            .bind_authenticated_connection(
                &connection_id,
                device_id,
                session_id,
                user_id,
                app_id,
                authorization,
                tenant,
            )
            .map_err(|error| format!("failed to bind verified connection: {error}"))?;
        if let Some(gate) = resume_gate {
            if !server
                .online_registry()
                .restore_resume_gate(&connection_id, gate)
            {
                return Err("failed to restore the verified wire2 gate".to_owned());
            }
        }
        session.set_authenticated(true);
        self.registered = true;
        info!(
            connection_id,
            device_id,
            app_scope = if app_id > 0 { "tenant" } else { "default" },
            "wire2 secure binding installed"
        );
        Ok(role)
    }
}

/// Removes the online connection and persists its resume state once the writer has stopped.
pub async fn detach<S: ServerStorage>(
    server: &RwLock<MessageServer<S>>,
    connection_id: &str,
    channel: &Wire2Connection,
    session_auth: impl FnOnce() -> Arc<Wire2SessionAuth>,
) -> bool {
    let context = server
        .read()
        .await
        .online_registry()
        .unregister_connection(connection_id);
    let (Some(session), Some(_)) = (channel.session(), channel.identity()) else {
        return false;
    };
    let gate = context
        .as_ref()
        .map_or(ResumeGate::Pending, |context| context.resume_gate());
    let _send_order = session.send_lock.lock().await;
    let detached = session_auth()
        .detach_connection(connection_id, session, gate)
        .await;
    debug!(connection_id, detached, "wire2 resume state detached");
    detached
}

#[cfg(test)]
mod tests;
