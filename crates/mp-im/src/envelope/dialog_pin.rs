//! Canonical dialog mutations and their account SEQ writes.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use diesel::prelude::*;
use diesel::sql_types::{Array, BigInt, Bool, Integer, Nullable, Text, Uuid};
use im_protocol::protocol::{DialogPinnedState, PinnedOrderState, StateEntry};
use prost::Message;

use super::account_state::put_state_value;
use super::dialog_unread::lock_group_dialog;
use super::send::dm_conversation_id;
use super::sync::{has_sync_baseline_in_scope, with_envelope_scope};
use super::EnvelopeStorageError;
use crate::protocol::auth_scope::AuthSessionScope;

#[derive(QueryableByName)]
struct PinnedOrder {
    #[diesel(sql_type = Nullable<Integer>)]
    pinned_order: Option<i32>,
}

#[derive(QueryableByName)]
struct DialogPinRow {
    #[diesel(sql_type = Text)]
    conversation_id: String,
    #[diesel(sql_type = Nullable<Integer>)]
    pinned_order: Option<i32>,
}

/// Updates the owner's canonical DM and coalesces the corresponding state in one transaction.
pub fn set_dm_pinned(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    peer_id: i64,
    pinned: bool,
) -> Result<Option<StateEntry>, EnvelopeStorageError> {
    let conversation_id = dm_conversation_id(scope.user_id, peer_id);
    with_envelope_scope(conn, scope, |tx| {
        lock_pin_updates(tx, scope)?;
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

        let order = if pinned {
            match existing.pinned_order {
                Some(order) => Some(order),
                None => Some(next_pin_order(tx, scope)?),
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
        Ok(Some(put_pin_state(tx, scope, &conversation_id, order)?))
    })
}

/// Pins the current basic-group membership and publishes its account state only on change.
pub(super) fn set_group_pinned(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
    pinned: bool,
) -> Result<Option<StateEntry>, EnvelopeStorageError> {
    with_envelope_scope(conn, scope, |tx| {
        lock_pin_updates(tx, scope)?;
        let conversation = lock_group_dialog(tx, scope, group_id)?;
        let existing = diesel::sql_query(
            "SELECT pinned_order FROM ab_im.chat_participants
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND chat_id = $4",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(group_id)
        .get_result::<PinnedOrder>(tx)?;
        if existing.pinned_order.is_some() == pinned {
            return Ok(None);
        }
        let rank = pinned.then(|| next_pin_order(tx, scope)).transpose()?;
        diesel::sql_query(
            "UPDATE ab_im.chat_participants SET pinned_order = $5
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND chat_id = $4",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(group_id)
        .bind::<Nullable<Integer>, _>(rank)
        .execute(tx)?;
        Ok(Some(put_pin_state(tx, scope, &conversation, rank)?))
    })
}

/// Allocates the next rank in the owner's shared private and group ordering.
fn next_pin_order(tx: &mut PgConnection, scope: &AuthSessionScope) -> QueryResult<i32> {
    diesel::sql_query(
        "SELECT greatest(
            (SELECT max(pinned_order) FROM ab_im.im_dialogs
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND pinned_order IS NOT NULL),
            (SELECT max(pinned_order) FROM ab_im.chat_participants
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND pinned_order IS NOT NULL),
            0) + 1 AS pinned_order",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .get_result::<PinnedOrder>(tx)?
    .pinned_order
    .ok_or(diesel::result::Error::NotFound)
}

/// Reorders the default folder's canonical pins and stores changed ranks plus the ordered list.
pub fn reorder_dm_pins(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    folder_id: i32,
    peer_ids: &[i64],
    contains_other_peers: bool,
    force: bool,
) -> Result<Option<Vec<StateEntry>>, EnvelopeStorageError> {
    let mut requested = Vec::with_capacity(peer_ids.len());
    let mut requested_ids = HashSet::new();
    for peer in peer_ids {
        let id = dm_conversation_id(scope.user_id, *peer);
        if requested_ids.insert(id.clone()) {
            requested.push(id);
        }
    }
    with_envelope_scope(conn, scope, |tx| {
        lock_pin_updates(tx, scope)?;
        let rows = diesel::sql_query(
            "SELECT conversation_id, pinned_order FROM ab_im.im_dialogs
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3
               AND conversation_id LIKE 'dm:%'
               AND (conversation_id = ANY($4) OR ($5 AND pinned_order IS NOT NULL))
             ORDER BY conversation_id FOR UPDATE",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<Array<Text>, _>(&requested)
        .bind::<Bool, _>(folder_id == 0)
        .load::<DialogPinRow>(tx)?;
        if rows.is_empty() {
            return Ok(None);
        }
        if folder_id != 0 {
            return Err(EnvelopeStorageError::Validation(
                "IM_DIALOG_FOLDER_UNAVAILABLE".into(),
            ));
        }
        let canonical_requests = rows
            .iter()
            .filter(|row| requested_ids.contains(&row.conversation_id))
            .count();
        if contains_other_peers || canonical_requests != requested.len() {
            return Err(EnvelopeStorageError::Validation(
                "IM_PIN_ORDER_MIXED_DIALOGS".into(),
            ));
        }

        let mut order = requested;
        if !force {
            let mut omitted = rows
                .iter()
                .filter(|row| !requested_ids.contains(&row.conversation_id))
                .filter_map(|row| row.pinned_order.map(|rank| (rank, &row.conversation_id)))
                .collect::<Vec<_>>();
            omitted.sort_unstable_by_key(|(rank, _)| Reverse(*rank));
            order.extend(omitted.into_iter().map(|(_, id)| id.clone()));
        }
        let state = PinnedOrderState {
            conversation_ids: order,
        };
        // The inline StateEntry payload is limited by im_state_entries.data.
        if state.encoded_len() > 65_536 {
            return Err(EnvelopeStorageError::Validation(
                "IM_PIN_ORDER_TOO_LARGE".into(),
            ));
        }
        let reserved: HashSet<_> = diesel::sql_query(
            "SELECT pinned_order FROM ab_im.chat_participants
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND pinned_order IS NOT NULL",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .load::<PinnedOrder>(tx)?
        .into_iter()
        .filter_map(|row| row.pinned_order)
        .collect();
        let desired = state
            .conversation_ids
            .iter()
            .rev()
            .map(String::as_str)
            .zip((1..).filter(|rank| !reserved.contains(rank)))
            .collect::<HashMap<_, _>>();
        let (changed, ranks): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .filter_map(|row| {
                let rank = desired.get(row.conversation_id.as_str()).copied();
                (rank != row.pinned_order).then_some((row.conversation_id, rank))
            })
            .unzip();
        replace_pin_ranks(tx, scope, &changed, &ranks)?;
        let mut entries = Vec::with_capacity(changed.len() + 1);
        for (id, rank) in changed.iter().zip(ranks) {
            entries.push(put_pin_state(tx, scope, id, rank)?);
        }
        entries.push(put_state_value(
            tx,
            scope,
            format!("dialogs:{folder_id}:pinned_order"),
            state.encode_to_vec(),
        )?);
        Ok(Some(entries))
    })
}

/// Serializes pin selection for this owner before taking dialog rows and account SEQ locks.
fn lock_pin_updates(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<(), EnvelopeStorageError> {
    if !has_sync_baseline_in_scope(tx, scope)? {
        return Err(EnvelopeStorageError::Validation(
            "SYNC_BASELINE_REQUIRED".into(),
        ));
    }
    diesel::sql_query(
        "SELECT pg_advisory_xact_lock(pg_catalog.hashtextextended(
            'ab_im.dialog_pin:' || $1::uuid::text || ':' || $2::bigint::text || ':' || $3::bigint::text, 0))",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .execute(tx)?;
    Ok(())
}

/// Clears affected ranks before applying their final values so that swaps satisfy the unique index.
fn replace_pin_ranks(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    changed: &[String],
    ranks: &[Option<i32>],
) -> QueryResult<()> {
    if changed.is_empty() {
        return Ok(());
    }
    diesel::sql_query(
        "UPDATE ab_im.im_dialogs SET pinned_order = NULL
         WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3
           AND conversation_id = ANY($4) AND pinned_order IS NOT NULL",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<Array<Text>, _>(changed)
    .execute(tx)?;
    diesel::sql_query(
        "UPDATE ab_im.im_dialogs AS dialog SET pinned_order = desired.rank
         FROM unnest($4::text[], $5::integer[]) AS desired(conversation_id, rank)
         WHERE dialog.tenant_id = $1 AND dialog.app_id = $2 AND dialog.user_id = $3
           AND dialog.conversation_id = desired.conversation_id AND desired.rank IS NOT NULL",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<Array<Text>, _>(changed)
    .bind::<Array<Nullable<Integer>>, _>(ranks)
    .execute(tx)?;
    Ok(())
}

/// Publishes a complete pin value to the account state queue within the current transaction.
pub(crate) fn put_pin_state(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    conversation_id: &str,
    order: Option<i32>,
) -> QueryResult<StateEntry> {
    let state = DialogPinnedState {
        pinned: order.is_some(),
        order: order.unwrap_or_default(),
    };
    put_state_value(
        tx,
        scope,
        format!("dialog:{conversation_id}:pinned"),
        state.encode_to_vec(),
    )
}
