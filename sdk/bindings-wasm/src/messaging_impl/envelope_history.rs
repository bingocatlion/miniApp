//! JavaScript history contract for canonical Wire2 messages.

use super::{map_core_error, to_js_sdk_error};
use im_protocol::protocol::{
    message_envelope, messages_affected_messages, ConversationKind, ConversationRef,
    MessageContent, MessageKey, MessagesGetHistoryRequest, MessagesGetHistoryResponse,
    MessagesReadHistoryRequest, MessagesReadHistoryResponse, MessagesSearchResponse, RelationKind,
    SenderKind, StoredMessage,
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

#[cfg(target_arch = "wasm32")]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ForwardRequest {
    conversation: String,
    author_id: String,
    random_id: String,
    sequence: String,
    #[serde(default)]
    drop_author: bool,
    #[serde(default)]
    drop_caption: bool,
}

/// Parses exact JavaScript references into a content-free durable Wire2 intent.
#[cfg(target_arch = "wasm32")]
pub(super) fn forward_request(
    conversation: &str,
    raw: JsValue,
) -> Result<im_protocol::protocol::MessageEnvelope, JsValue> {
    let request: ForwardRequest = serde_wasm_bindgen::from_value(raw)
        .map_err(|_| to_js_sdk_error("InvalidInput", "invalid Wire2 forward request"))?;
    mp_sdk_core::im::outbox::plain_forward_envelope(
        plain_conversation(conversation)?,
        plain_conversation(&request.conversation)?,
        message_key(&request.author_id, &request.random_id, &request.sequence)?,
        request.drop_author,
        request.drop_caption,
    )
    .map_err(map_core_error)
}

#[cfg(target_arch = "wasm32")]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MessageTarget {
    author_id: String,
    random_id: String,
    sequence: String,
}

/// Parses exact JavaScript coordinates before using the account's mutation outbox.
#[cfg(target_arch = "wasm32")]
pub(super) fn committed_message_target(raw: JsValue) -> Result<MessageKey, JsValue> {
    let target: MessageTarget = serde_wasm_bindgen::from_value(raw)
        .map_err(|_| to_js_sdk_error("InvalidInput", "invalid committed Wire2 message target"))?;
    message_key(&target.author_id, &target.random_id, &target.sequence)
}

/// Preserves the full canonical target and its nonzero signed random ID.
#[cfg(target_arch = "wasm32")]
fn message_key(author: &str, random: &str, sequence: &str) -> Result<MessageKey, JsValue> {
    let random_id = random
        .parse::<i64>()
        .ok()
        .filter(|value| *value != 0 && value.to_string() == random)
        .ok_or_else(|| to_js_sdk_error("InvalidInput", "random ID must be an exact nonzero i64"))?;
    Ok(MessageKey {
        author_user_id: position(author)?,
        conv_seq: position(sequence)?,
        random_id,
    })
}

/// Parses a positive decimal value without converting through JavaScript Number.
pub(super) fn position(raw: &str) -> Result<i64, JsValue> {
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

/// Resolves the other account in a canonical conversation owned by the confirmed user.
pub(super) fn private_counterparty(conversation: &str, user: i64) -> Result<i64, JsValue> {
    let conversation = private_conversation(conversation)?;
    match user {
        id if id == conversation.user_lo => Ok(conversation.user_hi),
        id if id == conversation.user_hi => Ok(conversation.user_lo),
        _ => Err(to_js_sdk_error(
            "InvalidInput",
            "private conversation does not belong to the confirmed account",
        )),
    }
}

/// Parses supported PLAIN conversation references without passing through JavaScript Number.
pub(super) fn plain_conversation(conversation: &str) -> Result<ConversationRef, JsValue> {
    match conversation.strip_prefix("chat:") {
        Some(id) => Ok(ConversationRef {
            kind: ConversationKind::Chat as i32,
            id: position(id)?,
            ..Default::default()
        }),
        None => private_conversation(conversation),
    }
}

/// Decodes the Web query into the matching private or group Wire2 coordinates.
pub(crate) fn request(
    conversation: &str,
    query: JsValue,
) -> Result<MessagesGetHistoryRequest, JsValue> {
    request_for_conversation(plain_conversation(conversation)?, query)
}

/// Builds a history query for the bound application's validated conversation type.
pub(crate) fn request_for_conversation(
    conversation: ConversationRef,
    query: JsValue,
) -> Result<MessagesGetHistoryRequest, JsValue> {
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
    let reaction_revision = message
        .annotations
        .as_ref()
        .and_then(|annotations| annotations.reaction_revision.as_ref());
    let reactions = message
        .annotations
        .as_ref()
        .map_or(&[][..], |annotations| {
            reaction_revision.map_or(annotations.reactions.as_slice(), |revision| {
                revision.results.as_slice()
            })
        })
        .iter()
        .map(|reaction| {
            json!({
                "emoji": reaction.emoji,
                "count": reaction.count,
                "mine": reaction.chosen,
                "userIds": reaction.recent_user_ids.iter().map(i64::to_string).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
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
    if im_protocol::wire2::retraction::withdrawal_position(message).is_some() {
        projected["retracted"] = json!(true);
    }
    if let Some(revision) = reaction_revision {
        projected["reactionAsOf"] = json!(revision.as_of_conv_seq.to_string());
    }
    if let Some(annotations) = message
        .annotations
        .as_ref()
        .filter(|value| value.revision > 0 && edited.is_some())
    {
        projected["editRevision"] = json!(annotations.revision);
        if annotations.as_of_conv_seq > key.conv_seq {
            projected["editAsOf"] = json!(annotations.as_of_conv_seq.to_string());
        }
    }
    if let Some(annotations) = message
        .annotations
        .as_ref()
        .filter(|value| value.reply_count > 0)
    {
        projected["replyCount"] = json!(annotations.reply_count);
    }
    if let Some(origin) = message
        .annotations
        .as_ref()
        .and_then(|annotations| annotations.forward_origin.as_ref())
        .filter(|origin| origin.attested)
    {
        projected["forwardOrigin"] = json!({
            "authorName": origin.author_name,
            "authorUserId": (origin.author_user_id > 0).then(|| origin.author_user_id.to_string()),
            "timestampMs": (origin.date_ms > 0).then_some(origin.date_ms),
        });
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

/// Validates scoped search matches and preserves their exact message and pagination coordinates.
pub(super) fn search_response(
    label: &str,
    conversation: &ConversationRef,
    page: MessagesSearchResponse,
) -> Result<JsValue, JsValue> {
    if page.result.is_some() || page.next_before_conv_seq < 0 {
        return Err(to_js_sdk_error(
            "SerializationError",
            "invalid canonical search response",
        ));
    }
    let messages = page
        .messages
        .iter()
        .map(|message| {
            if message
                .envelope
                .as_ref()
                .and_then(|envelope| envelope.conversation.as_ref())
                != Some(conversation)
            {
                return Err("search returned a different conversation".into());
            }
            message_json(label, message)
        })
        .collect::<Result<Vec<_>, String>>()
        .map_err(|error| to_js_sdk_error("SerializationError", error))?;
    let next_before =
        (page.next_before_conv_seq > 0).then(|| page.next_before_conv_seq.to_string());
    js_sys::JSON::parse(&json!({ "messages": messages, "nextBefore": next_before }).to_string())
}

/// Maps canonical validation and readiness failures to stable JavaScript error kinds.
pub(super) fn history_error(error: mp_sdk_core::errors::SdkError) -> JsValue {
    match error {
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Config(message),
            ..
        } => to_js_sdk_error("NotReady", message),
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(message),
            ..
        } => to_js_sdk_error("InvalidInput", message),
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::NotConnected(message),
            ..
        } => to_js_sdk_error("NotConnected", message),
        other => map_core_error(other),
    }
}

/// Reports current group entitlement loss without leaking the gateway's internal details.
pub(super) fn group_unavailable() -> JsValue {
    to_js_sdk_error(
        "GroupUnavailable",
        "the group is not available to the current member",
    )
}
