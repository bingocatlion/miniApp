//! OAuth form grants for authenticated mini-app SDK clients.

pub(super) mod authorizations;
mod developer;
mod identity;
pub(super) mod store_sync;
pub(super) mod userinfo;
pub use identity::IdTokenRuntime;

use actix_web::{
    guard, http::header, middleware::DefaultHeaders, web, HttpRequest, HttpResponse, ResponseError,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use mp_contract::{
    server::{mount_scoped_form, Handle, Wrap},
    OauthTokenDevice, OauthTokenDeviceRequest, OauthTokenDeviceResponse,
};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use serde_json::json;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{
    credentials::CredentialKind,
    device_session::{session_digest, DeviceSessionVerifier},
    sdk_authorize::{parse_scopes, sdk_app_id},
};
use crate::{
    errors::{ErrorCode, JsonApiError},
    middleware::rate_limit::{check_oauth_token_client, OAuthTokenQuotaError},
    monitoring::{
        oauth_metrics::{OAuthGrantKind, OAuthTokenFailure},
        SystemMetrics,
    },
    repository::{
        diesel_impl::{
            device_session::DeviceSessionRepository,
            sdk_token::{
                is_sdk_client_authorized, redeem_sdk_code, refresh_sdk_token, SdkGrant,
                SdkTokenOutcome,
            },
        },
        RepositoryError,
    },
};

/// Mounts the device grant with OAuth form input and an unwrapped token response.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_form::<OauthTokenDevice, _, _, _>(
        cfg,
        prefix,
        DeviceGrant,
        TokenForm,
        8192,
        |resource| {
            resource
                .guard(guard::fn_guard(|context| {
                    context
                        .head()
                        .headers
                        .get(header::AUTHORIZATION)
                        .and_then(|header| header.to_str().ok())
                        .is_some_and(|header| header.starts_with("Device "))
                }))
                .wrap(
                    DefaultHeaders::new()
                        .add((header::CACHE_CONTROL, "no-store"))
                        .add((header::PRAGMA, "no-cache")),
                )
        },
    );
    developer::mount(cfg, prefix);
}

#[derive(Clone, Copy)]
struct TokenForm;

impl Wrap for TokenForm {
    /// Serializes the RFC-compatible token success body.
    fn wrap<T: serde::Serialize>(&self, value: T) -> HttpResponse {
        HttpResponse::Ok().json(value)
    }

    /// Keeps malformed form errors in the common OAuth envelope.
    fn invalid_input(&self, _reason: String) -> HttpResponse {
        JsonApiError::invalid_fields(&[("body", "invalid_form")]).error_response()
    }
}

#[derive(Clone, Copy)]
struct DeviceGrant;

#[derive(Debug, thiserror::Error)]
enum TokenEndpointError {
    #[error("{0}")]
    Api(#[from] JsonApiError),
    #[error("OAuth client quota check denied the request")]
    Quota(#[from] OAuthTokenQuotaError),
}

impl TokenEndpointError {
    /// Reports the outcome once using only the request's normalized grant and error class.
    fn observe(&self, request: &HttpRequest, grant: OAuthGrantKind) {
        use OAuthTokenFailure as Failure;
        let Some(metrics) = request.app_data::<web::Data<SystemMetrics>>() else {
            return;
        };
        let failure = match self {
            Self::Api(error) => match error.code {
                ErrorCode::OAuthInvalidGrant | ErrorCode::OAuthTokenRevoked => {
                    Failure::InvalidGrant
                }
                ErrorCode::OAuthInvalidClient
                | ErrorCode::OAuthClientAuthRequired
                | ErrorCode::TokenInvalid => Failure::InvalidClient,
                ErrorCode::OAuthInvalidScope => Failure::InvalidScope,
                ErrorCode::OAuthRefreshReuse => Failure::Reuse,
                _ if error.status_code().is_server_error() => Failure::ServerError,
                _ => return,
            },
            Self::Quota(OAuthTokenQuotaError::Unavailable) => Failure::ServerError,
            Self::Quota(OAuthTokenQuotaError::Limited { .. }) => return,
        };
        metrics.oauth_token.record(grant, failure);
    }
}

impl ResponseError for TokenEndpointError {
    /// Preserves the underlying HTTP error status.
    fn status_code(&self) -> actix_web::http::StatusCode {
        use actix_web::http::StatusCode;
        match self {
            Self::Api(error) => error.status_code(),
            Self::Quota(OAuthTokenQuotaError::Limited { .. }) => StatusCode::TOO_MANY_REQUESTS,
            Self::Quota(OAuthTokenQuotaError::Unavailable) => StatusCode::SERVICE_UNAVAILABLE,
        }
    }

    /// Retains protocol error fields and any quota metadata.
    fn error_response(&self) -> HttpResponse {
        match self {
            Self::Api(error) => {
                let mut response = error.error_response();
                if matches!(error.code, ErrorCode::OAuthClientAuthRequired) {
                    response.headers_mut().insert(
                        header::WWW_AUTHENTICATE,
                        header::HeaderValue::from_static("Basic"),
                    );
                }
                response
            }
            Self::Quota(error) => error.error_response(),
        }
    }
}

impl Handle<OauthTokenDevice> for DeviceGrant {
    type Error = TokenEndpointError;

    /// Observes the final rejection after the selected device grant finishes.
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        body: OauthTokenDeviceRequest,
    ) -> Result<OauthTokenDeviceResponse, Self::Error> {
        let grant = OAuthGrantKind::from_form(Some(&body.grant_type));
        Self::exchange(&req, body)
            .await
            .inspect_err(|error| error.observe(&req, grant))
    }
}

impl DeviceGrant {
    /// Applies either the one-time code grant or a refresh using the same device authority.
    async fn exchange(
        req: &HttpRequest,
        body: OauthTokenDeviceRequest,
    ) -> Result<OauthTokenDeviceResponse, TokenEndpointError> {
        let kind = CredentialKind::DeviceSession;
        if !kind.is_present(req) {
            return Err(JsonApiError::new(kind.missing_code()).into());
        }
        let session =
            session_digest(req).ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let (client, input) = parse_grant(body)?;

        let (pool, clock) = req
            .app_data::<web::Data<DeviceSessionVerifier>>()
            .ok_or_else(unavailable)?
            .authority();
        let access = OpaqueToken::generate(TokenPrefix::AccessToken).map_err(|_| unavailable())?;
        let refresh =
            OpaqueToken::generate(TokenPrefix::RefreshToken).map_err(|_| unavailable())?;
        let access_digest = access.hash();
        let refresh_digest = refresh.hash();
        let outcome = web::block(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            let now = clock.now();
            let Some(binding) = DeviceSessionRepository::lookup_digest(&mut conn, &session, now)?
            else {
                return Ok(Ok(SdkTokenOutcome::Revoked));
            };
            let grant = SdkGrant {
                binding,
                session: &session,
                app: client.trim_end_matches(".sdk"),
                client: &client,
                new_access: &access_digest,
                new_refresh: &refresh_digest,
            };
            if binding.user_id.is_none() {
                return Ok(Ok(SdkTokenOutcome::Revoked));
            }
            if !is_sdk_client_authorized(&mut conn, &grant, now)? {
                return Ok(Ok(match input {
                    TokenGrant::Code { .. } => SdkTokenOutcome::InvalidGrant("invalid_code"),
                    TokenGrant::Refresh { .. } => SdkTokenOutcome::Revoked,
                }));
            }
            if let Err(quota) = check_oauth_token_client(binding.tenant_id, &client) {
                return Ok(Err(quota));
            }
            match input {
                TokenGrant::Code { digest, challenge } => redeem_sdk_code(
                    &mut conn,
                    &grant,
                    &digest,
                    challenge.as_deref(),
                    clock.as_ref(),
                ),
                TokenGrant::Refresh { digest, scopes } => {
                    refresh_sdk_token(&mut conn, &grant, &digest, scopes, clock.as_ref())
                }
            }
            .map(Ok)
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| {
            tracing::warn!("SDK device grant database failed");
            unavailable()
        })??;
        match outcome {
            SdkTokenOutcome::Issued {
                scopes,
                refresh: rotate,
                expires_in,
            } => {
                tracing::debug!(
                    rotate,
                    scope_count = scopes.len(),
                    "SDK access token issued"
                );
                Ok(OauthTokenDeviceResponse {
                    access_token: access.expose().to_owned(),
                    token_type: "Bearer".into(),
                    expires_in,
                    refresh_token: rotate.then(|| refresh.expose().to_owned()),
                    scope: scopes.join(" "),
                })
            }
            SdkTokenOutcome::InvalidGrant(reason) => Err(grant_error(reason).into()),
            SdkTokenOutcome::CodeReused(_revoked) => {
                #[cfg(feature = "redis-cache")]
                evict_replayed_access(req, &_revoked).await;
                Err(grant_error("code_reused").into())
            }
            SdkTokenOutcome::InvalidScope => {
                Err(JsonApiError::new(ErrorCode::OAuthInvalidScope).into())
            }
            SdkTokenOutcome::Revoked => Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked).into()),
            SdkTokenOutcome::RefreshReuse(_revoked) => {
                #[cfg(feature = "redis-cache")]
                evict_replayed_access(req, &_revoked).await;
                tracing::info!("SDK refresh reuse revoked a token family");
                Err(JsonApiError::new(ErrorCode::OAuthRefreshReuse).into())
            }
        }
    }
}

/// Evicts the access keys of a replay denial after its transaction has committed.
#[cfg(feature = "redis-cache")]
async fn evict_replayed_access(request: &HttpRequest, digests: &[[u8; 32]]) {
    use crate::services::CredentialCacheInvalidator;

    if let Some(cache) = request.app_data::<web::Data<CredentialCacheInvalidator>>() {
        cache.access_tokens().evict(digests).await;
    }
}

/// Checked grant inputs contain only digests of the transmitted credentials.
enum TokenGrant {
    Code {
        digest: [u8; 32],
        challenge: Option<String>,
    },
    Refresh {
        digest: [u8; 32],
        scopes: Option<Vec<String>>,
    },
}

/// Parses grant-specific fields and clears raw proof and credentials before storage.
fn parse_grant(body: OauthTokenDeviceRequest) -> Result<(String, TokenGrant), JsonApiError> {
    let code = body.code.map(Zeroizing::new);
    let verifier = body.code_verifier.map(Zeroizing::new);
    let refresh = body.refresh_token.map(Zeroizing::new);
    sdk_app_id(&body.client_id)?;
    if body.redirect_uri.is_some() {
        return Err(JsonApiError::new(ErrorCode::OAuthRedirectMismatch));
    }
    let grant = match body.grant_type.as_str() {
        "authorization_code" if refresh.is_none() && body.scope.is_none() => {
            let digest = code
                .as_ref()
                .and_then(|code| OpaqueToken::presented_hash(TokenPrefix::AuthorizationCode, code))
                .ok_or_else(|| grant_error("invalid_code"))?;
            let challenge = verifier
                .as_ref()
                .and_then(|verifier| pkce_challenge(verifier));
            TokenGrant::Code { digest, challenge }
        }
        "refresh_token" if code.is_none() && verifier.is_none() => {
            let digest = refresh
                .as_ref()
                .and_then(|refresh| OpaqueToken::presented_hash(TokenPrefix::RefreshToken, refresh))
                .ok_or_else(|| grant_error("invalid_refresh_token"))?;
            let scopes = body.scope.as_deref().map(parse_scopes).transpose()?;
            TokenGrant::Refresh { digest, scopes }
        }
        "authorization_code" | "refresh_token" => {
            return Err(JsonApiError::invalid_fields(&[(
                "body",
                "unexpected_grant_fields",
            )]));
        }
        _ => return Err(grant_error("unsupported_grant_type")),
    };
    Ok((body.client_id, grant))
}

/// Validates the verifier's RFC character set and returns its canonical S256 digest.
fn pkce_challenge(verifier: &str) -> Option<String> {
    ((43..=128).contains(&verifier.len())
        && verifier
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')))
    .then(|| URL_SAFE_NO_PAD.encode(Sha256::digest(verifier)))
}

/// Supplies a stable OAuth grant reason without reflecting a secret.
fn grant_error(reason: &'static str) -> JsonApiError {
    JsonApiError::new(ErrorCode::OAuthInvalidGrant).with_details(json!({"reason":reason}))
}

/// Reports an unavailable Auth dependency.
fn unavailable() -> JsonApiError {
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
