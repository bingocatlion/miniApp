//! Basic-group administrator changes under the shared roster lock.

use super::{
    member_removal::BAN_USERS,
    membership::{lock_group, INVITE_USERS},
    read_group,
    state::store_roster_state,
    CurrentGroup, GroupStateUpdate, GroupStorageError,
};
use diesel::{
    sql_types::{BigInt, Text, Uuid},
    PgConnection, RunQueryDsl,
};
use mp_kernel::im_session::AuthSessionScope;

/// Locks the current roster and requires its authenticated creator.
pub(super) fn lock_role_group(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
) -> Result<CurrentGroup, GroupStorageError> {
    let (_, current) = lock_group(tx, scope, group_id)?;
    if current.creator_id != scope.user_id
        || !current
            .members
            .iter()
            .any(|member| member.user_id == scope.user_id && member.role == "creator")
    {
        return Err(GroupStorageError::Validation("GROUP_ROLE_FORBIDDEN".into()));
    }
    Ok(current)
}

/// Assigns basic invite and removal rights or clears them, then stores the full roster for all members.
pub(super) fn apply_admin_role(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    current: CurrentGroup,
    target: i64,
    is_admin: bool,
) -> Result<(i64, Vec<GroupStateUpdate>), GroupStorageError> {
    let subject = current
        .members
        .iter()
        .find(|member| member.user_id == target)
        .ok_or_else(|| GroupStorageError::Validation("GROUP_MEMBER_NOT_AVAILABLE".into()))?;
    if target == current.creator_id || subject.role == "creator" {
        return Err(GroupStorageError::Validation("GROUP_ROLE_FORBIDDEN".into()));
    }
    let (role, rights) = if is_admin {
        ("admin", BAN_USERS | INVITE_USERS)
    } else {
        ("member", 0)
    };
    if subject.role == role {
        return Ok((current.member_revision, Vec::new()));
    }
    let affected = diesel::sql_query(
        "UPDATE ab_im.chat_participants SET role=$5,admin_rights=$6
         WHERE tenant_id=$1 AND app_id=$2 AND chat_id=$3 AND user_id=$4",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(current.id)
    .bind::<BigInt, _>(target)
    .bind::<Text, _>(role)
    .bind::<BigInt, _>(rights)
    .execute(tx)?;
    if affected != 1 {
        return Err(GroupStorageError::Validation(
            "GROUP_MEMBERSHIP_INCONSISTENT".into(),
        ));
    }
    diesel::sql_query(
        "UPDATE ab_im.chats SET member_revision=member_revision+1,updated_at=now()
         WHERE tenant_id=$1 AND app_id=$2 AND id=$3",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(current.id)
    .execute(tx)?;
    let after = read_group(tx, scope, current.id)?;
    let updates = store_roster_state(tx, scope, &after, None)?;
    tracing::debug!(
        app_id = scope.app_id,
        recipients = updates.len(),
        "stored group administrator change"
    );
    Ok((after.member_revision, updates))
}
