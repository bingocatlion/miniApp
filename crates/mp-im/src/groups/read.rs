//! Current authorized group views, independent of immutable creation-operation receipts.

use super::GroupStorageError;
use crate::tenancy;
use diesel::{
    sql_types::{BigInt, Nullable, Text, Uuid},
    PgConnection, RunQueryDsl,
};
use mp_kernel::im_session::AuthSessionScope;

/// Current group metadata and roster from one authorized database snapshot.
#[derive(Debug, PartialEq)]
pub struct CurrentGroup {
    /// Canonical basic-group identifier.
    pub id: i64,
    /// Current title, independently of its initial operation receipt.
    pub title: String,
    /// Current optional description.
    pub about: Option<String>,
    /// Current creator identity selected by storage.
    pub creator_id: i64,
    /// Stored creation time in whole Unix seconds.
    pub created_at_seconds: i64,
    /// Full-width current group metadata revision.
    pub revision: i64,
    /// Full-width current member-set revision.
    pub member_revision: i64,
    /// Current members in stable user-ID order.
    pub members: Vec<CurrentGroupMember>,
}

/// One current member and the server's stored role and permission masks.
#[derive(Debug, PartialEq)]
pub struct CurrentGroupMember {
    /// Full-width protocol account identifier.
    pub user_id: i64,
    /// Stored constrained role: creator, admin or member.
    pub role: String,
    /// Current administrator permission mask.
    pub admin_rights: i64,
    /// Current restriction mask.
    pub banned_rights: i64,
    /// Stored inviter when known; absent values retain the compatibility projection's creator fallback.
    pub inviter_id: Option<i64>,
    /// Stored membership join time in whole Unix seconds.
    pub joined_at_seconds: i64,
}

/// Reads current metadata and roles only for a currently authorized member in this app and tenant.
pub fn read_group(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
) -> Result<CurrentGroup, GroupStorageError> {
    scope.validate().map_err(GroupStorageError::Validation)?;
    if scope.tenant_id.is_nil() {
        return Err(GroupStorageError::Validation(
            "tenant_id must not be nil".into(),
        ));
    }
    if group_id <= 0 {
        return Err(unavailable());
    }
    tracing::debug!(app_id = scope.app_id, "reading current authorized group");
    tenancy::run_for_app(
        conn,
        scope.app_id,
        |app| GroupStorageError::Validation(format!("app_id {app} is not bound to a tenant")),
        |tx, tenant| {
            if tenant != scope.tenant_id {
                return Err(GroupStorageError::Validation(
                    "IM app scope mismatch".into(),
                ));
            }
            let rows = diesel::sql_query("SELECT g.id,g.title,g.about,g.creator_id,g.revision,g.member_revision,
                floor(extract(epoch FROM g.created_at))::bigint AS created_at_seconds,
                p.user_id,p.role,p.admin_rights,p.banned_rights,p.inviter_id,
                floor(extract(epoch FROM p.joined_at))::bigint AS joined_at_seconds
                FROM ab_im.chats g JOIN ab_im.chat_participants p
                  ON p.tenant_id=g.tenant_id AND p.app_id=g.app_id AND p.chat_id=g.id
                WHERE g.tenant_id=$1 AND g.app_id=$2 AND g.id=$4 AND g.deleted_at IS NULL
                  AND g.migrated_to_channel_id IS NULL
                  AND EXISTS (SELECT 1 FROM ab_im.group_member_period m
                    WHERE m.tenant_id=g.tenant_id AND m.app_id=g.app_id AND m.peer_type='chat'
                      AND m.peer_id=g.id AND m.user_id=p.user_id AND m.state='joined' AND m.left_pts IS NULL)
                  AND EXISTS (SELECT 1 FROM ab_im.chat_participants caller
                    JOIN ab_im.group_member_period membership
                      ON membership.tenant_id=caller.tenant_id AND membership.app_id=caller.app_id
                      AND membership.peer_type='chat' AND membership.peer_id=caller.chat_id
                      AND membership.user_id=caller.user_id AND membership.state='joined' AND membership.left_pts IS NULL
                    CROSS JOIN LATERAL mp_im.read_protocol_user_profile($1,$2,$3) profile
                    WHERE caller.tenant_id=g.tenant_id AND caller.app_id=g.app_id AND caller.chat_id=g.id AND caller.user_id=$3)
                ORDER BY p.user_id")
                .bind::<Uuid,_>(tenant).bind::<BigInt,_>(scope.app_id).bind::<BigInt,_>(scope.user_id)
                .bind::<BigInt,_>(group_id).load::<GroupRow>(tx)?;
            let first = rows.first().ok_or_else(unavailable)?;
            let result = CurrentGroup {
                id: first.id,
                title: first.title.clone(),
                about: first.about.clone(),
                creator_id: first.creator_id,
                created_at_seconds: first.created_at_seconds,
                revision: first.revision,
                member_revision: first.member_revision,
                members: rows
                    .into_iter()
                    .map(|row| CurrentGroupMember {
                        user_id: row.user_id,
                        role: row.role,
                        admin_rights: row.admin_rights,
                        banned_rights: row.banned_rights,
                        inviter_id: row.inviter_id,
                        joined_at_seconds: row.joined_at_seconds,
                    })
                    .collect(),
            };
            tracing::debug!(
                app_id = scope.app_id,
                member_count = result.members.len(),
                "read current authorized group"
            );
            Ok(result)
        },
    )
}

/// Hides the distinction between an unavailable group and an unavailable caller membership.
fn unavailable() -> GroupStorageError {
    GroupStorageError::Validation("GROUP_NOT_AVAILABLE".into())
}

/// Repeated metadata and roster columns loaded from the same PostgreSQL statement snapshot.
#[derive(diesel::QueryableByName)]
struct GroupRow {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Text)]
    title: String,
    #[diesel(sql_type = Nullable<Text>)]
    about: Option<String>,
    #[diesel(sql_type = BigInt)]
    creator_id: i64,
    #[diesel(sql_type = BigInt)]
    created_at_seconds: i64,
    #[diesel(sql_type = BigInt)]
    revision: i64,
    #[diesel(sql_type = BigInt)]
    member_revision: i64,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = Text)]
    role: String,
    #[diesel(sql_type = BigInt)]
    admin_rights: i64,
    #[diesel(sql_type = BigInt)]
    banned_rights: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    inviter_id: Option<i64>,
    #[diesel(sql_type = BigInt)]
    joined_at_seconds: i64,
}
