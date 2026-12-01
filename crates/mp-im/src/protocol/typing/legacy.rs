//! Compatibility typing dispatch without a dependency on the HTTP host.

use std::collections::HashSet;

use im_protocol::protocol::{
    peer, uk_update, MessagesSetTypingRequest, MessagesSetTypingResponse, Peer, PeerUserCtor,
    UkUpdate, UpdateChannelUserTypingCtor, UpdateChatUserTypingCtor,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::user_typing_update;
use crate::routing::resolve_input_peer_with_default;

/// Selects the membership repository for a compatibility peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypingRoom {
    /// A basic group chat.
    Chat(i64),
    /// A channel or supergroup.
    Channel(i64),
}

/// A membership page with eligible targets and the original repository counts.
pub struct TypingRecipientPage {
    /// Targets allowed by the host's membership repository.
    pub user_ids: Vec<i64>,
    /// Rows scanned before applying eligibility rules.
    pub scanned: usize,
    /// Total membership rows reported by the repository.
    pub total: i64,
}

/// Dispatches a compatibility typing request through the supplied adapters.
pub fn handle_set_typing(
    context: &RpcContext,
    params: &[u8],
    default_app_id: impl FnOnce() -> i64,
    mut list_members: impl FnMut(TypingRoom, u32, u32) -> ProtocolResult<TypingRecipientPage>,
    mut publish: impl FnMut(i64, i64, i64, UkUpdate),
) -> ProtocolResult<Vec<u8>> {
    let sender = context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
    let context_app = context.app_id().filter(|app| *app > 0);
    let app = context_app.unwrap_or_else(default_app_id);
    tracing::debug!(
        app_id = app,
        sender_id = sender,
        "routing messages.setTyping"
    );
    let request = MessagesSetTypingRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let input_peer = request
        .peer
        .as_ref()
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".into(),
        })?;
    let action = request.action.ok_or_else(|| ProtocolError::RpcError {
        code: 400,
        message: "action is required".into(),
    })?;
    let (resolved, is_channel) = resolve_input_peer_with_default(input_peer, sender, context_app)?;
    let from_peer = Some(Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id: sender,
            app_id: context_app,
        })),
    });

    let (room, update) = match resolved.kind {
        Some(peer::Kind::PeerUser(target)) => {
            if target.user_id != sender {
                publish(
                    app,
                    target.user_id,
                    context.device_id(),
                    user_typing_update(sender, request.top_msg_id, action),
                );
            }
            return Ok(MessagesSetTypingResponse { result: true }.encode_to_vec());
        }
        Some(peer::Kind::PeerChat(chat)) => (
            TypingRoom::Chat(chat.chat_id),
            uk_update::Kind::UpdateChatUserTyping(UpdateChatUserTypingCtor {
                chat_id: chat.chat_id,
                from_id: from_peer,
                action: Some(action),
            }),
        ),
        Some(peer::Kind::PeerChannel(channel)) if is_channel => (
            TypingRoom::Channel(channel.channel_id),
            uk_update::Kind::UpdateChannelUserTyping(UpdateChannelUserTypingCtor {
                channel_id: channel.channel_id,
                top_msg_id: request.top_msg_id,
                from_id: from_peer,
                action: Some(action),
            }),
        ),
        _ => {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "invalid peer for setTyping".into(),
            })
        }
    };
    let mut recipients = HashSet::new();
    let mut page = 1_u32;
    let page_size = 200_u32;
    loop {
        let result = list_members(room, page, page_size)?;
        recipients.extend(result.user_ids.into_iter().filter(|id| *id != sender));
        if result.scanned == 0 || i64::from(page) * i64::from(page_size) >= result.total {
            break;
        }
        page = page.saturating_add(1);
    }
    let update = UkUpdate { kind: Some(update) };
    for target in recipients {
        publish(app, target, context.device_id(), update.clone());
    }
    Ok(MessagesSetTypingResponse { result: true }.encode_to_vec())
}
