//! OAuth authentication and inspection for SDK device sessions.

mod managed_devices;

use std::sync::Arc;

use actix_web::{
    http::header::{AUTHORIZATION, CACHE_CONTROL},
    middleware::DefaultHeaders,
    web, HttpMessage, HttpRequest,
};
use chrono::SecondsFormat;
use futures_util::future::LocalBoxFuture;
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    OauthSessionLogout, OauthSessionLogoutRequest, OauthSessionLogoutResponse, OauthSessionMe,
    OauthSessionMeRequest, OauthSessionMeResponse,
};
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use serde_json::json;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::{
        diesel_impl::device_session::{
            DeviceLogout, DeviceSessionBinding, DeviceSessionRepository,
        },
        RepositoryError,
    },
    worker::Clock,
};

use super::{
    credentials::{Credential, CredentialKind, CredentialVerifier, WithCredential},
    Envelope,
};

#[cfg(feature = "redis-cache")]
use {
    crate::{
        monitoring::SystemMetrics, services::credential_hint_cache::CredentialCacheInvalidator,
    },
    mp_infra::cache::CacheClient,
};

/// Reads the current authoritative session before using it as an OAuth credential.
#[derive(Clone)]
pub struct DeviceSessionVerifier {
    pool: DbPool,
    clock: Arc<dyn Clock>,
    #[cfg(feature = "redis-cache")]
    cache: Option<Arc<CredentialCacheInvalidator>>,
}

impl DeviceSessionVerifier {
    /// Creates a verifier that uses the same clock and database as the serving process.
    pub fn new(pool: DbPool, clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            clock,
            #[cfg(feature = "redis-cache")]
            cache: None,
        }
    }

    /// Enables positive session bindings confirmed by PostgreSQL on each hit.
    #[cfg(feature = "redis-cache")]
    pub fn with_redis(mut self, client: CacheClient, metrics: Arc<SystemMetrics>) -> Self {
        self.cache = Some(Arc::new(CredentialCacheInvalidator::new(client, metrics)));
        self
    }

    /// Shares the Auth role's pool and clock with device-authorized routes.
    pub(super) fn authority(&self) -> (DbPool, Arc<dyn Clock>) {
        (self.pool.clone(), self.clock.clone())
    }

    /// Waits for exact-key eviction of device sessions retired by a committed request.
    #[cfg(all(feature = "redis-cache", feature = "miniapp-sdk-oauth"))]
    pub(super) async fn evict(&self, digests: &[[u8; 32]]) {
        if let Some(cache) = &self.cache {
            cache.device_sessions().evict(digests).await;
        }
    }

    /// Resolves a presented device session for OAuth and the IM credential exchange.
    pub(super) async fn verify_digest(
        &self,
        digest: [u8; 32],
    ) -> Result<DeviceSessionBinding, ErrorCode> {
        #[cfg(feature = "redis-cache")]
        let hints = self
            .cache
            .as_deref()
            .map(CredentialCacheInvalidator::device_sessions);
        #[cfg(feature = "redis-cache")]
        let observed = match hints {
            Some(cache) => cache.read(&digest).await,
            None => None,
        };
        let now = self.clock.now();
        #[cfg(feature = "redis-cache")]
        let hint = observed
            .as_deref()
            .and_then(|value| serde_json::from_slice::<DeviceSessionBinding>(value).ok())
            .filter(|binding| binding.expires_at > now);
        let pool = self.pool.clone();
        let (binding, _confirmed) = web::block(move || {
            let mut conn = pool.get()?;
            #[cfg(feature = "redis-cache")]
            if let Some(hint) = hint {
                if DeviceSessionRepository::confirm_binding(&mut conn, &digest, hint, now)? {
                    return Ok((Some(hint), true));
                }
            }
            DeviceSessionRepository::lookup_digest(&mut conn, &digest, now)
                .map(|binding| (binding, false))
        })
        .await
        .map_err(|_| dependency_failure("database task"))?
        .map_err(|_: RepositoryError| dependency_failure("database"))?;
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = hints {
            cache.record_lookup(_confirmed);
            if !_confirmed {
                if let Some(observed) = observed {
                    cache.forget_observed(&digest, &observed).await;
                }
                if let Some(binding) = binding {
                    let expires_at = binding
                        .created_at
                        .checked_add_signed(chrono::Duration::hours(24))
                        .map_or(binding.expires_at, |limit| binding.expires_at.min(limit));
                    cache
                        .remember(&digest, &binding, expires_at, self.clock.now())
                        .await;
                }
            }
        }
        binding.ok_or(ErrorCode::OAuthTokenRevoked)
    }

    /// Checks an exact presented session for IM's tenant suspension response.
    #[cfg(feature = "im")]
    pub(super) async fn im_tenant_suspended(&self, digest: [u8; 32]) -> Result<bool, JsonApiError> {
        let pool = self.pool.clone();
        let now = self.clock.now();
        web::block(move || {
            let mut conn = pool.get()?;
            DeviceSessionRepository::im_tenant_suspended(&mut conn, &digest, now)
        })
        .await
        .map_err(|_| JsonApiError::new(dependency_failure("IM tenant status task")))?
        .map_err(|_: RepositoryError| JsonApiError::new(dependency_failure("IM tenant status")))
    }
}

impl CredentialVerifier for DeviceSessionVerifier {
    /// Declares which authorization scheme this verifier accepts.
    fn kind(&self) -> CredentialKind {
        CredentialKind::DeviceSession
    }

    /// Validates the wire credential, then installs the current session context from PostgreSQL.
    fn verify(
        &self,
        request: &HttpRequest,
    ) -> LocalBoxFuture<'static, Result<Credential, ErrorCode>> {
        let digest = session_digest(request);
        let request = request.clone();
        let verifier = self.clone();
        Box::pin(async move {
            let digest = digest.ok_or(ErrorCode::OAuthTokenRevoked)?;
            let binding = verifier.verify_digest(digest).await?;
            request.extensions_mut().insert(binding);
            Ok(Credential {
                kind: CredentialKind::DeviceSession,
                tenant_id: Some(binding.tenant_id),
                subject: PublicIdKind::DeviceKey.encode(binding.device_key_id.as_u128()),
                scopes: Default::default(),
            })
        })
    }
}

/// Mounts session inspection and native logout using the generated OAuth catalog entries.
pub fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<OauthSessionMe, _, _, _>(
        cfg,
        prefix,
        SessionEndpoint,
        Envelope,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
    mount_scoped_resource::<OauthSessionLogout, _, _, _>(
        cfg,
        prefix,
        SessionEndpoint,
        Envelope,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
    managed_devices::mount(cfg, prefix);
}

#[derive(Clone, Copy)]
struct SessionEndpoint;

impl Handle<OauthSessionMe> for SessionEndpoint {
    type Error = JsonApiError;

    /// Delegates to the common credential handler with the application's configured verifier.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: OauthSessionMeRequest,
    ) -> Result<OauthSessionMeResponse, Self::Error> {
        let verifier = verifier(&request)?;
        WithCredential::new(ReadSession, verifier.into_inner())
            .handle(request, path, body)
            .await
    }
}

impl Handle<OauthSessionLogout> for SessionEndpoint {
    type Error = JsonApiError;

    /// Applies the device credential guard before attempting native logout.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: OauthSessionLogoutRequest,
    ) -> Result<OauthSessionLogoutResponse, Self::Error> {
        let verifier = verifier(&request)?.into_inner();
        WithCredential::new(
            LogoutSession {
                verifier: verifier.clone(),
            },
            verifier,
        )
        .handle(request, path, body)
        .await
    }
}

/// Uses the Auth process's configured device authority or a stable failure envelope.
pub(super) fn verifier(
    request: &HttpRequest,
) -> Result<web::Data<DeviceSessionVerifier>, JsonApiError> {
    request
        .app_data::<web::Data<DeviceSessionVerifier>>()
        .cloned()
        .ok_or_else(|| {
            let kind = CredentialKind::DeviceSession;
            let error = if kind.is_present(request) {
                dependency_failure("runtime")
            } else {
                kind.missing_code()
            };
            JsonApiError::new(error)
        })
}

#[derive(Clone)]
struct LogoutSession {
    verifier: Arc<DeviceSessionVerifier>,
}

impl Handle<OauthSessionLogout> for LogoutSession {
    type Error = JsonApiError;

    /// Revokes the credential family of the verified native device.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        _body: OauthSessionLogoutRequest,
    ) -> Result<OauthSessionLogoutResponse, Self::Error> {
        let inactive = || JsonApiError::new(ErrorCode::OAuthTokenRevoked);
        let binding = request
            .extensions()
            .get::<DeviceSessionBinding>()
            .copied()
            .ok_or_else(inactive)?;
        let digest = session_digest(&request).ok_or_else(inactive)?;
        let (pool, clock) = self.verifier.authority();
        let now = clock.now();
        let outcome = web::block(move || {
            let mut connection = pool.get()?;
            DeviceSessionRepository::logout_native(&mut connection, binding, &digest, now)
        })
        .await
        .map_err(|_| JsonApiError::new(dependency_failure("logout task")))?
        .map_err(|_: RepositoryError| JsonApiError::new(dependency_failure("logout database")))?;
        match outcome {
            DeviceLogout::Revoked(_revoked) => {
                #[cfg(feature = "redis-cache")]
                if let Some(cache) = &self.verifier.cache {
                    cache.evict(&_revoked).await;
                }
                Ok(json!({}))
            }
            DeviceLogout::Inactive => Err(inactive()),
            DeviceLogout::NotNative => Err(JsonApiError::new(ErrorCode::PermissionDenied)),
        }
    }
}

#[derive(Clone, Copy)]
struct ReadSession;

impl Handle<OauthSessionMe> for ReadSession {
    type Error = JsonApiError;

    /// Returns only the public device and user references and the session expiry.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        _body: OauthSessionMeRequest,
    ) -> Result<OauthSessionMeResponse, Self::Error> {
        let binding = request
            .extensions()
            .get::<DeviceSessionBinding>()
            .copied()
            .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let mut response = json!({
            "device_key_ref": PublicIdKind::DeviceKey.encode(binding.device_key_id.as_u128()),
            "expires_at": binding.expires_at.to_rfc3339_opts(SecondsFormat::Millis, true),
        });
        if let Some(user_id) = binding.user_id {
            response["user_ref"] = json!(PublicIdKind::EndUser.encode(user_id.as_u128()));
        }
        Ok(response)
    }
}

/// Validates the single Device authorization header without retaining the bearer string.
pub(super) fn session_digest(request: &HttpRequest) -> Option<[u8; 32]> {
    let mut headers = request.headers().get_all(AUTHORIZATION);
    let token = headers.next()?.to_str().ok()?.strip_prefix("Device ")?;
    if headers.next().is_some() {
        return None;
    }
    OpaqueToken::presented_hash(TokenPrefix::DeviceSession, token)
}

/// Reports only the unavailable stage.
fn dependency_failure(stage: &'static str) -> ErrorCode {
    tracing::warn!(stage, "device session dependency unavailable");
    ErrorCode::ServiceUnavailable
}
