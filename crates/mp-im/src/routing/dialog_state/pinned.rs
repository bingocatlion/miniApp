//! Compatibility projection for pinned snapshots and their top messages.

use im_protocol::protocol::{
    dialog, messages_peer_dialogs, updates_state, Chat, Dialog, DialogCtor,
    MessagesGetPinnedDialogsResponse, MessagesPeerDialogs, MessagesPeerDialogsCtor, Peer,
    PeerNotifySettings, UkMessage, UpdatesState, UpdatesStateCtor, User,
};
use prost::Message;

use super::DialogData;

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
