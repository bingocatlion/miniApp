//! Durable caller-scoped basic-group operation receipts, independent of transport request IDs.

use super::{
    create_group_with_state, normalize_members, CreatedGroup, GroupStateUpdate, GroupStorageError,
};
use crate::tenancy;
use diesel::{
    sql_types::{Array, BigInt, Bool, Text, Uuid as SqlUuid},
    OptionalExtension, PgConnection, RunQueryDsl,
};
use mp_kernel::im_session::AuthSessionScope;
use uuid::Uuid;

/// One stable group creation result; a replay carries no stale initial state notifications.
#[derive(Debug, PartialEq)]
pub struct GroupCreationReceipt {
    /// Original canonical group and normalized request roster.
    pub group: CreatedGroup,
    /// Committed initial state values for a new operation; empty on replay.
    pub updates: Vec<GroupStateUpdate>,
    /// Whether this caller-scoped operation had already committed.
    pub replayed: bool,
}

/// Commits a stable operation key with group metadata and all initial state allocations.
pub fn create_group_once(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    operation_id: Uuid,
    title: &str,
    members: &[i64],
) -> Result<GroupCreationReceipt, GroupStorageError> {
    scope.validate().map_err(GroupStorageError::Validation)?;
    if operation_id.is_nil() {
        return Err(GroupStorageError::Validation(
            "GROUP_CREATE_OPERATION_INVALID".into(),
        ));
    }
    tracing::debug!(
        app_id = scope.app_id,
        requested_member_count = members.len(),
        "processing stable group creation operation"
    );
    let result = tenancy::run_for_app(
        conn,
        scope.app_id,
        |app_id| GroupStorageError::Validation(format!("app_id {app_id} is not bound to a tenant")),
        |tx, tenant_id| {
            if tenant_id != scope.tenant_id {
                return Err(GroupStorageError::Validation(
                    "IM app scope mismatch".into(),
                ));
            }
            // Hash collisions only serialize unrelated operations; receipt identity uses every scoped column.
            diesel::sql_query(
                "SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1,0))",
            )
            .bind::<Text, _>(format!(
                "group.create:{tenant_id}:{}:{}:{operation_id}",
                scope.app_id, scope.user_id
            ))
            .execute(tx)?;
            if let Some(stored) = diesel::sql_query(
                "SELECT group_id AS id,title,member_ids AS members FROM ab_im.group_create_requests
                WHERE tenant_id=$1 AND app_id=$2 AND creator_id=$3 AND operation_id=$4",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<BigInt, _>(scope.app_id)
            .bind::<BigInt, _>(scope.user_id)
            .bind::<SqlUuid, _>(operation_id)
            .get_result::<StoredReceipt>(tx)
            .optional()?
            {
                let allowed = diesel::sql_query("SELECT EXISTS (
                    SELECT 1 FROM ab_im.chats c
                    JOIN ab_im.chat_participants p ON p.tenant_id=c.tenant_id AND p.app_id=c.app_id AND p.chat_id=c.id AND p.user_id=$3
                    JOIN ab_im.group_member_period m ON m.tenant_id=c.tenant_id AND m.app_id=c.app_id AND m.peer_type='chat'
                        AND m.peer_id=c.id AND m.user_id=$3 AND m.state='joined' AND m.left_pts IS NULL
                    CROSS JOIN LATERAL mp_im.read_protocol_user_profile($1,$2,$3) profile
                    WHERE c.tenant_id=$1 AND c.app_id=$2 AND c.id=$4 AND c.deleted_at IS NULL
                    ) AS allowed")
                    .bind::<SqlUuid,_>(tenant_id).bind::<BigInt,_>(scope.app_id).bind::<BigInt,_>(scope.user_id).bind::<BigInt,_>(stored.id)
                    .get_result::<ReplayEligibility>(tx)?.allowed;
                if !allowed {
                    return Err(GroupStorageError::Validation("GROUP_NOT_AVAILABLE".into()));
                }
                let normalized = normalize_members(scope.user_id, members);
                if stored.title != title.trim() || stored.members != normalized {
                    return Err(GroupStorageError::Validation(
                        "GROUP_CREATE_REQUEST_CONFLICT".into(),
                    ));
                }
                return Ok(GroupCreationReceipt {
                    group: CreatedGroup {
                        id: stored.id,
                        title: stored.title,
                        members: stored.members,
                    },
                    updates: Vec::new(),
                    replayed: true,
                });
            }
            let created = create_group_with_state(tx, scope, title, members)?;
            diesel::sql_query("INSERT INTO ab_im.group_create_requests (tenant_id,app_id,creator_id,operation_id,group_id,title,member_ids)
                VALUES ($1,$2,$3,$4,$5,$6,$7)")
                .bind::<SqlUuid,_>(tenant_id).bind::<BigInt,_>(scope.app_id).bind::<BigInt,_>(scope.user_id).bind::<SqlUuid,_>(operation_id)
                .bind::<BigInt,_>(created.group.id).bind::<Text,_>(&created.group.title).bind::<Array<BigInt>,_>(&created.group.members)
                .execute(tx)?;
            Ok(GroupCreationReceipt {
                group: created.group,
                updates: created.updates,
                replayed: false,
            })
        },
    );
    tracing::debug!(
        app_id = scope.app_id,
        ok = result.is_ok(),
        "stable group creation operation completed"
    );
    result
}

/// Restores the original normalized request outcome without consulting mutable member snapshots.
#[derive(diesel::QueryableByName)]
struct StoredReceipt {
    #[diesel(sql_type=BigInt)]
    id: i64,
    #[diesel(sql_type=Text)]
    title: String,
    #[diesel(sql_type=Array<BigInt>)]
    members: Vec<i64>,
}

/// Reports current host, group and active membership eligibility without exposing private identity records.
#[derive(diesel::QueryableByName)]
struct ReplayEligibility {
    #[diesel(sql_type=Bool)]
    allowed: bool,
}
