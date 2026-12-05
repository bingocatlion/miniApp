//! Incremental synchronization for the Store granted to the current OAuth user.

use std::collections::HashSet;

use actix_web::{http::header::CACHE_CONTROL, middleware::DefaultHeaders, web, HttpRequest};
use diesel::PgConnection;
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    OpenStoreSyncPull, OpenStoreSyncPullRequest, OpenStoreSyncPullResponse, OpenStoreSyncPush,
    OpenStoreSyncPushRequest, OpenStoreSyncPushResponse,
};

use super::{
    unavailable,
    userinfo::{bearer_digest, rejected},
};
use crate::{
    errors::{ErrorCode, JsonApiError},
    idempotency::{store, tx, IdempotencyCtx, IdempotencyKey},
    repository::{
        diesel_impl::{
            sdk_token::userinfo,
            store_sync::{self, StoreScope},
            TenantTx,
        },
        RepositoryError,
    },
    surfaces::{idempotent, issuer_host::request_host, oauth_jwks::JwksRuntime, Envelope},
};

const VALUE_LIMIT: usize = 64 * 1024;
const KEY_LIMIT: usize = 1024;
const BODY_LIMIT: usize = 8 * 1024 * 1024;

/// Mounts the private Store query and write on the Open HTTP scope.
pub(in crate::surfaces) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<OpenStoreSyncPull, _, _, _>(cfg, prefix, Pull, Envelope, |resource| {
        resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
    });
    mount_scoped_resource::<OpenStoreSyncPush, _, _, _>(cfg, prefix, Push, Envelope, |resource| {
        resource
            .app_data(web::PayloadConfig::new(BODY_LIMIT))
            .wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
    });
}

#[derive(Clone, Copy)]
struct Pull;

impl Handle<OpenStoreSyncPull> for Pull {
    type Error = JsonApiError;

    /// Loads one page of the authorized Store from a version checkpoint.
    async fn handle(
        &self,
        request: HttpRequest,
        _: Vec<String>,
        query: OpenStoreSyncPullRequest,
    ) -> Result<OpenStoreSyncPullResponse, Self::Error> {
        let since = query.since.unwrap_or(0);
        if since < 0 {
            return Err(JsonApiError::invalid_fields(&[("since", "out_of_range")]));
        }
        with_store(&request, move |conn, scope| scope.pull(conn, since)).await
    }
}

#[derive(Clone, Copy)]
struct Push;

impl Handle<OpenStoreSyncPush> for Push {
    type Error = JsonApiError;

    /// Commits eligible mutations and the idempotency receipt together.
    async fn handle(
        &self,
        request: HttpRequest,
        _: Vec<String>,
        body: OpenStoreSyncPushRequest,
    ) -> Result<OpenStoreSyncPushResponse, Self::Error> {
        validate_push(&body)?;
        let fingerprint = idempotent::IdempotencySlot::of(&request).map(|slot| slot.fingerprint());
        let message = crate::surfaces::success_message();
        let outcome = with_store(&request, move |conn, scope| {
            let context = fingerprint.map(|fingerprint| IdempotencyCtx {
                key: IdempotencyKey {
                    tenant_id: scope.tenant,
                    surface: "open".into(),
                    principal: format!("u:{}:{}", scope.app, scope.user),
                    request_id: fingerprint.request_id,
                },
                message,
                request_hash: fingerprint.request_hash.to_vec(),
            });
            if let Some(ctx) = &context {
                if let Some(replay) = store::lock_request(conn, ctx)? {
                    return Ok(replay);
                }
            }
            tx::run(conn, scope.tenant, context.as_ref(), |conn| {
                scope.push(conn, body.items)
            })
        })
        .await?;
        idempotent::settle(&request, outcome)
    }
}

/// Checks bounds and rejects ambiguous repeated keys before mutating a batch.
fn validate_push(body: &OpenStoreSyncPushRequest) -> Result<(), JsonApiError> {
    if body.items.len() > store_sync::BATCH_LIMIT {
        return Err(JsonApiError::invalid_fields(&[("items", "out_of_range")]));
    }
    let mut keys = HashSet::with_capacity(body.items.len());
    for item in &body.items {
        if item.key.trim().is_empty() || item.key.contains('\0') || item.key.len() > KEY_LIMIT {
            return Err(JsonApiError::invalid_fields(&[("key", "invalid_format")]));
        }
        if !keys.insert(&item.key) {
            return Err(JsonApiError::invalid_fields(&[("key", "duplicate")]));
        }
        if item.base_version < 0 {
            return Err(JsonApiError::invalid_fields(&[(
                "base_version",
                "out_of_range",
            )]));
        }
        if serde_json::to_vec(&item.value)
            .map_err(|_| unavailable())?
            .len()
            > VALUE_LIMIT
        {
            return Err(JsonApiError::invalid_fields(&[("value", "out_of_range")]));
        }
    }
    Ok(())
}

/// Resolves the live user grant and runs one bounded operation in its tenant transaction.
async fn with_store<T: Send + 'static>(
    request: &HttpRequest,
    operation: impl FnOnce(&mut PgConnection, StoreScope) -> Result<T, RepositoryError> + Send + 'static,
) -> Result<T, JsonApiError> {
    let digest =
        bearer_digest(request).ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
    let host =
        request_host(request).ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
    let runtime = request
        .app_data::<web::Data<JwksRuntime>>()
        .cloned()
        .ok_or_else(unavailable)?;
    web::block(move || {
        let (pool, clock, base_domain) = runtime.authority();
        let mut conn = pool.get().map_err(|_| unavailable())?;
        let tenant = userinfo::active_issuer(&mut conn, &host, base_domain)
            .map_err(|_| unavailable())?
            .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        TenantTx::run(&mut conn, tenant, |conn| {
            let grant = match userinfo::load_access(conn, tenant, &digest, clock.now())? {
                Ok(grant) => grant,
                Err(denial) => return Ok(Err(rejected(denial))),
            };
            if !grant.scopes.iter().any(|scope| scope == store_sync::SCOPE) || !store_sync::enabled(conn)? {
                return Ok(Err(JsonApiError::new(ErrorCode::OAuthInsufficientScope)));
            }
            Ok(Ok(operation(conn, StoreScope { tenant, app: grant.app, user: grant.user })?))
        }).map_err(|error| {
            tracing::warn!(kind = ?std::mem::discriminant(&error), "Open Store operation unavailable");
            unavailable()
        })?
    }).await.map_err(|_| unavailable())?
}
