//! Operations endpoints for submitting and adjudicating tenant state changes.

use actix_web::{http::StatusCode, web, HttpMessage, HttpRequest, HttpResponse};
use mp_contract::{
    server::{mount_scoped, Handle, Wrap},
    AdminApprovalsApprove, AdminApprovalsReject, AdminTenantsSuspend, AdminTenantsUnsuspend,
    MethodSpec,
};
use mp_kernel::ids::PublicIdKind;
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use crate::{
    db::DbPool,
    errors::{localized_message, ErrorCode, ErrorResponse, JsonApiError},
    middleware::{request_id::RequestId, TenantContext},
    repository::{
        diesel_impl::{
            tenant_approval_decision::{self, Decision, Verdict},
            tenant_approval_request::{
                self, ApprovalRequest, ApprovalRequestError, TenantApprovalAction,
            },
            tenant_tx::SYSTEM_TENANT,
        },
        RepositoryError,
    },
    services::auth::{
        console::{Audience, ConsoleIdentity},
        console_mfa_enrollment::ConsoleMfaEnrollment,
    },
};

use super::{
    console::{ConsolePrincipal, Guarded, PermissionChecker},
    idempotent, AppState, Envelope,
};

/// Registers the catalog commands with their accepted approval response.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped::<AdminTenantsSuspend, _, _>(
        cfg,
        prefix,
        GuardedRequest(SubmitRequest(TenantApprovalAction::Suspend)),
        Accepted,
    );
    mount_scoped::<AdminTenantsUnsuspend, _, _>(
        cfg,
        prefix,
        GuardedRequest(SubmitRequest(TenantApprovalAction::Unsuspend)),
        Accepted,
    );
    mount_scoped::<AdminApprovalsApprove, _, _>(
        cfg,
        prefix,
        GuardedRequest(DecideRequest(Verdict::Approve)),
        Envelope,
    );
    mount_scoped::<AdminApprovalsReject, _, _>(
        cfg,
        prefix,
        GuardedRequest(DecideRequest(Verdict::Reject)),
        Envelope,
    );
}

#[derive(Clone, Copy)]
struct Accepted;

impl Wrap for Accepted {
    /// Sends the full 3902 envelope already prepared by the transaction.
    fn wrap<T: serde::Serialize>(&self, value: T) -> HttpResponse {
        HttpResponse::Accepted().json(value)
    }

    /// Retains the normal catalog validation envelope.
    fn invalid_input(&self, reason: String) -> HttpResponse {
        Envelope.invalid_input(reason)
    }
}

#[derive(Clone, Copy)]
struct GuardedRequest<H>(H);

impl<M: MethodSpec<Req = Value, Resp = Value> + 'static, H: Handle<M, Error = JsonApiError>>
    Handle<M> for GuardedRequest<H>
{
    type Error = JsonApiError;

    /// Checks the catalog permission before considering the target or replay record.
    async fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        body: Value,
    ) -> Result<Value, JsonApiError> {
        let permissions = req
            .app_data::<web::Data<dyn PermissionChecker>>()
            .cloned()
            .ok_or_else(unavailable)?;
        <Guarded<H> as Handle<M>>::handle(
            &Guarded::new(self.0.clone(), permissions.into_inner()),
            req,
            path,
            body,
        )
        .await
    }
}

#[derive(Clone, Copy)]
struct SubmitRequest(TenantApprovalAction);

#[derive(Deserialize)]
struct Input {
    reason: String,
    expected_revision: Option<i64>,
}

impl<M: MethodSpec<Req = Value, Resp = Value> + 'static> Handle<M> for SubmitRequest {
    type Error = JsonApiError;

    /// Binds the target, verifies recent MFA and submits the transaction.
    async fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        body: Value,
    ) -> Result<Value, JsonApiError> {
        let tenant = path
            .first()
            .and_then(|value| {
                PublicIdKind::Tenant
                    .decode(value)
                    .map(Uuid::from_u128)
                    .or_else(|| Uuid::parse_str(value).ok())
            })
            .filter(|id| !id.is_nil())
            .ok_or_else(|| JsonApiError::new(ErrorCode::TenantNotFound))?;
        let (identity, request_id, selection) = operator_scope(&req)?;
        check_selection(selection, tenant)?;
        let input: Input = serde_json::from_value(body)
            .map_err(|_| JsonApiError::invalid_fields(&[("body", "invalid")]))?;
        let reason = input.reason.trim();
        if reason.is_empty() {
            return Err(JsonApiError::invalid_fields(&[("reason", "required")]));
        }

        let mfa = req
            .app_data::<web::Data<ConsoleMfaEnrollment>>()
            .ok_or_else(unavailable)?;
        mfa.require_recent(Audience::Ops, identity).await?;
        let mut context = idempotent::tx_context::<M>(&req);
        if let Some(ctx) = context.as_mut() {
            ctx.key.tenant_id = tenant;
        }
        let request_id = context
            .as_ref()
            .map_or(request_id, |ctx| ctx.key.request_id);
        let request = ApprovalRequest {
            tenant,
            resource_ref: PublicIdKind::Tenant.encode(tenant.as_u128()),
            actor: identity.user_id,
            request_id,
            action: self.0,
            reason: reason.to_owned(),
            expected_revision: input.expected_revision,
        };
        let pool = req
            .app_data::<web::Data<DbPool>>()
            .cloned()
            .ok_or_else(unavailable)?;
        let audit = req
            .app_data::<web::Data<AppState>>()
            .and_then(|state| state.audit.clone());
        let code = ErrorCode::SecondApprovalRequired;
        let mut receipt = ErrorResponse::new(code, localized_message(code));
        receipt.request_id = request_id.to_string();
        let outcome = web::block(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            tenant_approval_request::submit(
                &mut conn,
                request,
                context.as_ref(),
                receipt,
                audit.as_deref(),
            )
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(approval_error)?;
        let response = idempotent::settle(&req, outcome)?;
        debug_assert_eq!(response.status, StatusCode::ACCEPTED);
        Ok(response.body)
    }
}

#[derive(Clone, Copy)]
struct DecideRequest(Verdict);

#[derive(Deserialize)]
struct DecisionInput {
    reason: Option<String>,
}

impl<M: MethodSpec<Req = Value, Resp = Value> + 'static> Handle<M> for DecideRequest {
    type Error = JsonApiError;

    /// Resolves and adjudicates an approval under verified operations credentials.
    async fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        body: Value,
    ) -> Result<Value, JsonApiError> {
        let id = path
            .first()
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound))?;
        let (identity, request_id, selection) = operator_scope(&req)?;
        let reason = if body.is_null() {
            None
        } else {
            serde_json::from_value::<DecisionInput>(body)
                .map_err(|_| JsonApiError::invalid_fields(&[("body", "invalid")]))?
                .reason
        };
        let reason = reason
            .map(|reason| reason.trim().to_owned())
            .filter(|reason| !reason.is_empty());
        let mfa = req
            .app_data::<web::Data<ConsoleMfaEnrollment>>()
            .ok_or_else(unavailable)?;
        mfa.require_recent(Audience::Ops, identity).await?;
        let pool = req
            .app_data::<web::Data<DbPool>>()
            .cloned()
            .ok_or_else(unavailable)?;
        let audit = req
            .app_data::<web::Data<AppState>>()
            .and_then(|state| state.audit.clone());
        let mut context = idempotent::tx_context::<M>(&req);
        let request_id = context
            .as_ref()
            .map_or(request_id, |ctx| ctx.key.request_id);
        let verdict = self.0;
        let (tenant, outcome) = web::block(move || -> Result<_, ApprovalRequestError> {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            let tenant = tenant_approval_decision::locate(&mut conn, id)?
                .ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound))?;
            check_selection(selection, tenant)?;
            if let Some(ctx) = context.as_mut() {
                ctx.key.tenant_id = tenant;
            }
            let decision = Decision {
                id,
                tenant,
                actor: identity.user_id,
                request_id,
                verdict,
                reason,
            };
            let outcome = tenant_approval_decision::decide(
                &mut conn,
                &decision,
                context.as_ref(),
                audit.as_deref(),
            )?;
            Ok((tenant, outcome))
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(approval_error)?;
        let body = idempotent::settle(&req, outcome)?;
        if matches!(verdict, Verdict::Approve) {
            if let Some(directory) =
                req.app_data::<web::Data<super::tenancy::CachedTenantDirectory>>()
            {
                directory.invalidate(tenant);
            }
            #[cfg(feature = "miniapp-distribution")]
            if let Some(reader) = req
                .app_data::<web::Data<crate::services::snapshot_reader::SnapshotReader>>()
                .cloned()
            {
                actix_web::rt::spawn(async move {
                    if let Err(error) = reader.invalidate_tenant(tenant).await {
                        tracing::warn!(%tenant, %error, "tenant release snapshot invalidation failed");
                    }
                });
            }
        }
        Ok(body)
    }
}

/// Extracts the signed operator, request ID and an optional validated tenant selector.
fn operator_scope(
    req: &HttpRequest,
) -> Result<(ConsoleIdentity, Uuid, Option<Uuid>), JsonApiError> {
    let ext = req.extensions();
    let identity = ext
        .get::<ConsolePrincipal>()
        .and_then(|principal| principal.identity)
        .filter(|identity| identity.tenant_id == SYSTEM_TENANT)
        .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
    let scope = ext
        .get::<TenantContext>()
        .filter(|context| context.is_system_admin)
        .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
    let request_id = ext
        .get::<RequestId>()
        .and_then(|id| Uuid::parse_str(&id.0).ok())
        .ok_or_else(unavailable)?;
    let selection = req
        .headers()
        .contains_key("X-Tenant-Id")
        .then_some(scope.tenant_id);
    Ok((identity, request_id, selection))
}

/// A selected tenant must match the server-resolved target.
fn check_selection(selection: Option<Uuid>, tenant: Uuid) -> Result<(), JsonApiError> {
    if selection.is_some_and(|selected| selected != tenant) {
        return Err(JsonApiError::new(ErrorCode::PermissionDenied));
    }
    Ok(())
}

/// Preserves public business errors while masking database details.
fn approval_error(error: ApprovalRequestError) -> JsonApiError {
    match error {
        ApprovalRequestError::Rejected(error) => error,
        ApprovalRequestError::Database(error) => {
            tracing::error!(%error, "approval transaction failed");
            unavailable()
        }
    }
}

/// Returns the console's dependency error without exposing database internals.
fn unavailable() -> JsonApiError {
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
