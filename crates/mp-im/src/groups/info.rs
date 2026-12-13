//! Basic-group metadata edits serialized with current roster changes.

use super::{
    membership::{lock_group, with_group_scope},
    normalize_group_title, read_group,
    state::store_roster_state,
    GroupStateUpdate, GroupStorageError,
};
use diesel::{
    sql_types::{BigInt, Nullable, Text, Uuid},
    PgConnection, RunQueryDsl,
};
use mp_kernel::im_session::AuthSessionScope;

/// The administrator permission that allows changing the group title and description.
pub(super) const CHANGE_INFO: i64 = 1 << 0;

/// One field of the current basic-group profile.
pub(crate) enum GroupInfoEdit<'a> {
    Title(&'a str),
    About(&'a str),
}

/// Writes the profile and all current account snapshots in the same transaction.
pub(crate) fn edit_group_info(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
    edit: GroupInfoEdit<'_>,
) -> Result<Vec<GroupStateUpdate>, GroupStorageError> {
    with_group_scope(conn, scope, group_id, "GROUP_ID_INVALID", |tx| {
        let (_, before) = lock_group(tx, scope, group_id)?;
        let caller = before
            .members
            .iter()
            .find(|member| member.user_id == scope.user_id)
            .ok_or_else(|| GroupStorageError::Validation("GROUP_NOT_AVAILABLE".into()))?;
        if caller.role != "creator"
            && !(caller.role == "admin" && caller.admin_rights & CHANGE_INFO != 0)
        {
            return Err(GroupStorageError::Validation("GROUP_INFO_FORBIDDEN".into()));
        }
        let (title, about) = match edit {
            GroupInfoEdit::Title(title) => (normalize_group_title(title)?, before.about.as_deref()),
            GroupInfoEdit::About(about) => (before.title.as_str(), normalize_group_about(about)?),
        };
        if title == before.title && about == before.about.as_deref() {
            return Ok(Vec::new());
        }
        diesel::sql_query(
            "UPDATE ab_im.chats SET title=$4,about=$5,revision=revision+1,updated_at=now()
             WHERE tenant_id=$1 AND app_id=$2 AND id=$3",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(group_id)
        .bind::<Text, _>(title)
        .bind::<Nullable<Text>, _>(about)
        .execute(tx)?;
        let after = read_group(tx, scope, group_id)?;
        let updates = store_roster_state(tx, scope, &after, None)?;
        tracing::debug!(
            app_id = scope.app_id,
            revision = after.revision,
            recipients = updates.len(),
            "stored group metadata"
        );
        Ok(updates)
    })
}

/// Trims group descriptions and stores an empty value as an absent description.
fn normalize_group_about(about: &str) -> Result<Option<&str>, GroupStorageError> {
    let about = about.trim();
    if about.chars().count() > 512 || about.contains('\0') {
        return Err(GroupStorageError::Validation("GROUP_ABOUT_INVALID".into()));
    }
    Ok((!about.is_empty()).then_some(about))
}
