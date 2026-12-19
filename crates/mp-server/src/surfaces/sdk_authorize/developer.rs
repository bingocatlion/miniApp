//! Starts the developer client authorization and saves any required consent.

#[cfg(feature = "redis-cache")]
mod decision;

#[cfg(feature = "redis-cache")]
pub(super) use decision::mount_consent;

use actix_web::{web, HttpRequest};
use mp_contract::{
    OauthAuthorizeRequest, OauthAuthorizeResponse, OauthAuthorizeResponseConsent,
    OauthAuthorizeResponseConsentApp, OauthAuthorizeResponseConsentScopes,
};
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use serde::Serialize;
use serde_json::json;
use uuid::Uuid;

use super::{oauth_error, requested_scopes, unavailable, DeviceSessionVerifier};
use crate::{
    errors::{ErrorCode, JsonApiError},
    middleware::i18n::get_locale,
    repository::{
        diesel_impl::{
            device_session::DeviceSessionRepository,
            sdk_authorize::{issue_developer_code, DeveloperCodeRequest, SdkCodeRequest},
        },
        RepositoryError,
    },
};

/// Resolves a registered developer client and either issues its code or starts consent.
pub(super) async fn authorize(
    request: &HttpRequest,
    verifier: &DeviceSessionVerifier,
    mut body: OauthAuthorizeRequest,
    session: [u8; 32],
) -> Result<OauthAuthorizeResponse, JsonApiError> {
    let app_id = developer_app_id(&body.client_id).to_owned();
    if PublicIdKind::MiniApp.decode(&app_id).is_none() {
        return Err(JsonApiError::new(ErrorCode::OAuthInvalidClient));
    }
    let scopes = requested_scopes(&body, true)?;
    let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).map_err(|_| unavailable())?;
    let code_digest = code.hash();
    let lookup = body.clone();
    let lookup_scopes = scopes.clone();
    let locale = get_locale(request);
    let (pool, clock) = verifier.authority();
    let outcome = web::block(move || {
        let mut conn = pool.get().map_err(RepositoryError::from)?;
        let now = clock.now();
        let Some(binding) = DeviceSessionRepository::lookup_digest(&mut conn, &session, now)?
        else {
            return Ok(None);
        };
        let decision = issue_developer_code(
            &mut conn,
            DeveloperCodeRequest {
                authorization: SdkCodeRequest {
                    tenant_id: binding.tenant_id,
                    session: &session,
                    code: &code_digest,
                    app_id: &app_id,
                    scopes: &lookup_scopes,
                    challenge: &lookup.code_challenge,
                    nonce: lookup.nonce.as_deref(),
                    now,
                },
                client_id: &lookup.client_id,
                redirect_uri: lookup.redirect_uri.as_deref(),
                locale: &locale,
            },
        )?;
        Ok::<_, RepositoryError>(Some((binding.tenant_id, decision)))
    })
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| {
        tracing::warn!("developer authorization database failed");
        unavailable()
    })?;
    let (tenant_id, decision) = outcome
        .filter(|(_, decision)| decision.session_active)
        .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
    let user_source = decision
        .user_source
        .ok_or_else(|| oauth_error(ErrorCode::OAuthInvalidClient, "app_unavailable"))?;
    if !decision.redirect_allowed {
        return Err(JsonApiError::new(ErrorCode::OAuthRedirectMismatch));
    }
    let mut response = OauthAuthorizeResponse {
        status: "login_required".into(),
        code: None,
        expires_in: None,
        consent: None,
        consent_ref: None,
        state: body.state.take(),
        user_source: Some(user_source),
    };
    let Some(user_id) = decision.user_id else {
        return Ok(response);
    };
    response.user_source = None;
    if !decision.invalid.is_empty() {
        return Err(JsonApiError::new(ErrorCode::OAuthInvalidScope)
            .with_details(json!({"scopes": decision.invalid})));
    }
    if decision.issued {
        tracing::debug!("device-bound developer authorization code issued");
        response.status = "code".into();
        response.code = Some(code.expose().to_owned());
        response.expires_in = Some(60);
        return Ok(response);
    }
    if decision.needs_consent.is_empty() {
        return Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked));
    }
    if body.prompt.as_deref() == Some("none") {
        return Err(JsonApiError::new(ErrorCode::OAuthConsentRequired)
            .with_details(json!({"scopes": decision.needs_consent})));
    }

    let pending = PendingConsent {
        tenant_id,
        user_id,
        device_key_id: decision.device_key_id.ok_or_else(unavailable)?,
        client_id: body.client_id,
        requested: scopes,
        need: decision.needs_consent,
        code_challenge: body.code_challenge,
        nonce: body.nonce,
        redirect_uri: body.redirect_uri,
    };
    if pending.need.len() != decision.titles.len()
        || pending.need.len() != decision.descriptions.len()
    {
        return Err(unavailable());
    }
    response.consent = Some(OauthAuthorizeResponseConsent {
        app: OauthAuthorizeResponseConsentApp {
            name: decision.app_name.ok_or_else(unavailable)?,
            icon: None,
        },
        scopes: pending
            .need
            .iter()
            .cloned()
            .zip(decision.titles)
            .zip(decision.descriptions)
            .map(
                |((scope, title), description)| OauthAuthorizeResponseConsentScopes {
                    scope,
                    title,
                    description,
                },
            )
            .collect(),
    });
    response.consent_ref = Some(save_pending(request, &pending).await?);
    response.status = "consent_required".into();
    Ok(response)
}

/// Extracts the app ID from either registered developer client environment.
fn developer_app_id(client_id: &str) -> &str {
    client_id.strip_suffix(".sandbox").unwrap_or(client_id)
}

/// Bound server-side state required to finish a consent decision.
#[derive(Serialize)]
#[cfg_attr(feature = "redis-cache", derive(serde::Deserialize, Clone))]
struct PendingConsent {
    tenant_id: Uuid,
    user_id: Uuid,
    device_key_id: Uuid,
    client_id: String,
    requested: Vec<String>,
    need: Vec<String>,
    code_challenge: String,
    nonce: Option<String>,
    redirect_uri: Option<String>,
}

/// Reserves an unpredictable reference with the authorization consent expiry.
#[cfg(feature = "redis-cache")]
async fn save_pending(
    request: &HttpRequest,
    pending: &PendingConsent,
) -> Result<String, JsonApiError> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    use rand::{rngs::OsRng, RngCore};
    use std::time::Duration;

    use crate::surfaces::device_challenge::DeviceChallengeRuntime;

    let runtime = request
        .app_data::<web::Data<DeviceChallengeRuntime>>()
        .ok_or_else(unavailable)?;
    let mut bytes = [0u8; 16];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| unavailable())?;
    let reference = URL_SAFE_NO_PAD.encode(bytes);
    let key = format!("mp:consent:{reference}");
    let payload = serde_json::to_vec(pending).map_err(|_| unavailable())?;
    let stored = tokio::time::timeout(Duration::from_millis(500), async {
        runtime
            .cache()
            .connect()
            .await?
            .set_if_absent(&key, &payload, Some(600))
            .await
    })
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    if !stored {
        return Err(unavailable());
    }
    tracing::debug!("developer authorization consent reserved");
    Ok(reference)
}

/// Keeps silent authorization available when no shared consent store is built.
#[cfg(not(feature = "redis-cache"))]
async fn save_pending(_: &HttpRequest, _: &PendingConsent) -> Result<String, JsonApiError> {
    Err(unavailable())
}
