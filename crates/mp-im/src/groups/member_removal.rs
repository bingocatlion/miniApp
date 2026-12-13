//! Atomic roster removal and recoverable account-state invalidation.

use super::{
    membership::{lock_group, lock_group_row, with_member_scope, LockedGroup},
    state::store_roster_state,
    CurrentGroup, CurrentGroupMember, GroupStateUpdate, GroupStorageError, VisibleMembers,
};
use crate::envelope::dialog_pin::put_pin_state;
use diesel::{
    sql_types::{BigInt, Bool, Integer, Uuid},
    PgConnection, RunQueryDsl,
};
use mp_kernel::im_session::AuthSessionScope;

pub(super) const BAN_USERS: i64 = 1 << 4;

/// Removes one current member and returns state entries that may be published after the outer commit.
pub fn remove_group_member(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
    target: i64,
) -> Result<Vec<GroupStateUpdate>, GroupStorageError> {
    with_member_scope(
        conn,
        scope,
        group_id,
        target,
        "GROUP_REMOVE_INVALID",
        |tx| {
            let (locked, current) = lock_group(tx, scope, group_id)?;
            apply_remove(tx, scope, locked, current, target).map(|(_, updates)| updates)
        },
    )
}

/// Applies a removal after locking the group and reading its current roster.
pub(super) fn apply_remove(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    locked: LockedGroup,
    mut current: CurrentGroup,
    target: i64,
) -> Result<(i64, Vec<GroupStateUpdate>), GroupStorageError> {
    let actor = removal_actor(&current, scope.user_id)?;
    let subject = current
        .members
        .iter()
        .find(|member| member.user_id == target)
        .ok_or_else(|| denied("GROUP_MEMBER_NOT_AVAILABLE"))?;
    let can_remove = scope.user_id == target
        || (can_remove_others(actor) && (actor.role == "creator" || subject.role == "member"));
    if target == current.creator_id || subject.role == "creator" || !can_remove {
        return Err(denied("GROUP_REMOVE_FORBIDDEN"));
    }

    let had_pin = close_interval(tx, scope, current.id, target, locked.pts)?;
    current.members.retain(|member| member.user_id != target);
    current.member_revision = diesel::sql_query(
        "UPDATE ab_im.chats SET participant_count=$4,member_revision=member_revision+1,updated_at=now()
         WHERE tenant_id=$1 AND app_id=$2 AND id=$3 RETURNING member_revision",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(current.id)
    .bind::<Integer, _>(current.members.len() as i32)
    .get_result::<RosterRevision>(tx)?
    .member_revision;
    let mut updates = store_roster_state(tx, scope, &current, Some(target))?;
    if had_pin {
        // The roster writes have already acquired every recipient's account counter in order.
        let recipient = AuthSessionScope {
            user_id: target,
            ..scope.clone()
        };
        let entry = put_pin_state(tx, &recipient, &format!("chat:{}", current.id), None)?;
        updates.push(GroupStateUpdate {
            app_id: scope.app_id,
            user_id: target,
            entry,
        });
    }
    tracing::debug!(
        app_id = scope.app_id,
        recipients = updates.len(),
        "stored group removal"
    );
    Ok((current.member_revision, updates))
}

/// Checks current authority to recover an old removal receipt without applying it again.
pub(super) fn check_removal_replay(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
    target: i64,
) -> Result<(), GroupStorageError> {
    if target != scope.user_id {
        let (_, current) = lock_group(tx, scope, group_id)?;
        return if can_remove_others(removal_actor(&current, scope.user_id)?) {
            Ok(())
        } else {
            Err(denied("GROUP_REMOVE_FORBIDDEN"))
        };
    }

    lock_group_row(tx, scope, group_id)?;
    let visible = diesel::sql_query(
        "SELECT count(*)::bigint AS member_count FROM mp_im.read_protocol_user_profile($1,$2,$3)",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .get_result::<VisibleMembers>(tx)?;
    if visible.member_count != 1 {
        return Err(denied("GROUP_NOT_AVAILABLE"));
    }
    Ok(())
}

/// Finds the caller in the authorized roster.
fn removal_actor(
    current: &CurrentGroup,
    user_id: i64,
) -> Result<&CurrentGroupMember, GroupStorageError> {
    current
        .members
        .iter()
        .find(|member| member.user_id == user_id)
        .ok_or_else(|| denied("GROUP_NOT_AVAILABLE"))
}

/// Determines whether the current actor can remove any other members.
fn can_remove_others(actor: &CurrentGroupMember) -> bool {
    actor.role == "creator" || (actor.role == "admin" && actor.admin_rights & BAN_USERS != 0)
}

/// Closes the live interval and reports whether the removed roster row carried a pin.
fn close_interval(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
    target: i64,
    pts: i64,
) -> Result<bool, GroupStorageError> {
    let closed = diesel::sql_query(
        "UPDATE ab_im.group_member_period SET state='left',left_pts=$5,left_at=now()
         WHERE tenant_id=$1 AND app_id=$2 AND peer_type='chat' AND peer_id=$3 AND user_id=$4
           AND state='joined' AND left_pts IS NULL",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(group_id)
    .bind::<BigInt, _>(target)
    .bind::<BigInt, _>(pts)
    .execute(tx)?;
    let removed = diesel::sql_query(
        "DELETE FROM ab_im.chat_participants WHERE tenant_id=$1 AND app_id=$2 AND chat_id=$3 AND user_id=$4
         RETURNING pinned_order IS NOT NULL AS had_pin",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(group_id)
    .bind::<BigInt, _>(target)
    .load::<RemovedMembership>(tx)?;
    let [removed] = removed.as_slice() else {
        return Err(denied("GROUP_MEMBERSHIP_INCONSISTENT"));
    };
    if closed != 1 {
        return Err(denied("GROUP_MEMBERSHIP_INCONSISTENT"));
    }
    Ok(removed.had_pin)
}

#[derive(diesel::QueryableByName)]
struct RemovedMembership {
    #[diesel(sql_type = Bool)]
    had_pin: bool,
}

/// Reports a bounded group storage rejection without including the caller or target identity.
fn denied(reason: &str) -> GroupStorageError {
    GroupStorageError::Validation(reason.into())
}

/// The original roster revision after applying the removal.
#[derive(diesel::QueryableByName)]
struct RosterRevision {
    #[diesel(sql_type = BigInt)]
    member_revision: i64,
}
