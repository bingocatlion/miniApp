//! Applies canonical manual unread marks independently of read positions.

use im_protocol::protocol::{DialogUnreadState, StateEntry};
use prost::Message;

use crate::wire2_config::EnvelopeSyncScope;

use super::{
    dialog_pin::USER_PEER_TYPE,
    storage::{Result, UpdatesStorage},
    types::{LocalDialog, CHAT_PEER_TYPE},
};

/// Constructs the same stable account key used by the independent gateway.
fn entity_key(owner_id: i64, peer_type: i32, peer_id: i64) -> Option<String> {
    if owner_id <= 0 || peer_id <= 0 {
        return None;
    }
    match peer_type {
        USER_PEER_TYPE => Some(format!(
            "dialog:dm:{}:{}:unread",
            owner_id.min(peer_id),
            owner_id.max(peer_id)
        )),
        CHAT_PEER_TYPE => Some(format!("dialog:chat:{peer_id}:unread")),
        _ => None,
    }
}

/// Resolves a well-formed unread state key to an exact private peer or basic group.
pub(super) fn target(owner_id: i64, entry: &StateEntry) -> Option<(i32, i64)> {
    let chat = entry
        .entity_key
        .strip_prefix("dialog:chat:")
        .and_then(|id| id.strip_suffix(":unread"));
    let (peer_type, peer_id) = if let Some(chat) = chat {
        (CHAT_PEER_TYPE, chat.parse().ok()?)
    } else {
        let dm = entry
            .entity_key
            .strip_prefix("dialog:dm:")?
            .strip_suffix(":unread")?;
        let (lo, hi) = dm.split_once(':')?;
        let (lo, hi) = (lo.parse::<i64>().ok()?, hi.parse::<i64>().ok()?);
        let peer = if owner_id == lo {
            hi
        } else if owner_id == hi {
            lo
        } else {
            return None;
        };
        (USER_PEER_TYPE, peer)
    };
    (entity_key(owner_id, peer_type, peer_id).as_deref() == Some(entry.entity_key.as_str()))
        .then_some((peer_type, peer_id))
}

/// Projects a newer state value over the snapshot while preserving unread counts and read cursors.
pub(super) async fn project_after(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    owner_id: i64,
    dialog: &mut LocalDialog,
    snapshot_seq: i64,
) -> Result<()> {
    let Some(key) = entity_key(owner_id, dialog.peer_type, dialog.peer_id) else {
        return Ok(());
    };
    let entry = storage.get_envelope_state_entry(scope, &key).await?;
    if let Some(entry) = entry.filter(|entry| entry.seq > snapshot_seq) {
        if entry.removed {
            dialog.is_unread_mark = false;
        } else if let Some(value) = entry
            .data
            .as_deref()
            .and_then(|data| DialogUnreadState::decode(data).ok())
        {
            dialog.is_unread_mark = value.unread;
        }
    }
    Ok(())
}

/// Retains a group mark from an authorized snapshot without replacing a racing live update.
pub(super) async fn save_group_snapshot(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    owner_id: i64,
    group_id: i64,
    seq: i64,
    unread: bool,
) -> Result<()> {
    let Some(entity_key) = entity_key(owner_id, CHAT_PEER_TYPE, group_id) else {
        return Ok(());
    };
    let existing = storage.get_envelope_state_entry(scope, &entity_key).await?;
    if seq > 0 && existing.as_ref().map_or(unread, |entry| entry.seq < seq) {
        storage
            .save_envelope_state_entry(
                scope,
                &StateEntry {
                    seq,
                    entity_key,
                    removed: false,
                    rev: seq,
                    data: Some(DialogUnreadState { unread }.encode_to_vec()),
                },
            )
            .await?;
    }
    Ok(())
}
