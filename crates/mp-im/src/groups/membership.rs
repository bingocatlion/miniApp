//! Basic-group roster transitions under the authenticated application transaction.

use super::{
    read_group, state::store_roster_state, CurrentGroup, GroupStateUpdate, GroupStorageError,
    VisibleMembers,
};
use crate::tenancy;
use diesel::{
    sql_types::{BigInt, Integer, Uuid},
    OptionalExtension, PgConnection, RunQueryDsl,
};
use mp_kernel::im_session::AuthSessionScope;

pub(super) const INVITE_USERS: i64 = 1 << 5;

#[derive(diesel::QueryableByName)]
pub(super) struct LockedGroup {
    #[diesel(sql_type = BigInt)]
    pub(super) pts: i64,
    #[diesel(sql_type = Integer)]
    max_participants: i32,
    #[diesel(sql_type = BigInt)]
    pub(super) default_restrictions: i64,
}

/// Invites one current host user and returns the committed replacement snapshots.
/// Only publish these entries after the outermost transaction has committed.
pub fn invite_group_member(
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
        "GROUP_INVITE_INVALID",
        |tx| {
            let (locked, before) = lock_invite_group(tx, scope, group_id)?;
            apply_invite(tx, scope, locked, before, target).map(|(_, updates)| updates)
        },
    )
}

/// Checks the verified scope then enters the serving tenant transaction.
pub(super) fn with_member_scope<T>(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
    target: i64,
    invalid: &str,
    operation: impl FnOnce(&mut PgConnection) -> Result<T, GroupStorageError>,
) -> Result<T, GroupStorageError> {
    if target <= 0 {
        return Err(validation(invalid));
    }
    with_group_scope(conn, scope, group_id, invalid, operation)
}

/// Checks the verified group scope and enters the serving tenant transaction.
pub(super) fn with_group_scope<T>(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
    invalid: &str,
    operation: impl FnOnce(&mut PgConnection) -> Result<T, GroupStorageError>,
) -> Result<T, GroupStorageError> {
    scope.validate().map_err(GroupStorageError::Validation)?;
    if scope.tenant_id.is_nil() || group_id <= 0 {
        return Err(validation(invalid));
    }
    tenancy::run_for_app(
        conn,
        scope.app_id,
        |_| validation("GROUP_NOT_AVAILABLE"),
        |tx, tenant| {
            if tenant != scope.tenant_id {
                return Err(validation("GROUP_NOT_AVAILABLE"));
            }
            operation(tx)
        },
    )
}

/// Locks the group and verifies the caller's current invitation authority.
pub(super) fn lock_invite_group(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
) -> Result<(LockedGroup, CurrentGroup), GroupStorageError> {
    let (locked, before) = lock_group(tx, scope, group_id)?;
    let caller = before
        .members
        .iter()
        .find(|member| member.user_id == scope.user_id)
        .ok_or_else(|| validation("GROUP_NOT_AVAILABLE"))?;
    if caller.role != "creator"
        && !(caller.role == "admin" && caller.admin_rights & INVITE_USERS != 0)
    {
        return Err(validation("GROUP_INVITE_FORBIDDEN"));
    }
    Ok((locked, before))
}

/// Locks the group before membership checks and obtains its current authorized roster.
pub(super) fn lock_group(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
) -> Result<(LockedGroup, CurrentGroup), GroupStorageError> {
    let locked = lock_group_row(tx, scope, group_id)?;
    let before = read_group(tx, scope, group_id)?;
    Ok((locked, before))
}

/// Locks a live group in this scope, including for a former member's receipt recovery.
pub(super) fn lock_group_row(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
) -> Result<LockedGroup, GroupStorageError> {
    diesel::sql_query(
        "SELECT pts,max_participants,coalesce(banned_rights_default,0) AS default_restrictions
         FROM ab_im.chats
         WHERE tenant_id=$1 AND app_id=$2 AND id=$3
           AND deleted_at IS NULL AND migrated_to_channel_id IS NULL FOR UPDATE",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(group_id)
    .get_result::<LockedGroup>(tx)
    .optional()?
    .ok_or_else(|| validation("GROUP_NOT_AVAILABLE"))
}

/// Applies the invitation under the already acquired scoped group lock.
pub(super) fn apply_invite(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    locked: LockedGroup,
    before: CurrentGroup,
    target: i64,
) -> Result<(i64, Vec<GroupStateUpdate>), GroupStorageError> {
    let group_id = before.id;
    let visible = diesel::sql_query(
        "SELECT count(*)::bigint AS member_count
         FROM mp_im.read_protocol_user_profile($1,$2,$3)
         WHERE (
             SELECT state FROM ab_im.group_member_period
             WHERE tenant_id=$1 AND app_id=$2 AND user_id=$3
               AND peer_type='chat' AND peer_id=$4
             ORDER BY joined_pts DESC, interval_ordinal DESC LIMIT 1
         ) IS DISTINCT FROM 'banned'",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(target)
    .bind::<BigInt, _>(group_id)
    .get_result::<VisibleMembers>(tx)?;
    if visible.member_count != 1 {
        return Err(validation("GROUP_MEMBER_NOT_AVAILABLE"));
    }
    if before.members.iter().any(|member| member.user_id == target) {
        return Ok((before.member_revision, Vec::new()));
    }
    if before.members.len() as i32 >= locked.max_participants.min(200) {
        return Err(validation("GROUP_CAPACITY_REACHED"));
    }
    insert_invited_member(tx, scope, group_id, target, locked.pts)?;
    diesel::sql_query(
        "UPDATE ab_im.chats SET participant_count=$4,member_revision=member_revision+1,
             updated_at=now() WHERE tenant_id=$1 AND app_id=$2 AND id=$3",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(group_id)
    .bind::<Integer, _>(before.members.len() as i32 + 1)
    .execute(tx)?;
    let after = read_group(tx, scope, group_id)?;
    let updates = store_roster_state(tx, scope, &after, None)?;
    tracing::debug!(
        app_id = scope.app_id,
        recipients = updates.len(),
        "stored group invitation"
    );
    Ok((after.member_revision, updates))
}

/// Records the invited member and the conversation's committed membership boundary.
fn insert_invited_member(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
    target: i64,
    pts: i64,
) -> Result<(), GroupStorageError> {
    diesel::sql_query(
        "INSERT INTO ab_im.chat_participants(tenant_id,app_id,chat_id,user_id,inviter_id)
         VALUES ($1,$2,$3,$4,$5)",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(group_id)
    .bind::<BigInt, _>(target)
    .bind::<BigInt, _>(scope.user_id)
    .execute(tx)?;
    diesel::sql_query(
        "INSERT INTO ab_im.group_member_period(tenant_id,app_id,peer_type,peer_id,user_id,joined_pts,state)
         VALUES ($1,$2,'chat',$3,$4,$5,'joined')",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(group_id)
    .bind::<BigInt, _>(target)
    .bind::<BigInt, _>(pts)
    .execute(tx)?;
    Ok(())
}

/// Uses stable domain reasons without including target identities in public errors.
fn validation(reason: &str) -> GroupStorageError {
    GroupStorageError::Validation(reason.into())
}
