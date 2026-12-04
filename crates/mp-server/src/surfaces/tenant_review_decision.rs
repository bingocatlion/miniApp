//! Tenant review decision HTTP endpoint and its authorized transactional replay.

use actix_web::{web, HttpMessage, HttpRequest};
use chrono::Utc;
use mp_contract::{
    server::{mount_scoped, Handle},
    TenantReviewsDecide, TenantReviewsDecideRequest, TenantReviewsDecideResponse,
};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    idempotency::{store, tx, TxOutcome},
    middleware::{request_id::RequestId, TenantContext},
    repository::{
        diesel_impl::{
            review_decision::{self, ReviewDecisionError},
            TenantTx,
        },
        RepositoryError,
    },
};

use super::{
    console::{ConsolePrincipal, Guarded, PermissionChecker},
    idempotent, Envelope,
};

/// Mounts the tenant review's catalog route.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped::<TenantReviewsDecide, _, _>(cfg, prefix, GuardedDecision, Envelope);
}

#[derive(Clone, Copy)]
struct GuardedDecision;

impl Handle<TenantReviewsDecide> for GuardedDecision {
    type Error = JsonApiError;

    /// Applies current tenant reviewer permissions to new decisions and replays.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: TenantReviewsDecideRequest,
    ) -> Result<TenantReviewsDecideResponse, JsonApiError> {
        let permissions = request
            .app_data::<web::Data<dyn PermissionChecker>>()
            .cloned()
            .ok_or_else(unavailable)?;
        Guarded::new(Decide, permissions.into_inner())
            .handle(request, path, body)
            .await
    }
}

#[derive(Clone, Copy)]
struct Decide;

impl Handle<TenantReviewsDecide> for Decide {
    type Error = JsonApiError;

    /// Resolves the target and saves the review transaction's response before commit.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: TenantReviewsDecideRequest,
    ) -> Result<TenantReviewsDecideResponse, JsonApiError> {
        let (tenant, actor, request_id) = bound_actor(&request)?;
        let review = path
            .first()
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound))?;
        let pool = request
            .app_data::<web::Data<DbPool>>()
            .cloned()
            .ok_or_else(unavailable)?;
        let replay = idempotent::tx_context::<TenantReviewsDecide>(&request);
        if replay
            .as_ref()
            .is_some_and(|ctx| ctx.key.tenant_id != tenant)
        {
            return Err(JsonApiError::new(ErrorCode::PermissionDenied));
        }
        let request_id = replay.as_ref().map_or(request_id, |ctx| ctx.key.request_id);
        let outcome = web::block(move || -> Result<TxOutcome<Value>, ReviewDecisionError> {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            TenantTx::run_with(&mut conn, tenant, |conn| {
                let locked = review_decision::lock_for_actor_in(conn, tenant, actor, review)?;
                if let Some(ctx) = replay.as_ref() {
                    if let Some(stored) = store::find(conn, &ctx.key, Utc::now())? {
                        return Ok(if stored.request_hash == ctx.request_hash {
                            TxOutcome::Replay(stored)
                        } else {
                            TxOutcome::Conflict
                        });
                    }
                }
                let result = review_decision::decide_locked_in(conn, locked, request_id, &body)?;
                let result = serde_json::to_value(result).map_err(RepositoryError::from)?;
                if let Some(ctx) = replay.as_ref() {
                    let response = tx::success_envelope(&ctx.message, &result)?;
                    if store::insert(
                        conn,
                        &ctx.key,
                        &ctx.request_hash,
                        tx::SUCCESS_STATUS,
                        &response,
                        Utc::now(),
                    )? == store::InsertOutcome::Conflict
                    {
                        return Err(JsonApiError::new(ErrorCode::RequestConflict).into());
                    }
                }
                Ok(TxOutcome::Done(result))
            })
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(public_error)?;
        idempotent::settle(&request, outcome)
    }
}

/// Reads the actor, tenant and request ID from the verified middleware context.
fn bound_actor(request: &HttpRequest) -> Result<(Uuid, i64, Uuid), JsonApiError> {
    let extensions = request.extensions();
    let actor = extensions
        .get::<ConsolePrincipal>()
        .filter(|principal| principal.user_id > 0)
        .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
    let tenant = extensions
        .get::<TenantContext>()
        .filter(|context| !context.is_system_admin && context.tenant_id == actor.tenant_id)
        .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
    let request_id = extensions
        .get::<RequestId>()
        .and_then(|id| Uuid::parse_str(&id.0).ok())
        .ok_or_else(unavailable)?;
    Ok((tenant.tenant_id, actor.user_id, request_id))
}

/// Maps business rejections with details and masks PostgreSQL errors from the console.
fn public_error(error: ReviewDecisionError) -> JsonApiError {
    match error {
        ReviewDecisionError::Rejected(error) => error,
        ReviewDecisionError::Database(error) => {
            tracing::warn!(%error, "tenant review decision transaction failed");
            unavailable()
        }
    }
}

/// Reports that the review transaction could not be completed.
fn unavailable() -> JsonApiError {
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
