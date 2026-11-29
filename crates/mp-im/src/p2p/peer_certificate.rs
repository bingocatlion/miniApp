//! Platform proof interfaces for P2P registration and calling.

use async_trait::async_trait;
use im_protocol::{
    rpc_context::RpcContext, wire2::control::error_code, ProtocolError, ProtocolResult,
};

use super::peer::P2pPeerRecord;

#[cfg(feature = "postgres")]
pub mod postgres;

/// Authorizes access to peer registration and discovery in the gateway scope.
#[async_trait]
pub trait PeerRegistrationAuthority: Send + Sync {
    /// Checks the platform certificate and the signature bound to the endpoint ID.
    async fn authorize(
        &self,
        context: &RpcContext,
        peer: &P2pPeerRecord,
        certificate: &str,
        endpoint_signature: &[u8; 64],
    ) -> ProtocolResult<()>;

    /// Checks the current tenant policy before revealing peers in this app.
    async fn authorize_discovery(&self, context: &RpcContext, app_id: i64) -> ProtocolResult<()>;
}

/// Checks each exact IM device before its participation in a platform call.
#[async_trait]
pub trait P2pCallCertificateAuthority: Send + Sync {
    /// Verifies the stored certificate and queries the primary for its current F3 status.
    async fn authorize_device(
        &self,
        context: &RpcContext,
        app_id: i64,
        account_id: i64,
        device_id: i64,
    ) -> ProtocolResult<()>;
}

/// Reports any absent or invalid proof without echoing identity or endpoint data.
pub fn denied() -> ProtocolError {
    ProtocolError::RpcError {
        code: error_code::PERMISSION_DENIED,
        message: "PEER_CERTIFICATE_INVALID".into(),
    }
}

/// Reports a retryable dependency failure with a bounded diagnostic label.
pub fn unavailable(stage: &'static str) -> ProtocolError {
    tracing::warn!(stage, "peer certificate authority unavailable");
    ProtocolError::RpcError {
        code: error_code::UNAVAILABLE,
        message: "PEER_CERTIFICATE_UNAVAILABLE".into(),
    }
}
