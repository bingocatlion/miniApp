//! Read-only compatibility view, forward and reply counters.

use std::collections::HashMap;

use im_protocol::protocol::{
    message_replies, message_views, messages_message_views, Chat, InputPeer, MessageReplies,
    MessageRepliesCtor, MessageViews, MessageViewsCtor, MessagesGetMessagesViewsRequest,
    MessagesGetMessagesViewsResponse, MessagesMessageViews, MessagesMessageViewsCtor,
};
use im_protocol::{ProtocolError, ProtocolResult};
use prost::Message;
use serde_json::Value;

use super::replies::is_reply_to;

/// The validated selector for a legacy counter read.
pub struct LegacyViewsQuery {
    pub peer: InputPeer,
    ids: Vec<i32>,
}

impl LegacyViewsQuery {
    /// Decodes the original read request and retains its validation order.
    pub fn decode(params: &[u8]) -> ProtocolResult<Self> {
        let request = MessagesGetMessagesViewsRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        if request.id.len() > 200 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "message id batch size cannot exceed 200".into(),
            });
        }
        if request.id.iter().any(|id| *id <= 0) {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "message id must be positive".into(),
            });
        }
        if request.increment {
            return Err(ProtocolError::RpcError {
                code: 501,
                message:
                    "messages.getMessagesViews increment user state mutation is not implemented"
                        .into(),
            });
        }
        let peer = request.peer.ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".into(),
        })?;
        Ok(Self {
            peer,
            ids: request.id,
        })
    }

    /// Keeps the compatibility window used to select the requested messages and their replies.
    pub fn fetch_limit(&self) -> usize {
        (self.ids.len() * 8).clamp(50, 1200)
    }

    /// Projects counters from ordered rows of the authorized dialog, in request order.
    pub fn response<'a>(
        &self,
        chats: Vec<Chat>,
        rows: impl IntoIterator<Item = (i32, Option<&'a Value>)>,
    ) -> Vec<u8> {
        let rows: Vec<_> = rows.into_iter().collect();
        let mut by_id = HashMap::with_capacity(rows.len());
        for &(id, metadata) in &rows {
            by_id.entry(id).or_insert(metadata);
        }
        let mut counters = HashMap::with_capacity(self.ids.len());
        let views = self
            .ids
            .iter()
            .map(|&id| {
                let (views, forwards, replies) = *counters.entry(id).or_insert_with(|| {
                    let Some(&metadata) = by_id.get(&id) else {
                        return (0, 0, 0);
                    };
                    let views = read_counter(metadata, &["views", "views_count", "view_count"], 1);
                    let forwards = read_counter(
                        metadata,
                        &["forwards", "forwards_count", "forward_count"],
                        0,
                    );
                    let replies = rows
                        .iter()
                        .filter(|(_, metadata)| is_reply_to(*metadata, id))
                        .count();
                    (views, forwards, i32::try_from(replies).unwrap_or(i32::MAX))
                });
                view_row(views, forwards, replies)
            })
            .collect();
        MessagesGetMessagesViewsResponse {
            result: Some(MessagesMessageViews {
                kind: Some(messages_message_views::Kind::MessagesMessageViews(
                    MessagesMessageViewsCtor {
                        views,
                        chats,
                        users: vec![],
                    },
                )),
            }),
        }
        .encode_to_vec()
    }
}

/// Reads the first numeric legacy field and fits it to the wire counter range.
fn read_counter(metadata: Option<&Value>, keys: &[&str], default: i64) -> i32 {
    keys.iter()
        .find_map(|key| {
            let value = metadata?.get(key)?;
            value
                .as_i64()
                .or_else(|| value.as_u64().map(|raw| raw as i64))
                .or_else(|| value.as_str().and_then(|raw| raw.parse().ok()))
        })
        .unwrap_or(default)
        .clamp(0, i64::from(i32::MAX)) as i32
}

/// Wraps the three counters in the compatibility constructors.
fn view_row(views: i32, forwards: i32, replies: i32) -> MessageViews {
    MessageViews {
        kind: Some(message_views::Kind::MessageViews(MessageViewsCtor {
            views: Some(views),
            forwards: Some(forwards),
            replies: Some(MessageReplies {
                kind: Some(message_replies::Kind::MessageReplies(MessageRepliesCtor {
                    comments: None,
                    replies,
                    replies_pts: 0,
                    recent_repliers: vec![],
                    channel_id: None,
                    max_id: None,
                    read_max_id: None,
                })),
            }),
        })),
    }
}
