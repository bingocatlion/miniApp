//! Protocol Error Types (Shared Module)
//!
//! This module provides error types that are shared across all features
//! (client, server, and shared components). All error types are available
//! regardless of which features are enabled.
//!
//! # Error Classification
//!
//! Errors are classified by their error codes:
//! - 1xxx: Update/PTS related errors
//! - 2xxx: Compression/Encoding errors
//! - 3xxx: Authentication errors
//! - 4xxx: RPC errors
//! - 5xxx: State/Message errors
//! - 6xxx: Codec/Frame errors
//! - 7xxx: Device authentication errors
//! - 9xxx: Internal errors

use thiserror::Error;

/// Protocol error types shared across all modules.
///
/// This enum covers all possible failure modes in the protocol library,
/// from encoding/decoding issues to authentication and RPC errors.
#[derive(Error, Debug, Clone)]
pub enum ProtocolError {
    #[error("Duplicate update ID: {0}")]
    DuplicateUpdate(i64),

    #[error("Invalid PTS sequence: expected {expected}, got {got}")]
    InvalidPtsSequence { expected: i64, got: i64 },

    #[error("PTS gap detected: from {from} to {to}, missing {missing_count} updates")]
    PtsGap {
        from: i64,
        to: i64,
        missing_count: i32,
    },

    #[error("Message container overflow: {0} messages exceeds max batch size")]
    ContainerOverflow(usize),

    #[error("Invalid constructor ID: {0}")]
    InvalidConstructorId(i32),

    #[error("Compression failed: {0}")]
    CompressionError(String),

    #[error("Decompression failed: {0}")]
    DecompressionError(String),

    #[error("Encoding failed: {0}")]
    EncodingError(String),

    #[error("Decoding failed: {0}")]
    DecodingError(String),

    #[error("Authentication failed: {0}")]
    AuthenticationFailed(String),

    #[error("Session expired")]
    SessionExpired,

    #[error("RPC timeout")]
    RpcTimeout,

    #[error("RPC error: {code} - {message}")]
    RpcError { code: i32, message: String },

    /// An RPC failure with public details carried separately on the wire.
    #[error("RPC error: {code} - {message}")]
    RpcErrorWithDetails {
        code: i32,
        message: String,
        details: String,
    },

    #[error("State manager error: {0}")]
    StateManagerError(String),

    #[error("Message not found: {0}")]
    MessageNotFound(i64),

    #[error("Invalid message format")]
    InvalidMessageFormat,

    #[error("Update processing failed: {0}")]
    UpdateProcessingError(String),

    #[error("Codec error: {0}")]
    CodecError(String),

    #[error("Frame too large: size {size}, max allowed {max_size}")]
    FrameTooLarge { size: usize, max_size: usize },

    #[error("Internal error: {0}")]
    InternalError(String),

    #[error("Device authentication handshake failed: {0}")]
    HandshakeFailed(String),

    #[error("Invalid device authentication state")]
    InvalidState,

    /// wire2 transport/security violation (frame, handshake, record or message layer).
    #[error("wire2 error: {0}")]
    Wire(crate::wire2::WireError),
}

impl From<crate::wire2::WireError> for ProtocolError {
    fn from(err: crate::wire2::WireError) -> Self {
        ProtocolError::Wire(err)
    }
}

pub type ProtocolResult<T> = Result<T, ProtocolError>;

impl ProtocolError {
    /// Returns the client-facing payload for the RPC error's details field.
    pub fn rpc_details(&self) -> &str {
        match self {
            Self::RpcErrorWithDetails { details, .. } => details,
            _ => "",
        }
    }

    pub fn is_recoverable(&self) -> bool {
        matches!(
            self,
            ProtocolError::PtsGap { .. }
                | ProtocolError::RpcTimeout
                | ProtocolError::SessionExpired
        )
    }

    pub fn error_code(&self) -> i32 {
        match self {
            ProtocolError::DuplicateUpdate(_) => 1001,
            ProtocolError::InvalidPtsSequence { .. } => 1002,
            ProtocolError::PtsGap { .. } => 1003,
            ProtocolError::ContainerOverflow(_) => 1004,
            ProtocolError::InvalidConstructorId(_) => 1005,
            ProtocolError::CompressionError(_) => 2001,
            ProtocolError::DecompressionError(_) => 2002,
            ProtocolError::EncodingError(_) => 2003,
            ProtocolError::DecodingError(_) => 2004,
            ProtocolError::AuthenticationFailed(_) => 3001,
            ProtocolError::SessionExpired => 3002,
            ProtocolError::RpcTimeout => 4001,
            ProtocolError::RpcError { code, .. }
            | ProtocolError::RpcErrorWithDetails { code, .. } => *code,
            ProtocolError::StateManagerError(_) => 5001,
            ProtocolError::MessageNotFound(_) => 5002,
            ProtocolError::InvalidMessageFormat => 5003,
            ProtocolError::UpdateProcessingError(_) => 5004,
            ProtocolError::CodecError(_) => 6001,
            ProtocolError::FrameTooLarge { .. } => 6002,
            ProtocolError::HandshakeFailed(_) => 7001,
            ProtocolError::InvalidState => 7002,
            ProtocolError::Wire(_) => 6003,
            ProtocolError::InternalError(_) => 9999,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_error_codes() {
        let err = ProtocolError::DuplicateUpdate(123);
        assert_eq!(err.error_code(), 1001);

        let err = ProtocolError::SessionExpired;
        assert_eq!(err.error_code(), 3002);
    }

    #[test]
    fn test_is_recoverable() {
        let err = ProtocolError::PtsGap {
            from: 0,
            to: 10,
            missing_count: 5,
        };
        assert!(err.is_recoverable());

        let err = ProtocolError::InvalidConstructorId(999);
        assert!(!err.is_recoverable());
    }
}
