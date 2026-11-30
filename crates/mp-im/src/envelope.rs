//! PostgreSQL message envelope v2 runtime.

pub mod activity;
pub mod dialogs;
pub mod difference;
pub mod history;
pub mod inbox;
pub mod read_receipt;
pub mod rpc;
pub mod send;
pub mod sync;

/// Storage failures surfaced by message envelope repositories.
#[derive(Debug, thiserror::Error)]
pub enum EnvelopeStorageError {
    /// A scope, cursor, or payload failed validation.
    #[error("Validation error: {0}")]
    Validation(String),
    /// Stored protobuf bytes could not be decoded.
    #[error("Serialization error: {0}")]
    Serialization(String),
    /// Stored state violated a repository invariant.
    #[error("Internal error: {0}")]
    Internal(String),
    /// A PostgreSQL operation failed.
    #[error(transparent)]
    Database(#[from] diesel::result::Error),
}
