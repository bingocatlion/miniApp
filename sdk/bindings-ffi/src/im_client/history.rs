//! Native history records and their canonical Wire2 representation.

use crate::{error::FfiResult, SdkError};
use im_protocol::protocol::{
    message_content, message_envelope, ConversationRef, MessagesGetHistoryRequest,
    MessagesGetHistoryResponse, StoredMessage,
};
use once_cell::sync::OnceCell;
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor};

/// History position limits for one private conversation.
pub struct ImHistoryQuery {
    /// Reads older messages, excluding this sequence.
    pub before_conv_seq: Option<i64>,
    /// Reads newer messages, excluding this sequence.
    pub after_conv_seq: Option<i64>,
    /// Reads a page around this sequence.
    pub around_conv_seq: Option<i64>,
    /// Maximum number of items. Zero selects the service default of 50.
    pub limit: i32,
}

impl ImHistoryQuery {
    /// Converts the optional anchor into Wire2's zero sentinel for absent positions.
    pub(super) fn into_request(
        self,
        conversation: ConversationRef,
    ) -> FfiResult<MessagesGetHistoryRequest> {
        let anchors = [
            self.before_conv_seq,
            self.after_conv_seq,
            self.around_conv_seq,
        ];
        if anchors.iter().flatten().count() > 1
            || anchors.into_iter().flatten().any(|seq| seq <= 0)
            || self.limit < 0
        {
            return Err(SdkError::invalid_input());
        }
        Ok(MessagesGetHistoryRequest {
            conversation: Some(conversation),
            before_conv_seq: self.before_conv_seq.unwrap_or(0),
            after_conv_seq: self.after_conv_seq.unwrap_or(0),
            around_conv_seq: self.around_conv_seq.unwrap_or(0),
            limit: self.limit,
            ..Default::default()
        })
    }
}

/// A verified PLAIN message with native 64-bit fields and its full ProtoJSON record.
#[derive(Debug)]
pub struct ImHistoryMessage {
    pub conv_seq: i64,
    pub author_user_id: i64,
    pub random_id: i64,
    pub sent_at_ms: i64,
    pub outgoing: bool,
    /// Current text, including edits. Other content remains available in `message_json`.
    pub text: Option<String>,
    /// ProtoJSON for Wire2 `StoredMessage`, including content and annotations.
    pub message_json: String,
}

/// A history page sorted from the latest sequence to the earliest.
#[derive(Debug)]
pub struct ImHistoryPage {
    pub messages: Vec<ImHistoryMessage>,
    pub top_conv_seq: i64,
    pub e2ee_from_conv_seq: i64,
}

impl TryFrom<MessagesGetHistoryResponse> for ImHistoryPage {
    type Error = SdkError;

    /// Keeps the server head and message positions at full width.
    fn try_from(page: MessagesGetHistoryResponse) -> FfiResult<Self> {
        Ok(Self {
            messages: page
                .messages
                .into_iter()
                .map(project)
                .collect::<FfiResult<_>>()?,
            top_conv_seq: page.top_conv_seq,
            e2ee_from_conv_seq: page.e2ee_from_conv_seq,
        })
    }
}

/// Keeps all PLAIN content and extracts text for chat clients that render it directly.
fn project(message: StoredMessage) -> FfiResult<ImHistoryMessage> {
    let key = message
        .key
        .as_ref()
        .ok_or_else(SdkError::serialization_error)?;
    let Some(message_envelope::Payload::Plain(content)) = message
        .envelope
        .as_ref()
        .and_then(|envelope| envelope.payload.as_ref())
    else {
        return Err(SdkError::serialization_error());
    };
    let effective = message
        .annotations
        .as_ref()
        .and_then(|annotations| annotations.edited_content.as_ref())
        .unwrap_or(content);
    let text = match effective.kind.as_ref() {
        Some(message_content::Kind::Text(text)) => Some(text.text.clone()),
        _ => None,
    };
    Ok(ImHistoryMessage {
        conv_seq: key.conv_seq,
        author_user_id: key.author_user_id,
        random_id: key.random_id,
        sent_at_ms: message.date_ms,
        outgoing: message.out,
        text,
        message_json: stored_message_json(&message)?,
    })
}

/// Uses the protocol descriptor so nested 64-bit numbers use ProtoJSON strings.
fn stored_message_json(message: &StoredMessage) -> FfiResult<String> {
    static DESCRIPTOR: OnceCell<MessageDescriptor> = OnceCell::new();
    let descriptor = DESCRIPTOR.get_or_try_init(|| {
        DescriptorPool::decode(im_protocol::PROTOCOL_REFLECTION_DESCRIPTOR_SET)
            .map_err(|_| SdkError::serialization_error())?
            .get_message_by_name("im.protocol.StoredMessage")
            .ok_or_else(SdkError::serialization_error)
    })?;
    let mut dynamic = DynamicMessage::new(descriptor.clone());
    dynamic
        .transcode_from(message)
        .map_err(|_| SdkError::serialization_error())?;
    serde_json::to_string(&dynamic).map_err(|_| SdkError::serialization_error())
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{
        MessageAnnotations, MessageContent, MessageEnvelope, MessageKey, TextContent,
    };

    /// Keeps edited display text and the exact sequence in both native and ProtoJSON results.
    #[test]
    fn projects_edited_messages_without_narrowing_wire_positions() {
        let text = |value: &str| MessageContent {
            kind: Some(message_content::Kind::Text(TextContent {
                text: value.into(),
                ..Default::default()
            })),
            ..Default::default()
        };
        let sequence = (1_i64 << 53) + 1;
        let projected = project(StoredMessage {
            key: Some(MessageKey {
                conv_seq: sequence,
                random_id: i64::MIN,
                ..Default::default()
            }),
            envelope: Some(MessageEnvelope {
                payload: Some(message_envelope::Payload::Plain(text("original"))),
                ..Default::default()
            }),
            annotations: Some(MessageAnnotations {
                edited_content: Some(text("edited")),
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
        let record: serde_json::Value = serde_json::from_str(&projected.message_json).unwrap();
        assert_eq!(projected.text.as_deref(), Some("edited"));
        assert_eq!(projected.conv_seq, sequence);
        assert_eq!(projected.random_id, i64::MIN);
        assert_eq!(record["key"]["convSeq"], sequence.to_string());
        assert_eq!(record["key"]["randomId"], i64::MIN.to_string());
        assert_eq!(record["envelope"]["plain"]["text"]["text"], "original");
        assert_eq!(
            record["annotations"]["editedContent"]["text"]["text"],
            "edited"
        );
    }
}
