//! Projects committed Wire2 pin state over a cached direct dialog.

use super::dialog_snapshot;
use super::storage::{Result, UpdatesStorage};
use super::types::{LocalDialog, SdkUpdate};
use crate::wire2_config::EnvelopeSyncScope;
use im_protocol::protocol::{DialogPinnedState, StateEntry};
use prost::Message;
use std::cmp::Ordering;
use std::collections::BTreeSet;

pub(super) const DM_STATE_PREFIX: &str = "dialog:dm:";
pub(super) const USER_PEER_TYPE: i32 = 1;
const PIN_SUFFIX: &str = ":pinned";

/// Returns the entity key for an account and a private dialog's other participant.
fn dm_pin_key(owner_id: i64, peer_id: i64) -> String {
    let lo = owner_id.min(peer_id);
    let hi = owner_id.max(peer_id);
    format!("{DM_STATE_PREFIX}{lo}:{hi}{PIN_SUFFIX}")
}

/// Decodes a direct pin for this account, preserving the cached view for unknown values.
pub(super) fn decode_dm_pin(owner_id: i64, entry: &StateEntry) -> Option<(i64, DialogPinnedState)> {
    let conversation = entry
        .entity_key
        .strip_prefix(DM_STATE_PREFIX)?
        .strip_suffix(PIN_SUFFIX)?;
    let (lo, hi) = conversation.split_once(':')?;
    let (lo, hi) = (lo.parse::<i64>().ok()?, hi.parse::<i64>().ok()?);
    if lo <= 0 || lo > hi {
        return None;
    }
    let peer_id = if owner_id == lo {
        hi
    } else if owner_id == hi {
        lo
    } else {
        return None;
    };
    if entry.entity_key != dm_pin_key(owner_id, peer_id) {
        return None;
    }
    let pin = if entry.removed {
        DialogPinnedState::default()
    } else {
        match DialogPinnedState::decode(entry.data.as_deref()?) {
            Ok(pin) if (pin.pinned && pin.order > 0) || (!pin.pinned && pin.order == 0) => pin,
            _ => {
                tracing::debug!(seq = entry.seq, "ignored invalid Wire2 dialog pin value");
                return None;
            }
        }
    };
    Some((peer_id, pin))
}

/// Applies a decoded pin to its view while retaining the cached message and unread fields.
pub(super) fn apply_dm_pin(dialog: &mut LocalDialog, pin: &DialogPinnedState) {
    dialog.is_pinned = pin.pinned;
    dialog.pinned_order = pin.order;
}

/// Applies the latest device pin over a single direct dialog and reports whether it had a pin entry.
pub(super) async fn project_dm_pin(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    owner_id: i64,
    dialog: &mut LocalDialog,
) -> Result<bool> {
    project_dm_pin_after(storage, scope, owner_id, dialog, 0).await
}

/// Projects a pin only when its SEQ is newer than the dialog's snapshot.
pub(super) async fn project_dm_pin_after(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    owner_id: i64,
    dialog: &mut LocalDialog,
    as_of_seq: i64,
) -> Result<bool> {
    let key = dm_pin_key(owner_id, dialog.peer_id);
    let entry = storage.get_envelope_state_entry(scope, &key).await?;
    if let Some((_, pin)) = entry
        .as_ref()
        .filter(|entry| entry.seq > as_of_seq)
        .and_then(|entry| decode_dm_pin(owner_id, entry))
    {
        apply_dm_pin(dialog, &pin);
        return Ok(true);
    }
    Ok(false)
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
            project_dm_pin_after(storage, scope, owner_id, &mut dialog, record.seq).await?;
            return Ok(Some(dialog));
        }
    }
    let mut dialog = storage.get_dialog(USER_PEER_TYPE, peer_id).await?;
    if let Some(dialog) = dialog.as_mut() {
        project_dm_pin(storage, scope, owner_id, dialog).await?;
    }
    Ok(dialog)
}

/// Saves state and builds a single dialog notification for each pin affected by the batch.
pub(super) async fn save_entries_and_project_dialog_events<'entry>(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    owner_id: Option<i64>,
    entries: impl Iterator<Item = &'entry StateEntry> + Send,
    events: &mut Vec<SdkUpdate>,
) -> Result<()> {
    let mut changed_pins = BTreeSet::new();
    for entry in entries {
        storage.save_envelope_state_entry(scope, entry).await?;
        if let Some((peer_id, _)) = owner_id.and_then(|owner_id| decode_dm_pin(owner_id, entry)) {
            changed_pins.insert(peer_id);
        }
    }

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
                        project_dm_pin(storage, scope, owner_id, dialog).await?;
                    }
                    changed_pins.remove(&dialog.peer_id);
                }
            }
        }
        for peer_id in changed_pins {
            if let Some(dialog) = read_dm_dialog(storage, scope, owner_id, peer_id).await? {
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
