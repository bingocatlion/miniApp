//! Shared Repository-to-RPC error mapping for account-adjacent RPC handlers.
//!
//! The catalogued account report methods are intentionally registered by the
//! unsupported fallback until their complete six-backend moderation workflow
//! exists. Secret Chat reporting reuses this mapping for its internal errors.

use im_protocol::error::ProtocolError;

use crate::repository::RepositoryError;

/// Preserve repository failure semantics at the RPC boundary.
pub(crate) fn map_repository_error(error: RepositoryError) -> ProtocolError {
    match error {
        RepositoryError::NotFound(message) => ProtocolError::RpcError { code: 404, message },
        RepositoryError::Validation(message) => ProtocolError::RpcError { code: 400, message },
        RepositoryError::AlreadyExists(message) => ProtocolError::RpcError { code: 409, message },
        RepositoryError::Configuration(message) => ProtocolError::RpcError { code: 503, message },
        other => ProtocolError::InternalError(other.to_string()),
    }
}
