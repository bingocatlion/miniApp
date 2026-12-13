//! Writes durable account state values within the calling transaction.

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Bool, Nullable, Text, Uuid};
use im_protocol::protocol::StateEntry;

use crate::protocol::auth_scope::AuthSessionScope;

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

/// Allocates an account position and stores a complete inline value in that transaction.
pub(super) fn put_state_value(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    entity_key: String,
    data: Vec<u8>,
) -> QueryResult<StateEntry> {
    let seq = next_state_seq(tx, scope)?;
    let entry = StateEntry {
        seq,
        entity_key,
        removed: false,
        data: Some(data),
        rev: seq,
    };
    store_entry(tx, scope, &entry)?;
    Ok(entry)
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
