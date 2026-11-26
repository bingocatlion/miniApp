//! Canonical dialog mutations and their account SEQ writes.

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Bool, Integer, Nullable, Text, Uuid};
use im_protocol::protocol::{DialogPinnedState, StateEntry};
use prost::Message;

use super::envelope_send::dm_conversation_id;
use super::envelope_sync::{has_sync_baseline_in_scope, with_envelope_scope};
use crate::repository::{AuthSessionScope, RepositoryError};

#[derive(QueryableByName)]
struct PinnedOrder {
    #[diesel(sql_type = Nullable<Integer>)]
    pinned_order: Option<i32>,
}

#[derive(QueryableByName)]
struct NextSequence {
    #[diesel(sql_type = BigInt)]
    seq: i64,
}

#[derive(QueryableByName)]
struct EntryWrite {
    #[diesel(sql_type = Bool)]
    inserted: bool,
}

/// Updates the owner's canonical DM and coalesces the corresponding state in one transaction.
pub(super) fn set_dm_pinned(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    peer_id: i64,
    pinned: bool,
) -> Result<Option<StateEntry>, RepositoryError> {
    let conversation_id = dm_conversation_id(scope.user_id, peer_id);
    with_envelope_scope(conn, scope, |tx| {
        if !has_sync_baseline_in_scope(tx, scope)? {
            return Err(RepositoryError::Validation("SYNC_BASELINE_REQUIRED".into()));
        }
        let existing = diesel::sql_query(
            "SELECT pinned_order FROM ab_im.im_dialogs
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND conversation_id = $4
             FOR UPDATE",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<Text, _>(&conversation_id)
        .get_result::<PinnedOrder>(tx)
        .optional()?;
        let Some(existing) = existing else {
            return Ok(None);
        };

        // Lock the account after the dialog. This serializes order allocation across its dialogs.
        let seq = next_state_seq(tx, scope)?;
        let order = if pinned {
            match existing.pinned_order {
                Some(order) => Some(order),
                None => Some(
                    diesel::sql_query(
                        "SELECT COALESCE(MAX(pinned_order), 0) + 1 AS pinned_order
                     FROM ab_im.im_dialogs
                     WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3
                       AND pinned_order IS NOT NULL",
                    )
                    .bind::<Uuid, _>(scope.tenant_id)
                    .bind::<BigInt, _>(scope.app_id)
                    .bind::<BigInt, _>(scope.user_id)
                    .get_result::<PinnedOrder>(tx)?
                    .pinned_order
                    .ok_or_else(|| RepositoryError::Validation("missing pin order".into()))?,
                ),
            }
        } else {
            None
        };
        diesel::sql_query(
            "UPDATE ab_im.im_dialogs SET pinned_order = $5
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND conversation_id = $4",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<Text, _>(&conversation_id)
        .bind::<Nullable<Integer>, _>(order)
        .execute(tx)?;
        let state = DialogPinnedState {
            pinned,
            order: order.unwrap_or_default(),
        };
        let entry = StateEntry {
            seq,
            entity_key: format!("dialog:{conversation_id}:pinned"),
            removed: false,
            data: Some(state.encode_to_vec()),
            rev: seq,
        };
        store_entry(tx, scope, &entry)?;
        Ok(Some(entry))
    })
}

/// Locks the account and allocates a SEQ within the caller's transaction.
fn next_state_seq(tx: &mut PgConnection, scope: &AuthSessionScope) -> QueryResult<i64> {
    diesel::sql_query(
        "INSERT INTO ab_im.im_state_counters AS counter (tenant_id, app_id, user_id, seq)
         VALUES ($1, $2, $3, 1)
         ON CONFLICT (tenant_id, app_id, user_id) DO UPDATE SET seq = counter.seq + 1
         RETURNING seq",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .get_result::<NextSequence>(tx)
    .map(|row| row.seq)
}

/// Replaces the entity's previous entry under the account lock and counts new keys.
fn store_entry(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    entry: &StateEntry,
) -> QueryResult<()> {
    let write = diesel::sql_query(
        "INSERT INTO ab_im.im_state_entries (tenant_id, app_id, user_id, entity_key, seq, removed, data, rev)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (tenant_id, app_id, user_id, entity_key) DO UPDATE
         SET seq = EXCLUDED.seq, removed = EXCLUDED.removed, data = EXCLUDED.data,
             rev = EXCLUDED.rev, updated_at = now()
         RETURNING (xmax = 0) AS inserted",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<Text, _>(&entry.entity_key)
    .bind::<BigInt, _>(entry.seq)
    .bind::<Bool, _>(entry.removed)
    .bind::<Nullable<Binary>, _>(entry.data.as_deref())
    .bind::<BigInt, _>(entry.rev)
    .get_result::<EntryWrite>(tx)?;
    if write.inserted {
        diesel::sql_query(
            "UPDATE ab_im.im_state_counters SET entries = entries + 1
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .execute(tx)?;
    }
    Ok(())
}
