//! Request validation for compatibility media sends and forwards.

use im_protocol::protocol::{
    input_media, input_single_media, InputMedia, InputSingleMediaCtor,
    MessagesForwardMessagesRequest, MessagesSendMediaRequest, MessagesSendMultiMediaRequest,
};
use im_protocol::{ProtocolError, ProtocolResult};
use prost::Message;

use super::{bad_request, LegacySendPeer};

/// Decodes one media send and resolves its destination before the host opens a transaction.
pub fn decode_media_send(
    params: &[u8],
    sender_id: i64,
    app_id: Option<i64>,
) -> ProtocolResult<(MessagesSendMediaRequest, LegacySendPeer)> {
    let request = MessagesSendMediaRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let media = request
        .media
        .as_ref()
        .ok_or_else(|| bad_request("media is required"))?;
    reject_feed_media(media)?;
    let peer = request
        .peer
        .as_ref()
        .ok_or_else(|| bad_request("peer is required"))?;
    let destination = LegacySendPeer::resolve(peer, sender_id, app_id)?;
    Ok((request, destination))
}

/// Decodes an album and validates each item in wire order.
pub fn decode_album_send(
    params: &[u8],
    sender_id: i64,
    app_id: Option<i64>,
) -> ProtocolResult<(LegacySendPeer, Vec<InputSingleMediaCtor>)> {
    let request = MessagesSendMultiMediaRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    if request.multi_media.is_empty() {
        return Err(bad_request("multi_media is required"));
    }
    let peer = request
        .peer
        .as_ref()
        .ok_or_else(|| bad_request("peer is required"))?;
    let destination = LegacySendPeer::resolve(peer, sender_id, app_id)?;
    let items = request
        .multi_media
        .into_iter()
        .map(|single| {
            let Some(input_single_media::Kind::InputSingleMedia(item)) = single.kind else {
                return Err(bad_request("multi_media item requires media"));
            };
            let media = item
                .media
                .as_ref()
                .ok_or_else(|| bad_request("multi_media item requires media"))?;
            reject_feed_media(media)?;
            Ok(item)
        })
        .collect::<ProtocolResult<Vec<_>>>()?;
    Ok((destination, items))
}

/// Validates forwarded IDs and resolves the source and destination in the connection's scope.
pub fn decode_forward_send(
    params: &[u8],
    sender_id: i64,
    app_id: Option<i64>,
) -> ProtocolResult<(
    MessagesForwardMessagesRequest,
    LegacySendPeer,
    LegacySendPeer,
)> {
    let request = MessagesForwardMessagesRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    if request.id.is_empty() {
        return Err(bad_request("id is required"));
    }
    if request.id.iter().any(|id| *id <= 0) {
        return Err(bad_request("forward message ids must be positive"));
    }
    if !request.random_id.is_empty() && request.random_id.len() != request.id.len() {
        return Err(bad_request("random_id length must match id length"));
    }
    let from = request
        .from_peer
        .as_ref()
        .ok_or_else(|| bad_request("from_peer is required"))?;
    let to = request
        .to_peer
        .as_ref()
        .ok_or_else(|| bad_request("to_peer is required"))?;
    let source = LegacySendPeer::resolve(from, sender_id, app_id)?;
    let destination = LegacySendPeer::resolve(to, sender_id, app_id)?;
    Ok((request, source, destination))
}

/// Checks membership for each distinct group endpoint before the host persists a forward.
pub fn authorize_forward_chats(
    source: LegacySendPeer,
    destination: LegacySendPeer,
    mut authorize: impl FnMut(i64) -> ProtocolResult<()>,
) -> ProtocolResult<()> {
    if let LegacySendPeer::Chat(chat_id) = source {
        authorize(chat_id)?;
    }
    if let LegacySendPeer::Chat(chat_id) = destination {
        if destination != source {
            authorize(chat_id)?;
        }
    }
    Ok(())
}

/// Keeps the placeholder used by the compatibility store for blank media captions.
pub fn media_body(caption: &str) -> String {
    if caption.trim().is_empty() {
        "[media]".into()
    } else {
        caption.to_owned()
    }
}

/// Rejects the retired Feed variant before allocating any message or update.
fn reject_feed_media(media: &InputMedia) -> ProtocolResult<()> {
    if matches!(media.kind, Some(input_media::Kind::InputMediaFeed(_))) {
        return Err(bad_request("feed media is not supported"));
    }
    Ok(())
}
