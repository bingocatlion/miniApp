//! Immutable receipts for authenticated basic-group membership operations.

use super::{
    member_removal::{apply_remove, check_removal_replay},
    member_roles::{apply_admin_role, lock_role_group},
    membership::{apply_invite, lock_group, lock_invite_group, with_member_scope},
    GroupStateUpdate, GroupStorageError,
};
use diesel::{
    sql_types::{BigInt, Bool, Text, Uuid as SqlUuid},
    OptionalExtension, PgConnection, RunQueryDsl,
};
use mp_kernel::im_session::AuthSessionScope;
use uuid::Uuid;

#[derive(Clone, Copy)]
enum MemberAction {
    Invite,
    Remove,
    SetAdmin(bool),
}

impl MemberAction {
    /// Returns the persisted operation discriminator.
    fn kind(self) -> &'static str {
        match self {
            Self::Invite => "invite",
            Self::Remove => "remove",
            Self::SetAdmin(true) => "promote",
            Self::SetAdmin(false) => "demote",
        }
    }

    /// Returns the public reason for an invalid group or target ID.
    fn invalid_reason(self) -> &'static str {
        match self {
            Self::Invite => "GROUP_INVITE_INVALID",
            Self::Remove => "GROUP_REMOVE_INVALID",
            Self::SetAdmin(_) => "GROUP_ROLE_INVALID",
        }
    }
}

/// Original result of a durable member operation and state to publish after commit.
#[derive(Debug)]
pub struct GroupMemberReceipt {
    /// Whether the original request changed the roster.
    pub changed: bool,
    /// Exact roster revision after the original request.
    pub member_revision: i64,
    /// Whether this is a previously committed operation.
    pub replayed: bool,
    /// Committed account state entries. Replays carry none.
    pub updates: Vec<GroupStateUpdate>,
}

/// Original result of a durable invitation.
pub type GroupInvitationReceipt = GroupMemberReceipt;

/// Runs an invitation once per verified caller and durable operation ID.
///
/// An outer transaction owns the final commit. Returned updates may be published only afterward.
pub fn invite_group_member_once(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    operation_id: Uuid,
    group_id: i64,
    target: i64,
) -> Result<GroupInvitationReceipt, GroupStorageError> {
    member_request(
        conn,
        scope,
        operation_id,
        group_id,
        target,
        MemberAction::Invite,
    )
}

/// Removes a current member once for a verified caller and durable operation ID.
///
/// A retry recovers its original receipt without ending a subsequent membership.
/// Returned updates may be published after the outermost transaction commits.
pub fn remove_group_member_once(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    operation_id: Uuid,
    group_id: i64,
    target: i64,
) -> Result<GroupMemberReceipt, GroupStorageError> {
    member_request(
        conn,
        scope,
        operation_id,
        group_id,
        target,
        MemberAction::Remove,
    )
}

/// Updates basic-group administrator rights once for one verified caller and operation ID.
pub fn set_group_admin_once(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    operation_id: Uuid,
    group_id: i64,
    target: i64,
    is_admin: bool,
) -> Result<GroupMemberReceipt, GroupStorageError> {
    member_request(
        conn,
        scope,
        operation_id,
        group_id,
        target,
        MemberAction::SetAdmin(is_admin),
    )
}

/// Serializes a membership operation and commits its immutable receipt with the roster state.
fn member_request(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    operation_id: Uuid,
    group_id: i64,
    target: i64,
    action: MemberAction,
) -> Result<GroupMemberReceipt, GroupStorageError> {
    if operation_id.is_nil() {
        return Err(GroupStorageError::Validation(
            "GROUP_MEMBER_OPERATION_INVALID".into(),
        ));
    }
    with_member_scope(
        conn,
        scope,
        group_id,
        target,
        action.invalid_reason(),
        |tx| {
            // A hash collision only serializes unrelated requests. Rows retain the full operation scope.
            diesel::sql_query(
                "SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1,0))",
            )
            .bind::<Text, _>(format!(
                "group.member:{}:{}:{}:{operation_id}",
                scope.tenant_id, scope.app_id, scope.user_id
            ))
            .execute(tx)?;
            let stored = diesel::sql_query(
            "SELECT operation_kind,group_id,target_id,changed,member_revision FROM ab_im.group_member_requests
             WHERE tenant_id=$1 AND app_id=$2 AND actor_id=$3 AND operation_id=$4",
        )
        .bind::<SqlUuid,_>(scope.tenant_id)
        .bind::<BigInt,_>(scope.app_id)
        .bind::<BigInt,_>(scope.user_id)
        .bind::<SqlUuid,_>(operation_id)
        .get_result::<StoredRequest>(tx)
        .optional()?;
            if let Some(stored) = stored {
                match stored.operation_kind.as_str() {
                    "invite" => {
                        lock_invite_group(tx, scope, stored.group_id)?;
                    }
                    "remove" => check_removal_replay(tx, scope, stored.group_id, stored.target_id)?,
                    "promote" | "demote" => {
                        lock_role_group(tx, scope, stored.group_id)?;
                    }
                    _ => {
                        return Err(GroupStorageError::Validation(
                            "GROUP_MEMBER_REQUEST_INVALID".into(),
                        ))
                    }
                }
                if stored.operation_kind != action.kind()
                    || stored.group_id != group_id
                    || stored.target_id != target
                {
                    return Err(GroupStorageError::Validation(
                        "GROUP_MEMBER_REQUEST_CONFLICT".into(),
                    ));
                }
                tracing::debug!(
                    app_id = scope.app_id,
                    operation = action.kind(),
                    "replayed group member receipt"
                );
                return Ok(GroupMemberReceipt {
                    changed: stored.changed,
                    member_revision: stored.member_revision,
                    replayed: true,
                    updates: Vec::new(),
                });
            }
            let (member_revision, updates) = match action {
                MemberAction::Invite => {
                    let (locked, before) = lock_invite_group(tx, scope, group_id)?;
                    apply_invite(tx, scope, locked, before, target)?
                }
                MemberAction::Remove => {
                    let (locked, before) = lock_group(tx, scope, group_id)?;
                    apply_remove(tx, scope, locked, before, target)?
                }
                MemberAction::SetAdmin(is_admin) => {
                    let before = lock_role_group(tx, scope, group_id)?;
                    apply_admin_role(tx, scope, before, target, is_admin)?
                }
            };
            let changed = !updates.is_empty();
            diesel::sql_query(
            "INSERT INTO ab_im.group_member_requests
                (tenant_id,app_id,actor_id,operation_id,operation_kind,group_id,target_id,changed,member_revision)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
        )
        .bind::<SqlUuid,_>(scope.tenant_id)
        .bind::<BigInt,_>(scope.app_id)
        .bind::<BigInt,_>(scope.user_id)
        .bind::<SqlUuid,_>(operation_id)
        .bind::<Text,_>(action.kind())
        .bind::<BigInt,_>(group_id)
        .bind::<BigInt,_>(target)
        .bind::<Bool,_>(changed)
        .bind::<BigInt,_>(member_revision)
        .execute(tx)?;
            tracing::debug!(
                app_id = scope.app_id,
                operation = action.kind(),
                changed,
                "stored group member receipt"
            );
            Ok(GroupMemberReceipt {
                changed,
                member_revision,
                replayed: false,
                updates,
            })
        },
    )
}

/// The original normalized identity and result, independent of current membership.
#[derive(diesel::QueryableByName)]
struct StoredRequest {
    #[diesel(sql_type = Text)]
    operation_kind: String,
    #[diesel(sql_type = BigInt)]
    group_id: i64,
    #[diesel(sql_type = BigInt)]
    target_id: i64,
    #[diesel(sql_type = Bool)]
    changed: bool,
    #[diesel(sql_type = BigInt)]
    member_revision: i64,
}
