//! Shared message history selectors and legacy paging.

use im_protocol::protocol::{
    messages_messages, Chat, MessagesGetHistoryRequest, MessagesGetHistoryResponse,
    MessagesMessages, MessagesMessagesCtor, UkMessage,
};
use prost::Message;

pub mod discussion;
pub mod legacy_queries;
pub mod lookup;
pub mod read;
pub mod recent;
pub mod replies;
pub mod views;

/// Exclusive message ID bounds and the number of matching rows to skip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LegacyHistoryWindow {
    pub before_id: Option<i32>,
    pub after_id: i32,
    pub skip: u32,
}

impl LegacyHistoryWindow {
    /// Collapses the exclusive upper bounds and normalizes the offset.
    pub fn new(max_id: i32, min_id: i32, offset_id: i32, add_offset: i32) -> Self {
        Self {
            before_id: [max_id, offset_id].into_iter().filter(|id| *id > 0).min(),
            after_id: min_id,
            skip: add_offset.max(0) as u32,
        }
    }

    /// Restricts ordered rows to the requested window and skips matching rows.
    pub fn select<T>(
        self,
        rows: impl IntoIterator<Item = T>,
        mut message_id: impl FnMut(&T) -> i32,
    ) -> impl Iterator<Item = T> {
        rows.into_iter()
            .filter(move |row| {
                if self.before_id.is_none() && self.after_id <= 0 {
                    return true;
                }
                let id = message_id(row);
                self.before_id.is_none_or(|before| id < before)
                    && (self.after_id <= 0 || id > self.after_id)
            })
            .skip(self.skip as usize)
    }
}

/// Distinguishes explicit V2 history coordinates from the legacy peer and message IDs.
pub fn selects_canonical_history(request: &MessagesGetHistoryRequest) -> bool {
    request.conversation.is_some()
        || request.before_conv_seq != 0
        || request.after_conv_seq != 0
        || request.around_conv_seq != 0
}

/// Encodes authorized legacy messages and their chat metadata as a history response.
pub fn history_response(messages: Vec<UkMessage>, chats: Vec<Chat>) -> Vec<u8> {
    MessagesGetHistoryResponse {
        result: Some(messages_page(messages, chats)),
        ..Default::default()
    }
    .encode_to_vec()
}

/// Builds the shared compatibility messages page.
fn messages_page(messages: Vec<UkMessage>, chats: Vec<Chat>) -> MessagesMessages {
    MessagesMessages {
        kind: Some(messages_messages::Kind::MessagesMessages(
            MessagesMessagesCtor {
                messages,
                topics: vec![],
                chats,
                users: vec![],
            },
        )),
    }
}
