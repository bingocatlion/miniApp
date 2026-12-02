//! Device-bound PKCE authorization for SDK and developer clients.

mod developer;

use std::collections::BTreeSet;

use actix_web::{http::header, middleware::DefaultHeaders, web, HttpRequest};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    OauthAuthorize, OauthAuthorizeRequest, OauthAuthorizeResponse,
};
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use serde_json::json;

use super::{
    credentials::CredentialKind,
    device_session::{session_digest, DeviceSessionVerifier},
    Envelope,
};
use crate::{
    errors::{ErrorCode, JsonApiError},
    repository::{
        diesel_impl::{
            device_session::DeviceSessionRepository,
            sdk_authorize::{issue_sdk_code, SdkCodeRequest},
        },
        RepositoryError,
    },
};

/// Mounts OAuth authorization with a credential-safe cache policy.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<OauthAuthorize, _, _, _>(
        cfg,
        prefix,
        Authorize,
        Envelope,
        |resource| {
            resource.wrap(
                DefaultHeaders::new()
                    .add((header::CACHE_CONTROL, "no-store"))
                    .add((header::PRAGMA, "no-cache")),
            )
        },
    );
    #[cfg(feature = "redis-cache")]
    developer::mount_consent(cfg, prefix);
}

#[derive(Clone, Copy)]
struct Authorize;

impl Handle<OauthAuthorize> for Authorize {
    type Error = JsonApiError;

    /// Reads the device authority and issues a proof-bound code if consent already covers it.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: OauthAuthorizeRequest,
    ) -> Result<OauthAuthorizeResponse, Self::Error> {
        let (session, verifier) = authorization_device(&request)?;
        if !body.client_id.ends_with(".sdk") {
            return developer::authorize(&request, verifier, body, session).await;
        }
        sdk_app_id(&body.client_id)?;
        let (pool, clock) = verifier.authority();
        let scopes = requested_scopes(&body, false)?;
        let code =
            OpaqueToken::generate(TokenPrefix::AuthorizationCode).map_err(|_| unavailable())?;
        let code_digest = code.hash();
        let state = body.state;
        let decision = web::block(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            let now = clock.now();
            let Some(binding) = DeviceSessionRepository::lookup_digest(&mut conn, &session, now)?
            else {
                return Ok(None);
            };
            issue_sdk_code(
                &mut conn,
                SdkCodeRequest {
                    tenant_id: binding.tenant_id,
                    session: &session,
                    code: &code_digest,
                    app_id: body.client_id.trim_end_matches(".sdk"),
                    scopes: &scopes,
                    challenge: &body.code_challenge,
                    nonce: body.nonce.as_deref(),
                    now,
                },
            )
            .map(Some)
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| {
            tracing::warn!("SDK authorization database failed");
            unavailable()
        })?;

        let decision = decision
            .filter(|decision| decision.session_active)
            .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let source = decision
            .user_source
            .ok_or_else(|| oauth_error(ErrorCode::OAuthInvalidClient, "app_unavailable"))?;
        let mut response = OauthAuthorizeResponse {
            code: None,
            consent: None,
            consent_ref: None,
            expires_in: None,
            state,
            status: "login_required".into(),
            user_source: Some(source),
        };
        if !decision.account_bound {
            return Ok(response);
        }
        if !decision.invalid.is_empty() {
            return Err(JsonApiError::new(ErrorCode::OAuthInvalidScope)
                .with_details(json!({"scopes": decision.invalid})));
        }
        if !decision.needs_consent.is_empty() {
            return Err(JsonApiError::new(ErrorCode::OAuthConsentRequired)
                .with_details(json!({"scopes": decision.needs_consent})));
        }
        if !decision.issued {
            return Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked));
        }
        tracing::debug!("device-bound SDK authorization code issued");
        response.status = "code".into();
        response.user_source = None;
        response.code = Some(code.expose().to_owned());
        response.expires_in = Some(60);
        Ok(response)
    }
}

/// Extracts the shared authorization device proof and session authority.
fn authorization_device(
    request: &HttpRequest,
) -> Result<([u8; 32], &DeviceSessionVerifier), JsonApiError> {
    let kind = CredentialKind::DeviceSession;
    if !kind.is_present(request) {
        return Err(JsonApiError::new(kind.missing_code()));
    }
    let session =
        session_digest(request).ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
    let verifier = request
        .app_data::<web::Data<DeviceSessionVerifier>>()
        .ok_or_else(unavailable)?;
    Ok((session, verifier.get_ref()))
}

/// Validates the S256 proof and shared authorization request fields.
fn requested_scopes(
    request: &OauthAuthorizeRequest,
    allow_redirect: bool,
) -> Result<Vec<String>, JsonApiError> {
    if request.code_challenge_method.as_deref() != Some("S256") {
        return Err(oauth_error(ErrorCode::OAuthInvalidGrant, "pkce_method"));
    }
    let mut challenge = [0; 32];
    if request.code_challenge.len() != 43
        || URL_SAFE_NO_PAD
            .decode_slice(&request.code_challenge, &mut challenge)
            .ok()
            != Some(32)
    {
        return Err(oauth_error(ErrorCode::OAuthInvalidGrant, "pkce_challenge"));
    }
    if request
        .redirect_uri
        .as_ref()
        .is_some_and(|redirect| !allow_redirect || redirect.contains('\0'))
    {
        return Err(JsonApiError::new(ErrorCode::OAuthRedirectMismatch));
    }
    if request
        .prompt
        .as_deref()
        .is_some_and(|prompt| prompt != "none")
    {
        return Err(JsonApiError::invalid_fields(&[("prompt", "invalid")]));
    }
    if request
        .nonce
        .as_ref()
        .is_some_and(|nonce| nonce.len() > 1024 || nonce.contains('\0'))
        || request
            .state
            .as_ref()
            .is_some_and(|state| state.len() > 1024)
    {
        return Err(JsonApiError::invalid_fields(&[("body", "invalid")]));
    }
    parse_scopes(&request.scope)
}

/// Parses a bounded OAuth scope list and returns unique, sorted scopes.
pub(super) fn parse_scopes(value: &str) -> Result<Vec<String>, JsonApiError> {
    if value.len() > 4096 {
        return Err(JsonApiError::new(ErrorCode::OAuthInvalidScope));
    }
    let scopes = value
        .split(' ')
        .filter(|token| !token.is_empty())
        .collect::<BTreeSet<_>>();
    if scopes.is_empty()
        || scopes.len() > 64
        || scopes.iter().any(|scope| {
            scope.len() > 128
                || !scope
                    .bytes()
                    .all(|byte| matches!(byte, b'!' | b'#'..=b'[' | b']'..=b'~'))
        })
    {
        return Err(JsonApiError::new(ErrorCode::OAuthInvalidScope));
    }
    Ok(scopes.into_iter().map(str::to_owned).collect())
}

/// Returns the canonical mini-app ID represented by a public SDK client.
pub(super) fn sdk_app_id(client_id: &str) -> Result<&str, JsonApiError> {
    client_id
        .strip_suffix(".sdk")
        .filter(|app| PublicIdKind::MiniApp.decode(app).is_some())
        .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthInvalidClient))
}

/// Supplies a stable OAuth denial reason without reflecting credential material.
fn oauth_error(code: ErrorCode, reason: &'static str) -> JsonApiError {
    JsonApiError::new(code).with_details(json!({"reason": reason}))
}

/// Maps infrastructure failures to the standard unavailable response.
fn unavailable() -> JsonApiError {
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
