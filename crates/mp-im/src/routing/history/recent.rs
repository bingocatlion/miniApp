//! Compatibility queries for unread mentions and recent locations.

use im_protocol::protocol::{
    Chat, InputPeer, MessagesGetRecentLocationsRequest, MessagesGetRecentLocationsResponse,
    MessagesGetUnreadMentionsRequest, MessagesGetUnreadMentionsResponse, UkMessage,
};
use im_protocol::{ProtocolError, ProtocolResult};
use prost::Message;
use serde_json::Value;

use super::{messages_page, LegacyHistoryWindow};

enum RecentFilter {
    UnreadMentions {
        top_id: Option<i32>,
        window: LegacyHistoryWindow,
    },
    Locations,
}

/// Selects a page of already authorized, ordered history rows.
pub struct LegacyRecentQuery {
    pub peer: InputPeer,
    limit: usize,
    filter: RecentFilter,
}

/// The fields needed to classify one compatibility history row.
pub struct LegacyRecentMessage<'a> {
    pub id: i32,
    pub sender_id: Option<i64>,
    pub content: &'a str,
    pub message_type: &'a str,
    pub metadata: Option<&'a Value>,
}

impl LegacyRecentQuery {
    /// Decodes an unread-mentions request, retaining its inclusive top message ID.
    pub fn mentions(params: &[u8]) -> ProtocolResult<Self> {
        let request = MessagesGetUnreadMentionsRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        Self::new(
            request.peer,
            request.limit,
            RecentFilter::UnreadMentions {
                top_id: request.top_msg_id.filter(|id| *id > 0),
                window: LegacyHistoryWindow::new(
                    request.max_id,
                    request.min_id,
                    request.offset_id,
                    request.add_offset,
                ),
            },
        )
    }

    /// Decodes a recent-locations request.
    pub fn locations(params: &[u8]) -> ProtocolResult<Self> {
        let request = MessagesGetRecentLocationsRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        Self::new(request.peer, request.limit, RecentFilter::Locations)
    }

    /// Keeps the legacy validation order and page size cap for both methods.
    fn new(peer: Option<InputPeer>, limit: i32, filter: RecentFilter) -> ProtocolResult<Self> {
        if limit <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "limit must be positive".into(),
            });
        }
        let peer = peer.ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".into(),
        })?;
        Ok(Self {
            peer,
            limit: limit.min(100) as usize,
            filter,
        })
    }

    /// Returns the size of the recent window to load before classification.
    pub fn fetch_limit(&self) -> usize {
        (self.limit * 8).clamp(40, 800)
    }

    /// Applies the selected filter before skipping matching rows or capping the page.
    pub fn select<T>(
        &self,
        rows: impl IntoIterator<Item = T>,
        caller_id: i64,
        project: impl Fn(&T) -> LegacyRecentMessage<'_>,
    ) -> Vec<T> {
        let matching = rows.into_iter().filter(|row| {
            let message = project(row);
            match self.filter {
                RecentFilter::UnreadMentions { top_id, .. } => {
                    message.sender_id.is_some_and(|sender| sender != caller_id)
                        && top_id.is_none_or(|id| message.id <= id)
                        && is_unread_mention(message.metadata, message.content, caller_id)
                }
                RecentFilter::Locations => is_location(&message),
            }
        });
        match self.filter {
            RecentFilter::UnreadMentions { window, .. } => window
                .select(matching, |row| project(row).id)
                .take(self.limit)
                .collect(),
            RecentFilter::Locations => matching.take(self.limit).collect(),
        }
    }

    /// Encodes the page in the response type paired with the original request.
    pub fn response(&self, messages: Vec<UkMessage>, chats: Vec<Chat>) -> Vec<u8> {
        let result = Some(messages_page(messages, chats));
        match self.filter {
            RecentFilter::UnreadMentions { .. } => {
                MessagesGetUnreadMentionsResponse { result }.encode_to_vec()
            }
            RecentFilter::Locations => {
                MessagesGetRecentLocationsResponse { result }.encode_to_vec()
            }
        }
    }
}

/// Reads the historical per-user content acknowledgement without inspecting other users' fields.
pub fn content_read_by_user(metadata: Option<&Value>, user_id: i64) -> bool {
    user_id > 0
        && metadata
            .and_then(|value| value.get(format!("content_read_by_user_{user_id}")))
            .and_then(Value::as_bool)
            .unwrap_or(false)
}

/// Recognizes unread mentions stored as metadata or as the historical text fallback.
pub fn is_unread_mention(metadata: Option<&Value>, content: &str, user_id: i64) -> bool {
    if user_id <= 0 || content_read_by_user(metadata, user_id) {
        return false;
    }
    if let Some(metadata) = metadata {
        if metadata.get("mention_all").and_then(Value::as_bool) == Some(true) {
            return true;
        }
        let mentions = metadata
            .get("mentions")
            .or_else(|| metadata.get("mention_user_ids"));
        if mentions.and_then(Value::as_array).is_some_and(|values| {
            values.iter().any(|value| {
                value
                    .as_i64()
                    .or_else(|| value.as_str().and_then(|raw| raw.parse().ok()))
                    == Some(user_id)
            })
        }) {
            return true;
        }
    }
    content.contains('@')
}

/// Recognizes the stored location type, coordinates, media tag, or legacy text marker.
fn is_location(message: &LegacyRecentMessage<'_>) -> bool {
    if message.message_type.eq_ignore_ascii_case("location")
        || message.message_type.eq_ignore_ascii_case("geo")
    {
        return true;
    }
    if let Some(metadata) = message.metadata {
        if metadata.get("location").is_some()
            || (metadata.get("latitude").is_some() && metadata.get("longitude").is_some())
        {
            return true;
        }
        if metadata
            .get("media_type")
            .and_then(Value::as_str)
            .is_some_and(|kind| {
                kind.eq_ignore_ascii_case("location") || kind.eq_ignore_ascii_case("geo_point")
            })
        {
            return true;
        }
    }
    message.content.to_ascii_lowercase().contains("[location]")
}
