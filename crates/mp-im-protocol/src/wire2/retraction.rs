//! Canonical PLAIN message withdrawal preserves identity while replacing the delivered body.

use crate::protocol::{
    message_content, message_envelope, MessageAnnotations, MessageContent, MessageEnvelope,
    StoredMessage, TextContent,
};

/// Builds the content-free projection used for a withdrawn row and its update.
pub fn withdrawn_envelope(original: &MessageEnvelope) -> MessageEnvelope {
    MessageEnvelope {
        version: original.version,
        conversation: original.conversation.clone(),
        random_id: original.random_id,
        sender_user_id: original.sender_user_id,
        sender_device_id: original.sender_device_id,
        sender_kind: original.sender_kind,
        payload: Some(message_envelope::Payload::Plain(MessageContent {
            kind: Some(message_content::Kind::Text(TextContent {
                text: "消息已撤回".into(),
                ..Default::default()
            })),
            noforwards: true,
            ..Default::default()
        })),
        ..Default::default()
    }
}

/// Accepts the terminal marker only with the exact neutral projection and a later sequence.
pub fn withdrawal_position(message: &StoredMessage) -> Option<i64> {
    let annotations = message.annotations.as_ref()?;
    let position = annotations.retracted_at_conv_seq;
    let envelope = message.envelope.as_ref()?;
    let key = message.key.as_ref()?;
    (key.conv_seq > 0
        && position > key.conv_seq
        && !message.mentioned
        && *annotations
            == MessageAnnotations {
                retracted_at_conv_seq: position,
                ..Default::default()
            }
        && *envelope == withdrawn_envelope(envelope))
    .then_some(position)
}
