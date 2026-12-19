//! Completes an OAuth consent decision using a verified, single-use reference.

use std::time::Duration;

use actix_web::{http::header, middleware::DefaultHeaders, web, HttpRequest};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    OauthAuthorizeConsent, OauthAuthorizeConsentRequest, OauthAuthorizeConsentResponse,
};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};

use super::{
    developer_app_id, oauth_error, unavailable, DeviceSessionRepository, ErrorCode, JsonApiError,
    PendingConsent, RepositoryError, SdkCodeRequest,
};
use crate::{
    repository::diesel_impl::sdk_authorize::{
        approve_developer_consent, ApproveConsentError, DeveloperConsentRequest,
    },
    services::tenant_key::{TenantDerivationKey, TenantKeyService},
    surfaces::{
        device_challenge::DeviceChallengeRuntime,
        sdk_authorize::{authorization_device, DeviceSessionVerifier},
        Envelope,
    },
};

/// Mounts the catalog route with no caching of authorization results.
pub(in crate::surfaces::sdk_authorize) fn mount_consent(
    cfg: &mut web::ServiceConfig,
    prefix: &str,
) {
    mount_scoped_resource::<OauthAuthorizeConsent, _, _, _>(
        cfg,
        prefix,
        Decide,
        Envelope,
        |route| {
            route.wrap(
                DefaultHeaders::new()
                    .add((header::CACHE_CONTROL, "no-store"))
                    .add((header::PRAGMA, "no-cache")),
            )
        },
    );
}

#[derive(Clone, Copy)]
struct Decide;

impl Handle<OauthAuthorizeConsent> for Decide {
    type Error = JsonApiError;

    /// Validates current device binding before consuming a pending decision.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: OauthAuthorizeConsentRequest,
    ) -> Result<OauthAuthorizeConsentResponse, Self::Error> {
        let (session, verifier) = authorization_device(&request)?;
        let approve = match body.decision.as_str() {
            "deny" => false,
            "approve" => true,
            _ => return Err(JsonApiError::invalid_fields(&[("decision", "invalid")])),
        };
        let mut reference = [0u8; 16];
        if body.consent_ref.len() != 22
            || URL_SAFE_NO_PAD
                .decode_slice(&body.consent_ref, &mut reference)
                .ok()
                != Some(16)
        {
            return Err(consent_expired());
        }
        let runtime = request
            .app_data::<web::Data<DeviceChallengeRuntime>>()
            .ok_or_else(unavailable)?;
        let (pool, clock) = verifier.authority();
        let binding = web::block(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            DeviceSessionRepository::lookup_digest(&mut conn, &session, clock.now())
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?
        .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;

        let key = format!("mp:consent:{}", body.consent_ref);
        let pending = tokio::time::timeout(Duration::from_millis(500), async {
            let mut cache = runtime.cache().connect().await.map_err(|_| unavailable())?;
            let payload: Vec<u8> = cache
                .get::<Option<Vec<u8>>>(&key)
                .await
                .map_err(|_| unavailable())?
                .ok_or_else(consent_expired)?;
            let pending: PendingConsent =
                serde_json::from_slice(&payload).map_err(|_| unavailable())?;
            if pending.tenant_id != binding.tenant_id
                || Some(pending.user_id) != binding.user_id
                || pending.device_key_id != binding.device_key_id
            {
                return Err(consent_expired());
            }
            if approve
                && (body.granted_scopes.len() > 64
                    || body
                        .granted_scopes
                        .iter()
                        .any(|scope| !pending.need.contains(scope)))
            {
                return Err(JsonApiError::new(ErrorCode::OAuthInvalidScope));
            }
            let consumed = cache
                .delete_if_value(&key, &payload)
                .await
                .map_err(|_| unavailable())?;
            if !consumed {
                return Err(consent_expired());
            }
            Ok(pending)
        })
        .await
        .map_err(|_| unavailable())??;
        if approve {
            return issue_approved_code(&request, verifier, session, pending, body.granted_scopes)
                .await;
        }
        tracing::debug!("device-bound developer authorization denied");
        Ok(OauthAuthorizeConsentResponse {
            code: None,
            expires_in: None,
            granted_scopes: None,
            status: "denied".into(),
        })
    }
}

/// Issues a code after rechecking the device, redirect and scope policy in the tenant transaction.
async fn issue_approved_code(
    request: &HttpRequest,
    verifier: &DeviceSessionVerifier,
    session: [u8; 32],
    pending: PendingConsent,
    approved: Vec<String>,
) -> Result<OauthAuthorizeConsentResponse, JsonApiError> {
    let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).map_err(|_| unavailable())?;
    let code_digest = code.hash();
    let (pool, clock) = verifier.authority();
    let commit = |subject_key: Option<TenantDerivationKey>| {
        let pool = pool.clone();
        let clock = clock.clone();
        let pending = pending.clone();
        let approved = approved.clone();
        web::block(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            approve_developer_consent(
                &mut conn,
                DeveloperConsentRequest {
                    authorization: SdkCodeRequest {
                        tenant_id: pending.tenant_id,
                        session: &session,
                        code: &code_digest,
                        app_id: developer_app_id(&pending.client_id),
                        scopes: &pending.requested,
                        challenge: &pending.code_challenge,
                        nonce: pending.nonce.as_deref(),
                        now: clock.now(),
                    },
                    client_id: &pending.client_id,
                    redirect_uri: pending.redirect_uri.as_deref(),
                    user_id: pending.user_id,
                    device_key_id: pending.device_key_id,
                    displayed: &pending.need,
                    approved: &approved,
                },
                subject_key
                    .as_ref()
                    .map(|key| -> &[u8; 32] { key.expose() }),
            )
        })
    };
    let committed = match commit(None).await.map_err(|_| unavailable())? {
        Err(ApproveConsentError::SubjectKeyRequired) => {
            // The first attempt has already rolled back, so KMS is never called holding SQL locks.
            let tenant_keys = request
                .app_data::<web::Data<TenantKeyService>>()
                .ok_or_else(unavailable)?;
            let key = tenant_keys
                .get_or_init(pending.tenant_id)
                .await
                .map_err(|_| unavailable())?;
            commit(Some(key)).await.map_err(|_| unavailable())?
        }
        result => result,
    };
    let result = committed
        .map_err(|_| {
            tracing::warn!("developer consent database failed");
            unavailable()
        })?
        .ok_or_else(consent_expired)?;
    tracing::debug!(
        scopes_count = result.scopes.len(),
        "device-bound developer consent approved"
    );
    Ok(OauthAuthorizeConsentResponse {
        status: "code".into(),
        code: Some(code.expose().to_owned()),
        expires_in: Some(60),
        granted_scopes: Some(result.scopes),
    })
}

/// Deliberately gives missing, mismatched and consumed references the same response.
fn consent_expired() -> JsonApiError {
    oauth_error(ErrorCode::OAuthInvalidGrant, "consent_expired")
}
