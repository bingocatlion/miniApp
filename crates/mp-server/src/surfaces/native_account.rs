//! Interactive account authentication for native hosts.

use actix_web::{
    http::header::CACHE_CONTROL, middleware::DefaultHeaders, web, HttpMessage, HttpRequest,
};
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    OauthNativeLogin, OauthNativeLoginRequest, OauthNativeLoginResponse,
};
use mp_kernel::ids::PublicIdKind;
use serde::Deserialize;
use serde_json::json;
use zeroize::Zeroizing;

use super::{
    credentials::WithCredential,
    device_session::{session_digest, verifier},
    Envelope,
};
use crate::{
    errors::{ErrorCode, JsonApiError},
    repository::{
        diesel_impl::{
            device_binding::DeviceBindingError,
            device_session::DeviceSessionBinding,
            native_login::{login, NativeLogin, NativeLoginCredential, NativeLoginOutcome},
        },
        RepositoryError,
    },
    services::tenant_key::TenantKeyService,
};

/// Mounts the native login exchange without caching its device credential.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<OauthNativeLogin, _, _, _>(
        cfg,
        prefix,
        NativeLoginEndpoint,
        Envelope,
        |route| route.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
}

#[derive(Clone, Copy)]
struct NativeLoginEndpoint;

impl Handle<OauthNativeLogin> for NativeLoginEndpoint {
    type Error = JsonApiError;

    /// Resolves the device credential before accessing the account repository.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: OauthNativeLoginRequest,
    ) -> Result<OauthNativeLoginResponse, Self::Error> {
        let verifier = verifier(&request)?;
        WithCredential::new(AuthenticateAccount, verifier.into_inner())
            .handle(request, path, body)
            .await
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginBody {
    login_id: String,
    password: Option<String>,
    otp: Option<String>,
}

#[derive(Clone, Copy)]
struct AuthenticateAccount;

impl Handle<OauthNativeLogin> for AuthenticateAccount {
    type Error = JsonApiError;

    /// Validates and applies one login attempt to the verified anonymous device.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: OauthNativeLoginRequest,
    ) -> Result<OauthNativeLoginResponse, Self::Error> {
        let binding = request
            .extensions()
            .get::<DeviceSessionBinding>()
            .copied()
            .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let digest = session_digest(&request)
            .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let input: LoginBody = serde_json::from_value(body)
            .map_err(|_| JsonApiError::new(ErrorCode::InvalidParams))?;
        let (login_id, login_id_kind) = normalize_login_id(&input.login_id)
            .ok_or_else(|| JsonApiError::invalid_fields(&[("login_id", "invalid")]))?;
        let credential = match (
            input.password.map(Zeroizing::new),
            input.otp.map(Zeroizing::new),
        ) {
            (Some(password), None) if (1..=1024).contains(&password.len()) => {
                NativeLoginCredential::Password(password)
            }
            (None, Some(code))
                if code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit()) =>
            {
                NativeLoginCredential::Otp(code)
            }
            _ => {
                return Err(JsonApiError::invalid_fields(&[(
                    "credential",
                    "exactly_one_valid_proof_required",
                )]))
            }
        };
        let keys = request
            .app_data::<web::Data<TenantKeyService>>()
            .ok_or_else(unavailable)?;
        let key = keys
            .get_or_init(binding.tenant_id)
            .await
            .map_err(|_| unavailable())?;
        let (pool, clock) = verifier(&request)?.authority();
        let now = clock.now();
        let outcome = web::block(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            login(
                &mut conn,
                NativeLogin {
                    binding,
                    digest: &digest,
                    login_id: &login_id,
                    login_id_kind,
                    credential,
                    key: key.expose(),
                    now,
                },
            )
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|error| match error {
            DeviceBindingError::InvalidBinding => JsonApiError::new(ErrorCode::OAuthTokenRevoked),
            DeviceBindingError::DeviceLimit => JsonApiError::new(ErrorCode::DeviceLimitExceeded),
            DeviceBindingError::Repository(_) => unavailable(),
        })?;
        match outcome {
            NativeLoginOutcome::Bound(issued) => {
                let user = issued.user_id.ok_or_else(unavailable)?;
                Ok(json!({
                    "device_session": issued.token.expose(),
                    "expires_in": (issued.expires_at - now).num_seconds(),
                    "user_ref": PublicIdKind::EndUser.encode(user.as_u128())
                }))
            }
            NativeLoginOutcome::InvalidDeviceMode => {
                Err(JsonApiError::new(ErrorCode::PermissionDenied))
            }
            NativeLoginOutcome::StaleDevice => Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked)),
            NativeLoginOutcome::InvalidCredentials => Err(JsonApiError::new(ErrorCode::AuthFailed)),
            NativeLoginOutcome::OtpRequired => Err(JsonApiError::new(ErrorCode::MfaRequired)),
            NativeLoginOutcome::LockedUntil(until) => {
                let retry_ms = (until - now).num_milliseconds().max(1);
                let retry_after = (retry_ms + 999) / 1000;
                Err(JsonApiError::new(ErrorCode::RateLimited)
                    .with_details(json!({ "retry_after": retry_after })))
            }
        }
    }
}

/// Canonicalizes the phone or email used by native credential lookup and quotas.
fn normalize_login_id(input: &str) -> Option<(String, &'static str)> {
    let input = input.trim();
    if let Some(digits) = input.strip_prefix('+') {
        return ((2..=15).contains(&digits.len())
            && !digits.starts_with('0')
            && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| (input.to_owned(), "phone"));
    }
    let (local, domain) = input.split_once('@')?;
    let valid_local = !local.is_empty()
        && local.len() <= 64
        && local
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".!#$%&'*+-/=?^_`{|}~".contains(&byte))
        && local.split('.').all(|part| !part.is_empty());
    let valid_domain = domain.contains('.')
        && domain.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        });
    (input.len() <= 254 && valid_local && valid_domain)
        .then(|| (input.to_ascii_lowercase(), "email"))
}

/// Keeps dependency failures free of credential or contact details.
fn unavailable() -> JsonApiError {
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
