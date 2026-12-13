//! Projects committed Wire2 pins over cached private and basic-group dialogs.

use super::dialog_snapshot;
use super::dialog_unread;
use super::group_timeline;
use super::storage::{Result, UpdatesStorage};
use super::types::{LocalDialog, SdkUpdate, CHAT_PEER_TYPE};
use crate::wire2_config::EnvelopeSyncScope;
use im_protocol::protocol::{DialogPinnedState, StateEntry};
use prost::Message;
use std::cmp::Ordering;
use std::collections::BTreeSet;

pub(super) const DM_STATE_PREFIX: &str = "dialog:dm:";
pub(super) const GROUP_STATE_PREFIX: &str = "dialog:chat:";
pub(super) const USER_PEER_TYPE: i32 = 1;
const PIN_SUFFIX: &str = ":pinned";

/// Returns the entity key for an account and a private dialog's other participant.
fn dm_pin_key(owner_id: i64, peer_id: i64) -> String {
    let lo = owner_id.min(peer_id);
    let hi = owner_id.max(peer_id);
    format!("{DM_STATE_PREFIX}{lo}:{hi}{PIN_SUFFIX}")
}

/// Returns the stable state key for one supported dialog in this scope.
fn pin_key(owner_id: i64, peer_type: i32, peer_id: i64) -> Option<String> {
    if owner_id <= 0 || peer_id <= 0 {
        return None;
    }
    match peer_type {
        USER_PEER_TYPE => Some(dm_pin_key(owner_id, peer_id)),
        CHAT_PEER_TYPE => Some(format!("{GROUP_STATE_PREFIX}{peer_id}{PIN_SUFFIX}")),
        _ => None,
    }
}

/// Selects only state entries representing a scoped dialog pin.
pub(super) fn is_pin_key(key: &str) -> bool {
    key.ends_with(PIN_SUFFIX)
        && (key.starts_with(DM_STATE_PREFIX) || key.starts_with(GROUP_STATE_PREFIX))
}

/// Decodes a committed pin for this account, preserving the cached view for unknown values.
pub(super) fn decode_pin(
    owner_id: i64,
    entry: &StateEntry,
) -> Option<((i32, i64), DialogPinnedState)> {
    let key = entry.entity_key.strip_suffix(PIN_SUFFIX)?;
    let (peer_type, peer_id) = if let Some(group) = key.strip_prefix(GROUP_STATE_PREFIX) {
        (CHAT_PEER_TYPE, group.parse().ok()?)
    } else {
        let (lo, hi) = key.strip_prefix(DM_STATE_PREFIX)?.split_once(':')?;
        let (lo, hi) = (lo.parse::<i64>().ok()?, hi.parse::<i64>().ok()?);
        let peer_id = if owner_id == lo {
            hi
        } else if owner_id == hi {
            lo
        } else {
            return None;
        };
        (USER_PEER_TYPE, peer_id)
    };
    if pin_key(owner_id, peer_type, peer_id).as_deref() != Some(entry.entity_key.as_str()) {
        return None;
    }
    let pin = if entry.removed {
        DialogPinnedState::default()
    } else {
        match DialogPinnedState::decode(entry.data.as_deref()?) {
            Ok(pin) if valid_pin(pin.pinned, pin.order) => pin,
            _ => {
                tracing::debug!(seq = entry.seq, "ignored invalid Wire2 dialog pin value");
                return None;
            }
        }
    };
    Some(((peer_type, peer_id), pin))
}

/// Checks that an unpinned dialog has no rank and a pinned dialog has a positive rank.
pub(super) fn valid_pin(pinned: bool, rank: i32) -> bool {
    if pinned {
        rank > 0
    } else {
        rank == 0
    }
}

/// Applies a decoded pin while retaining message and unread fields.
pub(super) fn apply_pin(dialog: &mut LocalDialog, pin: &DialogPinnedState) {
    dialog.is_pinned = pin.pinned;
    dialog.pinned_order = pin.order;
}

/// Projects a pin only when its SEQ is newer than the dialog's snapshot.
pub(super) async fn project_after(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    owner_id: i64,
    dialog: &mut LocalDialog,
    as_of_seq: i64,
) -> Result<()> {
    let Some(key) = pin_key(owner_id, dialog.peer_type, dialog.peer_id) else {
        return Ok(());
    };
    let entry = storage.get_envelope_state_entry(scope, &key).await?;
    if let Some((_, pin)) = entry
        .as_ref()
        .filter(|entry| entry.seq > as_of_seq)
        .and_then(|entry| decode_pin(owner_id, entry))
    {
        apply_pin(dialog, &pin);
    }
    Ok(())
}

/// Retains the snapshot's group rank without overwriting a racing live account update.
pub(super) async fn save_group_snapshot(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    owner_id: i64,
    group_id: i64,
    seq: i64,
    pin: &DialogPinnedState,
) -> Result<()> {
    let Some(entity_key) = pin_key(owner_id, CHAT_PEER_TYPE, group_id) else {
        return Ok(());
    };
    let existing = storage.get_envelope_state_entry(scope, &entity_key).await?;
    if seq > 0
        && existing
            .as_ref()
            .map_or(pin.pinned, |entry| entry.seq < seq)
    {
        storage
            .save_envelope_state_entry(
                scope,
                &StateEntry {
                    seq,
                    entity_key,
                    removed: false,
                    rev: seq,
                    data: Some(pin.encode_to_vec()),
                },
            )
            .await?;
    }
    Ok(())
}

/// Selects the authenticated canonical view before projecting a newer state entry.
pub(super) async fn read_dm_dialog(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    owner_id: i64,
    peer_id: i64,
) -> Result<Option<LocalDialog>> {
    if let Some(record) = storage.get_envelope_dialog_record(scope, peer_id).await? {
        if let Some(mut dialog) = dialog_snapshot::local_dialog(&record, scope, owner_id) {
            project_after(storage, scope, owner_id, &mut dialog, record.seq).await?;
            dialog_unread::project_after(storage, scope, owner_id, &mut dialog, record.seq).await?;
            return Ok(Some(dialog));
        }
    }
    let mut dialog = storage.get_dialog(USER_PEER_TYPE, peer_id).await?;
    if let Some(dialog) = dialog.as_mut() {
        project_after(storage, scope, owner_id, dialog, 0).await?;
        dialog_unread::project_after(storage, scope, owner_id, dialog, 0).await?;
    }
    Ok(dialog)
}

/// Saves account state, invalidates revoked groups and projects affected dialog preferences.
pub(super) async fn save_entries_and_project_dialog_events<'entry>(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    owner_id: Option<i64>,
    entries: impl Iterator<Item = &'entry StateEntry> + Send,
    events: &mut Vec<SdkUpdate>,
) -> Result<()> {
    let mut changed_dialogs = BTreeSet::new();
    let mut changed_groups = BTreeSet::new();
    for entry in entries {
        storage.save_envelope_state_entry(scope, entry).await?;
        if let Some(group_id) = group_timeline::state_group_id(entry) {
            changed_groups.insert(group_id);
        }
        if let Some((target, _)) = owner_id.and_then(|owner_id| decode_pin(owner_id, entry)) {
            changed_dialogs.insert(target);
        }
        if let Some(target) = owner_id.and_then(|owner_id| dialog_unread::target(owner_id, entry)) {
            changed_dialogs.insert(target);
        }
    }
    group_timeline::project_group_changes(storage, scope, owner_id, changed_groups, events).await?;

    if let Some(owner_id) = owner_id {
        // In a mixed packet, the message's dialog event already carries the final view.
        for event in &mut *events {
            if let SdkUpdate::DialogUpdated { dialog } = event {
                if dialog.peer_type == USER_PEER_TYPE {
                    if let Some(projected) =
                        read_dm_dialog(storage, scope, owner_id, dialog.peer_id).await?
                    {
                        *dialog = projected;
                    } else {
                        project_after(storage, scope, owner_id, dialog, 0).await?;
                        dialog_unread::project_after(storage, scope, owner_id, dialog, 0).await?;
                    }
                } else if dialog.peer_type == CHAT_PEER_TYPE {
                    project_after(storage, scope, owner_id, dialog, 0).await?;
                    dialog_unread::project_after(storage, scope, owner_id, dialog, 0).await?;
                }
                changed_dialogs.remove(&(dialog.peer_type, dialog.peer_id));
            }
        }
        for (kind, peer_id) in changed_dialogs {
            let dialog = if kind == USER_PEER_TYPE {
                read_dm_dialog(storage, scope, owner_id, peer_id).await?
            } else {
                let mut dialog = storage.get_dialog(kind, peer_id).await?;
                if let Some(item) = dialog.as_mut() {
                    project_after(storage, scope, owner_id, item, 0).await?;
                    dialog_unread::project_after(storage, scope, owner_id, item, 0).await?;
                }
                dialog
            };
            if let Some(dialog) = dialog {
                events.push(SdkUpdate::DialogUpdated { dialog });
            }
        }
    }
    Ok(())
}

/// Orders dialog rows before paging, matching the local storage's dialog sort order.
pub(super) fn compare_dialogs(a: &LocalDialog, b: &LocalDialog) -> Ordering {
    b.pinned_order
        .cmp(&a.pinned_order)
        .then_with(|| b.updated_at.cmp(&a.updated_at))
        .then_with(|| b.top_message.cmp(&a.top_message))
        .then_with(|| a.peer_type.cmp(&b.peer_type))
        .then_with(|| a.peer_id.cmp(&b.peer_id))
}
