//! Compatibility reply requests and selection for pre-scoped messages.

use im_protocol::protocol::{
    Chat, InputPeer, MessagesGetRepliesRequest, MessagesGetRepliesResponse, UkMessage,
};
use im_protocol::{ProtocolError, ProtocolResult};
use prost::Message;
use serde_json::Value;

use super::{messages_page, LegacyHistoryWindow};

/// The legacy parent and page selector for an authorized dialog.
pub struct LegacyRepliesQuery {
    pub peer: InputPeer,
    pub parent_id: i32,
    pub limit: u32,
    pub window: LegacyHistoryWindow,
}

impl LegacyRepliesQuery {
    /// Decodes and validates a legacy replies request in wire order.
    pub fn decode(params: &[u8]) -> ProtocolResult<Self> {
        let request = MessagesGetRepliesRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        if request.msg_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "msg_id must be positive".into(),
            });
        }
        if request.limit <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "limit must be positive".into(),
            });
        }
        let peer = request.peer.ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".into(),
        })?;
        Ok(Self {
            peer,
            parent_id: request.msg_id,
            limit: request.limit.min(100) as u32,
            window: LegacyHistoryWindow::new(
                request.max_id,
                request.min_id,
                request.offset_id,
                request.add_offset,
            ),
        })
    }

    /// Filters an ordered dialog to replies before applying the page offset and limit.
    pub fn select<T>(
        &self,
        rows: impl IntoIterator<Item = T>,
        metadata: impl Fn(&T) -> Option<&Value>,
        message_id: impl FnMut(&T) -> i32,
    ) -> Vec<T> {
        let replies = rows
            .into_iter()
            .filter(|row| is_reply_to(metadata(row), self.parent_id));
        self.window
            .select(replies, message_id)
            .take(self.limit as usize)
            .collect()
    }
}

/// Matches all legacy reply metadata forms, including decimal IDs stored as strings.
pub fn is_reply_to(metadata: Option<&Value>, parent_id: i32) -> bool {
    let Some(metadata) = metadata.filter(|_| parent_id > 0) else {
        return false;
    };
    [
        metadata.get("reply_to_msg_id"),
        metadata.get("reply_to_message_id"),
        metadata.pointer("/reply_to/msg_id"),
    ]
    .into_iter()
    .flatten()
    .any(|value| {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|raw| raw.parse().ok()))
            == Some(i64::from(parent_id))
    })
}

/// Encodes scoped replies and chat metadata in the legacy response.
pub fn replies_response(messages: Vec<UkMessage>, chats: Vec<Chat>) -> Vec<u8> {
    MessagesGetRepliesResponse {
        result: Some(messages_page(messages, chats)),
    }
    .encode_to_vec()
}
