//! OAuth authentication and inspection for SDK device sessions.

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
    OauthSessionMe, OauthSessionMeRequest, OauthSessionMeResponse,
};
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use serde_json::json;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::{
        diesel_impl::device_session::{DeviceSessionBinding, DeviceSessionRepository},
        RepositoryError,
    },
    worker::Clock,
};

use super::{
    credentials::{Credential, CredentialKind, CredentialVerifier, WithCredential},
    Envelope,
};

/// Reads the current authoritative session before using it as an OAuth credential.
pub struct DeviceSessionVerifier {
    pool: DbPool,
    clock: Arc<dyn Clock>,
}

impl DeviceSessionVerifier {
    /// Creates a verifier that uses the same clock and database as the serving process.
    pub fn new(pool: DbPool, clock: Arc<dyn Clock>) -> Self {
        Self { pool, clock }
    }

    /// Shares the Auth role's pool and clock with device-authorized routes.
    pub(super) fn authority(&self) -> (DbPool, chrono::DateTime<chrono::Utc>) {
        (self.pool.clone(), self.clock.now())
    }

    /// Resolves an already parsed device session presented alongside a user access token.
    #[cfg(feature = "im")]
    pub(super) async fn verify_digest(
        &self,
        digest: [u8; 32],
    ) -> Result<DeviceSessionBinding, ErrorCode> {
        resolve_binding(self.pool.clone(), digest, self.clock.now()).await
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
        let pool = self.pool.clone();
        let now = self.clock.now();
        Box::pin(async move {
            let digest = digest.ok_or(ErrorCode::OAuthTokenRevoked)?;
            let binding = resolve_binding(pool, digest, now).await?;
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

/// Reads the current binding through the shared device-session authority.
async fn resolve_binding(
    pool: DbPool,
    digest: [u8; 32],
    now: chrono::DateTime<chrono::Utc>,
) -> Result<DeviceSessionBinding, ErrorCode> {
    web::block(move || {
        let mut connection = pool.get()?;
        DeviceSessionRepository::lookup_digest(&mut connection, &digest, now)
    })
    .await
    .map_err(|_| dependency_failure("database task"))?
    .map_err(|_: RepositoryError| dependency_failure("database"))?
    .ok_or(ErrorCode::OAuthTokenRevoked)
}

/// Mounts session inspection using the generated OAuth catalog entry.
pub fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<OauthSessionMe, _, _, _>(
        cfg,
        prefix,
        SessionEndpoint,
        Envelope,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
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
        let verifier = request
            .app_data::<web::Data<DeviceSessionVerifier>>()
            .cloned()
            .ok_or_else(|| {
                let kind = CredentialKind::DeviceSession;
                let error = if kind.is_present(&request) {
                    dependency_failure("runtime")
                } else {
                    kind.missing_code()
                };
                JsonApiError::new(error)
            })?;
        WithCredential::new(ReadSession, verifier.into_inner())
            .handle(request, path, body)
            .await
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
