//! Scoped compatibility lookup for `messages.getMessages`.

use std::collections::{HashMap, HashSet};

use im_protocol::protocol::{
    input_message, peer, InputMessage, MessagesGetMessagesRequest, MessagesGetMessagesResponse,
    Peer, UkMessage,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::messages_page;

const MAX_MESSAGE_IDS: usize = 200;

/// Authenticated application and account used to look up protocol message IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageLookupScope {
    pub app_id: i64,
    pub user_id: i64,
}

impl MessageLookupScope {
    /// Checks the resolved target against current visibility in the connected application.
    pub fn can_read(
        self,
        message_app_id: i64,
        sender_id: i64,
        target: &Peer,
        chat_visible: impl FnOnce(i64) -> ProtocolResult<bool>,
        channel_visible: impl FnOnce(i64) -> ProtocolResult<bool>,
    ) -> ProtocolResult<bool> {
        if message_app_id != self.app_id {
            return Ok(false);
        }
        match target.kind.as_ref() {
            Some(peer::Kind::PeerUser(user)) if user.app_id == Some(self.app_id) => {
                Ok(sender_id == self.user_id || user.user_id == self.user_id)
            }
            Some(peer::Kind::PeerChat(chat)) if chat.app_id == Some(self.app_id) => {
                chat_visible(chat.chat_id)
            }
            Some(peer::Kind::PeerChannel(channel)) if channel.app_id == Some(self.app_id) => {
                channel_visible(channel.channel_id)
            }
            _ => Ok(false),
        }
    }
}

/// Retrieves authorized compatibility messages in request order.
///
/// The recent and indexed adapters each return only messages visible to the scoped account.
/// An indexed lookup fills incomplete recent results without replacing a selected row.
pub fn get_messages(
    context: &RpcContext,
    params: &[u8],
    recent: impl FnOnce(MessageLookupScope, &[i32]) -> ProtocolResult<HashMap<i32, UkMessage>>,
    indexed: impl FnOnce(MessageLookupScope, &[i32]) -> ProtocolResult<HashMap<i32, UkMessage>>,
) -> ProtocolResult<Vec<u8>> {
    let user_id = context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
    let app_id = context
        .app_id()
        .filter(|app_id| *app_id > 0)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "app_id is required".into(),
        })?;
    let request = MessagesGetMessagesRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let ids = requested_ids(&request.id)?;
    if ids.is_empty() {
        return Ok(lookup_response(Vec::new()));
    }

    let scope = MessageLookupScope { app_id, user_id };
    let mut found = recent(scope, &ids)?;
    let missing = ids
        .iter()
        .copied()
        .filter(|id| !found.contains_key(id))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        let mut indexed = indexed(scope, &missing)?;
        for id in missing {
            if let Some(message) = indexed.remove(&id) {
                found.insert(id, message);
            }
        }
    }
    let messages: Vec<_> = ids.iter().filter_map(|id| found.remove(id)).collect();
    tracing::debug!(
        app_id,
        requested = ids.len(),
        returned = messages.len(),
        "messages.getMessages lookup"
    );
    Ok(lookup_response(messages))
}

/// Validates batch size and deduplicates the supported selectors in request order.
fn requested_ids(input: &[InputMessage]) -> ProtocolResult<Vec<i32>> {
    if input.len() > MAX_MESSAGE_IDS {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: format!("message id batch size cannot exceed {MAX_MESSAGE_IDS}"),
        });
    }
    let mut ids = Vec::with_capacity(input.len());
    let mut seen = HashSet::with_capacity(input.len());
    for item in input {
        let id = match item.kind.as_ref() {
            Some(input_message::Kind::InputMessageId(value)) => value.id,
            Some(input_message::Kind::InputMessageReplyTo(value)) => value.id,
            Some(input_message::Kind::InputMessageCallbackQuery(value)) => value.id,
            Some(input_message::Kind::InputMessagePinned(_)) | None => continue,
        };
        if id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "message id must be positive".into(),
            });
        }
        if seen.insert(id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// Encodes an ordered list of authorized legacy messages.
fn lookup_response(messages: Vec<UkMessage>) -> Vec<u8> {
    MessagesGetMessagesResponse {
        result: Some(messages_page(messages, Vec::new())),
    }
    .encode_to_vec()
}

#[cfg(test)]
mod tests;
