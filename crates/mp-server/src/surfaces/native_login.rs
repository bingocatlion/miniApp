//! Device-authorized native account entry points on the OAuth catalog routes.

use actix_web::{
    http::header::CACHE_CONTROL, middleware::DefaultHeaders, web, HttpMessage, HttpRequest,
};
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    MethodSpec, OauthNativeLogin, OauthNativeLoginRequest, OauthNativeLoginResponse,
    OauthNativeOtp, OauthNativeOtpRequest, OauthNativeOtpResponse, OauthNativeRegister,
    OauthNativeRegisterRequest, OauthNativeRegisterResponse,
};
use mp_kernel::ids::PublicIdKind;
use serde::Deserialize;
use serde_json::json;

use super::{
    credentials::WithCredential,
    device_session::{self, DeviceSessionVerifier},
    Envelope,
};
use crate::{
    errors::{ErrorCode, JsonApiError},
    repository::{
        diesel_impl::{
            device_session::DeviceSessionBinding,
            native_login::{self, NativeCredential, NativeLoginOutcome},
            native_signup::{self, EmailOtpPurpose, NativeDeviceAuthority},
        },
        RepositoryError,
    },
};

#[derive(Deserialize)]
struct Login {
    login_id: String,
    password: Option<String>,
    otp: Option<String>,
}

#[derive(Deserialize)]
struct OtpRequest {
    login_id: String,
    purpose: EmailOtpPurpose,
}

#[derive(Deserialize)]
struct Registration {
    login_id: String,
    login_id_kind: String,
    password: String,
    otp: String,
}

/// Mounts native account routes with the shared OAuth device verifier and no-store responses.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<OauthNativeLogin, _, _, _>(
        cfg,
        prefix,
        Endpoint,
        Envelope,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
    mount_scoped_resource::<OauthNativeOtp, _, _, _>(cfg, prefix, Endpoint, Envelope, |resource| {
        resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
    });
    mount_scoped_resource::<OauthNativeRegister, _, _, _>(
        cfg,
        prefix,
        Endpoint,
        Envelope,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
}

#[derive(Clone, Copy)]
struct Endpoint;

impl<M> Handle<M> for Endpoint
where
    M: MethodSpec + 'static,
    Authenticated: Handle<M, Error = JsonApiError>,
{
    type Error = JsonApiError;

    /// Rejects absent or revoked devices before reading native account credentials.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: M::Req,
    ) -> Result<M::Resp, Self::Error> {
        let verifier = device_session::verifier(&request)?;
        let handler = WithCredential::new(
            Authenticated {
                verifier: verifier.clone(),
            },
            verifier.into_inner(),
        );
        <WithCredential<Authenticated> as Handle<M>>::handle(&handler, request, path, body).await
    }
}

#[derive(Clone)]
struct Authenticated {
    verifier: web::Data<DeviceSessionVerifier>,
}

impl Authenticated {
    /// Resolves the proof and authority clock for a native account operation.
    fn authority(&self, request: &HttpRequest) -> Result<NativeDeviceAuthority, JsonApiError> {
        let binding = request
            .extensions()
            .get::<DeviceSessionBinding>()
            .copied()
            .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let digest = device_session::session_digest(request)
            .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let (_, clock) = self.verifier.authority();
        Ok(NativeDeviceAuthority {
            binding,
            digest,
            now: clock.now(),
        })
    }
}

impl Handle<OauthNativeLogin> for Authenticated {
    type Error = JsonApiError;

    /// Performs native credential verification and device/session binding on the database worker pool.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: OauthNativeLoginRequest,
    ) -> Result<OauthNativeLoginResponse, Self::Error> {
        let invalid = || JsonApiError::invalid_fields(&[("credentials", "invalid")]);
        let input: Login = serde_json::from_value(body).map_err(|_| invalid())?;
        if input.login_id.trim().is_empty() || input.login_id.len() > 320 {
            return Err(invalid());
        }
        let credential = match (input.password, input.otp) {
            (Some(password), None) if !password.is_empty() && password.len() <= 1024 => {
                NativeCredential::Password(password)
            }
            (None, Some(otp)) if valid_email(input.login_id.trim()) && valid_otp(&otp) => {
                NativeCredential::EmailOtp(otp)
            }
            _ => return Err(invalid()),
        };
        let authority = self.authority(&request)?;
        let (pool, _) = self.verifier.authority();
        let outcome = web::block(move || {
            let mut conn = pool.get()?;
            native_login::login(
                &mut conn,
                authority.binding,
                &authority.digest,
                input.login_id.trim(),
                credential,
                authority.now,
            )
        })
        .await
        .map_err(|_| JsonApiError::new(ErrorCode::ServiceUnavailable))?
        .map_err(|_: RepositoryError| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        match outcome {
            NativeLoginOutcome::Authenticated(user) => {
                Ok(json!({"user_ref": PublicIdKind::EndUser.encode(user.as_u128())}))
            }
            NativeLoginOutcome::Denied(code) => Err(JsonApiError::new(code)),
        }
    }
}

impl Handle<OauthNativeOtp> for Authenticated {
    type Error = JsonApiError;

    /// Requests a purpose-bound email code only after the device proves its native Auth session.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: OauthNativeOtpRequest,
    ) -> Result<OauthNativeOtpResponse, Self::Error> {
        let input: OtpRequest = serde_json::from_value(body)
            .map_err(|_| JsonApiError::invalid_fields(&[("otp", "invalid")]))?;
        if !valid_email(input.login_id.trim()) {
            return Err(JsonApiError::invalid_fields(&[("otp", "invalid")]));
        }
        let authority = self.authority(&request)?;
        let (pool, _) = self.verifier.authority();
        let outcome = web::block(move || {
            let mut conn = pool.get()?;
            native_signup::issue_email_otp(
                &mut conn,
                authority,
                input.login_id.trim(),
                input.purpose,
            )
        })
        .await
        .map_err(|_| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        signup_outcome(outcome)?;
        Ok(json!({"queued": true, "expires_in": native_signup::OTP_LIFETIME_SECONDS}))
    }
}

impl Handle<OauthNativeRegister> for Authenticated {
    type Error = JsonApiError;

    /// Creates the account from a valid OTP and returns the database-assigned username.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: OauthNativeRegisterRequest,
    ) -> Result<OauthNativeRegisterResponse, Self::Error> {
        let input: Registration = serde_json::from_value(body)
            .map_err(|_| JsonApiError::invalid_fields(&[("credentials", "invalid")]))?;
        if input.login_id_kind != "email"
            || !valid_email(input.login_id.trim())
            || !(8..=1024).contains(&input.password.len())
            || !valid_otp(&input.otp)
        {
            return Err(JsonApiError::invalid_fields(&[("credentials", "invalid")]));
        }
        let authority = self.authority(&request)?;
        let (pool, _) = self.verifier.authority();
        let outcome = web::block(move || {
            let mut conn = pool.get()?;
            native_signup::register_email(
                &mut conn,
                authority,
                input.login_id.trim(),
                &input.password,
                &input.otp,
            )
        })
        .await
        .map_err(|_| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        let identity = signup_outcome(outcome)?;
        Ok(json!({"user_ref": identity.user_ref, "username": identity.username}))
    }
}

/// Accepts six ASCII digits, including leading zeroes.
fn valid_otp(otp: &str) -> bool {
    otp.len() == 6 && otp.bytes().all(|byte| byte.is_ascii_digit())
}

/// Maps committed business outcomes without exposing database errors to callers.
fn signup_outcome<T>(outcome: native_signup::SignupResult<T>) -> Result<T, JsonApiError> {
    outcome
        .map_err(|_| JsonApiError::new(ErrorCode::ServiceUnavailable))?
        .map_err(JsonApiError::new)
}

/// Accepts an ASCII mailbox in dot-atom and DNS hostname form for the delivery outbox.
fn valid_email(mailbox: &str) -> bool {
    let Some((local, domain)) = mailbox.split_once('@') else {
        return false;
    };
    mailbox.len() <= 254
        && local.len() <= 64
        && local.split('.').all(|part| {
            !part.is_empty()
                && part.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&byte)
                })
        })
        && domain.contains('.')
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}
