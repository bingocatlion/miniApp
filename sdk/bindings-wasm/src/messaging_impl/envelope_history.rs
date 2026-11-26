//! JavaScript history contract for canonical Wire2 messages.

use super::{map_core_error, to_js_sdk_error};
use im_protocol::protocol::{
    message_envelope, ConversationKind, ConversationRef, MessageContent, MessageKey,
    MessagesGetHistoryRequest, MessagesGetHistoryResponse, RelationKind, SenderKind, StoredMessage,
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

/// Decodes the Web query into the matching private Wire2 coordinates.
pub(super) fn request(
    conversation: &str,
    query: JsValue,
) -> Result<MessagesGetHistoryRequest, JsValue> {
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
        conversation: Some(ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo,
            user_hi,
            id: 0,
        }),
        before_conv_seq: anchors[0].map(position).transpose()?.unwrap_or(0),
        after_conv_seq: anchors[1].map(position).transpose()?.unwrap_or(0),
        around_conv_seq: anchors[2].map(position).transpose()?.unwrap_or(0),
        limit: query.limit,
        ..Default::default()
    })
}

/// Uses the built protocol schema so all nested 64-bit fields follow ProtoJSON as well.
fn proto_json(content: &MessageContent) -> Result<Value, String> {
    static CONTENT_DESCRIPTOR: OnceCell<MessageDescriptor> = OnceCell::new();
    let descriptor = CONTENT_DESCRIPTOR.get_or_try_init(|| {
        DescriptorPool::decode(im_protocol::PROTOCOL_DESCRIPTOR_SET)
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
pub(super) fn response(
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
    use mp_sdk_core::errors::SdkError::{Config, InvalidInput, NotConnected};
    match error {
        Config(message) => to_js_sdk_error("NotReady", message),
        InvalidInput(message) => to_js_sdk_error("InvalidInput", message),
        NotConnected(message) => to_js_sdk_error("NotConnected", message),
        other => map_core_error(other),
    }
}
