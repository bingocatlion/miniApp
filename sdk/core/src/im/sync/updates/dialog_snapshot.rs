//! Scoped dialog bootstrap and merge with the live canonical account stream.

use super::dialog_pin::{self, USER_PEER_TYPE};
use super::dialog_unread;
use super::envelope_history;
use super::envelope_sync::{
    basic_chat_id, private_peer, reply_target, PlainReadReceipt, ReadDirection,
};
use super::group_timeline;
use super::storage::{Result, UpdatesStorage, UpdatesWriteBatch};
use super::types::{EnvelopeDialogRecord, LocalDialog, LocalMessage, SdkUpdate, CHAT_PEER_TYPE};
use crate::errors::SdkError;
use crate::wire2_config::EnvelopeSyncScope;
use im_protocol::protocol::{
    ConversationPolicy, DialogItem, MessagesGetDialogsResponse, StoredMessage,
};

pub(super) const PROGRESS_KEY: i64 = 0;
pub(super) const PAGE_SIZE: i32 = 20;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod group_tests {
    use super::*;
    use crate::updates::native_storage::RusqliteUpdatesStorage;
    use im_protocol::protocol::{ConversationKind, ConversationRef, StateEntry, SyncState};

    /// A late dialog page cannot turn the preview back to the original body.
    #[tokio::test]
    async fn should_keep_the_committed_edit_when_merging_a_stale_dialog_preview() {
        use im_protocol::protocol::{
            message_content, message_envelope, MessageAnnotations, MessageContent, MessageEnvelope,
            MessageKey, TextContent,
        };

        let store = RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap();
        let scope = EnvelopeSyncScope {
            app_id: 91,
            account_ref: "reader".into(),
            device_ref: "device".into(),
        };
        let conversation = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: 41,
            user_hi: 42,
            ..Default::default()
        };
        let text = |value: &str| MessageContent {
            kind: Some(message_content::Kind::Text(TextContent {
                text: value.into(),
                ..Default::default()
            })),
            ..Default::default()
        };
        let original = StoredMessage {
            key: Some(MessageKey {
                conv_seq: 7,
                author_user_id: 42,
                random_id: -13,
            }),
            date_ms: 1_000,
            envelope: Some(MessageEnvelope {
                version: 1,
                sender_user_id: 42,
                random_id: -13,
                conversation: Some(conversation.clone()),
                payload: Some(message_envelope::Payload::Plain(text("original"))),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut updated = original.clone();
        updated.annotations = Some(MessageAnnotations {
            edited_content: Some(text("edited")),
            revision: 1,
            as_of_conv_seq: 8,
            edit_date_ms: 2_000,
            ..Default::default()
        });
        envelope_history::apply_point(&store, &scope, 42, 41, &updated, None)
            .await
            .unwrap();
        let mut snapshot = SnapshotBatch {
            scope: scope.clone(),
            owner_id: 41,
            previous: None,
            include_basic_groups: false,
            page: MessagesGetDialogsResponse {
                state: Some(SyncState {
                    pts: 6,
                    ..Default::default()
                }),
                items: vec![DialogItem {
                    conversation: Some(conversation),
                    policy: ConversationPolicy::Plain as i32,
                    top_conv_seq: 7,
                    top_date_ms: 1_000,
                    top_message: Some(original),
                    unread_count: 1,
                    ..Default::default()
                }],
                ..Default::default()
            },
            events: Vec::new(),
            retry: false,
        };
        store.try_commit_batch(&mut snapshot).await.unwrap();
        let item = store
            .get_envelope_dialog_record(&scope, 42)
            .await
            .unwrap()
            .unwrap()
            .item
            .unwrap();
        assert_eq!(item.top_message, Some(updated));
        assert_eq!(item.unread_count, 1);
    }

    /// An inbox receipt advances numeric unread without changing the account's manual mark.
    #[tokio::test]
    async fn should_preserve_a_snapshot_unread_mark_when_the_inbox_receipt_advances() {
        let store = RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap();
        let scope = EnvelopeSyncScope {
            app_id: 91,
            account_ref: "reader".into(),
            device_ref: "device".into(),
        };
        store
            .save_envelope_dialog_record(
                &scope,
                42,
                &EnvelopeDialogRecord {
                    item: Some(DialogItem {
                        conversation: Some(ConversationRef {
                            kind: ConversationKind::Dm as i32,
                            user_lo: 41,
                            user_hi: 42,
                            ..Default::default()
                        }),
                        policy: ConversationPolicy::Plain as i32,
                        top_conv_seq: 7,
                        unread_count: 1,
                        unread_mark: true,
                        ..Default::default()
                    }),
                    pts: 6,
                    seq: 2,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let result = apply_read_receipt(
            &store,
            &scope,
            41,
            &PlainReadReceipt {
                peer_id: 42,
                max_conv_seq: 7,
                direction: ReadDirection::Inbox { unread_count: 0 },
                pts: 7,
            },
        )
        .await
        .unwrap();
        assert!(matches!(result, Some(SdkUpdate::DialogUpdated { dialog })
            if dialog.unread_count == 0 && dialog.read_inbox_max == 7 && dialog.is_unread_mark));
        let saved = store
            .get_envelope_dialog_record(&scope, 42)
            .await
            .unwrap()
            .unwrap();
        assert!(saved.item.unwrap().unread_mark);
    }

    /// Keeps a fresh device's group independent of a same-numbered DM and fences stale removal.
    #[tokio::test]
    async fn should_project_current_group_refs_and_keep_newer_removal_authoritative() {
        let store = RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap();
        let scope = EnvelopeSyncScope {
            app_id: 91,
            account_ref: "member".into(),
            device_ref: "fresh-device".into(),
        };
        let id = (1_i64 << 53) + 1;
        for (group, seq) in [(id + 1, 5), (id + 2, 21)] {
            store
                .save_envelope_state_entry(
                    &scope,
                    &StateEntry {
                        entity_key: format!("chat:{group}"),
                        seq,
                        rev: 2,
                        removed: true,
                        data: None,
                    },
                )
                .await
                .unwrap();
        }
        let group = |id| DialogItem {
            conversation: Some(ConversationRef {
                kind: ConversationKind::Chat as i32,
                id,
                ..Default::default()
            }),
            policy: ConversationPolicy::Plain as i32,
            top_date_ms: 1_800_000_000_000,
            info_rev: 3,
            ..Default::default()
        };
        let mut batch = SnapshotBatch {
            scope: scope.clone(),
            owner_id: 8,
            previous: None,
            include_basic_groups: true,
            page: MessagesGetDialogsResponse {
                items: vec![
                    DialogItem {
                        conversation: Some(ConversationRef {
                            kind: ConversationKind::Dm as i32,
                            user_lo: 8,
                            user_hi: id,
                            ..Default::default()
                        }),
                        policy: ConversationPolicy::Plain as i32,
                        ..Default::default()
                    },
                    group(id),
                    group(id + 1),
                    group(id + 2),
                ],
                state: Some(SyncState {
                    pts: 30,
                    seq: 20,
                    ..Default::default()
                }),
                ..Default::default()
            },
            events: vec![],
            retry: false,
        };

        assert!(store.try_commit_batch(&mut batch).await.unwrap());
        let private = store
            .get_envelope_dialog_record(&scope, id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            local_dialog(&private, &scope, 8).unwrap().peer_type,
            USER_PEER_TYPE
        );
        let projected = store.get_dialog(CHAT_PEER_TYPE, id).await.unwrap().unwrap();
        assert_eq!(
            (projected.top_message, projected.updated_at),
            (0, 1_800_000_000)
        );
        assert!(store
            .get_dialog(CHAT_PEER_TYPE, id + 1)
            .await
            .unwrap()
            .is_some());
        assert!(store
            .get_dialog(CHAT_PEER_TYPE, id + 2)
            .await
            .unwrap()
            .is_none());
        let restored = store
            .get_envelope_state_entry(&scope, &format!("chat:{}", id + 1))
            .await
            .unwrap()
            .unwrap();
        assert_eq!((restored.seq, restored.removed), (20, false));
        assert!(batch.events.iter().all(|event| !matches!(
            event, SdkUpdate::DialogUpdated { dialog } if dialog.peer_type == CHAT_PEER_TYPE && dialog.peer_id == id + 2
        )));
    }
}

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
pub(super) struct SnapshotBatch {
    pub scope: EnvelopeSyncScope,
    pub owner_id: i64,
    pub previous: Option<EnvelopeDialogRecord>,
    pub include_basic_groups: bool,
    pub page: MessagesGetDialogsResponse,
    pub events: Vec<SdkUpdate>,
    pub retry: bool,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl UpdatesWriteBatch for SnapshotBatch {
    /// Commits the page only if another client has not already moved its saved continuation.
    async fn apply(&mut self, storage: &dyn UpdatesStorage) -> Result<()> {
        let progress = storage
            .get_envelope_dialog_record(&self.scope, PROGRESS_KEY)
            .await?;
        if progress != self.previous {
            self.retry = true;
            return Ok(());
        }
        let state = self
            .page
            .state
            .as_ref()
            .ok_or_else(|| SdkError::Serialization("missing dialog snapshot state".into()))?;
        // A fresh peer may only have cached the racing push, without its historical unread count.
        if storage
            .get_envelope_sync_state(&self.scope)
            .await?
            .is_some_and(|local| local.pts > state.pts)
        {
            self.retry = true;
            return Ok(());
        }
        let mut seen = std::collections::HashSet::new();
        for mut item in std::mem::take(&mut self.page.items) {
            if let Some(group_id) = item.conversation.as_ref().and_then(basic_chat_id) {
                if !self.include_basic_groups
                    || !seen.insert((CHAT_PEER_TYPE, group_id))
                    || item.policy != ConversationPolicy::Plain as i32
                    || item.top_date_ms <= 0
                    || item.top_conv_seq != 0
                    || item.top_message.is_some()
                    || !dialog_pin::valid_pin(item.pinned, item.pinned_order)
                {
                    return Err(SdkError::Serialization(
                        "invalid Wire2 basic group discovery item".into(),
                    ));
                }
                if let Some(mut dialog) = group_timeline::project_discovered_group(
                    storage,
                    &self.scope,
                    group_id,
                    state.seq,
                    item.top_date_ms / 1_000,
                )
                .await?
                {
                    let pin = im_protocol::protocol::DialogPinnedState {
                        pinned: item.pinned,
                        order: item.pinned_order,
                    };
                    dialog_pin::save_group_snapshot(
                        storage,
                        &self.scope,
                        self.owner_id,
                        group_id,
                        state.seq,
                        &pin,
                    )
                    .await?;
                    dialog_pin::apply_pin(&mut dialog, &pin);
                    dialog_pin::project_after(
                        storage,
                        &self.scope,
                        self.owner_id,
                        &mut dialog,
                        state.seq,
                    )
                    .await?;
                    dialog_unread::save_group_snapshot(
                        storage,
                        &self.scope,
                        self.owner_id,
                        group_id,
                        state.seq,
                        item.unread_mark,
                    )
                    .await?;
                    dialog.is_unread_mark = item.unread_mark;
                    dialog_unread::project_after(
                        storage,
                        &self.scope,
                        self.owner_id,
                        &mut dialog,
                        state.seq,
                    )
                    .await?;
                    self.events.push(SdkUpdate::DialogUpdated { dialog });
                }
                continue;
            }
            let peer_id = validated_peer(&item, self.owner_id)?;
            if !seen.insert((USER_PEER_TYPE, peer_id)) {
                return Err(SdkError::Serialization(
                    "duplicate Wire2 dialog in snapshot".into(),
                ));
            }
            if let Some(top) = item.top_message.as_ref() {
                item.top_message = Some(
                    envelope_history::apply_point(
                        storage,
                        &self.scope,
                        peer_id,
                        self.owner_id,
                        top,
                        None,
                    )
                    .await?,
                );
            }
            let mut pts = state.pts;
            let mut seq = state.seq;
            if let Some(old) = storage
                .get_envelope_dialog_record(&self.scope, peer_id)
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
                .save_envelope_dialog_record(&self.scope, peer_id, &record)
                .await?;
            if let Some(mut dialog) = local_dialog(&record, &self.scope, self.owner_id) {
                dialog_pin::project_after(storage, &self.scope, self.owner_id, &mut dialog, seq)
                    .await?;
                dialog_unread::project_after(storage, &self.scope, self.owner_id, &mut dialog, seq)
                    .await?;
                self.events.push(SdkUpdate::DialogUpdated { dialog });
            }
        }
        storage
            .save_envelope_dialog_record(
                &self.scope,
                PROGRESS_KEY,
                &EnvelopeDialogRecord {
                    next_cursor: std::mem::take(&mut self.page.next_cursor),
                    generation: self.previous.as_ref().map_or(0, |record| record.generation),
                    includes_basic_groups: self.include_basic_groups,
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
    if message.peer_type == CHAT_PEER_TYPE {
        return envelope_history::apply_group_point(storage, scope, message, stored).await;
    }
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
    let stored = envelope_history::apply_point(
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

/// Commits a revision and replaces its top preview without new-message effects.
pub(super) async fn apply_message_revision(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    owner_id: Option<i64>,
    revision: &super::envelope_sync::CanonicalMessage,
) -> Result<SdkUpdate> {
    let stored = envelope_history::apply_message_revision(storage, scope, revision).await?;
    let message = super::envelope_sync::decode_plain_content(&stored, scope.app_id, owner_id)
        .ok_or_else(|| SdkError::Serialization("invalid cached Wire2 message revision".into()))?;
    storage.upsert_message(&message).await?;
    if message.peer_type == USER_PEER_TYPE && storage.supports_envelope_dialogs() {
        if let Some(mut record) = storage
            .get_envelope_dialog_record(scope, message.peer_id)
            .await?
        {
            if let Some(item) = record
                .item
                .as_mut()
                .filter(|item| item.top_conv_seq == message.message_id)
            {
                item.top_message = Some(stored);
                storage
                    .save_envelope_dialog_record(scope, message.peer_id, &record)
                    .await?;
            }
        }
    }
    Ok(SdkUpdate::MessageEdited { message })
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
    dialog_pin::project_after(storage, scope, owner_id, &mut dialog, record.seq).await?;
    dialog_unread::project_after(storage, scope, owner_id, &mut dialog, record.seq).await?;
    Ok(Some(SdkUpdate::DialogUpdated { dialog }))
}
