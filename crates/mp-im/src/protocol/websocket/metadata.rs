//! Connection metadata shared by the Wire2 WebSocket adapters.

use im_protocol::server::session_auth::AuthenticatedIdentity;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Connection metadata for tracking and debugging
#[derive(Debug, Clone)]
pub struct ConnectionMetadata {
    /// Unique connection identifier
    pub connection_id: String,

    /// User ID associated with this connection (if authenticated)
    pub user_id: Option<Uuid>,

    /// Protocol user ID associated with this connection (if authenticated)
    pub protocol_user_id: Option<i64>,

    /// App ID bound to this protocol session (if authenticated)
    pub app_id: Option<i64>,

    /// Device ID for im-protocol integration
    pub device_id: Option<i64>,

    /// Session ID for im-protocol integration
    pub session_id: Option<i64>,

    /// Server-verified JWT authorization session id, never supplied by control JSON.
    pub auth_session_id: Option<String>,

    /// Server-verified tenant of the same authorization session (used when the wire2 binding is installed after
    /// the token auth).
    pub tenant_id: Option<String>,

    /// Remote address of the client
    pub remote_addr: Option<String>,

    /// Connection establishment timestamp
    pub connected_at: Instant,

    /// Last activity timestamp
    pub last_activity: Instant,

    /// Authentication status
    pub is_authenticated: bool,
}

/// Session ID used while a Wire2 connection finishes authentication.
pub const CLIENT_SESSION_ID: i64 = 1;
/// Compatibility device ID if an authenticated caller supplies a nonpositive ID.
pub const AUTHENTICATED_FALLBACK_DEVICE_ID: i64 = 1;

impl ConnectionMetadata {
    /// Creates new connection metadata with a unique ID
    pub fn new(remote_addr: Option<String>) -> Self {
        let now = Instant::now();
        Self {
            connection_id: Uuid::new_v4().to_string(),
            user_id: None,
            protocol_user_id: None,
            app_id: None,
            device_id: None,
            session_id: None,
            auth_session_id: None,
            tenant_id: None,
            remote_addr,
            connected_at: now,
            last_activity: now,
            is_authenticated: false,
        }
    }

    /// Updates the last activity timestamp
    pub fn update_activity(&mut self) {
        self.last_activity = Instant::now();
    }

    /// Marks the connection as authenticated
    pub fn authenticate(
        &mut self,
        user_id: Uuid,
        protocol_user_id: i64,
        device_id: i64,
        session_id: i64,
    ) {
        let normalized_device_id = if device_id > 0 {
            device_id
        } else {
            AUTHENTICATED_FALLBACK_DEVICE_ID
        };
        let normalized_session_id = if session_id > 0 {
            session_id
        } else {
            CLIENT_SESSION_ID
        };
        self.user_id = Some(user_id);
        self.protocol_user_id = Some(protocol_user_id);
        self.device_id = Some(normalized_device_id);
        self.session_id = Some(normalized_session_id);
        self.is_authenticated = true;
        self.update_activity();
    }

    /// Records the verified Wire2 scope while applying the gateway's protocol user mapping.
    pub fn authenticate_wire2(
        &mut self,
        identity: &AuthenticatedIdentity,
        protocol_user_id: i64,
    ) -> Result<Uuid, String> {
        let authorization = Uuid::parse_str(&identity.auth_session_id)
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(|| "invalid verified authorization session identity".to_string())?;
        self.authenticate(
            Uuid::from_u128(identity.user_id as u128),
            protocol_user_id,
            identity.device_id,
            identity.session_id,
        );
        self.app_id = Some(identity.app_id);
        self.auth_session_id = Some(identity.auth_session_id.clone());
        self.tenant_id = Some(identity.tenant_id.clone());
        Ok(authorization)
    }

    /// Returns `(device_id, session_id)` for protocol runtime calls.
    ///
    /// Keep unauthenticated flows backward-compatible with `0` sentinel values
    /// (handshake/bootstrapping). For authenticated flows, avoid falling back to 0.
    pub fn protocol_runtime_ids(&self) -> (i64, i64) {
        if !self.is_authenticated {
            return (self.device_id.unwrap_or(0), self.session_id.unwrap_or(0));
        }

        let device_id = self
            .device_id
            .filter(|value| *value > 0)
            .unwrap_or(AUTHENTICATED_FALLBACK_DEVICE_ID);
        let session_id = self
            .session_id
            .filter(|value| *value > 0)
            .unwrap_or(CLIENT_SESSION_ID);
        (device_id, session_id)
    }

    /// Checks if the connection has timed out
    pub fn is_timed_out(&self, timeout: Duration) -> bool {
        self.last_activity.elapsed() > timeout
    }
}
