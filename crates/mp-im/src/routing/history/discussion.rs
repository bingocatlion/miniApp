//! Shared compatibility discussion request and response handling.

use im_protocol::protocol::{
    messages_discussion_message, Chat, InputPeer, MessagesDiscussionMessage,
    MessagesDiscussionMessageCtor, MessagesGetDiscussionMessageRequest,
    MessagesGetDiscussionMessageResponse, UkMessage,
};
use im_protocol::{ProtocolError, ProtocolResult};
use prost::Message;
use serde_json::Value;

use super::replies::is_reply_to;

/// A legacy parent selector for a previously authorized peer.
pub struct LegacyDiscussionQuery {
    pub peer: InputPeer,
    pub parent_id: i32,
}

impl LegacyDiscussionQuery {
    /// Maximum number of parent and reply messages in one legacy discussion page.
    pub const LIMIT: u32 = 100;

    /// Decodes the wire request and validates its parent and peer fields.
    pub fn decode(params: &[u8]) -> ProtocolResult<Self> {
        let request = MessagesGetDiscussionMessageRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        if request.msg_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "msg_id must be positive".into(),
            });
        }
        let peer = request.peer.ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".into(),
        })?;
        Ok(Self {
            peer,
            parent_id: request.msg_id,
        })
    }

    /// Selects the parent and direct replies from ordered rows in the authorized dialog.
    pub fn select<T>(
        &self,
        rows: impl IntoIterator<Item = T>,
        message_id: impl Fn(&T) -> i32,
        metadata: impl Fn(&T) -> Option<&Value>,
    ) -> Vec<T> {
        rows.into_iter()
            .filter(|row| {
                message_id(row) == self.parent_id || is_reply_to(metadata(row), self.parent_id)
            })
            .take(Self::LIMIT as usize)
            .collect()
    }

    /// Encodes the page and derives its legacy positions from each ID and outbound flag.
    pub fn response(
        &self,
        chats: Vec<Chat>,
        rows: impl IntoIterator<Item = (i32, bool, Option<UkMessage>)>,
    ) -> Vec<u8> {
        let mut messages = Vec::new();
        let mut max_id = None;
        let mut read_outbox_max_id = 0;
        let mut unread_count = 0_i32;
        for (id, outbound, message) in rows {
            messages.extend(message);
            if id > 0 {
                max_id = max_id.max(Some(id));
                if outbound {
                    read_outbox_max_id = read_outbox_max_id.max(id);
                } else {
                    unread_count = unread_count.saturating_add(1);
                }
            }
        }
        let page = MessagesDiscussionMessageCtor {
            messages,
            max_id: max_id.or(Some(self.parent_id)),
            read_inbox_max_id: Some(0),
            read_outbox_max_id: Some(read_outbox_max_id),
            unread_count,
            chats,
            users: vec![],
        };
        MessagesGetDiscussionMessageResponse {
            result: Some(MessagesDiscussionMessage {
                kind: Some(messages_discussion_message::Kind::MessagesDiscussionMessage(page)),
            }),
        }
        .encode_to_vec()
    }
}
