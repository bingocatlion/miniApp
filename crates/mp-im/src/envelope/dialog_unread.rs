//! Persists a manual unread mark and its account-only Wire2 state together.

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Text, Uuid};
use im_protocol::protocol::{DialogUnreadState, StateEntry};
use prost::Message;

use crate::protocol::auth_scope::AuthSessionScope;
use crate::routing::dialog_unread::{
    dialog_unread_mark_rule_variant, postgres::set_mark_if_changed, DialogUnreadMarkKey,
};

use super::{
    account_state::put_state_value,
    send::dm_conversation_id,
    sync::{has_sync_baseline_in_scope, with_envelope_scope},
    EnvelopeStorageError,
};

#[derive(QueryableByName)]
struct VisibleDialog {
    #[diesel(sql_type = Bool)]
    visible: bool,
}

/// Checks current visibility, then commits the owner's mark and SEQ without advancing read cursors.
pub(super) fn set_dialog_unread(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    key: DialogUnreadMarkKey,
    unread: bool,
) -> Result<Option<StateEntry>, EnvelopeStorageError> {
    with_envelope_scope(conn, scope, |tx| {
        if !has_sync_baseline_in_scope(tx, scope)? {
            return Err(EnvelopeStorageError::Validation(
                "SYNC_BASELINE_REQUIRED".into(),
            ));
        }
        let conversation_id = match key {
            DialogUnreadMarkKey::User(peer) => lock_private_dialog(tx, scope, peer)?,
            DialogUnreadMarkKey::Chat(group) => lock_group_dialog(tx, scope, group)?,
            _ => {
                return Err(EnvelopeStorageError::Validation(
                    "DIALOG_UNREAD_UNSUPPORTED".into(),
                ))
            }
        };
        let changed = set_mark_if_changed(
            tx,
            scope.tenant_id,
            scope.app_id,
            scope.user_id,
            &dialog_unread_mark_rule_variant(key),
            unread,
        )?;
        if !changed {
            return Ok(None);
        }
        Ok(Some(put_state_value(
            tx,
            scope,
            format!("dialog:{conversation_id}:unread"),
            DialogUnreadState { unread }.encode_to_vec(),
        )?))
    })
}

/// Locks the owner's existing canonical PLAIN conversation row during the mark.
fn lock_private_dialog(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    peer: i64,
) -> Result<String, EnvelopeStorageError> {
    let conversation = dm_conversation_id(scope.user_id, peer);
    let row = diesel::sql_query(
        "SELECT true AS visible FROM ab_im.im_dialogs d
         JOIN ab_im.im_conversations c USING (tenant_id, app_id, conversation_id)
         WHERE d.tenant_id = $1 AND d.app_id = $2 AND d.user_id = $3 AND d.conversation_id = $4
           AND c.policy = 1 AND $3 IN (c.user_lo, c.user_hi)
         FOR UPDATE OF d",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<Text, _>(&conversation)
    .get_result::<VisibleDialog>(tx)
    .optional()?;
    if row.is_some_and(|row| row.visible) {
        Ok(conversation)
    } else {
        Err(EnvelopeStorageError::Validation(
            "PRIVATE_DIALOG_UNAVAILABLE".into(),
        ))
    }
}

/// Locks current group membership for an account-local dialog mutation.
pub(super) fn lock_group_dialog(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    group: i64,
) -> Result<String, EnvelopeStorageError> {
    let row = diesel::sql_query(
        "SELECT true AS visible FROM ab_im.chat_participants roster
         JOIN ab_im.chats g ON (g.tenant_id, g.app_id, g.id) = (roster.tenant_id, roster.app_id, roster.chat_id)
         WHERE roster.tenant_id = $1 AND roster.app_id = $2 AND roster.user_id = $3 AND g.id = $4
           AND g.deleted_at IS NULL AND g.migrated_to_channel_id IS NULL
           AND EXISTS (SELECT 1 FROM mp_im.read_protocol_user_profile($1, $2, $3))
           AND EXISTS (SELECT 1 FROM ab_im.group_member_period p
             WHERE (p.tenant_id, p.app_id, p.peer_id) = (g.tenant_id, g.app_id, g.id)
               AND p.peer_type = 'chat' AND p.user_id = $3 AND p.state = 'joined' AND p.left_pts IS NULL)
         FOR UPDATE OF roster",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(group)
    .get_result::<VisibleDialog>(tx)
    .optional()?;
    if row.is_some_and(|row| row.visible) {
        Ok(format!("chat:{group}"))
    } else {
        Err(EnvelopeStorageError::Validation(
            "GROUP_HISTORY_NOT_AVAILABLE".into(),
        ))
    }
}
