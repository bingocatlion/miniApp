//! Verified identity of an IM authorization session.

use uuid::Uuid;

/// Namespaced Redis channel used by IM gateways for prompt authority rechecks.
pub const IM_REVOCATION_CHANNEL: &str = "mp:im:revoke";

/// Exact, server-verified identity of a revocable authorization session.
///
/// ApiMethodId deliberately does not appear here: it is a fixed wire routing
/// discriminator, not authentication state and must never be persisted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthSessionScope {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub protocol_session_id: i64,
    pub auth_session_id: Uuid,
}

impl AuthSessionScope {
    /// Reject invalid scopes before they reach a storage backend.
    pub fn validate(&self) -> Result<(), String> {
        if self.app_id <= 0 {
            return Err("app_id must be positive".to_string());
        }
        if self.user_id <= 0 {
            return Err("user_id must be positive".to_string());
        }
        if self.device_id <= 0 {
            return Err("device_id must be positive".to_string());
        }
        if self.protocol_session_id <= 0 {
            return Err("protocol_session_id must be positive".to_string());
        }
        if self.auth_session_id.is_nil() {
            return Err("auth_session_id must not be nil".to_string());
        }
        Ok(())
    }
}
