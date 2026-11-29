//! Resolves authenticated RPC identity for IM storage operations.

use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use uuid::Uuid;

pub use mp_kernel::im_session::AuthSessionScope;

/// Extracts the scope bound by the server on a negotiated v2 connection.
pub fn envelope_scope_of_connection(
    context: &im_protocol::server::ConnectionContext,
) -> Option<AuthSessionScope> {
    if !context.message_envelope_v2() {
        return None;
    }
    Some(AuthSessionScope {
        tenant_id: Uuid::parse_str(context.tenant_id.as_deref()?).ok()?,
        app_id: context.app_id?,
        user_id: context.user_id?,
        device_id: context.device_id,
        protocol_session_id: context.session_id,
        auth_session_id: Uuid::parse_str(context.auth_session_id.as_deref()?).ok()?,
    })
}

/// Convert only the gateway-verified RPC identity into a durable auth scope.
/// Missing or malformed fields fail closed instead of falling back to defaults.
pub fn auth_session_scope_from_context(context: &RpcContext) -> ProtocolResult<AuthSessionScope> {
    let tenant_id = context
        .tenant_id()
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| ProtocolError::RpcError {
            code: 401,
            message: "AUTH_SESSION_TENANT_REQUIRED".to_string(),
        })?;
    let auth_session_id = context
        .auth_session_id()
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| ProtocolError::RpcError {
            code: 401,
            message: "AUTH_SESSION_ID_REQUIRED".to_string(),
        })?;
    let app_id = context.app_id().ok_or_else(|| ProtocolError::RpcError {
        code: 401,
        message: "AUTH_SESSION_APP_REQUIRED".to_string(),
    })?;
    let user_id = context.user_id().ok_or_else(|| ProtocolError::RpcError {
        code: 401,
        message: "AUTH_SESSION_USER_REQUIRED".to_string(),
    })?;
    let device_id = context.device_id();
    let protocol_session_id = context.session_id();
    if app_id <= 0 || user_id <= 0 || device_id <= 0 || protocol_session_id <= 0 {
        return Err(ProtocolError::RpcError {
            code: 401,
            message: "AUTH_SESSION_SCOPE_INVALID".to_string(),
        });
    }
    Ok(AuthSessionScope {
        tenant_id,
        app_id,
        user_id,
        device_id,
        protocol_session_id,
        auth_session_id,
    })
}
