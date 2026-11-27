//! OAuth form grants for authenticated mini-app SDK clients.

use actix_web::{
    http::header, middleware::DefaultHeaders, web, HttpRequest, HttpResponse, ResponseError,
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
    sdk_authorize::sdk_app_id,
};
use crate::{
    errors::{ErrorCode, JsonApiError},
    repository::{
        diesel_impl::{
            device_session::DeviceSessionRepository,
            sdk_token::{redeem_sdk_code, RedeemOutcome, RedeemSdkCode, ACCESS_TTL_SECONDS},
        },
        RepositoryError,
    },
};

/// Mounts the device grant with OAuth form input and an unwrapped token response.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_form::<OauthTokenDevice, _, _, _>(
        cfg,
        prefix,
        RedeemCode,
        TokenForm,
        8192,
        |resource| {
            resource.wrap(
                DefaultHeaders::new()
                    .add((header::CACHE_CONTROL, "no-store"))
                    .add((header::PRAGMA, "no-cache")),
            )
        },
    );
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
struct RedeemCode;

impl Handle<OauthTokenDevice> for RedeemCode {
    type Error = JsonApiError;

    /// Uses device authorization and PKCE to exchange an independently issued SDK code.
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        mut body: OauthTokenDeviceRequest,
    ) -> Result<OauthTokenDeviceResponse, Self::Error> {
        let client = body.client_id;
        let code = body.code.take().map(Zeroizing::new);
        let verifier = body.code_verifier.take().map(Zeroizing::new);
        let kind = CredentialKind::DeviceSession;
        if !kind.is_present(&req) {
            return Err(JsonApiError::new(kind.missing_code()));
        }
        let session =
            session_digest(&req).ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        sdk_app_id(&client)?;
        if body.grant_type != "authorization_code" {
            return Err(grant_error("unsupported_grant_type"));
        }
        if body.redirect_uri.is_some() {
            return Err(JsonApiError::new(ErrorCode::OAuthRedirectMismatch));
        }
        let code = code
            .as_ref()
            .and_then(|code| OpaqueToken::presented_hash(TokenPrefix::AuthorizationCode, code))
            .ok_or_else(|| grant_error("invalid_code"))?;
        let challenge = verifier
            .as_ref()
            .and_then(|verifier| pkce_challenge(verifier));
        drop(verifier);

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
                return Ok(RedeemOutcome::Revoked);
            };
            redeem_sdk_code(
                &mut conn,
                RedeemSdkCode {
                    binding,
                    session: &session,
                    code: &code,
                    challenge: challenge.as_deref(),
                    app: client.trim_end_matches(".sdk"),
                    client: &client,
                    access: &access_digest,
                    refresh: &refresh_digest,
                    now,
                },
                clock.as_ref(),
            )
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| {
            tracing::warn!("SDK code redemption database failed");
            unavailable()
        })?;
        match outcome {
            RedeemOutcome::Issued { scopes, offline } => {
                tracing::debug!(
                    offline,
                    scope_count = scopes.len(),
                    "SDK access token issued"
                );
                Ok(OauthTokenDeviceResponse {
                    access_token: access.expose().to_owned(),
                    token_type: "Bearer".into(),
                    expires_in: ACCESS_TTL_SECONDS,
                    refresh_token: offline.then(|| refresh.expose().to_owned()),
                    scope: scopes.join(" "),
                })
            }
            RedeemOutcome::InvalidGrant(reason) => Err(grant_error(reason)),
            RedeemOutcome::Revoked => Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked)),
        }
    }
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
