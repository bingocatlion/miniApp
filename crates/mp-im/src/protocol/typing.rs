//! Realtime typing updates shared by the IM hosts.

use im_protocol::protocol::{uk_update, SendMessageAction, UkUpdate, UpdateUserTypingCtor};

pub mod legacy;
#[cfg(feature = "postgres")]
pub mod postgres;

/// Creates a direct-message typing signal for the authenticated sender.
pub fn user_typing_update(
    sender_id: i64,
    top_msg_id: Option<i32>,
    action: SendMessageAction,
) -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
            user_id: sender_id,
            top_msg_id,
            action: Some(action),
        })),
    }
}
