//! Fenced-by-row decisions on pending tenant state approvals.

use chrono::{DateTime, Utc};
use diesel::{
    pg::PgConnection,
    prelude::*,
    sql_types::{BigInt, Jsonb, Text, Timestamptz, Uuid as SqlUuid},
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    audit::{AuditDetails, AuditEntry, AuditLogManager, AuditWriter},
    errors::{ErrorCode, JsonApiError},
    idempotency::{store, tx, IdempotencyCtx, TxOutcome},
    outbox::TenantTxConn,
    repository::RepositoryError,
    revision::check_revision,
};

use super::{
    tenant_approval_executor::execute_transition,
    tenant_approval_request::{
        current_role, lock_target, ApprovalRequestError, TenantApprovalAction,
    },
    SystemScope, TenantTx,
};

#[derive(Clone, Copy)]
pub(crate) enum Verdict {
    Approve,
    Reject,
}

/// Actor and target bound by the console route.
pub(crate) struct Decision {
    pub id: Uuid,
    pub tenant: Uuid,
    pub actor: i64,
    pub request_id: Uuid,
    pub verdict: Verdict,
    pub reason: Option<String>,
}

#[derive(QueryableByName)]
struct Owner {
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
}

#[derive(QueryableByName)]
struct Approval {
    #[diesel(sql_type = Text)]
    action: String,
    #[diesel(sql_type = Text)]
    resource_ref: String,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Timestamptz)]
    expires_at: DateTime<Utc>,
    #[diesel(sql_type = BigInt)]
    requested_by: i64,
    #[diesel(sql_type = Jsonb)]
    payload: Value,
}

/// Resolves only the target tenant using the existing operations-read role.
pub(crate) fn locate(conn: &mut PgConnection, id: Uuid) -> Result<Option<Uuid>, RepositoryError> {
    TenantTx::run_system(conn, SystemScope::OpsReadonly, |conn| {
        Ok(
            diesel::sql_query("SELECT tenant_id FROM mp_audit.approval WHERE id=$1")
                .bind::<SqlUuid, _>(id)
                .get_result::<Owner>(conn)
                .optional()?
                .map(|row| row.tenant_id),
        )
    })
}

/// Serializes decisions and commits execution, audit and the idempotency record together.
pub(crate) fn decide(
    conn: &mut PgConnection,
    decision: &Decision,
    context: Option<&IdempotencyCtx>,
    audit: Option<&AuditLogManager>,
) -> Result<TxOutcome<Value>, ApprovalRequestError> {
    TenantTx::run_with(conn, decision.tenant, |conn| {
        let tenant = lock_target(conn, decision.tenant)?;
        let approval = lock_approval(conn, decision)?;
        let role = current_role(conn, decision.actor)?
            .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
        if decision.actor == approval.requested_by || !can_decide(&role, &approval.payload) {
            return Err(JsonApiError::new(ErrorCode::PermissionDenied).into());
        }
        let now = Utc::now();
        if let Some(context) = context {
            if let Some(stored) = store::find(conn, &context.key, now)? {
                return Ok(if stored.request_hash == context.request_hash {
                    TxOutcome::Replay(stored)
                } else {
                    TxOutcome::Conflict
                });
            }
        }
        if approval.expires_at <= now {
            return Err(conflict("approval_expired", &approval.state).into());
        }
        if approval.state != "pending" {
            return Err(conflict("approval_not_pending", &approval.state).into());
        }
        let action = TenantApprovalAction::from_key(&approval.action)
            .ok_or_else(|| conflict("unsupported_approval_action", &approval.state))?;
        let transition = match decision.verdict {
            Verdict::Reject => None,
            Verdict::Approve => {
                let expected = approval.payload["expected_revision"]
                    .as_i64()
                    .ok_or_else(|| conflict("missing_target_revision", &approval.state))?;
                check_revision(expected, tenant.revision)?;
                if tenant.state != action.contract().1 {
                    return Err(conflict("target_state_changed", &tenant.state).into());
                }
                Some(action)
            }
        };

        Ok(tx::run(conn, decision.tenant, context, |conn| {
            let state = if let Some(action) = transition {
                update_approval(conn, decision, "approved", Some(decision.actor), None)?;
                write_audit(
                    conn,
                    decision,
                    &approval,
                    "approval.approved",
                    "pending",
                    "approved",
                    audit,
                    now,
                )?;
                execute_transition(conn, decision.tenant, decision.id, action, now)?;
                update_approval(conn, decision, "executed", Some(decision.actor), Some(now))?;
                write_audit(
                    conn,
                    decision,
                    &approval,
                    "approval.executed",
                    "approved",
                    "executed",
                    audit,
                    now,
                )?;
                "executed"
            } else {
                update_approval(conn, decision, "rejected", None, None)?;
                write_audit(
                    conn,
                    decision,
                    &approval,
                    "approval.rejected",
                    "pending",
                    "rejected",
                    audit,
                    now,
                )?;
                "rejected"
            };
            tracing::debug!(approval_id=%decision.id, tenant_id=%decision.tenant, state, "approval decision recorded");
            Ok(json!({"approval_id":decision.id,"state":state}))
        })?)
    })
}

/// Locks the row under the verified tenant, after locking its target.
fn lock_approval(
    conn: &mut PgConnection,
    decision: &Decision,
) -> Result<Approval, ApprovalRequestError> {
    diesel::sql_query(
        "SELECT action,resource_ref,state,expires_at,requested_by,payload
         FROM mp_audit.approval WHERE tenant_id=$1 AND id=$2 FOR UPDATE",
    )
    .bind::<SqlUuid, _>(decision.tenant)
    .bind::<SqlUuid, _>(decision.id)
    .get_result(conn)
    .optional()?
    .ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound).into())
}

/// An administrator can decide an administrator or security request.
fn can_decide(role: &str, payload: &Value) -> bool {
    match payload["requester_role"].as_str() {
        Some("platform_admin") => role == "platform_admin",
        Some("platform_security") => matches!(role, "platform_admin" | "platform_security"),
        _ => false,
    }
}

/// Returns a stable business-conflict description for absent execution prerequisites.
fn conflict(reason: &str, state: &str) -> JsonApiError {
    JsonApiError::new(ErrorCode::RequestConflict)
        .with_details(json!({"reason":reason,"state":state}))
}

/// Persists a transition while the caller holds the row lock.
fn update_approval(
    conn: &mut PgConnection,
    decision: &Decision,
    state: &str,
    approver: Option<i64>,
    executed_at: Option<DateTime<Utc>>,
) -> Result<(), RepositoryError> {
    use diesel::sql_types::Nullable;
    diesel::sql_query(
        "UPDATE mp_audit.approval SET state=$3,approved_by=$4,executed_at=$5
         WHERE tenant_id=$1 AND id=$2",
    )
    .bind::<SqlUuid, _>(decision.tenant)
    .bind::<SqlUuid, _>(decision.id)
    .bind::<Text, _>(state)
    .bind::<Nullable<BigInt>, _>(approver)
    .bind::<Nullable<Timestamptz>, _>(executed_at)
    .execute(conn)?;
    Ok(())
}

/// Appends a decision audit under the same transaction as its state change.
#[allow(clippy::too_many_arguments)]
fn write_audit(
    conn: &mut PgConnection,
    decision: &Decision,
    approval: &Approval,
    action: &str,
    before: &str,
    after: &str,
    audit: Option<&AuditLogManager>,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    let entry = AuditEntry {
        surface: "admin".into(),
        actor_kind: "user".into(),
        actor_id: decision.actor.to_string(),
        action: action.into(),
        resource_ref: approval.resource_ref.clone(),
        created_at: now,
        details: AuditDetails::Admin {
            request_id: decision.request_id,
            before: json!({"state":before}),
            after: json!({"approval_id":decision.id,"state":after,"action":approval.action,"reason":decision.reason}),
        },
    };
    let mut tx = TenantTxConn::new(conn, decision.tenant);
    match audit {
        Some(audit) => audit.write_in(&mut tx, entry),
        None => AuditWriter.write_in(&mut tx, entry),
    }
}
