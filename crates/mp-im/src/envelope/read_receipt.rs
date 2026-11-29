//! Transactional read receipts for a canonical PLAIN private dialog.

use diesel::prelude::*;
use diesel::sql_types::{BigInt, SmallInt, Text, Uuid};
use im_protocol::protocol::{
    uk_update, ConversationKind, ConversationRef, UkUpdate, UpdateReadHistoryInboxCtor,
    UpdateReadHistoryOutboxCtor,
};

use super::send::dm_conversation_id;
use super::sync::{has_sync_baseline_in_scope, read_sync_positions_in_scope, with_envelope_scope};
use super::EnvelopeStorageError;
use crate::protocol::auth_scope::AuthSessionScope;
use crate::updates::backends::diesel_unified_backend::{
    append_pts_message_on, next_counter_on, PTS_COUNTERS_TABLE,
};
use crate::updates::types::{UpdateMessage, UpdatePartitionKey, UpdatesEvent};
use crate::updates::write::build_write_pts_event;

/// The current reader position and any PTS records committed by one canonical read.
pub struct EnvelopeDmRead {
    pub pts: i64,
    pub updates: Vec<UpdateMessage>,
}

#[derive(QueryableByName)]
struct DialogReadPosition {
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = BigInt)]
    read_inbox_max_conv_seq: i64,
    #[diesel(sql_type = BigInt)]
    read_outbox_max_conv_seq: i64,
}

#[derive(QueryableByName)]
struct ReadHead {
    #[diesel(sql_type = BigInt)]
    top_conv_seq: i64,
    #[diesel(sql_type = SmallInt)]
    policy: i16,
}

#[derive(QueryableByName)]
struct RemainingUnread {
    #[diesel(sql_type = BigInt)]
    unread_count: i64,
}

/// Advances monotonic dialog positions and the account PTS records in one tenant transaction.
pub fn mark_dm_read(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    peer_id: i64,
    max_conv_seq: i64,
) -> Result<EnvelopeDmRead, EnvelopeStorageError> {
    let conversation_id = dm_conversation_id(scope.user_id, peer_id);
    with_envelope_scope(conn, scope, |tx| {
        if !has_sync_baseline_in_scope(tx, scope)? {
            return Err(EnvelopeStorageError::Validation(
                "SYNC_BASELINE_REQUIRED".into(),
            ));
        }
        // L2 precedes both PTS locks. The send path locks the same dialog rows in this order.
        let dialogs = lock_dialog_positions(tx, scope, peer_id, &conversation_id)?;
        let caller = dialogs
            .iter()
            .find(|row| row.user_id == scope.user_id)
            .filter(|_| dialogs.len() == if scope.user_id == peer_id { 1 } else { 2 })
            .ok_or_else(|| EnvelopeStorageError::Validation("NOT_A_MEMBER".into()))?;
        let head = read_head(tx, scope, &conversation_id)?;
        if head.policy != 1 {
            return Err(EnvelopeStorageError::Validation(
                "IM_READ_POLICY_UNSUPPORTED".into(),
            ));
        }
        let position = max_conv_seq.min(head.top_conv_seq);
        if position <= caller.read_inbox_max_conv_seq {
            return Ok(EnvelopeDmRead {
                pts: read_sync_positions_in_scope(tx, scope)?.pts,
                updates: Vec::new(),
            });
        }

        let unread_count = advance_inbox(tx, scope, &conversation_id, position, head.top_conv_seq)?;
        let conversation = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: scope.user_id.min(peer_id),
            user_hi: scope.user_id.max(peer_id),
            ..Default::default()
        };
        let mut updates = Vec::with_capacity(dialogs.len());
        let mut reader_pts = None;
        for row in &dialogs {
            let reader = row.user_id == scope.user_id;
            if !reader {
                if position <= row.read_outbox_max_conv_seq {
                    continue;
                }
                advance_outbox(tx, scope, row.user_id, &conversation_id, position)?;
            }
            let update = append_receipt(
                tx,
                scope,
                row.user_id,
                &conversation,
                position,
                unread_count,
            )?;
            if reader {
                reader_pts = Some(update.pts);
            }
            updates.push(update);
        }
        Ok(EnvelopeDmRead {
            pts: reader_pts
                .ok_or_else(|| EnvelopeStorageError::Internal("reader PTS missing".into()))?,
            updates,
        })
    })
}

/// Locks the participant rows in the same global user order used for canonical sends.
fn lock_dialog_positions(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    peer_id: i64,
    conversation_id: &str,
) -> QueryResult<Vec<DialogReadPosition>> {
    diesel::sql_query(
        "SELECT user_id, read_inbox_max_conv_seq, read_outbox_max_conv_seq
           FROM ab_im.im_dialogs
          WHERE tenant_id = $1 AND app_id = $2 AND conversation_id = $3 AND user_id IN ($4, $5)
          ORDER BY user_id FOR UPDATE",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(conversation_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(peer_id)
    .load(tx)
}

/// Reads the last committed head after the dialog locks are acquired.
fn read_head(tx: &mut PgConnection, scope: &AuthSessionScope, id: &str) -> QueryResult<ReadHead> {
    diesel::sql_query(
        "SELECT top_conv_seq, policy FROM ab_im.im_conversations
          WHERE tenant_id = $1 AND app_id = $2 AND conversation_id = $3",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(id)
    .get_result(tx)
}

/// Counts incoming messages above the new position and clears mentions at the head.
fn advance_inbox(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    id: &str,
    position: i64,
    head: i64,
) -> QueryResult<i32> {
    let row: RemainingUnread = diesel::sql_query(
        "UPDATE ab_im.im_dialogs SET read_inbox_max_conv_seq = $5,
            unread_count = (
                SELECT count(*) FROM ab_im.im_messages
                 WHERE tenant_id = $1 AND app_id = $2 AND conversation_id = $3
                   AND sender_user_id <> $4 AND conv_seq > $5 AND conv_seq <= $6
            ),
            unread_mentions_count = CASE WHEN $5 = $6 THEN 0 ELSE unread_mentions_count END
          WHERE tenant_id = $1 AND app_id = $2 AND conversation_id = $3 AND user_id = $4
          RETURNING unread_count",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(position)
    .bind::<BigInt, _>(head)
    .get_result(tx)?;
    Ok(row.unread_count.min(i64::from(i32::MAX)) as i32)
}

/// Stores the peer-visible read position on the already locked sender dialog.
fn advance_outbox(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    user_id: i64,
    id: &str,
    position: i64,
) -> QueryResult<()> {
    diesel::sql_query(
        "UPDATE ab_im.im_dialogs SET read_outbox_max_conv_seq = $5
          WHERE tenant_id = $1 AND app_id = $2 AND conversation_id = $3 AND user_id = $4",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(id)
    .bind::<BigInt, _>(user_id)
    .bind::<BigInt, _>(position)
    .execute(tx)?;
    Ok(())
}

/// Allocates one account PTS and appends its full-width typed receipt.
fn append_receipt(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    user_id: i64,
    conversation: &ConversationRef,
    position: i64,
    unread_count: i32,
) -> Result<UpdateMessage, EnvelopeStorageError> {
    let key = UpdatePartitionKey::User {
        app_id: scope.app_id,
        user_id,
    };
    let pts = next_counter_on(tx, PTS_COUNTERS_TABLE, key)?;
    let reader = user_id == scope.user_id;
    let kind = if reader {
        uk_update::Kind::UpdateReadHistoryInbox(UpdateReadHistoryInboxCtor {
            conversation: Some(conversation.clone()),
            max_conv_seq: position,
            still_unread_count: unread_count,
            pts,
            pts_count: 1,
            ..Default::default()
        })
    } else {
        uk_update::Kind::UpdateReadHistoryOutbox(UpdateReadHistoryOutboxCtor {
            conversation: Some(conversation.clone()),
            max_conv_seq: position,
            pts,
            pts_count: 1,
            ..Default::default()
        })
    };
    let UpdatesEvent::WritePts(update) = build_write_pts_event(
        scope.app_id,
        user_id,
        if reader { scope.device_id } else { 0 },
        pts,
        0,
        UkUpdate { kind: Some(kind) },
    ) else {
        unreachable!("the PTS builder returns WritePts");
    };
    append_pts_message_on(tx, key, &update)?;
    Ok(update)
}
