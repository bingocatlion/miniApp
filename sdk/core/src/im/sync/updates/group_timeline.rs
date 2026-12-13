//! Membership projection and invalidation for account-scoped Wire2 basic-group timelines.

use super::storage::{ensure_dialog_exists_for_peer, Result, UpdatesStorage};
use super::types::{LocalDialog, SdkUpdate, CHAT_PEER_TYPE};
use crate::wire2_config::EnvelopeSyncScope;
use im_protocol::protocol::{
    chat, chat_full, chat_participant, chat_participants, messages_chat_full, MessagesChatFull,
    StateEntry,
};
use prost::Message;
use std::collections::BTreeSet;

/// Reads a canonical basic-group state key.
pub(super) fn state_group_id(entry: &StateEntry) -> Option<i64> {
    let id: i64 = entry.entity_key.strip_prefix("chat:")?.parse().ok()?;
    (id > 0 && entry.entity_key == format!("chat:{id}")).then_some(id)
}

/// Projects a membership-only dialog from the gateway's authorized account snapshot.
pub(super) async fn project_discovered_group(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    group_id: i64,
    snapshot_seq: i64,
    date: i64,
) -> Result<Option<LocalDialog>> {
    if let Some(tombstone) = storage
        .get_envelope_state_entry(scope, &format!("chat:{group_id}"))
        .await?
        .filter(|entry| entry.removed)
    {
        if tombstone.seq >= snapshot_seq {
            return Ok(None);
        }
        // This authorized page supersedes a retained removal. A future roster update
        // will replace this reference at its own account sequence.
        storage
            .save_envelope_state_entry(
                scope,
                &StateEntry {
                    seq: snapshot_seq,
                    removed: false,
                    ..tombstone
                },
            )
            .await?;
    }
    ensure_dialog_exists_for_peer(storage, CHAT_PEER_TYPE, group_id, date).await?;
    storage.get_dialog(CHAT_PEER_TYPE, group_id).await
}

/// Checks the stored group's scope and current roster before creating an empty local dialog.
fn verified_group_date(
    entry: &StateEntry,
    scope: &EnvelopeSyncScope,
    group_id: i64,
    owner_id: i64,
) -> Option<i64> {
    let snapshot = MessagesChatFull::decode(entry.data.as_deref()?).ok()?;
    let messages_chat_full::Kind::MessagesChatFull(snapshot) = snapshot.kind?;
    let chat_full::Kind::ChatFull(full) = snapshot.full_chat?.kind? else {
        return None;
    };
    let chat_participants::Kind::ChatParticipants(roster) = full.participants?.kind? else {
        return None;
    };
    if full.id != group_id || roster.chat_id != group_id {
        return None;
    }
    // A private state entry alone does not establish membership without a matching roster.
    let contains_owner = roster.participants.iter().any(|member| {
        let user_id = match &member.kind {
            Some(chat_participant::Kind::ChatParticipantCreator(member)) => member.user_id,
            Some(chat_participant::Kind::ChatParticipantAdmin(member)) => member.user_id,
            Some(chat_participant::Kind::ChatParticipant(member)) => member.user_id,
            None => return false,
        };
        user_id == owner_id
    });
    let [only_chat] = snapshot.chats.as_slice() else {
        return None;
    };
    let Some(chat::Kind::Chat(chat)) = &only_chat.kind else {
        return None;
    };
    (contains_owner
        && chat.id == group_id
        && chat.app_id == Some(scope.app_id)
        && !chat.left.unwrap_or(false)
        && !chat.deactivated.unwrap_or(false))
    .then_some(i64::from(chat.date))
}

/// Deletes the derived timeline and hole state for this basic group.
pub(super) async fn clear_projection(storage: &dyn UpdatesStorage, group_id: i64) -> Result<()> {
    storage
        .delete_messages_by_peer(CHAT_PEER_TYPE, group_id)
        .await?;
    storage.delete_all_holes(CHAT_PEER_TYPE, group_id).await
}

/// Projects changed active groups and applies tombstones before publishing dialog or message events.
pub(super) async fn project_group_changes(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    owner_id: Option<i64>,
    changed: BTreeSet<i64>,
    events: &mut Vec<SdkUpdate>,
) -> Result<()> {
    let mut candidates = changed.clone();
    candidates.extend(events.iter().filter_map(|event| match event {
        SdkUpdate::NewMessage { message } if message.peer_type == CHAT_PEER_TYPE => {
            Some(message.peer_id)
        }
        _ => None,
    }));

    for group_id in candidates {
        let Some(entry) = storage
            .get_envelope_state_entry(scope, &format!("chat:{group_id}"))
            .await?
        else {
            continue;
        };
        if !entry.removed {
            if let Some(date) = owner_id
                .filter(|_| changed.contains(&group_id))
                .and_then(|owner| verified_group_date(&entry, scope, group_id, owner))
            {
                ensure_dialog_exists_for_peer(storage, CHAT_PEER_TYPE, group_id, date).await?;
                if !events.iter().any(|event| matches!(
                    event, SdkUpdate::DialogUpdated { dialog } if dialog.peer_type == CHAT_PEER_TYPE && dialog.peer_id == group_id
                )) {
                    if let Some(dialog) = storage.get_dialog(CHAT_PEER_TYPE, group_id).await? {
                        events.push(SdkUpdate::DialogUpdated { dialog });
                    }
                }
            }
            continue;
        }
        clear_projection(storage, group_id).await?;
        storage
            .delete_envelope_group_history(scope, group_id)
            .await?;
        events.retain(|event| match event {
            SdkUpdate::NewMessage { message } => {
                (message.peer_type, message.peer_id) != (CHAT_PEER_TYPE, group_id)
            }
            SdkUpdate::DialogUpdated { dialog } => {
                (dialog.peer_type, dialog.peer_id) != (CHAT_PEER_TYPE, group_id)
            }
            _ => true,
        });
        if changed.contains(&group_id) {
            events.push(SdkUpdate::HistoryInvalidated {
                peer_type: CHAT_PEER_TYPE,
                peer_id: group_id,
                min_id: 1,
                max_id: i64::MAX,
                reason: "group_membership_removed".into(),
            });
            if let Some(dialog) = storage.get_dialog(CHAT_PEER_TYPE, group_id).await? {
                events.push(SdkUpdate::DialogUpdated { dialog });
            }
        }
        tracing::debug!(
            app_id = scope.app_id,
            group_id,
            "invalidated revoked group timeline"
        );
    }
    Ok(())
}
