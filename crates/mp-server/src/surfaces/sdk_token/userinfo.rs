//! Bearer-only UserInfo at the configured tenant issuer.

use actix_web::{
    http::header::{AUTHORIZATION, CACHE_CONTROL},
    middleware::DefaultHeaders,
    web, HttpMessage, HttpRequest,
};
use mp_contract::{
    server::{mount_scoped_resource, Handle, RawJson},
    OauthUserinfo, OauthUserinfoRequest, OauthUserinfoResponse,
};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use uuid::Uuid;

use super::unavailable;
use crate::{
    errors::{ErrorCode, JsonApiError},
    middleware::request_id::RequestId,
    repository::{
        diesel_impl::sdk_token::userinfo::{self, AccessPreflight, UserInfoDenial},
        RepositoryError,
    },
    services::tenant_key::TenantKeyService,
    surfaces::{issuer_host::request_host, oauth_jwks::JwksRuntime},
};

#[cfg(feature = "redis-cache")]
use crate::{
    repository::diesel_impl::sdk_token::userinfo::AccessTokenBinding,
    services::CredentialCacheInvalidator,
};

/// Registers the raw UserInfo document with all responses excluded from caches.
pub(in crate::surfaces) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<OauthUserinfo, _, _, _>(
        cfg,
        prefix,
        ReadUserInfo,
        RawJson,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
}

#[derive(Clone, Copy)]
struct ReadUserInfo;

impl Handle<OauthUserinfo> for ReadUserInfo {
    type Error = JsonApiError;

    /// Resolves the issuer, obtains the verified tenant key and returns scope-limited claims.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        _body: OauthUserinfoRequest,
    ) -> Result<OauthUserinfoResponse, Self::Error> {
        let digest =
            bearer_digest(&request).ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        let host = request_host(&request)
            .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let request_id = request
            .extensions()
            .get::<RequestId>()
            .and_then(|request_id| Uuid::parse_str(&request_id.0).ok());
        let runtime = request
            .app_data::<web::Data<JwksRuntime>>()
            .cloned()
            .ok_or_else(unavailable)?;
        #[cfg(feature = "redis-cache")]
        let cache = request
            .app_data::<web::Data<CredentialCacheInvalidator>>()
            .map(|caches| caches.access_tokens());
        #[cfg(feature = "redis-cache")]
        let observed = match cache {
            Some(cache) => cache.read(&digest).await,
            None => None,
        };
        #[cfg(feature = "redis-cache")]
        let hint = observed
            .as_deref()
            .and_then(|value| serde_json::from_slice::<AccessTokenBinding>(value).ok());
        #[cfg(not(feature = "redis-cache"))]
        let hint = None;
        let lookup = runtime.clone();
        let AccessPreflight {
            issuer: _issuer,
            binding,
            confirmed_hint: _confirmed,
        } = web::block(move || {
            let (pool, clock, base_domain) = lookup.authority();
            let mut connection = pool.get().map_err(RepositoryError::from)?;
            userinfo::authenticate(
                &mut connection,
                &host,
                base_domain,
                &digest,
                clock.now(),
                hint,
            )
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = cache {
            cache.record_lookup(_confirmed);
            if !_confirmed
                && _issuer.is_some()
                && hint.is_none_or(|hint| Some(hint.tenant_id) == _issuer)
            {
                if let Some(observed) = observed.as_deref() {
                    cache.forget_observed(&digest, observed).await;
                }
            }
        }
        let binding = binding.map_err(rejected)?;
        let tenant = binding.tenant_id;
        let key = request
            .app_data::<web::Data<TenantKeyService>>()
            .ok_or_else(unavailable)?
            .get_or_init(tenant)
            .await
            .map_err(|_| unavailable())?;
        let lookup = runtime.clone();
        let claims = web::block(move || {
            let (pool, clock, _) = lookup.authority();
            let mut connection = pool.get().map_err(RepositoryError::from)?;
            userinfo::read(
                &mut connection,
                tenant,
                &digest,
                clock.now(),
                key.expose(),
                request_id,
            )
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| {
            tracing::warn!("UserInfo projection or disclosure audit failed");
            unavailable()
        })?
        .map_err(rejected)?;
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = cache.filter(|_| !_confirmed) {
            cache
                .remember(
                    &digest,
                    &binding,
                    binding.expires_at,
                    runtime.authority().1.now(),
                )
                .await;
        }
        serde_json::to_value(claims).map_err(|_| unavailable())
    }
}

/// Hashes exactly one Authorization bearer without retaining the presented value.
pub(in crate::surfaces) fn bearer_digest(request: &HttpRequest) -> Option<[u8; 32]> {
    let mut headers = request.headers().get_all(AUTHORIZATION);
    let token = headers.next()?.to_str().ok()?.strip_prefix("Bearer ")?;
    if headers.next().is_some() {
        return None;
    }
    OpaqueToken::presented_hash(TokenPrefix::AccessToken, token)
}

/// Maps expiration and rejection to separate platform codes.
pub(super) fn rejected(denial: UserInfoDenial) -> JsonApiError {
    JsonApiError::new(match denial {
        UserInfoDenial::Revoked => ErrorCode::OAuthTokenRevoked,
        UserInfoDenial::Expired => ErrorCode::TokenExpired,
        UserInfoDenial::ClientToken => ErrorCode::PermissionDenied,
    })
}
