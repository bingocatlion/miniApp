//! Compatibility catalog for message read state and typing routes.

use std::time::Duration;

use im_protocol::protocol::{
    peer, received_notify_message, ApiMethodId, MessagesReadDiscussionRequest,
    MessagesReadMentionsRequest, MessagesReceivedMessagesRequest, MessagesReceivedMessagesResponse,
    Peer, ReceivedNotifyMessage, ReceivedNotifyMessageCtor,
};
use im_protocol::{server::rpc::RpcHandler, ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::user_state_mutation_pending;
use crate::routing::{
    read_history::ensure_positive_max_id, resolve_input_peer_with_default,
    tenant_scope::AuthenticatedAppScope, MethodMeta,
};

/// Validates an unavailable discussion write in the authenticated app and dialog.
pub fn handle_read_discussion(
    context: &RpcContext,
    params: &[u8],
    require_tenant_app: impl FnOnce(AuthenticatedAppScope) -> ProtocolResult<()>,
    require_peer: impl FnOnce(AuthenticatedAppScope, &Peer) -> ProtocolResult<()>,
) -> ProtocolResult<Vec<u8>> {
    let scope = AuthenticatedAppScope::from_context(context)?;
    require_tenant_app(scope)?;
    let request = MessagesReadDiscussionRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    if request.msg_id <= 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "msg_id must be positive".into(),
        });
    }
    if request.read_max_id <= 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "read_max_id must be positive".into(),
        });
    }
    let input = request
        .peer
        .as_ref()
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".into(),
        })?;
    let (peer, _) = resolve_input_peer_with_default(input, scope.caller_id, Some(scope.app_id))?;
    require_peer(scope, &peer)?;
    Err(user_state_mutation_pending("messages.readDiscussion"))
}

/// Native read-state handlers supplied by the compatibility host.
pub struct MessageReadStateHandlers {
    pub discussion_message: Box<dyn RpcHandler>,
    pub read_discussion: Box<dyn RpcHandler>,
    pub full_chat: Box<dyn RpcHandler>,
    pub read_history: Box<dyn RpcHandler>,
    pub read_contents: Box<dyn RpcHandler>,
    pub typing: Box<dyn RpcHandler>,
}

impl MessageReadStateHandlers {
    /// Combines native handlers and storage-independent routes in compatibility order.
    pub fn entries(self) -> [(MethodMeta, Box<dyn RpcHandler>); 8] {
        use ApiMethodId::*;
        [
            (
                ApiMessagesGetdiscussionmessage,
                "messages.getDiscussionMessage",
                false,
                self.discussion_message,
            ),
            (
                ApiMessagesReaddiscussion,
                "messages.readDiscussion",
                true,
                self.read_discussion,
            ),
            (
                ApiMessagesReadmentions,
                "messages.readMentions",
                true,
                Box::new(MessagesReadMentionsHandler::new()),
            ),
            (
                ApiMessagesGetfullchat,
                "messages.getFullChat",
                false,
                self.full_chat,
            ),
            (
                ApiMessagesReadhistory,
                "messages.readHistory",
                true,
                self.read_history,
            ),
            (
                ApiMessagesReceivedmessages,
                "messages.receivedMessages",
                true,
                Box::new(MessagesReceivedMessagesHandler::new()),
            ),
            (
                ApiMessagesReadmessagecontents,
                "messages.readMessageContents",
                true,
                self.read_contents,
            ),
            (
                ApiMessagesSettyping,
                "messages.setTyping",
                true,
                self.typing,
            ),
        ]
        .map(|(id, name, mutating, handler)| {
            (
                MethodMeta {
                    method_id: id as i32,
                    name: name.into(),
                    mutating,
                    requires_auth: true,
                    revoke_time_limit: None,
                },
                handler,
            )
        })
    }
}

/// Validates read mentions requests and preserves rejection until scoped mutation is available.
#[derive(Default)]
pub struct MessagesReadMentionsHandler;

impl MessagesReadMentionsHandler {
    /// Creates the storage-independent compatibility route.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesReadMentionsHandler {
    /// Checks the caller and peer before returning the existing unavailable response.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let request = MessagesReadMentionsRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let input = request
            .peer
            .as_ref()
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "peer is required".into(),
            })?;
        let app_id = context.app_id().filter(|app_id| *app_id > 0);
        let (peer, _) = resolve_input_peer_with_default(input, caller_id, app_id)?;
        match peer.kind.as_ref() {
            Some(peer::Kind::PeerChannel(channel)) if channel.channel_id > 0 => {}
            Some(peer::Kind::PeerChat(chat)) if chat.chat_id > 0 => {}
            Some(peer::Kind::PeerUser(user)) if user.user_id > 0 => {}
            _ => {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "invalid peer".into(),
                });
            }
        }
        Err(ProtocolError::RpcError {
            code: 501,
            message: "messages.readMentions user state mutation is not implemented".into(),
        })
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesReadmentions as i32
    }

    /// Preserves the compatibility route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Acknowledges a client's positive legacy high-water mark without touching storage.
#[derive(Default)]
pub struct MessagesReceivedMessagesHandler;

impl MessagesReceivedMessagesHandler {
    /// Creates the stateless receipt handler.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesReceivedMessagesHandler {
    /// Validates the reported ID and encodes the original receipt.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let request = MessagesReceivedMessagesRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        ensure_positive_max_id(request.max_id)?;
        tracing::debug!(
            caller_id,
            max_id = request.max_id,
            "handling messages.receivedMessages"
        );
        Ok(MessagesReceivedMessagesResponse {
            result: vec![ReceivedNotifyMessage {
                kind: Some(received_notify_message::Kind::ReceivedNotifyMessage(
                    ReceivedNotifyMessageCtor {
                        id: request.max_id,
                        flags: 0,
                    },
                )),
            }],
        }
        .encode_to_vec())
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesReceivedmessages as i32
    }

    /// Preserves the compatibility route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Rejects missing compatibility caller identity before payload decoding.
fn require_user_id(context: &RpcContext) -> ProtocolResult<i64> {
    context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))
}

#[cfg(test)]
mod tests;
