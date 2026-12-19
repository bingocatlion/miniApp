//! Tenant state approval requests and their transactional side effects.

use actix_web::http::StatusCode;
use chrono::{Duration, Utc};
use diesel::{
    pg::PgConnection,
    prelude::*,
    sql_types::{BigInt, Jsonb, Text, Timestamptz, Uuid as SqlUuid},
};
use serde_json::json;
use uuid::Uuid;

use crate::{
    audit::{AuditDetails, AuditEntry, AuditLogManager, AuditWriter},
    errors::{ErrorCode, ErrorResponse, JsonApiError},
    idempotency::{store, tx, IdempotencyCtx, TxOutcome},
    outbox::{NewMailOutbox, OutboxWriter, PostgresOutboxWriter, TenantTxConn},
    repository::RepositoryError,
    revision::check_revision,
};

use super::{tenant_tx::SYSTEM_TENANT, TenantTx};

const REQUESTED: &str = "approval.requested";

/// Supported quorum-controlled tenant state transitions.
#[derive(Clone, Copy)]
pub(crate) enum TenantApprovalAction {
    Suspend,
    Unsuspend,
}

impl TenantApprovalAction {
    /// Resolves an action stored in an approval row.
    pub(super) fn from_key(key: &str) -> Option<Self> {
        match key {
            "tenant.suspend" => Some(Self::Suspend),
            "tenant.unsuspend" => Some(Self::Unsuspend),
            _ => None,
        }
    }

    /// Returns the durable executor key and required source state.
    pub(super) fn contract(self) -> (&'static str, &'static str) {
        match self {
            Self::Suspend => ("tenant.suspend", "active"),
            Self::Unsuspend => ("tenant.unsuspend", "suspended"),
        }
    }
}

/// Target and actor bound by the operations handler.
pub(crate) struct ApprovalRequest {
    pub tenant: Uuid,
    pub resource_ref: String,
    pub actor: i64,
    pub request_id: Uuid,
    pub action: TenantApprovalAction,
    pub reason: String,
    pub expected_revision: Option<i64>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ApprovalRequestError {
    #[error(transparent)]
    Rejected(#[from] JsonApiError),
    #[error(transparent)]
    Database(#[from] RepositoryError),
}

impl From<diesel::result::Error> for ApprovalRequestError {
    fn from(error: diesel::result::Error) -> Self {
        Self::Database(error.into())
    }
}

#[derive(QueryableByName)]
pub(super) struct Target {
    #[diesel(sql_type = Text)]
    pub state: String,
    #[diesel(sql_type = BigInt)]
    pub revision: i64,
}

#[derive(QueryableByName)]
struct Role {
    #[diesel(sql_type = Text)]
    name: String,
}

#[derive(QueryableByName)]
struct Recipient {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Text)]
    email: String,
    #[diesel(sql_type = Text)]
    locale: String,
}

/// Locks the target and verifies the current role before serving a stored response or creating an approval.
pub(crate) fn submit(
    conn: &mut PgConnection,
    request: ApprovalRequest,
    idempotency: Option<&IdempotencyCtx>,
    mut receipt: ErrorResponse,
    audit: Option<&AuditLogManager>,
) -> Result<TxOutcome<tx::HttpWriteResponse>, ApprovalRequestError> {
    TenantTx::run_with(conn, request.tenant, |conn| {
        let target = lock_target(conn, request.tenant)?;
        let role = current_role(conn, request.actor)?
            .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
        if let Some(ctx) = idempotency {
            if let Some(stored) = store::find(conn, &ctx.key, Utc::now())? {
                return Ok(if stored.request_hash == ctx.request_hash {
                    TxOutcome::Replay(stored)
                } else {
                    TxOutcome::Conflict
                });
            }
        }
        if let Some(expected) = request.expected_revision {
            check_revision(expected, target.revision)?;
        }
        let (action, required_state) = request.action.contract();
        if target.state != required_state {
            return Err(JsonApiError::new(ErrorCode::TenantInactive)
                .with_details(json!({"state":target.state}))
                .into());
        }

        let approval_id = Uuid::now_v7();
        receipt.details = Some(json!({"approval_id": approval_id}));
        let body = serde_json::to_value(&receipt).map_err(RepositoryError::from)?;
        Ok(tx::run_http(conn, request.tenant, idempotency, |conn| {
            create_in(conn, &request, &target, &role, action, approval_id, audit)?;
            Ok(tx::HttpWriteResponse {
                status: StatusCode::ACCEPTED,
                body,
            })
        })?)
    })
}

/// Reads the tenant state and serializes approval changes for that tenant.
pub(super) fn lock_target(
    conn: &mut PgConnection,
    tenant: Uuid,
) -> Result<Target, ApprovalRequestError> {
    diesel::sql_query("SELECT state,revision FROM public.tenants WHERE id=$1 FOR NO KEY UPDATE")
        .bind::<SqlUuid, _>(tenant)
        .get_result::<Target>(conn)
        .optional()?
        .ok_or_else(|| JsonApiError::new(ErrorCode::TenantNotFound).into())
}

/// Reads the operator's highest currently applicable platform role.
pub(super) fn current_role(
    conn: &mut PgConnection,
    actor: i64,
) -> Result<Option<String>, RepositoryError> {
    Ok(diesel::sql_query(
        "SELECT v1 AS name FROM public.casbin_rule
         WHERE ptype='g' AND v0=$1 AND v2='*' AND v1 IN ('platform_admin','platform_security')
         ORDER BY v1 LIMIT 1",
    )
    .bind::<Text, _>(format!("u:{actor}"))
    .get_result::<Role>(conn)
    .optional()?
    .map(|role| role.name))
}

/// Inserts a pending record and commits its audit and notification intents along with it.
fn create_in(
    conn: &mut PgConnection,
    request: &ApprovalRequest,
    target: &Target,
    role: &str,
    action: &str,
    approval_id: Uuid,
    audit: Option<&AuditLogManager>,
) -> Result<(), RepositoryError> {
    let now = Utc::now();
    diesel::sql_query(
        "INSERT INTO mp_audit.approval
           (id,tenant_id,action,resource_ref,payload,requested_by,created_at,expires_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
    )
    .bind::<SqlUuid, _>(approval_id)
    .bind::<SqlUuid, _>(request.tenant)
    .bind::<Text, _>(action)
    .bind::<Text, _>(&request.resource_ref)
    .bind::<Jsonb, _>(json!({
        "expected_revision":target.revision,"requester_role":role,"reason":request.reason
    }))
    .bind::<BigInt, _>(request.actor)
    .bind::<Timestamptz, _>(now)
    .bind::<Timestamptz, _>(now + Duration::hours(24))
    .execute(conn)?;

    let entry = AuditEntry {
        surface: "admin".into(),
        actor_kind: "user".into(),
        actor_id: request.actor.to_string(),
        action: REQUESTED.into(),
        resource_ref: request.resource_ref.clone(),
        created_at: now,
        details: AuditDetails::Admin {
            request_id: request.request_id,
            before: json!({"state":target.state,"revision":target.revision}),
            after: json!({"approval_id":approval_id,"approval_state":"pending","action":action}),
        },
    };
    let mut tenant_tx = TenantTxConn::new(conn, request.tenant);
    if let Some(audit) = audit {
        audit.write_in(&mut tenant_tx, entry)?;
    } else {
        AuditWriter.write_in(&mut tenant_tx, entry)?;
    }

    let params = json!({
        "approval_id":approval_id,"action":action,"resource_ref":request.resource_ref
    });
    TenantTx::in_nested_scope(conn, request.tenant, SYSTEM_TENANT, |conn| {
        notify_approvers(conn, request.actor, role == "platform_admin", &params)
    })
}

/// Queues delivery to active system operators eligible to decide this approval.
fn notify_approvers(
    conn: &mut PgConnection,
    requester: i64,
    admin_only: bool,
    params: &serde_json::Value,
) -> Result<(), RepositoryError> {
    let recipients = diesel::sql_query(
        "SELECT u.id, u.email::text AS email, coalesce(u.locale,'zh-CN') AS locale FROM public.users u
         WHERE u.tenant_id=$1 AND u.id<>$2 AND u.account_kind='operator'
           AND u.is_active AND u.deleted_at IS NULL
           AND EXISTS (SELECT 1 FROM public.casbin_rule g
             WHERE g.ptype='g' AND g.v0='u:'||u.id::text AND g.v2='*'
               AND (g.v1='platform_admin' OR (NOT $3 AND g.v1='platform_security')))
         ORDER BY u.id",
    )
    .bind::<SqlUuid, _>(SYSTEM_TENANT)
    .bind::<BigInt, _>(requester)
    .bind::<diesel::sql_types::Bool, _>(admin_only)
    .load::<Recipient>(conn)?;
    let mut system_tx = TenantTxConn::new(conn, SYSTEM_TENANT);
    for recipient in recipients {
        diesel::sql_query(
            "INSERT INTO mp_notify.inbox_item
               (tenant_id,surface,recipient_user_id,kind,title_key,params,link)
             VALUES ($1,'admin',$2,$3,$3,$4,'/approvals')",
        )
        .bind::<SqlUuid, _>(SYSTEM_TENANT)
        .bind::<BigInt, _>(recipient.id)
        .bind::<Text, _>(REQUESTED)
        .bind::<Jsonb, _>(params)
        .execute(system_tx.connection())?;
        PostgresOutboxWriter.write_mail(
            &mut system_tx,
            NewMailOutbox {
                to_addr: recipient.email,
                template: REQUESTED.into(),
                locale: recipient.locale,
                params: params.clone(),
            },
        )?;
    }
    Ok(())
}
