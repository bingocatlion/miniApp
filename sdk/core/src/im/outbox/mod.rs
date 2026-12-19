//! Durable Wire2 PLAIN message dispatch and platform storage.

use std::time::Duration;

use im_protocol::protocol::{message_envelope, MessageEnvelope, MessagesSendRequest, SendResult};
use prost::Message;
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use uuid::Uuid;

use super::encryption_disabled;
use crate::{
    errors::SdkError as ImError, group_channel_session::AccountSession, SdkError, SdkResult,
};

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

/// Builds a durable PLAIN submission containing a verified standalone file reference.
pub fn plain_attachment_envelope(
    conversation: im_protocol::protocol::ConversationRef,
    file_id: Uuid,
    kind: im_protocol::protocol::MediaType,
    caption: String,
) -> SdkResult<MessageEnvelope> {
    use im_protocol::protocol::{
        message_content, FileRef, MediaContent, MediaType, MessageContent,
    };

    if file_id.is_nil()
        || !matches!(
            kind,
            MediaType::Photo | MediaType::Audio | MediaType::Video | MediaType::File
        )
        || caption.chars().take(1025).count() > 1024
    {
        return Err(SdkError::InvalidInput("invalid attachment message".into()));
    }
    Ok(MessageEnvelope {
        version: 1,
        conversation: Some(conversation),
        payload: Some(message_envelope::Payload::Plain(MessageContent {
            kind: Some(message_content::Kind::Media(MediaContent {
                r#type: kind as i32,
                caption,
                file: Some(FileRef {
                    file_id: file_id.to_string(),
                    ..Default::default()
                }),
                ..Default::default()
            })),
            ..Default::default()
        })),
        ..Default::default()
    })
}

/// Encodes a committed source key as a durable forward intent for server-side resolution.
pub fn plain_forward_envelope(
    conversation: im_protocol::protocol::ConversationRef,
    from: im_protocol::protocol::ConversationRef,
    source: im_protocol::protocol::MessageKey,
    drop_author: bool,
    drop_caption: bool,
) -> SdkResult<MessageEnvelope> {
    use im_protocol::protocol::{message_content, ForwardContent, MessageContent};
    if source.conv_seq <= 0 || source.author_user_id <= 0 || source.random_id == 0 {
        return Err(SdkError::InvalidInput(
            "forward requires a committed message key".into(),
        ));
    }
    Ok(MessageEnvelope {
        version: 1,
        conversation: Some(conversation),
        payload: Some(message_envelope::Payload::Plain(MessageContent {
            kind: Some(message_content::Kind::Forward(ForwardContent {
                from: Some(from),
                source: Some(source),
                drop_author,
                drop_caption,
            })),
            ..Default::default()
        })),
        ..Default::default()
    })
}

/// Builds the canonical PLAIN text envelope for the authenticated sender.
pub(super) fn plain_text_envelope(
    conversation: &str,
    user_id: i64,
    text: String,
) -> SdkResult<MessageEnvelope> {
    text_envelope(super::private_conversation(conversation, user_id)?, text)
}

/// Builds the same bounded PLAIN text body for a normal send or a reply.
fn text_envelope(
    conversation: im_protocol::protocol::ConversationRef,
    text: String,
) -> SdkResult<MessageEnvelope> {
    use im_protocol::protocol::{message_content, MessageContent, TextContent};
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

/// Builds a durable edit of a committed canonical text message.
pub fn plain_text_edit_envelope(
    conversation: im_protocol::protocol::ConversationRef,
    user_id: i64,
    target: im_protocol::protocol::MessageKey,
    text: String,
) -> SdkResult<MessageEnvelope> {
    use im_protocol::protocol::{
        message_content, EditContent, MessageContent, MessageRelation, RelationKind, TextContent,
    };

    if !authored_target(&conversation, user_id, &target) {
        return Err(SdkError::InvalidInput(
            "edit requires an authored, committed message key".into(),
        ));
    }
    if text.trim().is_empty() || text.chars().take(4_097).count() > 4_096 {
        return Err(SdkError::InvalidInput(
            "message text must contain 1 to 4096 characters".into(),
        ));
    }
    Ok(MessageEnvelope {
        version: 1,
        conversation: Some(conversation),
        relation: Some(MessageRelation {
            kind: RelationKind::Edit as i32,
            target: Some(target),
        }),
        payload: Some(message_envelope::Payload::Plain(MessageContent {
            kind: Some(message_content::Kind::Edit(Box::new(EditContent {
                content: Some(Box::new(MessageContent {
                    kind: Some(message_content::Kind::Text(TextContent {
                        text,
                        ..Default::default()
                    })),
                    ..Default::default()
                })),
            }))),
            ..Default::default()
        })),
        ..Default::default()
    })
}

/// Builds a durable withdrawal of a committed authored message.
pub fn plain_retraction_envelope(
    conversation: im_protocol::protocol::ConversationRef,
    user_id: i64,
    target: im_protocol::protocol::MessageKey,
) -> SdkResult<MessageEnvelope> {
    use im_protocol::protocol::{
        message_content, DeleteContent, MessageContent, MessageRelation, RelationKind,
    };

    if !authored_target(&conversation, user_id, &target) {
        return Err(SdkError::InvalidInput(
            "retraction requires an authored, committed message key".into(),
        ));
    }
    Ok(MessageEnvelope {
        version: 1,
        conversation: Some(conversation),
        relation: Some(MessageRelation {
            kind: RelationKind::Delete as i32,
            target: Some(target),
        }),
        payload: Some(message_envelope::Payload::Plain(MessageContent {
            kind: Some(message_content::Kind::Delete(DeleteContent {})),
            ..Default::default()
        })),
        ..Default::default()
    })
}

/// Validates the exact authored key and the supported conversation shape before queuing.
fn authored_target(
    conversation: &im_protocol::protocol::ConversationRef,
    user_id: i64,
    target: &im_protocol::protocol::MessageKey,
) -> bool {
    target.author_user_id == user_id && visible_target_shape(conversation, user_id, target)
}

/// Verifies the complete key before the service enforces current history access.
fn visible_target_shape(
    conversation: &im_protocol::protocol::ConversationRef,
    user_id: i64,
    target: &im_protocol::protocol::MessageKey,
) -> bool {
    use im_protocol::protocol::ConversationKind;

    if user_id <= 0 || target.author_user_id <= 0 || target.conv_seq <= 0 || target.random_id == 0 {
        return false;
    }
    match ConversationKind::try_from(conversation.kind) {
        Ok(ConversationKind::Dm) => {
            conversation.id == 0
                && conversation.user_lo > 0
                && conversation.user_lo <= conversation.user_hi
                && [conversation.user_lo, conversation.user_hi].contains(&user_id)
                && [conversation.user_lo, conversation.user_hi].contains(&target.author_user_id)
        }
        Ok(ConversationKind::Chat) => {
            conversation.id > 0 && conversation.user_lo == 0 && conversation.user_hi == 0
        }
        _ => false,
    }
}

/// Builds a durable add or remove intent for a visible committed message.
pub fn plain_reaction_envelope(
    conversation: im_protocol::protocol::ConversationRef,
    user_id: i64,
    target: im_protocol::protocol::MessageKey,
    emoji: String,
    remove: bool,
) -> SdkResult<MessageEnvelope> {
    use im_protocol::protocol::{
        message_content, MessageContent, MessageRelation, ReactionContent, RelationKind,
    };

    if !visible_target_shape(&conversation, user_id, &target)
        || !im_protocol::wire2::reactions::supports_emoji(&emoji)
    {
        return Err(SdkError::InvalidInput(
            "invalid reaction target or emoji".into(),
        ));
    }
    Ok(MessageEnvelope {
        version: 1,
        conversation: Some(conversation),
        relation: Some(MessageRelation {
            kind: RelationKind::Reaction as i32,
            target: Some(target),
        }),
        payload: Some(message_envelope::Payload::Plain(MessageContent {
            kind: Some(message_content::Kind::Reaction(ReactionContent {
                emoji,
                remove,
            })),
            ..Default::default()
        })),
        ..Default::default()
    })
}

#[cfg(test)]
mod reply_tests {
    use super::*;
    use im_protocol::protocol::RelationKind;

    /// Persists the explicit selection state and never narrows a peer's target key.
    #[test]
    fn should_preserve_an_incoming_reaction_intent_in_the_durable_outbox() {
        use im_protocol::protocol::{
            message_content, ConversationKind, ConversationRef, MessageKey,
        };
        let actor = 9_007_199_254_740_993;
        let peer = actor + 1;
        let target = MessageKey {
            conv_seq: actor + 5,
            author_user_id: peer,
            random_id: -actor,
        };
        let conversation = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: actor,
            user_hi: peer,
            ..Default::default()
        };
        let id = Uuid::parse_str("018f9bea-39c8-7c3a-b27a-e11388c4db65").unwrap();
        let build = |key, emoji: &str, remove| {
            plain_reaction_envelope(conversation.clone(), actor, key, emoji.into(), remove)
        };

        let added = Submission::new(id, build(target.clone(), "👍", false).unwrap()).unwrap();

        let replay = Submission::new(id, build(target.clone(), "👍", false).unwrap()).unwrap();
        let removed = Submission::new(id, build(target.clone(), "👍", true).unwrap()).unwrap();
        assert_eq!(added.envelope, replay.envelope);
        assert_eq!(added.random_id, removed.random_id);
        assert_ne!(added.fingerprint, removed.fingerprint);
        let envelope = MessageEnvelope::decode(removed.envelope.as_slice()).unwrap();
        assert_eq!(
            envelope.relation.as_ref().unwrap().target,
            Some(target.clone())
        );
        assert_eq!(
            envelope.relation.as_ref().unwrap().kind,
            RelationKind::Reaction as i32
        );
        assert!(
            matches!(envelope.payload, Some(message_envelope::Payload::Plain(content))
            if matches!(&content.kind, Some(message_content::Kind::Reaction(reaction)) if reaction.emoji == "👍" && reaction.remove))
        );
        assert!(build(
            MessageKey {
                author_user_id: peer + 1,
                ..target.clone()
            },
            "👍",
            true
        )
        .is_err());
        assert!(build(target, "arbitrary text", false).is_err());
    }

    /// Confirms that a durable withdrawal includes only exact coordinates and a stable operation.
    #[test]
    fn should_preserve_a_retraction_intent_in_the_durable_outbox() {
        use im_protocol::protocol::{
            message_content, ConversationKind, ConversationRef, MessageKey,
        };

        let author = 9_007_199_254_740_993;
        let key = MessageKey {
            conv_seq: author + 5,
            author_user_id: author,
            random_id: -author,
        };
        let id = Uuid::parse_str("018f9bea-39c8-7c3a-b27a-e11388c4db65").unwrap();
        let dm = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: author,
            user_hi: author + 1,
            ..Default::default()
        };
        let chat = ConversationRef {
            kind: ConversationKind::Chat as i32,
            id: author + 7,
            ..Default::default()
        };
        for conversation in [dm.clone(), chat] {
            let build = |target| plain_retraction_envelope(conversation.clone(), author, target);
            let first = Submission::new(id, build(key.clone()).unwrap()).unwrap();
            let retry = Submission::new(id, build(key.clone()).unwrap()).unwrap();
            let different = Submission::new(
                id,
                build(MessageKey {
                    conv_seq: key.conv_seq + 1,
                    ..key.clone()
                })
                .unwrap(),
            )
            .unwrap();
            let envelope = MessageEnvelope::decode(first.envelope.as_slice()).unwrap();
            assert_eq!(envelope.conversation.as_ref(), Some(&conversation));
            let relation = envelope.relation.unwrap();
            assert_eq!(relation.kind, RelationKind::Delete as i32);
            assert_eq!(relation.target, Some(key.clone()));
            assert!(
                matches!(envelope.payload, Some(message_envelope::Payload::Plain(ref content))
                if matches!(content.kind, Some(message_content::Kind::Delete(_)))
                && *content == im_protocol::protocol::MessageContent { kind: content.kind.clone(), ..Default::default() })
            );
            assert_eq!(first.envelope, retry.envelope);
            assert_eq!(first.random_id, different.random_id);
            assert_ne!(first.fingerprint, different.fingerprint);
            assert!(build(MessageKey {
                author_user_id: author + 1,
                ..key.clone()
            })
            .is_err());
            assert!(build(MessageKey {
                random_id: 0,
                ..key.clone()
            })
            .is_err());
        }
        assert!(plain_retraction_envelope(dm, author + 2, key).is_err());
    }

    /// Confirms that the persisted edit keeps full-width coordinates and deduplicates only matching intent.
    #[test]
    fn should_preserve_the_authored_text_edit_in_the_durable_outbox() {
        use im_protocol::protocol::{
            message_content, ConversationKind, ConversationRef, MessageKey,
        };

        let owner = 9_007_199_254_740_993;
        let target = MessageKey {
            conv_seq: owner + 8,
            author_user_id: owner,
            random_id: -owner - 2,
        };
        let client_id = Uuid::parse_str("018f9bea-39c8-7c3a-b27a-e11388c4db65").unwrap();
        let private = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: owner,
            user_hi: owner + 1,
            ..Default::default()
        };
        let group = ConversationRef {
            kind: ConversationKind::Chat as i32,
            id: owner + 3,
            ..Default::default()
        };
        for conversation in [private.clone(), group] {
            let intent = |text: &str| {
                plain_text_edit_envelope(conversation.clone(), owner, target.clone(), text.into())
            };
            let first = Submission::new(client_id, intent("校正\\n原文").unwrap()).unwrap();
            let retry = Submission::new(client_id, intent("校正\\n原文").unwrap()).unwrap();
            let different = Submission::new(client_id, intent("再次校正").unwrap()).unwrap();
            let stored = MessageEnvelope::decode(first.envelope.as_slice()).unwrap();
            assert_eq!(stored.conversation.as_ref(), Some(&conversation));
            let relation = stored.relation.unwrap();
            assert_eq!(relation.kind, RelationKind::Edit as i32);
            assert_eq!(relation.target, Some(target.clone()));
            let Some(message_envelope::Payload::Plain(payload)) = stored.payload else {
                panic!("missing PLAIN body");
            };
            let Some(message_content::Kind::Edit(edit)) = payload.kind else {
                panic!("missing edit content");
            };
            assert!(
                matches!(edit.content.unwrap().kind, Some(message_content::Kind::Text(body)) if body.text == "校正\\n原文")
            );
            assert_ne!(stored.random_id, target.random_id);
            assert_eq!(first.envelope, retry.envelope);
            assert_eq!(first.random_id, different.random_id);
            assert_ne!(first.fingerprint, different.fingerprint);
            assert!(intent(" ").is_err());
            assert!(intent(&"字".repeat(4_097)).is_err());
        }
        assert!(plain_text_edit_envelope(
            private.clone(),
            owner + 1,
            target.clone(),
            "修改他人".into()
        )
        .is_err());
        let unrelated = ConversationRef {
            user_lo: 3,
            user_hi: 5,
            ..private
        };
        assert!(plain_text_edit_envelope(unrelated, owner, target, "跨会话修改".into()).is_err());
    }

    /// Confirms that retries retain the committed target and changed targets change idempotency.
    #[test]
    fn should_keep_a_full_width_reply_target_in_the_durable_submission() {
        let conversation = "dm:9007199254740993:9007199254740994";
        let owner = 9_007_199_254_740_993;
        let target = 9_007_199_254_741_001;
        let message = Uuid::parse_str("018f9bea-39c8-7c3a-b27a-e11388c4db65").unwrap();
        let reply = |sequence: &str| {
            plain_text_reply_envelope(conversation, owner, sequence, "你好，收到".into())
        };
        let first = Submission::new(message, reply(&target.to_string()).unwrap()).unwrap();
        let retry = Submission::new(message, reply(&target.to_string()).unwrap()).unwrap();
        let different =
            Submission::new(message, reply(&(target + 1).to_string()).unwrap()).unwrap();
        let wire = MessageEnvelope::decode(first.envelope.as_slice()).unwrap();
        let relation = wire.relation.expect("reply target in stored envelope");
        assert_eq!(relation.kind, RelationKind::Reply as i32);
        assert_eq!(relation.target.unwrap().conv_seq, target);
        assert_eq!(first.envelope, retry.envelope);
        assert_eq!(first.random_id, different.random_id);
        assert_ne!(first.fingerprint, different.fingerprint);
        for invalid in ["0", "-1", "01", "+1", "1.5", "9223372036854775808"] {
            assert!(matches!(
                reply(invalid),
                Err(SdkError {
                    diagnostic: crate::SdkErrorKind::InvalidInput(_),
                    ..
                })
            ));
        }
        assert!(plain_text_reply_envelope(conversation, owner - 1, "1", "跨会话".into()).is_err());
    }

    /// Preserves the canonical group and target position while keeping private account validation.
    #[test]
    fn should_prepare_a_reply_to_an_exact_committed_basic_group_position() {
        use im_protocol::protocol::{ConversationKind, ConversationRef, MessageKey};

        let group = "chat:9007199254740993";
        let author = 9_007_199_254_740_995;
        let sequence = 9_007_199_254_741_017;
        let client_id = Uuid::parse_str("018f9bea-39c8-7c3a-b27a-e11388c4db65").unwrap();
        let build = |conversation: &str, target: &str| {
            plain_text_reply_envelope(conversation, author, target, "群聊回复".into())
        };
        let target = sequence.to_string();

        let first = Submission::new(client_id, build(group, &target).unwrap()).unwrap();
        let retry = Submission::new(client_id, build(group, &target).unwrap()).unwrap();
        let different = Submission::new(
            client_id,
            build(group, &(sequence + 1).to_string()).unwrap(),
        )
        .unwrap();

        let wire = MessageEnvelope::decode(first.envelope.as_slice()).unwrap();
        assert_eq!(
            wire.conversation,
            Some(ConversationRef {
                kind: ConversationKind::Chat as i32,
                id: 9_007_199_254_740_993,
                ..Default::default()
            })
        );
        let relation = wire.relation.unwrap();
        assert_eq!(relation.kind, RelationKind::Reply as i32);
        assert_eq!(
            relation.target,
            Some(MessageKey {
                conv_seq: sequence,
                ..Default::default()
            })
        );
        assert_eq!(first.envelope, retry.envelope);
        assert_ne!(first.fingerprint, different.fingerprint);
        for invalid in [
            "chat:0",
            "chat:01",
            "chat:+1",
            "chat:9223372036854775808",
            "chat:1:2",
            "channel:1",
            "dm:41:42",
        ] {
            assert!(
                build(invalid, &target).is_err(),
                "unexpected conversation {invalid}"
            );
        }
    }
}

/// Builds a private or basic-group reply using a committed message position.
fn plain_text_reply_envelope(
    conversation: &str,
    user_id: i64,
    target_sequence: &str,
    text: String,
) -> SdkResult<MessageEnvelope> {
    use im_protocol::protocol::{MessageKey, MessageRelation, RelationKind};

    let target = target_sequence
        .parse::<i64>()
        .ok()
        .filter(|value| *value > 0 && value.to_string() == target_sequence)
        .ok_or_else(|| {
            SdkError::InvalidInput("reply target must be a committed decimal i64 sequence".into())
        })?;
    let mut envelope = text_envelope(super::plain_conversation(conversation, user_id)?, text)?;
    envelope.relation = Some(MessageRelation {
        kind: RelationKind::Reply as i32,
        // The gateway checks visibility and resolves the author and random ID in this conversation.
        target: Some(MessageKey {
            conv_seq: target,
            ..Default::default()
        }),
    });
    Ok(envelope)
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
    let reply_or_reaction = envelope.relation.as_ref().is_some_and(|relation| {
        use im_protocol::protocol::RelationKind;
        relation.kind == RelationKind::Reply as i32
            || relation.kind == RelationKind::Reaction as i32
    });
    let attachment = matches!(&envelope.payload,
        Some(message_envelope::Payload::Plain(content))
        if matches!(&content.kind, Some(im_protocol::protocol::message_content::Kind::Media(media)) if media.file.is_some())
    );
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
        Err(ImError {
            diagnostic:
                crate::SdkErrorKind::Api {
                    code: code @ (400 | 409 | 413 | 422),
                    ..
                },
            ..
        }) => Ok((None, Some(code))),
        Err(ImError {
            diagnostic:
                crate::SdkErrorKind::Api {
                    code: code @ (403 | 404),
                    ..
                },
            ..
        }) if reply_or_reaction || attachment => Ok((None, Some(code))),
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
    SdkError::api_failure(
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
