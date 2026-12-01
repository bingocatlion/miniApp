//! Compatibility dialog-list ordering, cursor and response rules.

use std::cmp::Reverse;

use im_protocol::protocol::{
    input_peer, messages_dialogs, Chat, Dialog, MessagesDialogs, MessagesDialogsCtor,
    MessagesDialogsSliceCtor, MessagesGetDialogsRequest, UkMessage, User,
};

use super::{resolve_scoped_dialog_peer, DialogData, DialogPeerKey};

/// Orders pinned snapshots first, then newest activity and stable peer coordinates.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DialogListOrder<'a> {
    unpinned: bool,
    pin: i32,
    updated_at: Reverse<i64>,
    top_message: Reverse<i64>,
    peer_type: &'a str,
    peer_id: i64,
}

impl<'a> DialogListOrder<'a> {
    /// Builds the order used for both stored and derived snapshots.
    pub fn new(
        pin: Option<i32>,
        updated_at: i64,
        top_message: i64,
        peer_type: &'a str,
        peer_id: i64,
    ) -> Self {
        Self {
            unpinned: pin.is_none(),
            pin: pin.unwrap_or(i32::MAX),
            updated_at: Reverse(updated_at),
            top_message: Reverse(top_message),
            peer_type,
            peer_id,
        }
    }

    /// Builds a boundary from persisted coordinates.
    pub fn from_snapshot(snapshot: &'a DialogData) -> Self {
        Self::new(
            snapshot.pinned_order,
            snapshot.updated_at,
            snapshot.top_message,
            &snapshot.peer_type,
            snapshot.peer_id,
        )
    }
}

/// Holds the legacy offset coordinates. A peer is usable only in the connection application.
pub struct LegacyDialogOffset {
    pub peer: Option<DialogPeerKey>,
    date: i64,
    message: i64,
}

impl LegacyDialogOffset {
    /// Decodes the optional peer along with the date and message supplied by the client.
    pub fn from_request(request: &MessagesGetDialogsRequest, caller_id: i64, app_id: i64) -> Self {
        let peer = request
            .offset_peer
            .as_ref()
            .filter(|input| !matches!(input.kind, Some(input_peer::Kind::InputPeerSelf(_))))
            .and_then(|input| {
                resolve_scoped_dialog_peer(input, caller_id, app_id, Some(app_id))
                    .ok()
                    .map(|(key, _)| key)
            });
        Self {
            peer,
            date: i64::from(request.offset_date),
            message: i64::from(request.offset_id),
        }
    }

    /// Uses a previously authorized stored boundary when the cursor left the visible page set.
    /// Falls back to client-provided positions when no such boundary can be loaded.
    pub fn includes(
        &self,
        order: DialogListOrder<'_>,
        authorized_boundary: Option<DialogListOrder<'_>>,
    ) -> bool {
        if let Some(boundary) = authorized_boundary {
            return order > boundary;
        }
        if self.date <= 0 && self.message <= 0 {
            return true;
        }
        if self.date > 0 && order.updated_at.0 != self.date {
            return order.updated_at.0 < self.date;
        }
        if self.message > 0 && order.top_message.0 != self.message {
            return order.top_message.0 < self.message;
        }
        self.peer
            .is_some_and(|peer| (order.peer_type, order.peer_id) > peer.storage_peer())
    }
}

/// Encodes the selected rows and the total number of accessible snapshots before the cursor.
pub fn legacy_dialogs_result(
    dialogs: Vec<Dialog>,
    messages: Vec<UkMessage>,
    chats: Vec<Chat>,
    users: Vec<User>,
    total_count: usize,
) -> MessagesDialogs {
    let kind = if total_count > dialogs.len() {
        messages_dialogs::Kind::MessagesDialogsSlice(MessagesDialogsSliceCtor {
            count: i32::try_from(total_count).unwrap_or(i32::MAX),
            dialogs,
            messages,
            chats,
            users,
        })
    } else {
        messages_dialogs::Kind::MessagesDialogs(MessagesDialogsCtor {
            dialogs,
            messages,
            chats,
            users,
        })
    };
    MessagesDialogs { kind: Some(kind) }
}
