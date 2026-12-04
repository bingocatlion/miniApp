//! Host-signed terminal-user session issuance.

use std::sync::Arc;

use actix_web::{
    http::header::CACHE_CONTROL,
    middleware::{from_fn, DefaultHeaders},
    web, HttpRequest,
};
use chrono::SecondsFormat;
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    DistHostSessionsIssue, DistHostSessionsIssueRequest, DistHostSessionsIssueResponse,
    DistHostSessionsRevoke, DistHostSessionsRevokeRequest, DistHostSessionsRevokeResponse,
};
use serde_json::json;

use super::{
    device_registration::verified_device_scope,
    host_signature::{verify_configured, HostSignatureMiddleware},
    Envelope,
};
use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::{
        diesel_impl::host_session::{
            HostSessionError, HostSessionRepository, HostSessionRequest, HostUserProfile,
        },
        RepositoryError,
    },
    worker::Clock,
};

#[cfg(feature = "redis-cache")]
use crate::services::CredentialCacheInvalidator;

/// Mounts the generated host session methods under original-body signature verification.
pub fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<DistHostSessionsIssue, _, _, _>(
        cfg,
        prefix,
        IssueHostSession,
        Envelope,
        |resource| {
            resource
                .wrap(from_fn(verify_configured))
                .wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
        },
    );
    mount_scoped_resource::<DistHostSessionsRevoke, _, _, _>(
        cfg,
        prefix,
        RevokeHostSession,
        Envelope,
        |resource| {
            resource
                .wrap(from_fn(verify_configured))
                .wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
        },
    );
}

#[derive(Clone, Copy)]
struct IssueHostSession;

impl Handle<DistHostSessionsIssue> for IssueHostSession {
    type Error = JsonApiError;

    /// Issues a token for the mapped user in the already verified host's scope.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: DistHostSessionsIssueRequest,
    ) -> Result<DistHostSessionsIssueResponse, Self::Error> {
        let scope = verified_device_scope(&request)?;
        let (pool, clock) = serving_dependencies(&request)?;
        let issued = web::block(move || {
            let mut connection = pool.get().map_err(RepositoryError::from)?;
            let profile = body.profile.as_ref().map(|profile| HostUserProfile {
                nickname: &profile.nickname,
                avatar_url: &profile.avatar_url,
                phone: profile.phone.as_deref(),
            });
            HostSessionRepository::issue(
                &mut connection,
                scope,
                HostSessionRequest {
                    host_user_id: &body.host_user_id,
                    profile,
                    ttl_secs: body.ttl,
                },
                clock.now(),
            )
        })
        .await
        .map_err(|_| unavailable("database task"))?
        .map_err(issue_error)?;
        Ok(DistHostSessionsIssueResponse {
            host_user_token: issued.token.expose().to_owned(),
            expires_at: issued
                .expires_at
                .to_rfc3339_opts(SecondsFormat::Millis, true),
        })
    }
}

#[derive(Clone, Copy)]
struct RevokeHostSession;

impl Handle<DistHostSessionsRevoke> for RevokeHostSession {
    type Error = JsonApiError;

    /// Revokes only the selected user's credentials for the authenticated host.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: DistHostSessionsRevokeRequest,
    ) -> Result<DistHostSessionsRevokeResponse, Self::Error> {
        let scope = verified_device_scope(&request)?;
        let (pool, clock) = serving_dependencies(&request)?;
        let (_, _revoked) = web::block(move || {
            let mut connection = pool.get().map_err(RepositoryError::from)?;
            HostSessionRepository::revoke_with_effects(
                &mut connection,
                scope,
                &body.host_user_id,
                clock.now(),
            )
        })
        .await
        .map_err(|_| unavailable("database task"))?
        .map_err(issue_error)?;
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = request.app_data::<web::Data<CredentialCacheInvalidator>>() {
            cache.evict(&_revoked).await;
        }
        Ok(json!({}))
    }
}

/// Resolves the serving pool and the clock that verified the signed request.
fn serving_dependencies(request: &HttpRequest) -> Result<(DbPool, Arc<dyn Clock>), JsonApiError> {
    let pool = request
        .app_data::<web::Data<DbPool>>()
        .map(|pool| pool.get_ref().clone())
        .ok_or_else(|| unavailable("runtime"))?;
    let verifier = request
        .app_data::<web::Data<HostSignatureMiddleware>>()
        .ok_or_else(|| unavailable("host verifier"))?;
    Ok((pool, verifier.clock()))
}

/// Maps repository outcomes without exposing host identifiers or credential material.
fn issue_error(error: HostSessionError) -> JsonApiError {
    match error {
        HostSessionError::HostUnavailable => JsonApiError::new(ErrorCode::HostKeyInvalid),
        HostSessionError::NativeHost => JsonApiError::new(ErrorCode::PermissionDenied)
            .with_details(json!({"reason": "user_source_native"})),
        HostSessionError::UserDisabled => JsonApiError::new(ErrorCode::UserDisabled),
        HostSessionError::Invalid(field) => JsonApiError::invalid_fields(&[(field, "invalid")]),
        HostSessionError::Repository(_) => unavailable("database"),
    }
}

/// Logs only the failed dependency stage.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "host session dependency unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
