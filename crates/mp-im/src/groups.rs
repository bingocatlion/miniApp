//! Tenant-scoped PostgreSQL basic-group storage and state.

use std::collections::BTreeSet;

use crate::tenancy;
use diesel::{
    sql_types::{Array, BigInt, Integer, Text, Uuid},
    PgConnection, RunQueryDsl,
};
use mp_kernel::im_session::AuthSessionScope;

mod state;
pub use state::{create_group_with_state, CreatedGroupWithState, GroupStateUpdate};
mod requests;
pub use requests::{create_group_once, GroupCreationReceipt};
mod read;
pub use read::{read_group, CurrentGroup, CurrentGroupMember};
mod membership;
pub use membership::invite_group_member;
mod member_removal;
pub use member_removal::remove_group_member;
mod info;
mod member_requests;
mod member_roles;
pub(crate) use info::{edit_group_info, GroupInfoEdit};
mod message_roster;
pub use member_requests::{
    invite_group_member_once, remove_group_member_once, set_group_admin_once,
    GroupInvitationReceipt, GroupMemberReceipt,
};
pub(crate) use message_roster::{
    group_typing_recipients, lock_message_roster, GROUP_SEND_MESSAGES, GROUP_SEND_PLAIN,
    MAX_GROUP_TYPING_RECIPIENTS,
};
pub(crate) mod view;
pub(crate) use view::project_current_group;

/// Metadata produced by one atomic group-and-roster operation.
/// An explicit outer transaction still owns its final commit before any update may be published.
#[derive(Debug, PartialEq)]
pub struct CreatedGroup {
    /// Database-generated basic-group ID, shared by every initial member.
    pub id: i64,
    /// Validated, trimmed Unicode group title.
    pub title: String,
    /// Sorted unique IM users, always including the creator.
    pub members: Vec<i64>,
}

/// Basic-group storage failures independent of RPC transport.
#[derive(Debug, thiserror::Error)]
pub enum GroupStorageError {
    /// The title, normalized roster or caller's application scope is invalid or unavailable.
    #[error("Validation error: {0}")]
    Validation(String),
    /// A PostgreSQL statement or final commit failed; the tenant transaction is rolled back.
    #[error(transparent)]
    Database(#[from] diesel::result::Error),
}

/// Retains the full-width database-generated basic-group identifier.
#[derive(diesel::QueryableByName)]
struct GroupId {
    #[diesel(sql_type = BigInt)]
    id: i64,
}

/// Counts authorized public subjects without loading private identity records into the IM writer.
#[derive(diesel::QueryableByName)]
struct VisibleMembers {
    #[diesel(sql_type = BigInt)]
    member_count: i64,
}

/// Creates one basic group with its creator, normalized roster and initial membership intervals atomically.
/// The caller supplies a gateway-verified scope; no identity is accepted from the requested roster.
pub fn create_group(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    title: &str,
    members: &[i64],
) -> Result<CreatedGroup, GroupStorageError> {
    let title = normalize_group_title(title)?.to_owned();
    let members = normalize_members(scope.user_id, members);
    if members.len() > 200 || members.iter().any(|member| *member <= 0) {
        return Err(GroupStorageError::Validation(
            "GROUP_MEMBERS_INVALID".into(),
        ));
    }
    scope.validate().map_err(GroupStorageError::Validation)?;
    if scope.tenant_id.is_nil() {
        return Err(GroupStorageError::Validation(
            "tenant_id must not be nil".into(),
        ));
    }
    tenancy::run_for_app(
        conn,
        scope.app_id,
        |app_id| GroupStorageError::Validation(format!("app_id {app_id} is not bound to a tenant")),
        |tx, tenant_id| {
            if tenant_id != scope.tenant_id {
                return Err(GroupStorageError::Validation(
                    "IM app scope mismatch".into(),
                ));
            }
            let visible = diesel::sql_query(
                "SELECT count(*)::bigint AS member_count FROM unnest($3::bigint[]) member
                 CROSS JOIN LATERAL mp_im.read_protocol_user_profile($1,$2,member) profile",
            )
            .bind::<Uuid, _>(scope.tenant_id)
            .bind::<BigInt, _>(scope.app_id)
            .bind::<Array<BigInt>, _>(&members)
            .get_result::<VisibleMembers>(tx)?;
            if visible.member_count != members.len() as i64 {
                return Err(GroupStorageError::Validation(
                    "GROUP_MEMBER_NOT_AVAILABLE".into(),
                ));
            }
            let id = diesel::sql_query(
                "INSERT INTO ab_im.chats(tenant_id,app_id,title,creator_id,participant_count,member_revision)
                 VALUES ($1,$2,$3,$4,$5,1) RETURNING id",
            )
            .bind::<Uuid, _>(scope.tenant_id)
            .bind::<BigInt, _>(scope.app_id)
            .bind::<Text, _>(&title)
            .bind::<BigInt, _>(scope.user_id)
            .bind::<Integer, _>(members.len() as i32)
            .get_result::<GroupId>(tx)?
            .id;
            diesel::sql_query(
                "INSERT INTO ab_im.chat_participants(tenant_id,app_id,chat_id,user_id,role,inviter_id)
                 SELECT $1,$2,$3,member,CASE WHEN member=$4 THEN 'creator' ELSE 'member' END,$4
                 FROM unnest($5::bigint[]) member",
            )
            .bind::<Uuid, _>(scope.tenant_id)
            .bind::<BigInt, _>(scope.app_id)
            .bind::<BigInt, _>(id)
            .bind::<BigInt, _>(scope.user_id)
            .bind::<Array<BigInt>, _>(&members)
            .execute(tx)?;
            diesel::sql_query(
                "INSERT INTO ab_im.group_member_period(tenant_id,app_id,peer_type,peer_id,user_id,joined_pts,state)
                 SELECT $1,$2,'chat',$3,member,0,'joined' FROM unnest($4::bigint[]) member",
            )
            .bind::<Uuid, _>(scope.tenant_id)
            .bind::<BigInt, _>(scope.app_id)
            .bind::<BigInt, _>(id)
            .bind::<Array<BigInt>, _>(&members)
            .execute(tx)?;
            tracing::debug!(
                app_id = scope.app_id,
                member_count = members.len(),
                "created group metadata in tenant transaction"
            );
            Ok(CreatedGroup { id, title, members })
        },
    )
}

/// Validates and trims titles for creation and subsequent metadata edits.
fn normalize_group_title(title: &str) -> Result<&str, GroupStorageError> {
    let title = title.trim();
    if !(1..=255).contains(&title.chars().count()) || title.contains('\0') {
        return Err(GroupStorageError::Validation("GROUP_TITLE_INVALID".into()));
    }
    Ok(title)
}

/// Uses one canonical roster for initial persistence and stable-operation replay comparisons.
fn normalize_members(creator_id: i64, members: &[i64]) -> Vec<i64> {
    members
        .iter()
        .copied()
        .chain([creator_id])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}
