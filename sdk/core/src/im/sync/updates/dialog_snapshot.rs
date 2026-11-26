//! Scoped dialog bootstrap and merge with the live canonical account stream.

use super::dialog_pin::{self, USER_PEER_TYPE};
use super::envelope_history;
use super::envelope_sync::{private_peer, reply_target, PlainReadReceipt, ReadDirection};
use super::storage::{Result, UpdatesStorage, UpdatesWriteBatch};
use super::types::{EnvelopeDialogRecord, LocalDialog, LocalMessage, SdkUpdate};
use crate::errors::SdkError;
use crate::wire2_config::EnvelopeSyncScope;
use im_protocol::protocol::{
    ConversationPolicy, DialogItem, MessagesGetDialogsResponse, StoredMessage,
};

pub(super) const PROGRESS_KEY: i64 = 0;
pub(super) const PAGE_SIZE: i32 = 20;

/// Projects the canonical cache without copying its sequence into the legacy message keyspace.
pub(super) fn local_dialog(
    record: &EnvelopeDialogRecord,
    scope: &EnvelopeSyncScope,
    owner_id: i64,
) -> Option<LocalDialog> {
    let item = record.item.as_ref()?;
    let peer_id = private_peer(item.conversation.as_ref()?, owner_id)?;
    Some(LocalDialog {
        app_id: scope.app_id,
        peer_type: USER_PEER_TYPE,
        peer_id,
        top_message: item.top_conv_seq,
        read_inbox_max: item.read_inbox_max_conv_seq,
        read_outbox_max: item.read_outbox_max_conv_seq,
        unread_count: item.unread_count,
        unread_mentions: item.unread_mentions_count,
        unread_reactions: 0,
        pts: 0,
        folder_id: item.folder_id,
        ttl_period: None,
        has_draft: item.draft.is_some(),
        pinned_order: item.pinned_order,
        is_pinned: item.pinned,
        is_unread_mark: item.unread_mark,
        notify_mute_until: (item.mute_until > 0).then_some(item.mute_until),
        notify_settings: None,
        updated_at: item.top_date_ms / 1_000,
    })
}

/// Uses the newer PTS and SEQ fields independently when a push races a snapshot request.
fn merge(item: &mut DialogItem, pts: i64, seq: i64, old: &EnvelopeDialogRecord) {
    let Some(previous) = old.item.as_ref() else {
        return;
    };
    if previous.top_conv_seq > item.top_conv_seq {
        item.top_conv_seq = previous.top_conv_seq;
        item.top_date_ms = previous.top_date_ms;
        item.top_message.clone_from(&previous.top_message);
    }
    item.read_inbox_max_conv_seq = item
        .read_inbox_max_conv_seq
        .max(previous.read_inbox_max_conv_seq);
    item.read_outbox_max_conv_seq = item
        .read_outbox_max_conv_seq
        .max(previous.read_outbox_max_conv_seq);
    if old.pts > pts {
        item.unread_count = previous.unread_count;
        item.unread_mentions_count = previous.unread_mentions_count;
    }
    if old.seq > seq {
        item.pinned = previous.pinned;
        item.pinned_order = previous.pinned_order;
        item.folder_id = previous.folder_id;
        item.unread_mark = previous.unread_mark;
        item.mute_until = previous.mute_until;
        item.draft.clone_from(&previous.draft);
    }
}

/// Validates a DM item before writing or publishing any change from its page.
fn validated_peer(item: &DialogItem, owner_id: i64) -> Result<i64> {
    let invalid = || SdkError::Serialization("invalid Wire2 private dialog snapshot".into());
    let conversation = item.conversation.as_ref().ok_or_else(invalid)?;
    let peer_id = private_peer(conversation, owner_id).ok_or_else(invalid)?;
    if item.policy != ConversationPolicy::Plain as i32
        || item.top_conv_seq < 0
        || item.unread_count < 0
        || item.unread_mentions_count < 0
        || item.read_inbox_max_conv_seq < 0
        || item.read_outbox_max_conv_seq < 0
        || item.top_message.as_ref().is_some_and(|top| {
            top.key
                .as_ref()
                .is_none_or(|key| key.conv_seq != item.top_conv_seq)
                || top
                    .envelope
                    .as_ref()
                    .and_then(|envelope| envelope.conversation.as_ref())
                    != Some(conversation)
        })
    {
        return Err(invalid());
    }
    Ok(peer_id)
}

/// A server page and its continuation, staged and committed with the changed dialogs.
pub(super) struct SnapshotBatch<'a> {
    pub scope: &'a EnvelopeSyncScope,
    pub owner_id: i64,
    pub requested_cursor: Option<String>,
    pub generation: u64,
    pub page: MessagesGetDialogsResponse,
    pub events: Vec<SdkUpdate>,
    pub retry: bool,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl UpdatesWriteBatch for SnapshotBatch<'_> {
    /// Commits the page only if another client has not already moved its saved continuation.
    async fn apply(&mut self, storage: &dyn UpdatesStorage) -> Result<()> {
        let progress = storage
            .get_envelope_dialog_record(self.scope, PROGRESS_KEY)
            .await?;
        if progress.as_ref().map_or(0, |record| record.generation) != self.generation
            || progress
                .as_ref()
                .and_then(EnvelopeDialogRecord::ready_cursor)
                != self.requested_cursor.as_deref()
        {
            return Ok(());
        }
        let state = self
            .page
            .state
            .as_ref()
            .ok_or_else(|| SdkError::Serialization("missing dialog snapshot state".into()))?;
        // A fresh peer may only have cached the racing push, without its historical unread count.
        if storage
            .get_envelope_sync_state(self.scope)
            .await?
            .is_some_and(|local| local.pts > state.pts)
        {
            self.retry = true;
            return Ok(());
        }
        let mut seen = std::collections::HashSet::new();
        for mut item in std::mem::take(&mut self.page.items) {
            let peer_id = validated_peer(&item, self.owner_id)?;
            if !seen.insert(peer_id) {
                return Err(SdkError::Serialization(
                    "duplicate Wire2 dialog in snapshot".into(),
                ));
            }
            if let Some(top) = item.top_message.as_ref() {
                envelope_history::apply_point(
                    storage,
                    self.scope,
                    peer_id,
                    self.owner_id,
                    top,
                    None,
                )
                .await?;
            }
            let mut pts = state.pts;
            let mut seq = state.seq;
            if let Some(old) = storage
                .get_envelope_dialog_record(self.scope, peer_id)
                .await?
            {
                merge(&mut item, pts, seq, &old);
                pts = pts.max(old.pts);
                seq = seq.max(old.seq);
            }
            let record = EnvelopeDialogRecord {
                item: Some(item),
                pts,
                seq,
                ..Default::default()
            };
            storage
                .save_envelope_dialog_record(self.scope, peer_id, &record)
                .await?;
            if let Some(mut dialog) = local_dialog(&record, self.scope, self.owner_id) {
                dialog_pin::project_dm_pin_after(
                    storage,
                    self.scope,
                    self.owner_id,
                    &mut dialog,
                    seq,
                )
                .await?;
                self.events.push(SdkUpdate::DialogUpdated { dialog });
            }
        }
        storage
            .save_envelope_dialog_record(
                self.scope,
                PROGRESS_KEY,
                &EnvelopeDialogRecord {
                    next_cursor: std::mem::take(&mut self.page.next_cursor),
                    generation: self.generation,
                    ..Default::default()
                },
            )
            .await
    }
}

/// Stages a canonical message in the same scoped batch as PTS, retaining exact message content.
pub(super) async fn apply_message(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    message: &LocalMessage,
    stored: &StoredMessage,
    pts: i64,
) -> Result<()> {
    if !storage.supports_envelope_dialogs() {
        return Ok(());
    }
    let reader = if stored.out {
        message.from_id
    } else {
        stored
            .envelope
            .as_ref()
            .and_then(|envelope| envelope.conversation.as_ref())
            .and_then(|conversation| private_peer(conversation, message.from_id))
            .ok_or_else(|| SdkError::Serialization("invalid Wire2 private message reader".into()))?
    };
    envelope_history::apply_point(
        storage,
        scope,
        message.peer_id,
        reader,
        stored,
        reply_target(stored),
    )
    .await?;
    let mut record = storage
        .get_envelope_dialog_record(scope, message.peer_id)
        .await?
        .unwrap_or_default();
    if pts <= record.pts {
        return Ok(());
    }
    let item = record.item.get_or_insert_with(|| DialogItem {
        conversation: stored
            .envelope
            .as_ref()
            .and_then(|envelope| envelope.conversation.clone()),
        policy: ConversationPolicy::Plain as i32,
        ..Default::default()
    });
    if message.message_id > item.top_conv_seq {
        item.top_conv_seq = message.message_id;
        item.top_date_ms = stored.date_ms;
        item.top_message = Some(stored.clone());
        if !stored.out && message.message_id > item.read_inbox_max_conv_seq {
            item.unread_count = item.unread_count.saturating_add(1);
            if stored.mentioned {
                item.unread_mentions_count = item.unread_mentions_count.saturating_add(1);
            }
        }
    }
    record.pts = pts;
    storage
        .save_envelope_dialog_record(scope, message.peer_id, &record)
        .await
}

/// Advances the scoped dialog receipt and returns its committed-view notification.
pub(super) async fn apply_read_receipt(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    owner_id: i64,
    receipt: &PlainReadReceipt,
) -> Result<Option<SdkUpdate>> {
    if !storage.supports_envelope_dialogs() {
        return Ok(None);
    }
    // A dialog absent from the local pages will get both positions from its server snapshot.
    let Some(mut record) = storage
        .get_envelope_dialog_record(scope, receipt.peer_id)
        .await?
    else {
        return Ok(None);
    };
    let Some(item) = record.item.as_mut().filter(|_| receipt.pts > record.pts) else {
        return Ok(None);
    };
    match receipt.direction {
        ReadDirection::Inbox { unread_count }
            if receipt.max_conv_seq > item.read_inbox_max_conv_seq =>
        {
            item.read_inbox_max_conv_seq = receipt.max_conv_seq;
            item.unread_count = unread_count;
            item.unread_mark = false;
            if receipt.max_conv_seq >= item.top_conv_seq {
                item.unread_mentions_count = 0;
            }
        }
        ReadDirection::Outbox if receipt.max_conv_seq > item.read_outbox_max_conv_seq => {
            item.read_outbox_max_conv_seq = receipt.max_conv_seq;
        }
        _ => return Ok(None),
    }
    record.pts = receipt.pts;
    storage
        .save_envelope_dialog_record(scope, receipt.peer_id, &record)
        .await?;
    let mut dialog = local_dialog(&record, scope, owner_id)
        .ok_or_else(|| SdkError::Serialization("invalid Wire2 private receipt dialog".into()))?;
    dialog_pin::project_dm_pin_after(storage, scope, owner_id, &mut dialog, record.seq).await?;
    Ok(Some(SdkUpdate::DialogUpdated { dialog }))
}
