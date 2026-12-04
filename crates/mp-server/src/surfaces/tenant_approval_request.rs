//! Operations endpoints for submitting tenant state changes to second approval.

use actix_web::{http::StatusCode, web, HttpMessage, HttpRequest, HttpResponse};
use mp_contract::{
    server::{mount_scoped, Handle, Wrap},
    AdminTenantsSuspend, AdminTenantsUnsuspend, MethodSpec,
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
            tenant_approval_request::{
                self, ApprovalRequest, ApprovalRequestError, TenantApprovalAction,
            },
            tenant_tx::SYSTEM_TENANT,
        },
        RepositoryError,
    },
    services::auth::{console::Audience, console_mfa_enrollment::ConsoleMfaEnrollment},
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
        GuardedRequest(TenantApprovalAction::Suspend),
        Accepted,
    );
    mount_scoped::<AdminTenantsUnsuspend, _, _>(
        cfg,
        prefix,
        GuardedRequest(TenantApprovalAction::Unsuspend),
        Accepted,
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
struct GuardedRequest(TenantApprovalAction);

impl<M: MethodSpec<Req = Value, Resp = Value> + 'static> Handle<M> for GuardedRequest {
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
        <Guarded<SubmitRequest> as Handle<M>>::handle(
            &Guarded::new(SubmitRequest(self.0), permissions.into_inner()),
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
        let (identity, request_id) = {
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
            if req.headers().contains_key("X-Tenant-Id") && scope.tenant_id != tenant {
                return Err(JsonApiError::new(ErrorCode::PermissionDenied));
            }
            let request_id = ext
                .get::<RequestId>()
                .and_then(|id| Uuid::parse_str(&id.0).ok())
                .ok_or_else(unavailable)?;
            (identity, request_id)
        };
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
            tenant_approval_request::submit(&mut conn, request, context.as_ref(), receipt, audit.as_deref())
        }).await.map_err(|_| unavailable())?.map_err(|error| match error {
            ApprovalRequestError::Rejected(error) => error,
            ApprovalRequestError::Database(error) => {
                tracing::error!(%error, %tenant, %request_id, "approval request transaction failed");
                unavailable()
            }
        })?;
        let response = idempotent::settle(&req, outcome)?;
        debug_assert_eq!(response.status, StatusCode::ACCEPTED);
        Ok(response.body)
    }
}

/// Returns the console's dependency error without exposing database internals.
fn unavailable() -> JsonApiError {
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
