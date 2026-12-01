//! Request validation and execution for compatibility media sends and forwards.

use im_protocol::protocol::{
    input_media, input_single_media, InputMedia, InputSingleMediaCtor,
    MessagesForwardMessagesRequest, MessagesForwardMessagesResponse, MessagesSendMediaRequest,
    MessagesSendMediaResponse, MessagesSendMultiMediaRequest, MessagesSendMultiMediaResponse,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::{
    bad_request, send_updates_receipt, LegacySendPeer, SendOutcome, SendTarget, WrittenUpdate,
};

/// Compatibility batch method selected by the RPC registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyBatchMethod {
    Media,
    Album,
    Forward,
}

impl LegacyBatchMethod {
    /// Returns the registered method name for diagnostics.
    pub fn name(self) -> &'static str {
        match self {
            Self::Media => "messages.sendMedia",
            Self::Album => "messages.sendMultiMedia",
            Self::Forward => "messages.forwardMessages",
        }
    }
}

/// Authenticated account and storage coordinates of one send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchSendScope {
    pub app_id: i64,
    pub sender_id: i64,
    pub device_id: i64,
}

/// Content and client key for one message, in protocol request order.
pub struct BatchSendMessage {
    pub body: String,
    pub random_id: i64,
}

/// Data the host commits using its message and update repositories.
pub struct BatchSendPlan {
    pub scope: BatchSendScope,
    pub destination: LegacySendPeer,
    pub target: SendTarget,
    pub message_type: &'static str,
    pub messages: Vec<BatchSendMessage>,
}

/// Repository, delivery and audit hooks for compatibility batch sends.
pub trait BatchSendHost {
    /// Supplies the application used by legacy connections without an explicit application.
    fn default_app_id(&self) -> i64;

    /// Authorizes the group and returns its delivery recipients for media sends.
    fn media_recipients(
        &self,
        scope: BatchSendScope,
        chat_id: i64,
        method: LegacyBatchMethod,
    ) -> ProtocolResult<Vec<i64>>;

    /// Authorizes one group endpoint of a forward.
    fn authorize_forward_chat(&self, scope: BatchSendScope, chat_id: i64) -> ProtocolResult<()>;

    /// Stores the whole batch or returns the original positions on retry.
    fn accept(&self, plan: BatchSendPlan) -> ProtocolResult<SendOutcome>;

    /// Publishes committed updates still pending delivery.
    fn publish(&self, updates: &[WrittenUpdate]);

    /// Advances the dialogs affected by a successful commit.
    fn update_dialogs(
        &self,
        scope: BatchSendScope,
        destination: LegacySendPeer,
        top_id: i64,
        count: i32,
        updates: &[WrittenUpdate],
    ) -> ProtocolResult<()>;

    /// Records the original legacy audit action and metadata.
    fn audit(
        &self,
        scope: BatchSendScope,
        destination: LegacySendPeer,
        action: &'static str,
        payload: serde_json::Value,
    );
}

/// Validates, persists, and completes a compatibility media or forward batch.
pub fn execute_batch_send(
    host: &impl BatchSendHost,
    context: &RpcContext,
    method: LegacyBatchMethod,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let sender_id = context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
    let connection_app = context.app_id().filter(|id| *id > 0);
    let scope = BatchSendScope {
        app_id: connection_app.unwrap_or_else(|| host.default_app_id()),
        sender_id,
        device_id: context.device_id(),
    };
    let (plan, audit_action, audit_payload) =
        prepare_batch(host, scope, connection_app, method, params)?;
    let destination = plan.destination;
    let count = plan.messages.len();
    let outcome = host.accept(plan)?;
    let (update, seq) =
        destination.batch_receipt(outcome, |top_id, updates, publish_pending| {
            if publish_pending {
                host.publish(updates);
            }
            if method != LegacyBatchMethod::Forward
                || !matches!(destination, LegacySendPeer::Channel(_))
            {
                host.update_dialogs(scope, destination, top_id, count as i32, updates)?;
            }
            Ok(())
        })?;

    let (target_type, target_id) = destination.peer();
    tracing::debug!(
        app_id = scope.app_id,
        method = method.name(),
        target_type,
        target_id,
        count,
        "completed compatibility batch send"
    );
    host.audit(scope, destination, audit_action, audit_payload);

    let result = Some(send_updates_receipt(update, seq));
    Ok(match method {
        LegacyBatchMethod::Media => MessagesSendMediaResponse { result }.encode_to_vec(),
        LegacyBatchMethod::Album => MessagesSendMultiMediaResponse { result }.encode_to_vec(),
        LegacyBatchMethod::Forward => MessagesForwardMessagesResponse { result }.encode_to_vec(),
    })
}

/// Resolves authorization and then builds the ordered batch and original audit fields.
fn prepare_batch(
    host: &impl BatchSendHost,
    scope: BatchSendScope,
    connection_app: Option<i64>,
    method: LegacyBatchMethod,
    params: &[u8],
) -> ProtocolResult<(BatchSendPlan, &'static str, serde_json::Value)> {
    let (destination, target, message_type, messages, action, payload) = match method {
        LegacyBatchMethod::Media => {
            let (request, destination) =
                decode_media_send(params, scope.sender_id, connection_app)?;
            let target = destination.target(|id| host.media_recipients(scope, id, method))?;
            let (peer_type, peer_id) = destination.peer();
            let payload = serde_json::json!({
                "peer_id": peer_id,
                "peer_type": peer_type,
                "caption_len": request.message.len(),
                "has_reply_to": request.reply_to.is_some(),
                "random_id": request.random_id,
            });
            let messages = vec![BatchSendMessage {
                body: media_body(&request.message),
                random_id: request.random_id,
            }];
            (
                destination,
                target,
                "media",
                messages,
                "messages.send_media",
                payload,
            )
        }
        LegacyBatchMethod::Album => {
            let (destination, items) = decode_album_send(params, scope.sender_id, connection_app)?;
            let target = destination.target(|id| host.media_recipients(scope, id, method))?;
            let (peer_type, peer_id) = destination.peer();
            let payload = serde_json::json!({
                "peer_id": peer_id,
                "peer_type": peer_type,
                "media_count": items.len(),
            });
            let messages = items
                .into_iter()
                .map(|item| BatchSendMessage {
                    body: media_body(&item.message),
                    random_id: item.random_id,
                })
                .collect();
            (
                destination,
                target,
                "media",
                messages,
                "messages.send_multi_media",
                payload,
            )
        }
        LegacyBatchMethod::Forward => {
            let (request, source, destination) =
                decode_forward_send(params, scope.sender_id, connection_app)?;
            authorize_forward_chats(source, destination, |id| {
                host.authorize_forward_chat(scope, id)
            })?;
            // Group forwards create only the sender's update in the compatibility protocol.
            let target = destination.target(|_| Ok(Vec::new()))?;
            let (source_type, source_id) = source.peer();
            let (target_type, target_id) = destination.peer();
            let payload = serde_json::json!({
                "from_peer_id": source_id,
                "from_peer_type": source_type,
                "to_peer_id": target_id,
                "to_peer_type": target_type,
                "forwarded_count": request.id.len(),
            });
            let messages = request
                .id
                .into_iter()
                .enumerate()
                .map(|(index, message_id)| BatchSendMessage {
                    body: format!("forward:{source_id}:{message_id}"),
                    random_id: request.random_id.get(index).copied().unwrap_or(0),
                })
                .collect();
            (
                destination,
                target,
                "forward",
                messages,
                "messages.forward_messages",
                payload,
            )
        }
    };
    Ok((
        BatchSendPlan {
            scope,
            destination,
            target,
            message_type,
            messages,
        },
        action,
        payload,
    ))
}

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
