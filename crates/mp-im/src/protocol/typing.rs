//! Realtime typing updates shared by the IM hosts.

use im_protocol::protocol::{
    peer, uk_update, Peer, PeerUserCtor, SendMessageAction, UkUpdate, UpdateChatUserTypingCtor,
    UpdateUserTypingCtor,
};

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

/// Creates an ordinary group typing signal with the verified application on the actor peer.
pub(super) fn group_typing_update(
    app_id: i64,
    sender_id: i64,
    group_id: i64,
    action: SendMessageAction,
) -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateChatUserTyping(
            UpdateChatUserTypingCtor {
                chat_id: group_id,
                from_id: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: sender_id,
                        app_id: Some(app_id),
                    })),
                }),
                action: Some(action),
            },
        )),
    }
}
