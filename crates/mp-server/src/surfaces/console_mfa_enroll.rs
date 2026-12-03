//! Console MFA enrollment entry.

use actix_web::{
    http::header::CACHE_CONTROL, middleware::DefaultHeaders, web, HttpMessage, HttpRequest,
};
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    AuthMfaDisableAdmin, AuthMfaDisableDev, AuthMfaDisableTenant, AuthMfaEnrollAdmin,
    AuthMfaEnrollDev, AuthMfaEnrollTenant, AuthMfaVerifyAdmin, AuthMfaVerifyDev,
    AuthMfaVerifyTenant, MethodSpec, Surface,
};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    audit::console as audit,
    errors::{ErrorCode, JsonApiError},
    services::auth::console::{Audience, ConsoleIdentity},
};

pub use crate::services::auth::console_mfa_enrollment::ConsoleMfaEnrollment;

use super::{console::ConsolePrincipal, console_login::CredentialEnvelope};

/// Registers MFA operations inside the protected scope of each console surface.
pub(super) fn mount(cfg: &mut web::ServiceConfig, surface: Surface, prefix: &str) {
    match surface {
        Surface::Dev => {
            mount_secret::<AuthMfaEnrollDev, _>(cfg, prefix, Enroll);
            mount_secret::<AuthMfaVerifyDev, _>(cfg, prefix, Verify);
            mount_secret::<AuthMfaDisableDev, _>(cfg, prefix, Disable);
        }
        Surface::Tenant => {
            mount_secret::<AuthMfaEnrollTenant, _>(cfg, prefix, Enroll);
            mount_secret::<AuthMfaVerifyTenant, _>(cfg, prefix, Verify);
            mount_secret::<AuthMfaDisableTenant, _>(cfg, prefix, Disable);
        }
        Surface::Admin => {
            mount_secret::<AuthMfaEnrollAdmin, _>(cfg, prefix, Enroll);
            mount_secret::<AuthMfaVerifyAdmin, _>(cfg, prefix, Verify);
            mount_secret::<AuthMfaDisableAdmin, _>(cfg, prefix, Disable);
        }
        _ => {}
    }
}

/// Sets a no-store policy on enrollment responses that carry authenticator material.
fn mount_secret<M, H>(cfg: &mut web::ServiceConfig, prefix: &str, handler: H)
where
    M: MethodSpec<Req = Value, Resp = Value> + 'static,
    H: Handle<M>,
{
    mount_scoped_resource::<M, _, _, _>(cfg, prefix, handler, CredentialEnvelope, |resource| {
        resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
    });
}

#[derive(Clone, Copy)]
struct Enroll;

impl<M> Handle<M> for Enroll
where
    M: MethodSpec<Req = Value, Resp = Value>,
{
    type Error = JsonApiError;

    /// Begins enrollment for the signed actor regardless of the operator's tenant routing header.
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        body: Value,
    ) -> Result<Value, JsonApiError> {
        if !body.as_object().is_some_and(|object| object.is_empty()) {
            return Err(JsonApiError::invalid_fields(&[("body", "invalid")]));
        }
        let (runtime, audience, identity) = mfa_context::<M>(&req)?;
        let setup = audit::scope(&req, runtime.begin(audience, identity))
            .await
            .map_err(JsonApiError::new)?;
        serde_json::to_value(setup).map_err(|_| JsonApiError::new(ErrorCode::General))
    }
}

#[derive(Clone, Copy)]
struct Verify;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyEnrollment {
    challenge_id: Uuid,
    totp: String,
}

impl<M> Handle<M> for Verify
where
    M: MethodSpec<Req = Value, Resp = Value>,
{
    type Error = JsonApiError;

    /// Confirms the challenge bound to the signed actor's current session.
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        body: Value,
    ) -> Result<Value, JsonApiError> {
        let (runtime, audience, identity) = mfa_context::<M>(&req)?;
        let input: VerifyEnrollment = serde_json::from_value(body)
            .map_err(|_| JsonApiError::invalid_fields(&[("body", "invalid")]))?;
        let code = Zeroizing::new(input.totp);
        let confirmed = audit::scope(
            &req,
            runtime.confirm(audience, identity, input.challenge_id, code.as_str()),
        )
        .await
        .map_err(JsonApiError::new)?;
        serde_json::to_value(confirmed).map_err(|_| JsonApiError::new(ErrorCode::General))
    }
}

#[derive(Clone, Copy)]
struct Disable;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DisableMfa {
    password: String,
    totp: String,
}

impl<M> Handle<M> for Disable
where
    M: MethodSpec<Req = Value, Resp = Value>,
{
    type Error = JsonApiError;

    /// Removes the authenticated actor's MFA after verifying both current credentials.
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        body: Value,
    ) -> Result<Value, JsonApiError> {
        let (runtime, audience, identity) = mfa_context::<M>(&req)?;
        let input: DisableMfa = serde_json::from_value(body)
            .map_err(|_| JsonApiError::invalid_fields(&[("body", "invalid")]))?;
        let password = Zeroizing::new(input.password);
        let code = Zeroizing::new(input.totp);
        let updated = audit::scope(
            &req,
            runtime.disable(audience, identity, password, code.as_str()),
        )
        .await
        .map_err(JsonApiError::new)?;
        serde_json::to_value(updated).map_err(|_| JsonApiError::new(ErrorCode::General))
    }
}

/// Resolves the authenticated actor and configured dependencies for the mounted console method.
fn mfa_context<M: MethodSpec>(
    req: &HttpRequest,
) -> Result<(&ConsoleMfaEnrollment, Audience, ConsoleIdentity), JsonApiError> {
    let identity = req
        .extensions()
        .get::<ConsolePrincipal>()
        .and_then(|p| p.identity)
        .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
    let runtime = req
        .app_data::<web::Data<ConsoleMfaEnrollment>>()
        .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
    let audience = Audience::from_path_prefix(M::SURFACE.prefix())
        .expect("MFA is mounted only on console surfaces");
    Ok((runtime.get_ref(), audience, identity))
}
