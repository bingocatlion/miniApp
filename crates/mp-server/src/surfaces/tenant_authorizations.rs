//! Lists and withdraws terminal-user consents through the tenant console.

use std::{collections::HashMap, sync::Arc};

use actix_web::{
    http::header::CACHE_CONTROL, middleware::DefaultHeaders, web, HttpMessage, HttpRequest,
};
use mp_contract::{
    server::{mount_scoped_resource, Handle, RawJson},
    MethodSpec, TenantUsersAuthorizationsList, TenantUsersAuthorizationsListRequest,
    TenantUsersAuthorizationsRevoke, TenantUsersAuthorizationsRevokeRequest,
};
use mp_kernel::ids::PublicIdKind;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    audit::{AuditDetails, AuditEntry, AuditWriter},
    db::DbPool,
    errors::{ErrorCode, JsonApiError, PagedResponse},
    idempotency::tx,
    middleware::{RequestId, TenantContext},
    outbox::TenantTxConn,
    pagination::{CreatedAtOnly, PageParams, SortDir},
    repository::{
        diesel_impl::{
            revocation::RevokedCredentialDigests,
            sdk_token::authorizations::{self, ConsentScope},
            TenantTx,
        },
        RepositoryError,
    },
    worker::{Clock, SystemClock},
};

#[cfg(feature = "redis-cache")]
use crate::services::CredentialCacheInvalidator;

use super::{
    console::{ConsolePrincipal, Guarded, PermissionChecker},
    idempotent, success_message, Envelope,
};

/// Registers authorization management behind each catalog method's permission check.
pub(super) fn mount(
    cfg: &mut web::ServiceConfig,
    prefix: &str,
    permissions: Arc<dyn PermissionChecker>,
) {
    mount_scoped_resource::<TenantUsersAuthorizationsList, _, _, _>(
        cfg,
        prefix,
        Guarded::new(List, permissions.clone()),
        RawJson,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
    mount_scoped_resource::<TenantUsersAuthorizationsRevoke, _, _, _>(
        cfg,
        prefix,
        Guarded::new(Revoke, permissions),
        Envelope,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
}

#[derive(Clone, Copy)]
struct List;

impl Handle<TenantUsersAuthorizationsList> for List {
    type Error = JsonApiError;

    /// Reads one page of active authorizations for the requested user.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        _body: TenantUsersAuthorizationsListRequest,
    ) -> Result<Value, Self::Error> {
        let target = Target::from_request(&request, &path)?;
        let query = web::Query::<HashMap<String, String>>::from_query(request.query_string())
            .map_err(|_| JsonApiError::invalid_fields(&[("query", "invalid_format")]))?;
        let params = PageParams::<CreatedAtOnly>::parse(&query)?;
        let page = i32::try_from(params.page)
            .map_err(|_| JsonApiError::invalid_fields(&[("page", "out_of_range")]))?;
        let pool = database(&request)?;
        let page_size = params.page_size as i32;
        let result = web::block(move || {
            let mut conn = pool.get()?;
            TenantTx::run(&mut conn, target.tenant, |conn| {
                let user = authorizations::find_tenant_user(conn, target.tenant, &target.user_ref)?;
                authorizations::list_tenant_page(
                    conn,
                    target.tenant,
                    user,
                    params.sort.dir == SortDir::Asc,
                    i64::from(page_size),
                    params.offset() as i64,
                )
            })
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(map_repository)?;
        Ok(json!(PagedResponse::new(
            success_message(),
            result.items,
            page,
            page_size,
            result.total
        )))
    }
}

#[derive(Clone, Copy)]
struct Revoke;

/// Carries post-commit cache identities without including them in the response or replay record.
#[derive(serde::Serialize)]
#[serde(transparent)]
struct CommittedRevocation {
    response: Value,
    #[serde(skip)]
    revoked: RevokedCredentialDigests,
}

impl Handle<TenantUsersAuthorizationsRevoke> for Revoke {
    type Error = JsonApiError;

    /// Commits the grant withdrawal and administrative audit in the caller's tenant transaction.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        _body: TenantUsersAuthorizationsRevokeRequest,
    ) -> Result<Value, Self::Error> {
        let target = Target::from_request(&request, &path)?;
        let consent = path
            .get(1)
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(not_found)?;
        let request_id = request
            .extensions()
            .get::<RequestId>()
            .and_then(|id| Uuid::parse_str(&id.0).ok())
            .ok_or_else(unavailable)?;
        let pool = database(&request)?;
        let replay = idempotent::tx_context::<TenantUsersAuthorizationsRevoke>(&request);
        let outcome = web::block(move || {
            let mut conn = pool.get()?;
            tx::run(&mut conn, target.tenant, replay.as_ref(), |conn| {
                let user = authorizations::find_tenant_user(conn, target.tenant, &target.user_ref)?;
                if authorizations::lock_account(conn, target.tenant, user)?.is_none() {
                    return Err(RepositoryError::NotFound(
                        "terminal user in tenant scope".into(),
                    ));
                }
                let now = SystemClock.now();
                let mut tx = TenantTxConn::new(conn, target.tenant);
                let outcome =
                    authorizations::revoke(&mut tx, user, consent, ConsentScope::Tenant, now)?
                        .ok_or_else(|| {
                            RepositoryError::NotFound("authorization in tenant scope".into())
                        })?;
                if outcome.changed {
                    AuditWriter.write_in(
                        &mut tx,
                        AuditEntry {
                            surface: "tenant".into(),
                            actor_kind: "user".into(),
                            actor_id: target.actor.to_string(),
                            action: TenantUsersAuthorizationsRevoke::ID.into(),
                            resource_ref: consent.to_string(),
                            created_at: now,
                            details: AuditDetails::Admin {
                                request_id,
                                before: json!({"state": "active"}),
                                after: json!({"state": "revoked", "user_ref": target.user_ref}),
                            },
                        },
                    )?;
                }
                Ok(CommittedRevocation {
                    response: json!({}),
                    revoked: outcome.digests,
                })
            })
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(map_repository)?;
        let CommittedRevocation {
            response,
            revoked: _revoked,
        } = idempotent::settle(&request, outcome)?;
        #[cfg(feature = "redis-cache")]
        if let Some(caches) = request.app_data::<web::Data<CredentialCacheInvalidator>>() {
            caches.evict(&_revoked).await;
        }
        Ok(response)
    }
}

/// Tenant and operator come exclusively from the console middleware.
struct Target {
    tenant: Uuid,
    actor: i64,
    user_ref: String,
}

impl Target {
    /// Validates the public path identifier and rejects an unbound console tenant.
    fn from_request(request: &HttpRequest, path: &[String]) -> Result<Self, JsonApiError> {
        let extensions = request.extensions();
        let principal = extensions
            .get::<ConsolePrincipal>()
            .filter(|principal| principal.user_id > 0)
            .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        let tenant = extensions
            .get::<TenantContext>()
            .filter(|context| !context.is_system_admin && context.tenant_id == principal.tenant_id)
            .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
        let user_ref = path
            .first()
            .filter(|value| PublicIdKind::EndUser.decode(value).is_some())
            .ok_or_else(not_found)?
            .clone();
        Ok(Self {
            tenant: tenant.tenant_id,
            actor: principal.user_id,
            user_ref,
        })
    }
}

/// Uses the database pool registered for console handlers.
fn database(request: &HttpRequest) -> Result<DbPool, JsonApiError> {
    request
        .app_data::<web::Data<DbPool>>()
        .map(|pool| pool.get_ref().clone())
        .ok_or_else(unavailable)
}

/// Returns the same response for missing and foreign resources.
fn not_found() -> JsonApiError {
    JsonApiError::new(ErrorCode::ResourceNotFound)
}

/// Projects repository failures without revealing authorization or audit data.
fn map_repository(error: RepositoryError) -> JsonApiError {
    match error {
        RepositoryError::NotFound(_) => not_found(),
        _ => unavailable(),
    }
}

/// Reports an unavailable dependency without exposing the requested account.
fn unavailable() -> JsonApiError {
    tracing::warn!("tenant authorization operation unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
