//! Compatibility projection for pinned snapshots and their top messages.

use im_protocol::protocol::{
    dialog, dialog_peer, input_dialog_peer, messages_peer_dialogs, peer, uk_update, updates_state,
    Chat, Dialog, DialogCtor, DialogPeer, DialogPeerCtor, InputDialogPeer,
    MessagesGetPinnedDialogsResponse, MessagesPeerDialogs, MessagesPeerDialogsCtor, Peer,
    PeerChannelCtor, PeerChatCtor, PeerNotifySettings, PeerUserCtor, UkMessage, UkUpdate,
    UpdateDialogPinnedCtor, UpdatePinnedDialogsCtor, UpdatesState, UpdatesStateCtor, User,
};
use im_protocol::{ProtocolError, ProtocolResult};
use prost::Message;
use std::collections::HashSet;

use super::DialogData;
use crate::routing::resolve_input_peer_with_default;

/// Legacy dialog coordinates for storing and reporting an authorized pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DialogPinKey {
    User(i64),
    Chat(i64),
    Channel(i64),
}

impl DialogPinKey {
    /// Decodes coordinates from an existing snapshot without accepting invalid IDs.
    pub fn from_snapshot(data: &DialogData) -> Option<Self> {
        if data.peer_id <= 0 {
            return None;
        }
        match data.peer_type.as_str() {
            "user" => Some(Self::User(data.peer_id)),
            "chat" => Some(Self::Chat(data.peer_id)),
            "channel" => Some(Self::Channel(data.peer_id)),
            _ => None,
        }
    }

    /// Returns the storage discriminator and numeric target.
    pub fn storage_peer(self) -> (&'static str, i64) {
        match self {
            Self::User(id) => ("user", id),
            Self::Chat(id) => ("chat", id),
            Self::Channel(id) => ("channel", id),
        }
    }

    /// Builds the protocol peer for authorization or the legacy update.
    pub fn peer(self, app_id: Option<i64>) -> Peer {
        let kind = match self {
            Self::User(user_id) => peer::Kind::PeerUser(PeerUserCtor { user_id, app_id }),
            Self::Chat(chat_id) => peer::Kind::PeerChat(PeerChatCtor { chat_id, app_id }),
            Self::Channel(channel_id) => {
                peer::Kind::PeerChannel(PeerChannelCtor { channel_id, app_id })
            }
        };
        Peer { kind: Some(kind) }
    }
}

/// Resolves a pin target and checks any explicit application against the effective write scope.
pub fn resolve_dialog_pin_key(
    input: &InputDialogPeer,
    caller_id: i64,
    app_id: i64,
) -> ProtocolResult<Option<DialogPinKey>> {
    let input = match input.kind.as_ref() {
        Some(input_dialog_peer::Kind::InputDialogPeer(dialog)) => dialog
            .peer
            .as_ref()
            .ok_or_else(|| invalid_pin_peer("input dialog peer is missing peer"))?,
        Some(input_dialog_peer::Kind::InputDialogPeerFolder(_)) => return Ok(None),
        None => return Err(invalid_pin_peer("invalid input dialog peer")),
    };
    let (resolved, _) = resolve_input_peer_with_default(input, caller_id, Some(app_id))?;
    let (key, peer_app) = match resolved.kind {
        Some(peer::Kind::PeerUser(peer)) => (DialogPinKey::User(peer.user_id), peer.app_id),
        Some(peer::Kind::PeerChat(peer)) => (DialogPinKey::Chat(peer.chat_id), peer.app_id),
        Some(peer::Kind::PeerChannel(peer)) => {
            (DialogPinKey::Channel(peer.channel_id), peer.app_id)
        }
        _ => return Ok(None),
    };
    if peer_app != Some(app_id) {
        return Err(ProtocolError::RpcError {
            code: 403,
            message: "APP_ID_MISMATCH".into(),
        });
    }
    if key.storage_peer().1 <= 0 {
        return Err(invalid_pin_peer("dialog peer ID must be positive"));
    }
    Ok(Some(key))
}

/// Returns a bad request for malformed pin selectors.
fn invalid_pin_peer(message: &'static str) -> ProtocolError {
    ProtocolError::RpcError {
        code: 400,
        message: message.into(),
    }
}

/// Deduplicates explicit pins in request order and flags non-DM selectors for Wire2 routing.
pub fn resolve_pin_order(
    requested: &[InputDialogPeer],
    caller_id: i64,
    app_id: i64,
) -> ProtocolResult<(Vec<DialogPinKey>, bool)> {
    let mut order = Vec::with_capacity(requested.len());
    let mut seen = HashSet::new();
    let mut contains_other_peers = false;
    for peer in requested {
        let key = resolve_dialog_pin_key(peer, caller_id, app_id)?;
        contains_other_peers |= !matches!(key, Some(DialogPinKey::User(_)));
        if let Some(key) = key.filter(|key| seen.insert(*key)) {
            order.push(key);
        }
    }
    Ok((order, contains_other_peers))
}

/// Wraps an authorized protocol peer in a dialog selector.
fn pin_dialog_peer(key: DialogPinKey, app_id: Option<i64>) -> DialogPeer {
    DialogPeer {
        kind: Some(dialog_peer::Kind::DialogPeer(DialogPeerCtor {
            peer: Some(key.peer(app_id)),
        })),
    }
}

/// Builds the compatibility update for a single pin change.
pub fn pin_update(key: DialogPinKey, pinned: bool, app_id: Option<i64>) -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateDialogPinned(
            UpdateDialogPinnedCtor {
                pinned: Some(pinned),
                folder_id: None,
                peer: Some(pin_dialog_peer(key, app_id)),
            },
        )),
    }
}

/// Builds the compatibility update from the same authorized order used by storage.
pub fn pin_order_update(
    order: &[DialogPinKey],
    folder_id: Option<i32>,
    app_id: Option<i64>,
) -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdatePinnedDialogs(
            UpdatePinnedDialogsCtor {
                folder_id,
                order: order
                    .iter()
                    .map(|key| pin_dialog_peer(*key, app_id))
                    .collect(),
            },
        )),
    }
}

/// Rejects snapshots from another application or explicitly owned by another account.
pub fn is_pinned_snapshot_for(dialog: &DialogData, app_id: i64, account_id: i64) -> bool {
    app_id > 0
        && account_id > 0
        && dialog.app_id == app_id
        && dialog.pinned_order.is_some()
        && dialog.owner_user_id.is_none_or(|owner| owner == account_id)
}

/// Checks the storage coordinates of a recent or indexed message against the pinned dialog.
pub fn contains_message(
    dialog: &DialogData,
    account_id: i64,
    message_app_id: i64,
    sender_id: i64,
    target_type: &str,
    target_id: Option<&str>,
) -> bool {
    if dialog.app_id != message_app_id || !dialog.peer_type.eq_ignore_ascii_case(target_type) {
        return false;
    }
    let Some(target_id) = target_id.and_then(|value| value.parse::<i64>().ok()) else {
        return false;
    };
    if dialog.peer_type == "user" {
        (sender_id == account_id && target_id == dialog.peer_id)
            || (sender_id == dialog.peer_id && target_id == account_id)
    } else {
        dialog.peer_id == target_id
    }
}

/// Selects the latest matching row, or the latest valid row when no position was recorded.
pub fn top_from_recent<'a, T, Order: Ord>(
    dialog: &DialogData,
    messages: &'a [T],
    id: impl Fn(&T) -> i32,
    order: impl Fn(&T) -> Order,
) -> Option<&'a T> {
    messages
        .iter()
        .filter(|row| {
            let id = i64::from(id(row));
            id > 0 && (dialog.top_message <= 0 || dialog.top_message == id)
        })
        .max_by_key(|row| order(row))
}

/// Encodes the existing pinned dialog fields from the authorized snapshot.
pub fn pinned_dialog(
    data: &DialogData,
    peer: Peer,
    wire_app_id: Option<i64>,
    top_message: i32,
    notify_settings: PeerNotifySettings,
) -> Dialog {
    let narrow = |value: i64| value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    Dialog {
        kind: Some(dialog::Kind::Dialog(DialogCtor {
            app_id: wire_app_id,
            peer: Some(peer),
            pinned: Some(true),
            top_message,
            read_inbox_max_id: narrow(data.read_inbox_max),
            unread_count: data.unread_count,
            pts: Some(narrow(data.pts)),
            notify_settings: Some(notify_settings),
            ..Default::default()
        })),
    }
}

/// Builds the shared legacy response payload used by peer and pinned dialog RPCs.
pub fn peer_dialogs_result(
    dialogs: Vec<Dialog>,
    messages: Vec<UkMessage>,
    chats: Vec<Chat>,
    users: Vec<User>,
) -> MessagesPeerDialogs {
    MessagesPeerDialogs {
        kind: Some(messages_peer_dialogs::Kind::MessagesPeerDialogs(
            MessagesPeerDialogsCtor {
                dialogs,
                messages,
                chats,
                users,
                state: Some(UpdatesState {
                    kind: Some(updates_state::Kind::UpdatesState(UpdatesStateCtor {
                        date: chrono::Utc::now().timestamp() as i32,
                        ..Default::default()
                    })),
                }),
            },
        )),
    }
}

/// Serializes the pinned dialog method's own response instead of relying on an equivalent wrapper.
pub fn pinned_dialogs_response(
    dialogs: Vec<Dialog>,
    messages: Vec<UkMessage>,
    chats: Vec<Chat>,
    users: Vec<User>,
) -> Vec<u8> {
    MessagesGetPinnedDialogsResponse {
        result: Some(peer_dialogs_result(dialogs, messages, chats, users)),
    }
    .encode_to_vec()
}
