//! JavaScript history contract for canonical Wire2 messages.

use super::{map_core_error, to_js_sdk_error};
use im_protocol::protocol::{
    message_envelope, messages_affected_messages, ConversationKind, ConversationRef,
    MessageContent, MessageKey, MessagesGetHistoryRequest, MessagesGetHistoryResponse,
    MessagesReadHistoryRequest, MessagesReadHistoryResponse, RelationKind, SenderKind,
    StoredMessage,
};
use once_cell::sync::OnceCell;
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor};
use serde::Deserialize;
use serde_json::{json, Value};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(typescript_custom_section)]
const HISTORY_TYPES: &str = include_str!("../../types/wire2-history.d.ts");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryQuery {
    before: Option<String>,
    after: Option<String>,
    around: Option<String>,
    limit: i32,
}

/// Parses a positive decimal value without converting through JavaScript Number.
fn position(raw: &str) -> Result<i64, JsValue> {
    raw.parse::<i64>()
        .ok()
        .filter(|value| *value > 0 && value.to_string() == raw)
        .ok_or_else(|| {
            to_js_sdk_error(
                "InvalidInput",
                "positions require positive decimal i64 strings",
            )
        })
}

/// Resolves the canonical private conversation string used by history reads and receipts.
pub(super) fn private_conversation(conversation: &str) -> Result<ConversationRef, JsValue> {
    let mut parts = conversation.split(':');
    let (Some("dm"), Some(low), Some(high), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(to_js_sdk_error(
            "InvalidInput",
            "conversation must use dm:<low>:<high>",
        ));
    };
    let user_lo = position(low)?;
    let user_hi = position(high)?;
    if user_lo > user_hi {
        return Err(to_js_sdk_error(
            "InvalidInput",
            "DM user IDs must be sorted",
        ));
    }
    Ok(ConversationRef {
        kind: ConversationKind::Dm as i32,
        user_lo,
        user_hi,
        id: 0,
    })
}

/// Decodes the Web query into the matching private Wire2 coordinates.
pub(crate) fn request(
    conversation: &str,
    query: JsValue,
) -> Result<MessagesGetHistoryRequest, JsValue> {
    let conversation = private_conversation(conversation)?;
    let query: HistoryQuery = serde_wasm_bindgen::from_value(query).map_err(|error| {
        to_js_sdk_error(
            "InvalidInput",
            format!("invalid Wire2 history query: {error}"),
        )
    })?;
    let anchors = [
        query.before.as_deref(),
        query.after.as_deref(),
        query.around.as_deref(),
    ];
    if query.limit < 0 || anchors.iter().flatten().count() > 1 {
        return Err(to_js_sdk_error(
            "InvalidInput",
            "use one history position and a non-negative limit",
        ));
    }
    Ok(MessagesGetHistoryRequest {
        conversation: Some(conversation),
        before_conv_seq: anchors[0].map(position).transpose()?.unwrap_or(0),
        after_conv_seq: anchors[1].map(position).transpose()?.unwrap_or(0),
        around_conv_seq: anchors[2].map(position).transpose()?.unwrap_or(0),
        limit: query.limit,
        ..Default::default()
    })
}

/// Builds a canonical receipt request without narrowing its PLAIN position.
pub(super) fn read_request(
    conversation: &str,
    max_conv_seq: &str,
) -> Result<MessagesReadHistoryRequest, JsValue> {
    Ok(MessagesReadHistoryRequest {
        conversation: Some(private_conversation(conversation)?),
        max_conv_seq: position(max_conv_seq)?,
        ..Default::default()
    })
}

/// Encodes the receipt's full-width account PTS as a decimal JavaScript string.
pub(super) fn read_response(response: MessagesReadHistoryResponse) -> Result<JsValue, JsValue> {
    let receipt = response.result.and_then(|result| result.kind);
    match receipt {
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(receipt))
            if receipt.pts >= 0
                && matches!(receipt.pts_count, 0 | 1)
                && (receipt.pts_count == 0 || receipt.pts > 0) =>
        {
            js_sys::JSON::parse(
                &json!({
                    "pts": receipt.pts.to_string(),
                    "ptsCount": receipt.pts_count,
                })
                .to_string(),
            )
        }
        _ => Err(to_js_sdk_error(
            "SerializationError",
            "invalid Wire2 read history receipt",
        )),
    }
}

/// Uses the built protocol schema so all nested 64-bit fields follow ProtoJSON as well.
fn proto_json(content: &MessageContent) -> Result<Value, String> {
    static CONTENT_DESCRIPTOR: OnceCell<MessageDescriptor> = OnceCell::new();
    let descriptor = CONTENT_DESCRIPTOR.get_or_try_init(|| {
        DescriptorPool::decode(im_protocol::PROTOCOL_REFLECTION_DESCRIPTOR_SET)
            .map_err(|error| error.to_string())?
            .get_message_by_name("im.protocol.MessageContent")
            .ok_or_else(|| "missing MessageContent descriptor".to_string())
    })?;
    let mut dynamic = DynamicMessage::new(descriptor.clone());
    dynamic
        .transcode_from(content)
        .map_err(|error| error.to_string())?;
    serde_json::to_value(dynamic).map_err(|error| error.to_string())
}

/// Keeps author and random IDs precise, including negative random IDs.
fn message_ref(conversation: &str, key: &MessageKey) -> Value {
    json!({
        "conversation": conversation,
        "authorUserId": key.author_user_id.to_string(),
        "randomId": key.random_id.to_string(),
    })
}

/// Projects a verified PLAIN message into the Web history view.
fn message_json(conversation: &str, message: &StoredMessage) -> Result<Value, String> {
    let key = message.key.as_ref().ok_or("missing message key")?;
    let envelope = message.envelope.as_ref().ok_or("missing PLAIN envelope")?;
    let sender_kind = match SenderKind::try_from(envelope.sender_kind) {
        Ok(SenderKind::Human) => "human",
        Ok(SenderKind::Bot) => "bot",
        Ok(SenderKind::System) => "system",
        _ => return Err("unknown history sender kind".into()),
    };
    let Some(message_envelope::Payload::Plain(body)) = envelope.payload.as_ref() else {
        return Err("missing PLAIN content".into());
    };
    let edited = message
        .annotations
        .as_ref()
        .and_then(|annotations| annotations.edited_content.as_ref());
    let body = edited.unwrap_or(body);
    let content = proto_json(body)?;
    let reactions: Vec<_> = message
        .annotations
        .iter()
        .flat_map(|annotations| &annotations.reactions)
        .map(|reaction| {
            json!({
                "emoji": reaction.emoji,
                "count": reaction.count,
                "mine": reaction.chosen,
                "userIds": reaction.recent_user_ids.iter().map(i64::to_string).collect::<Vec<_>>(),
            })
        })
        .collect();
    let mut projected = json!({
        "ref": message_ref(conversation, key),
        "convSeq": key.conv_seq.to_string(),
        "policy": "plain",
        "sender": { "userId": envelope.sender_user_id.to_string(), "deviceId": envelope.sender_device_id.to_string(), "kind": sender_kind },
        "out": message.out,
        "timestampMs": message.date_ms,
        "receivedAtMs": message.date_ms,
        "order": format!("{:019}", key.conv_seq),
        "edited": edited.is_some(),
        "reactions": reactions,
        "flags": {},
    });
    if let Some(annotations) = message
        .annotations
        .as_ref()
        .filter(|value| value.reply_count > 0)
    {
        projected["replyCount"] = json!(annotations.reply_count);
    }
    if let Some(relation) = envelope
        .relation
        .as_ref()
        .filter(|relation| relation.kind == RelationKind::Reply as i32)
    {
        if let Some(target) = relation.target.as_ref() {
            projected["replyTo"] = message_ref(conversation, target);
        }
    }
    if let Some(quote) = body.reply_quote.as_ref() {
        projected["replyQuote"] = json!({ "text": quote.text, "offset": quote.offset });
    }
    projected["content"] = content;
    Ok(projected)
}

/// Returns plain JavaScript objects with exact opaque cursor strings.
pub(crate) fn response(
    conversation: &str,
    page: MessagesGetHistoryResponse,
) -> Result<JsValue, JsValue> {
    let messages = page
        .messages
        .iter()
        .map(|message| message_json(conversation, message))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| to_js_sdk_error("SerializationError", error))?;
    let page = json!({
        "messages": messages,
        "topConvSeq": page.top_conv_seq.to_string(),
        "e2eeFromConvSeq": page.e2ee_from_conv_seq.to_string(),
    });
    js_sys::JSON::parse(&page.to_string())
}

/// Maps canonical validation and readiness failures to stable JavaScript error kinds.
pub(super) fn history_error(error: mp_sdk_core::errors::SdkError) -> JsValue {
    use mp_sdk_core::{SdkError, SdkErrorKind};
    match error {
        SdkError {
            diagnostic: SdkErrorKind::Config(message),
            ..
        } => to_js_sdk_error("NotReady", message),
        SdkError {
            diagnostic: SdkErrorKind::InvalidInput(message),
            ..
        } => to_js_sdk_error("InvalidInput", message),
        SdkError {
            diagnostic: SdkErrorKind::NotConnected(message),
            ..
        } => to_js_sdk_error("NotConnected", message),
        other => map_core_error(other),
    }
}

#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    use super::*;
    use im_protocol::protocol::{
        message_content, FileRef, MediaContent, MediaType, MessageEnvelope,
    };
    use wasm_bindgen_test::wasm_bindgen_test;

    /// Preserves nested 64-bit attachment fields when a history page crosses into JavaScript.
    #[wasm_bindgen_test]
    fn history_preserves_nested_attachment_protojson() {
        let sequence = (1_i64 << 53) + 1;
        let stored = StoredMessage {
            key: Some(MessageKey {
                conv_seq: sequence,
                author_user_id: 7,
                random_id: i64::MIN,
                ..Default::default()
            }),
            envelope: Some(MessageEnvelope {
                sender_user_id: 7,
                sender_kind: SenderKind::Human as i32,
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Media(MediaContent {
                        r#type: MediaType::File as i32,
                        file: Some(FileRef {
                            file_id: "fixture.pdf".into(),
                            size: sequence,
                            mime_type: "application/pdf".into(),
                            ..Default::default()
                        }),
                        ..Default::default()
                    })),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        };
        let page = MessagesGetHistoryResponse {
            messages: vec![stored],
            top_conv_seq: sequence,
            ..Default::default()
        };

        let value = response("dm:7:8", page).unwrap();
        let result: Value = serde_wasm_bindgen::from_value(value).unwrap();
        let message = &result["messages"][0];
        assert_eq!(result["topConvSeq"], sequence.to_string());
        assert_eq!(message["ref"]["randomId"], i64::MIN.to_string());
        assert_eq!(message["content"]["media"]["type"], "MEDIA_TYPE_FILE");
        assert_eq!(
            message["content"]["media"]["file"]["size"],
            sequence.to_string()
        );
        assert_eq!(
            message["content"]["media"]["file"]["mimeType"],
            "application/pdf"
        );
    }
}
