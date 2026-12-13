//! PostgreSQL message envelope v2 runtime.

mod account_state;
pub mod activity;
pub mod attachment;
pub mod dialog_pin;
mod dialog_unread;
pub mod dialogs;
pub mod difference;
pub mod history;
pub mod inbox;
mod reactions;
pub mod read_receipt;
pub mod rpc;
pub mod send;
pub mod sync;

/// Delivers forward provenance in annotations so older PLAIN readers can consume the message body.
pub(super) fn project_forward_origin(message: &mut im_protocol::protocol::StoredMessage) {
    use im_protocol::protocol::message_envelope::Payload;
    if let Some(Payload::Plain(content)) = message
        .envelope
        .as_mut()
        .and_then(|value| value.payload.as_mut())
    {
        if let Some(origin) = content.origin.take().filter(|value| value.attested) {
            message
                .annotations
                .get_or_insert_with(Default::default)
                .forward_origin = Some(origin);
        }
    }
}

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
