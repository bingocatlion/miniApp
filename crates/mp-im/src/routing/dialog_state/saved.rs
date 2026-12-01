//! Compatibility selectors, paging and projection for saved dialogs.

use std::{cmp::Reverse, collections::HashSet};

use im_protocol::protocol::{
    messages_saved_dialogs, saved_dialog, Chat, InputPeer, MessagesGetSavedDialogsByIdRequest,
    MessagesGetSavedDialogsRequest, MessagesSavedDialogs, MessagesSavedDialogsCtor,
    MessagesSavedDialogsNotModifiedCtor, MessagesSavedDialogsSliceCtor, SavedDialog,
    SavedDialogCtor, UkMessage, User,
};
use im_protocol::{ProtocolError, ProtocolResult};

use super::{resolve_scoped_dialog_peer, DialogPeerKey};

/// Resolves group and channel selectors in the active app. Legacy user selectors are neutral.
fn saved_peer(
    input: &InputPeer,
    caller_id: i64,
    app_id: i64,
) -> ProtocolResult<Option<DialogPeerKey>> {
    let (key, _) = resolve_scoped_dialog_peer(input, caller_id, app_id, Some(app_id))?;
    Ok((!matches!(key, DialogPeerKey::User(_))).then_some(key))
}

/// An app-scoped parent and cursor for the compatibility list.
pub struct SavedDialogsPage {
    parent: Option<DialogPeerKey>,
    cursor: Option<DialogPeerKey>,
    offset_date: i64,
    offset_id: i64,
    limit: usize,
}

impl SavedDialogsPage {
    /// Validates the full list request before the host reads group or channel data.
    pub fn from_request(
        request: &MessagesGetSavedDialogsRequest,
        caller_id: i64,
        app_id: i64,
    ) -> ProtocolResult<Self> {
        if request.limit <= 0 {
            return Err(bad_request("limit must be positive"));
        }
        let offset = request
            .offset_peer
            .as_ref()
            .ok_or_else(|| bad_request("offset_peer is required"))?;
        let parent = match request.parent_peer.as_ref() {
            Some(peer) => saved_peer(peer, caller_id, app_id)?,
            None => None,
        };
        Ok(Self {
            parent,
            cursor: saved_peer(offset, caller_id, app_id)?,
            offset_date: i64::from(request.offset_date),
            offset_id: i64::from(request.offset_id),
            limit: request.limit.min(100) as usize,
        })
    }

    /// Selects from the already authorized group and channel rows, then returns the remaining count.
    pub fn select<T>(
        &self,
        mut visible: Vec<T>,
        coordinates: impl Fn(&T) -> (DialogPeerKey, i64),
    ) -> (usize, Vec<T>) {
        if let Some(parent) = self.parent {
            visible.retain(|item| coordinates(item).0 == parent);
        }
        visible.sort_by_key(|item| {
            let (key, updated_at) = coordinates(item);
            (
                Reverse(updated_at),
                Reverse(key.storage_peer().1),
                matches!(key, DialogPeerKey::Channel(_)),
            )
        });
        if let Some(index) = self.cursor.and_then(|cursor| {
            visible
                .iter()
                .position(|item| coordinates(item).0 == cursor)
        }) {
            visible.drain(..=index);
        } else {
            let offset_id = if self.offset_id > 0 {
                Some(self.offset_id)
            } else {
                self.cursor.map(|peer| peer.storage_peer().1)
            };
            visible.retain(|item| {
                let (key, updated_at) = coordinates(item);
                if self.offset_date > 0 && updated_at != self.offset_date {
                    return updated_at < self.offset_date;
                }
                offset_id.map_or(self.offset_date <= 0, |offset| {
                    key.storage_peer().1 < offset
                })
            });
        }
        let count = visible.len();
        visible.truncate(self.limit);
        (count, visible)
    }
}

/// Validates every requested ID and keeps the first matching occurrence in request order.
pub fn saved_dialog_keys(
    request: &MessagesGetSavedDialogsByIdRequest,
    caller_id: i64,
    app_id: i64,
) -> ProtocolResult<Vec<DialogPeerKey>> {
    if request.ids.is_empty() {
        return Err(bad_request("ids must not be empty"));
    }
    let parent = match request.parent_peer.as_ref() {
        Some(peer) => saved_peer(peer, caller_id, app_id)?,
        None => None,
    };
    let mut seen = HashSet::new();
    let mut keys = Vec::new();
    for input in &request.ids {
        let Some(key) = saved_peer(input, caller_id, app_id)? else {
            continue;
        };
        if parent.is_none_or(|parent| parent == key) && seen.insert(key) {
            keys.push(key);
        }
    }
    Ok(keys)
}

/// Uses the existing bad-request envelope for unparseable selectors and page sizes.
fn bad_request(message: &str) -> ProtocolError {
    ProtocolError::RpcError {
        code: 400,
        message: message.into(),
    }
}

/// Builds the wire projection for a visible saved dialog.
pub fn saved_dialog(key: DialogPeerKey, top_message: i32, app_id: Option<i64>) -> SavedDialog {
    SavedDialog {
        kind: Some(saved_dialog::Kind::SavedDialog(SavedDialogCtor {
            pinned: None,
            peer: Some(key.peer(app_id)),
            top_message: top_message.max(0),
        })),
    }
}

/// Builds the shared result for both compatibility methods.
pub fn saved_dialogs_result(
    dialogs: Vec<SavedDialog>,
    messages: Vec<UkMessage>,
    chats: Vec<Chat>,
    users: Vec<User>,
    total_count: usize,
) -> MessagesSavedDialogs {
    let kind = if total_count > dialogs.len() {
        messages_saved_dialogs::Kind::MessagesSavedDialogsSlice(MessagesSavedDialogsSliceCtor {
            count: i32::try_from(total_count).unwrap_or(i32::MAX),
            dialogs,
            messages,
            chats,
            users,
        })
    } else {
        messages_saved_dialogs::Kind::MessagesSavedDialogs(MessagesSavedDialogsCtor {
            dialogs,
            messages,
            chats,
            users,
        })
    };
    MessagesSavedDialogs { kind: Some(kind) }
}

/// Preserves the legacy cached-page response when the selected rows match the request hash.
pub fn saved_dialogs_not_modified(count: usize) -> MessagesSavedDialogs {
    MessagesSavedDialogs {
        kind: Some(
            messages_saved_dialogs::Kind::MessagesSavedDialogsNotModified(
                MessagesSavedDialogsNotModifiedCtor {
                    count: i32::try_from(count).unwrap_or(i32::MAX),
                },
            ),
        ),
    }
}
