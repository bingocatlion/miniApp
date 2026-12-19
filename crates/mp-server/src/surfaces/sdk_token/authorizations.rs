//! Authorization receipts for the current SDK user.

use std::collections::HashMap;

use actix_web::{http::header::CACHE_CONTROL, middleware::DefaultHeaders, web, HttpRequest};
use chrono::{DateTime, Utc};
use diesel::PgConnection;
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    OpenAuthorizationsList, OpenAuthorizationsListRequest, OpenAuthorizationsListResponse,
    OpenAuthorizationsRevoke, OpenAuthorizationsRevokeRequest, OpenAuthorizationsRevokeResponse,
};
use serde_json::json;
use uuid::Uuid;

use super::{
    unavailable,
    userinfo::{bearer_digest, rejected},
};
use crate::{
    errors::{ErrorCode, JsonApiError},
    outbox::TenantTxConn,
    pagination::{CursorCodec, CursorPage, CursorParams, CursorPosition},
    repository::{
        diesel_impl::{
            revocation::RevokedCredentialDigests,
            sdk_token::{authorizations, userinfo},
            TenantTx,
        },
        RepositoryError,
    },
    surfaces::{issuer_host::request_host, oauth_jwks::JwksRuntime, Envelope},
    worker::Clock,
};

#[cfg(feature = "redis-cache")]
use crate::services::CredentialCacheInvalidator;

/// Registers the account authorization routes and disables response caching.
pub(in crate::surfaces) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<OpenAuthorizationsList, _, _, _>(
        cfg,
        prefix,
        ListAuthorizations,
        Envelope,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
    mount_scoped_resource::<OpenAuthorizationsRevoke, _, _, _>(
        cfg,
        prefix,
        RevokeAuthorization,
        Envelope,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
}

#[derive(Clone, Copy)]
struct ListAuthorizations;

impl Handle<OpenAuthorizationsList> for ListAuthorizations {
    type Error = JsonApiError;

    /// Resolves the issuer and reads the requested consent view from a verified SDK grant.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        _body: OpenAuthorizationsListRequest,
    ) -> Result<OpenAuthorizationsListResponse, Self::Error> {
        let digest =
            bearer_digest(&request).ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        let host = request_host(&request)
            .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let query = web::Query::<HashMap<String, String>>::from_query(request.query_string())
            .map_err(|_| JsonApiError::invalid_fields(&[("query", "invalid_format")]))?
            .into_inner();
        let runtime = request
            .app_data::<web::Data<JwksRuntime>>()
            .cloned()
            .ok_or_else(unavailable)?;
        let codec = request
            .app_data::<web::Data<CursorCodec>>()
            .cloned()
            .ok_or_else(unavailable)?;
        web::block(move || {
            let (pool, clock, base_domain) = runtime.authority();
            let mut conn = pool.get().map_err(|_| unavailable())?;
            let tenant = userinfo::active_issuer(&mut conn, &host, base_domain)
                .map_err(|_| unavailable())?
                .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
            let page = TenantTx::run(&mut conn, tenant, |conn| {
                read_page(conn, tenant, &digest, clock.now(), &query, &codec)
            })
            .map_err(|_| unavailable())??;
            serde_json::to_value(page).map_err(|_| unavailable())
        })
        .await
        .map_err(|_| unavailable())?
    }
}

/// Checks the SDK caller and reads the page in the same tenant transaction.
fn read_page(
    conn: &mut PgConnection,
    tenant: Uuid,
    digest: &[u8; 32],
    now: DateTime<Utc>,
    query: &HashMap<String, String>,
    codec: &CursorCodec,
) -> Result<Result<CursorPage<authorizations::AuthorizationReceipt>, JsonApiError>, RepositoryError>
{
    let grant = match sdk_user(userinfo::load_access(conn, tenant, digest, now)?) {
        Ok(grant) => grant,
        Err(error) => return Ok(Err(error)),
    };
    let app = match app_only(query) {
        Ok(restricted) => restricted.then_some(grant.app),
        Err(error) => return Ok(Err(error)),
    };
    let view = app.as_ref().map_or(&[][..], |id| id.as_bytes().as_slice());
    let codec = codec.scoped(&[
        b"open.authorizations.list",
        tenant.as_bytes(),
        grant.user.as_bytes(),
        view,
    ]);
    let params = match CursorParams::parse(query, &codec, now.timestamp()) {
        Ok(params) => params,
        Err(error) => return Ok(Err(error)),
    };
    let after = match params.after {
        Some(position) => match (
            DateTime::parse_from_rfc3339(&position.sort_key),
            Uuid::parse_str(&position.id),
        ) {
            (Ok(granted_at), Ok(id)) => Some((granted_at.with_timezone(&Utc), id)),
            _ => return Ok(Err(JsonApiError::new(ErrorCode::CursorExpired))),
        },
        None => None,
    };
    let mut items = authorizations::list(conn, tenant, grant.user, app, after, params.limit)?;
    let has_more = items.len() > params.limit as usize;
    items.truncate(params.limit as usize);
    let next_cursor = items.last().filter(|_| has_more).map(|last| {
        codec.encode(
            &CursorPosition {
                sort_key: last.granted_at.to_rfc3339(),
                id: last.id.to_string(),
            },
            now.timestamp(),
        )
    });
    Ok(Ok(CursorPage { items, next_cursor }))
}

/// Gives the trusted account view its default and prevents accidental view escalation.
fn app_only(query: &HashMap<String, String>) -> Result<bool, JsonApiError> {
    match query.get("view").map(String::as_str) {
        None | Some("account") => Ok(false),
        Some("app") => Ok(true),
        _ => Err(JsonApiError::invalid_fields(&[("view", "invalid_value")])),
    }
}

/// Accepts only an SDK user bearer with effective subject access.
fn sdk_user(
    grant: Result<userinfo::UserGrant, userinfo::UserInfoDenial>,
) -> Result<userinfo::UserGrant, JsonApiError> {
    match grant {
        Ok(grant) if grant.sdk && grant.scopes.iter().any(|scope| scope == "openid") => Ok(grant),
        Ok(_) => Err(JsonApiError::new(ErrorCode::PermissionDenied)),
        Err(denial) => Err(rejected(denial)),
    }
}

#[derive(Clone, Copy)]
struct RevokeAuthorization;

impl Handle<OpenAuthorizationsRevoke> for RevokeAuthorization {
    type Error = JsonApiError;

    /// Revokes one authorization using the current issuer and SDK account authority.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        _body: OpenAuthorizationsRevokeRequest,
    ) -> Result<OpenAuthorizationsRevokeResponse, Self::Error> {
        let digest =
            bearer_digest(&request).ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        let host = request_host(&request)
            .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let consent = path
            .first()
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound))?;
        let query = web::Query::<HashMap<String, String>>::from_query(request.query_string())
            .map_err(|_| JsonApiError::invalid_fields(&[("query", "invalid_format")]))?;
        match query.get("view").map(String::as_str) {
            None | Some("app") => {}
            Some("account") => return Err(JsonApiError::new(ErrorCode::PermissionDenied)),
            _ => return Err(JsonApiError::invalid_fields(&[("view", "invalid_value")])),
        }
        let runtime = request
            .app_data::<web::Data<JwksRuntime>>()
            .cloned()
            .ok_or_else(unavailable)?;
        let _revoked = web::block(move || {
            let (pool, clock, base_domain) = runtime.authority();
            let mut conn = pool.get().map_err(|_| unavailable())?;
            let tenant = userinfo::active_issuer(&mut conn, &host, base_domain)
                .map_err(|_| unavailable())?
                .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
            TenantTx::run_outbox(&mut conn, tenant, |tx| {
                revoke_receipt(tx, &digest, consent, clock)
            })
            .map_err(|_| {
                tracing::warn!("authorization revocation transaction failed");
                unavailable()
            })?
        })
        .await
        .map_err(|_| unavailable())??;
        #[cfg(feature = "redis-cache")]
        if let Some(caches) = request.app_data::<web::Data<CredentialCacheInvalidator>>() {
            caches.evict(&_revoked).await;
        }
        Ok(json!({}))
    }
}

/// Serializes with new grants and verifies the bearer again before changing the consent.
fn revoke_receipt(
    tx: &mut TenantTxConn<'_>,
    digest: &[u8; 32],
    consent: Uuid,
    clock: &dyn Clock,
) -> Result<Result<RevokedCredentialDigests, JsonApiError>, RepositoryError> {
    let tenant = tx.tenant_id();
    let initial = match sdk_user(userinfo::inspect_access(
        tx.connection(),
        tenant,
        digest,
        clock.now(),
    )?) {
        Ok(grant) => grant,
        Err(error) => return Ok(Err(error)),
    };
    if authorizations::lock_account(tx.connection(), tenant, initial.user)? != Some(true) {
        return Ok(Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked)));
    }
    let now = clock.now();
    let grant = match sdk_user(userinfo::inspect_access(
        tx.connection(),
        tenant,
        digest,
        now,
    )?) {
        Ok(grant) if grant.user == initial.user && grant.app == initial.app => grant,
        Ok(_) => return Ok(Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked))),
        Err(error) => return Ok(Err(error)),
    };
    let Some(outcome) = authorizations::revoke(
        tx,
        grant.user,
        consent,
        authorizations::ConsentScope::UserApp(grant.app),
        now,
    )?
    else {
        return Ok(Err(JsonApiError::new(ErrorCode::ResourceNotFound)));
    };
    Ok(Ok(outcome.digests))
}
