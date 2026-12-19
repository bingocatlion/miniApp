//! Interactive account authentication for native hosts.

use actix_web::{
    http::header::CACHE_CONTROL, middleware::DefaultHeaders, web, HttpMessage, HttpRequest,
};
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    OauthNativeLogin, OauthNativeLoginRequest, OauthNativeLoginResponse, OauthNativeOtp,
    OauthNativeOtpRequest, OauthNativeOtpResponse, OauthNativeRegister, OauthNativeRegisterRequest,
    OauthNativeRegisterResponse,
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
            native_account::{
                login, queue_otp, register, NativeAccountOutcome, NativeAccountRequest,
                NativeLoginCredential,
            },
            native_otp::NativeOtpPurpose,
        },
        RepositoryError,
    },
    services::tenant_key::TenantKeyService,
};

/// Mounts native account methods without caching their responses.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<OauthNativeLogin, _, _, _>(
        cfg,
        prefix,
        NativeAccountEndpoint,
        Envelope,
        |route| route.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
    mount_scoped_resource::<OauthNativeRegister, _, _, _>(
        cfg,
        prefix,
        NativeAccountEndpoint,
        Envelope,
        |route| route.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
    mount_scoped_resource::<OauthNativeOtp, _, _, _>(
        cfg,
        prefix,
        NativeAccountEndpoint,
        Envelope,
        |route| route.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
}

#[derive(Clone, Copy)]
struct NativeAccountEndpoint;

impl Handle<OauthNativeLogin> for NativeAccountEndpoint {
    type Error = JsonApiError;

    /// Resolves the device credential before accessing the account repository.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: OauthNativeLoginRequest,
    ) -> Result<OauthNativeLoginResponse, Self::Error> {
        let verifier = verifier(&request)?;
        Handle::<OauthNativeLogin>::handle(
            &WithCredential::new(AuthenticateAccount, verifier.into_inner()),
            request,
            path,
            body,
        )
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
            (None, Some(code)) if valid_otp(&code) => NativeLoginCredential::Otp(code),
            _ => {
                return Err(JsonApiError::invalid_fields(&[(
                    "credential",
                    "exactly_one_valid_proof_required",
                )]))
            }
        };
        execute_account_command(
            &request,
            login_id,
            login_id_kind,
            AccountCommand::Login(credential),
        )
        .await
    }
}

impl Handle<OauthNativeRegister> for NativeAccountEndpoint {
    type Error = JsonApiError;

    /// Verifies the anonymous device before accepting registration input.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: OauthNativeRegisterRequest,
    ) -> Result<OauthNativeRegisterResponse, Self::Error> {
        let verifier = verifier(&request)?;
        Handle::<OauthNativeRegister>::handle(
            &WithCredential::new(AuthenticateAccount, verifier.into_inner()),
            request,
            path,
            body,
        )
        .await
    }
}

impl Handle<OauthNativeOtp> for NativeAccountEndpoint {
    type Error = JsonApiError;

    /// Verifies the device receipt before handling a request to send a code.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: OauthNativeOtpRequest,
    ) -> Result<OauthNativeOtpResponse, Self::Error> {
        let verifier = verifier(&request)?;
        Handle::<OauthNativeOtp>::handle(
            &WithCredential::new(AuthenticateAccount, verifier.into_inner()),
            request,
            path,
            body,
        )
        .await
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OtpBody {
    login_id: String,
    purpose: String,
}

impl Handle<OauthNativeOtp> for AuthenticateAccount {
    type Error = JsonApiError;

    /// Validates the destination and purpose before queuing a protected notification.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: OauthNativeOtpRequest,
    ) -> Result<OauthNativeOtpResponse, Self::Error> {
        let input: OtpBody = serde_json::from_value(body)
            .map_err(|_| JsonApiError::new(ErrorCode::InvalidParams))?;
        let (login_id, login_id_kind) = normalize_login_id(&input.login_id)
            .ok_or_else(|| JsonApiError::invalid_fields(&[("login_id", "invalid")]))?;
        let purpose = match input.purpose.as_str() {
            "register" => NativeOtpPurpose::Register,
            "login" => NativeOtpPurpose::Login,
            _ => return Err(JsonApiError::invalid_fields(&[("purpose", "invalid")])),
        };
        execute_account_command(
            &request,
            login_id,
            login_id_kind,
            AccountCommand::QueueOtp(purpose),
        )
        .await
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterBody {
    login_id: String,
    login_id_kind: String,
    password: String,
    otp: String,
}

impl Handle<OauthNativeRegister> for AuthenticateAccount {
    type Error = JsonApiError;

    /// Validates new account input and dispatches the registration transaction.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: OauthNativeRegisterRequest,
    ) -> Result<OauthNativeRegisterResponse, Self::Error> {
        let input: RegisterBody = serde_json::from_value(body)
            .map_err(|_| JsonApiError::new(ErrorCode::InvalidParams))?;
        let password = Zeroizing::new(input.password);
        let otp = Zeroizing::new(input.otp);
        let (login_id, login_id_kind) = normalize_login_id(&input.login_id)
            .ok_or_else(|| JsonApiError::invalid_fields(&[("login_id", "invalid")]))?;
        if input.login_id_kind != login_id_kind {
            return Err(JsonApiError::invalid_fields(&[(
                "login_id_kind",
                "mismatch",
            )]));
        }
        if password.len() > 1024 || password.chars().take(8).count() < 8 {
            return Err(JsonApiError::invalid_fields(&[("password", "length")]));
        }
        if !valid_otp(&otp) {
            return Err(JsonApiError::invalid_fields(&[("otp", "invalid")]));
        }
        execute_account_command(
            &request,
            login_id,
            login_id_kind,
            AccountCommand::Register { password, otp },
        )
        .await
    }
}

enum AccountCommand {
    Login(NativeLoginCredential),
    QueueOtp(NativeOtpPurpose),
    Register {
        password: Zeroizing<String>,
        otp: Zeroizing<String>,
    },
}

/// Runs an account command under the authenticated device authority and shapes the receipt.
async fn execute_account_command(
    request: &HttpRequest,
    login_id: String,
    login_id_kind: &'static str,
    command: AccountCommand,
) -> Result<serde_json::Value, JsonApiError> {
    let binding = request
        .extensions()
        .get::<DeviceSessionBinding>()
        .copied()
        .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
    let digest =
        session_digest(request).ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
    let keys = request
        .app_data::<web::Data<TenantKeyService>>()
        .ok_or_else(unavailable)?;
    let key = keys
        .get_or_init(binding.tenant_id)
        .await
        .map_err(|_| unavailable())?;
    let verifier = verifier(request)?;
    let (pool, clock) = verifier.authority();
    let now = clock.now();
    let outcome = web::block(move || {
        let mut conn = pool.get().map_err(RepositoryError::from)?;
        let scope = NativeAccountRequest {
            binding,
            digest: &digest,
            login_id: &login_id,
            login_id_kind,
            key: key.expose(),
            now,
        };
        match command {
            AccountCommand::Login(credential) => login(&mut conn, scope, credential),
            AccountCommand::QueueOtp(purpose) => queue_otp(&mut conn, scope, purpose),
            AccountCommand::Register { password, otp } => {
                register(&mut conn, scope, &password, &otp)
            }
        }
    })
    .await
    .map_err(|_| unavailable())?
    .map_err(|error| match error {
        DeviceBindingError::InvalidBinding => JsonApiError::new(ErrorCode::OAuthTokenRevoked),
        DeviceBindingError::DeviceLimit => JsonApiError::new(ErrorCode::DeviceLimitExceeded),
        DeviceBindingError::Repository(_) => unavailable(),
    })?;
    match outcome {
        NativeAccountOutcome::OtpQueued { expires_at } => {
            Ok(json!({ "expires_in": (expires_at - now).num_seconds() }))
        }
        NativeAccountOutcome::Bound {
            issued,
            revoked_device_sessions: _revoked,
        } => {
            #[cfg(feature = "redis-cache")]
            verifier.evict(&_revoked).await;
            let user = issued.user_id.ok_or_else(unavailable)?;
            Ok(json!({
                "device_session": issued.token.expose(),
                "expires_in": (issued.expires_at - now).num_seconds(),
                "user_ref": PublicIdKind::EndUser.encode(user.as_u128())
            }))
        }
        NativeAccountOutcome::InvalidDeviceMode => {
            Err(JsonApiError::new(ErrorCode::PermissionDenied))
        }
        NativeAccountOutcome::StaleDevice => Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked)),
        NativeAccountOutcome::InvalidCredentials => Err(JsonApiError::new(ErrorCode::AuthFailed)),
        NativeAccountOutcome::UserExists => Err(JsonApiError::new(ErrorCode::UserExists)),
        NativeAccountOutcome::OtpRequired => Err(JsonApiError::new(ErrorCode::MfaRequired)),
        NativeAccountOutcome::LockedUntil(until) => {
            let retry_ms = (until - now).num_milliseconds().max(1);
            let retry_after = (retry_ms + 999) / 1000;
            Err(JsonApiError::new(ErrorCode::RateLimited)
                .with_details(json!({ "retry_after": retry_after })))
        }
    }
}

/// Checks the canonical six-digit verification code format.
fn valid_otp(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit())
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
