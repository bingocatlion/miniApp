//! Durable Wire2 PLAIN message dispatch and platform storage.

use std::time::Duration;

use im_protocol::protocol::{message_envelope, MessageEnvelope, MessagesSendRequest, SendResult};
use prost::Message;
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use uuid::Uuid;

use super::encryption_disabled;
use crate::{group_channel_session::AccountSession, SdkError, SdkResult};

#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(not(target_arch = "wasm32"))]
mod native;

#[cfg(target_arch = "wasm32")]
pub use browser::BrowserImOutbox;
#[cfg(all(not(target_arch = "wasm32"), feature = "updates"))]
pub(super) use native::AppOutbox;
#[cfg(not(target_arch = "wasm32"))]
pub use native::NativeImOutbox;

/// Builds the canonical PLAIN text envelope for the authenticated sender.
#[cfg(any(feature = "updates", not(target_arch = "wasm32")))]
pub(super) fn plain_text_envelope(
    conversation: &str,
    user_id: i64,
    text: String,
) -> SdkResult<MessageEnvelope> {
    use im_protocol::protocol::{message_content, MessageContent, TextContent};

    let conversation = super::private_conversation(conversation, user_id)?;
    if text.trim().is_empty() || text.chars().take(4097).count() > 4096 {
        return Err(SdkError::InvalidInput(
            "message text must contain 1 to 4096 characters".into(),
        ));
    }
    Ok(MessageEnvelope {
        version: 1,
        conversation: Some(conversation),
        payload: Some(message_envelope::Payload::Plain(MessageContent {
            kind: Some(message_content::Kind::Text(TextContent {
                text,
                ..Default::default()
            })),
            ..Default::default()
        })),
        ..Default::default()
    })
}

/// Delivery state for a client message ID in the application outbox.
#[derive(Debug, PartialEq)]
pub enum AppOutboxStatus {
    /// The message is stored locally and awaiting a server receipt.
    Queued,
    /// The server committed the message and returned its sequence.
    Sent(SendResult),
    /// The gateway rejected the message permanently.
    Rejected {
        /// The gateway's error code.
        code: i32,
    },
}

/// Immutable Wire2 data and its local idempotency fingerprint.
struct Submission {
    random_id: i64,
    envelope: Vec<u8>,
    fingerprint: Vec<u8>,
}

impl Submission {
    /// Assigns the same Wire2 deduplication key on every submission of an application UUIDv7.
    fn new(id: Uuid, mut envelope: MessageEnvelope) -> SdkResult<Self> {
        validate_client_id(id)?;
        match envelope.payload.as_ref() {
            Some(message_envelope::Payload::Plain(_)) => {}
            Some(message_envelope::Payload::Sealed(_)) => return Err(encryption_disabled().into()),
            None => return Err(SdkError::InvalidInput("message payload is required".into())),
        }
        let digest = Sha256::digest(id.as_bytes());
        let bits = i64::from_be_bytes(digest[..8].try_into().expect("SHA-256 prefix"));
        let random_id = (bits & i64::MAX).max(1);
        envelope.random_id = random_id;
        let envelope = envelope.encode_to_vec();
        let fingerprint = Sha256::digest(&envelope).to_vec();
        Ok(Self {
            random_id,
            envelope,
            fingerprint,
        })
    }
}

/// Keeps the dispatch operation on the Wire2 reader's local async executor.
#[async_trait::async_trait(?Send)]
trait DispatchQueue {
    /// Advances the next entry if the gateway returned a final outcome.
    async fn send_next(&self, messages: &AccountSession) -> SdkResult<bool>;
}

/// Drains a durable queue and backs off when a submission is still uncertain.
async fn drive(queue: &impl DispatchQueue, wake: &Notify, messages: &AccountSession) {
    let mut delay = Duration::from_millis(500);
    loop {
        match queue.send_next(messages).await {
            Ok(true) => delay = Duration::from_millis(500),
            Ok(false) => {
                wake.notified().await;
                delay = Duration::from_millis(500);
            }
            Err(error) => {
                tracing::debug!(code = error.error_code(), "application IM queue will retry");
                crate::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(30));
            }
        }
    }
}

/// Sends the original bytes and resolves only a matching receipt or permanent rejection.
async fn send(
    messages: &AccountSession,
    random_id: i64,
    envelope: &[u8],
) -> SdkResult<(Option<Vec<u8>>, Option<i32>)> {
    let envelope = MessageEnvelope::decode(envelope).map_err(|_| unavailable())?;
    let response = messages
        .messages_send(MessagesSendRequest {
            envelopes: vec![envelope],
            ..Default::default()
        })
        .await;
    match response {
        Ok(response) => {
            let [result] = response.results.as_slice() else {
                return Err(unexpected_receipt());
            };
            if !result
                .key
                .as_ref()
                .is_some_and(|key| key.random_id == random_id && key.conv_seq > 0)
            {
                return Err(unexpected_receipt());
            }
            Ok((Some(result.encode_to_vec()), None))
        }
        Err(crate::SdkError {
            diagnostic:
                crate::SdkErrorKind::Api {
                    code: code @ (400 | 409 | 413 | 422),
                    ..
                },
            ..
        }) => Ok((None, Some(code))),
        Err(error) => Err(error.into()),
    }
}

/// Reconstitutes the delivery state from one atomic storage record.
fn status(receipt: Option<Vec<u8>>, rejection: Option<i32>) -> SdkResult<AppOutboxStatus> {
    match (receipt, rejection) {
        (Some(bytes), None) => SendResult::decode(bytes.as_slice())
            .map(AppOutboxStatus::Sent)
            .map_err(|_| unavailable()),
        (None, Some(code)) => Ok(AppOutboxStatus::Rejected { code }),
        (None, None) => Ok(AppOutboxStatus::Queued),
        (Some(_), Some(_)) => Err(unavailable()),
    }
}

/// Rejects transport IDs and unversioned identifiers at the application boundary.
fn validate_client_id(id: Uuid) -> SdkResult<()> {
    if id.get_version_num() != 7 || id.get_variant() != uuid::Variant::RFC4122 {
        return Err(SdkError::InvalidInput(
            "client message ID must be a UUIDv7".into(),
        ));
    }
    Ok(())
}

/// Reports a repeated application message ID whose canonical payload changed.
fn conflict() -> SdkError {
    crate::SdkError::api_failure(
        409,
        "client message ID already used with different content".into(),
    )
}

/// Reports malformed success replies as uncertain sends so the original key stays queued.
fn unexpected_receipt() -> SdkError {
    SdkError::NetworkError("application IM send receipt did not match the queued message".into())
}

/// Reports outbox storage failures with a stable SDK category.
fn unavailable() -> SdkError {
    SdkError::StorageError("application IM outbox storage is unavailable".into())
}

/// Hashes explicit field boundaries for a stable filesystem or browser storage key.
fn hash_parts(parts: &[&str]) -> String {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part.as_bytes());
    }
    hex::encode(digest.finalize())
}
