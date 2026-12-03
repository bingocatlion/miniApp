//! The three public password login endpoints.

use std::sync::Arc;

use actix_web::{
    guard,
    http::header::{AUTHORIZATION, CACHE_CONTROL},
    middleware::DefaultHeaders,
    web, HttpRequest, HttpResponse, ResponseError,
};
use mp_contract::{
    server::{mount_scoped_resource, Handle, Wrap},
    AuthLoginAdmin, AuthLoginDev, AuthLoginRequest, AuthLoginResponse, AuthLoginTenant,
    AuthMfaVerifyAdmin, AuthMfaVerifyDev, AuthMfaVerifyTenant, MethodSpec,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    errors::JsonApiError,
    services::auth::{
        console::Audience,
        console_login::{ConsoleLogin, LoginMfaCode},
    },
};

use super::{issuer_host::request_host, Envelope};

/// Registers pre-authentication routes when a login service and its policy are available.
pub fn mount_login(cfg: &mut web::ServiceConfig, service: Arc<ConsoleLogin>) {
    mount::<AuthLoginDev>(cfg, service.clone());
    mount::<AuthLoginTenant>(cfg, service.clone());
    mount::<AuthLoginAdmin>(cfg, service.clone());
    mount_challenge::<AuthMfaVerifyDev>(cfg, service.clone());
    mount_challenge::<AuthMfaVerifyTenant>(cfg, service.clone());
    mount_challenge::<AuthMfaVerifyAdmin>(cfg, service);
}

/// Routes bearer-free MFA verification to the login challenge flow.
fn mount_challenge<M>(cfg: &mut web::ServiceConfig, service: Arc<ConsoleLogin>)
where
    M: MethodSpec<Req = Value, Resp = Value> + 'static,
{
    mount_scoped_resource::<M, _, _, _>(
        cfg,
        "",
        VerifyLoginChallenge(service),
        CredentialEnvelope,
        |resource| {
            resource
                .guard(guard::fn_guard(|ctx| {
                    !ctx.head().headers().contains_key(AUTHORIZATION)
                }))
                .wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
        },
    );
}

/// Mounts an exact POST path before the protected console scope.
fn mount<M>(cfg: &mut web::ServiceConfig, service: Arc<ConsoleLogin>)
where
    M: MethodSpec<Req = AuthLoginRequest, Resp = AuthLoginResponse> + 'static,
{
    mount_scoped_resource::<M, _, _, _>(cfg, "", Login(service), CredentialEnvelope, |resource| {
        resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
    });
}

/// Keeps credential payloads out of malformed-request diagnostics.
#[derive(Clone, Copy)]
pub(super) struct CredentialEnvelope;

impl Wrap for CredentialEnvelope {
    fn wrap<T: Serialize>(&self, value: T) -> HttpResponse {
        Envelope.wrap(value)
    }

    fn invalid_input(&self, _reason: String) -> HttpResponse {
        JsonApiError::invalid_fields(&[("body", "invalid")]).error_response()
    }
}

#[derive(Clone)]
struct Login(Arc<ConsoleLogin>);

#[derive(Clone)]
struct VerifyLoginChallenge(Arc<ConsoleLogin>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyLoginInput {
    challenge_id: Uuid,
    totp: Option<String>,
    recovery_code: Option<String>,
}

impl<M> Handle<M> for VerifyLoginChallenge
where
    M: MethodSpec<Req = Value, Resp = Value>,
{
    type Error = JsonApiError;

    /// Completes the primary login challenge for the console audience selected by the route.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: Value,
    ) -> Result<Value, JsonApiError> {
        let input: VerifyLoginInput = serde_json::from_value(body)
            .map_err(|_| JsonApiError::invalid_fields(&[("body", "invalid")]))?;
        let totp = input.totp.map(Zeroizing::new);
        let recovery = input.recovery_code.map(Zeroizing::new);
        let code = match (totp, recovery) {
            (Some(code), None) => LoginMfaCode::Totp(code),
            (None, Some(code)) => LoginMfaCode::Recovery(code),
            _ => return Err(JsonApiError::invalid_fields(&[("factor", "expected_one")])),
        };
        let (audience, host) = login_surface::<M>(&request);
        let grant = self
            .0
            .verify_challenge(audience, host, input.challenge_id, code)
            .await?;
        serde_json::to_value(grant)
            .map_err(|_| JsonApiError::new(crate::errors::ErrorCode::General))
    }
}

impl<M> Handle<M> for Login
where
    M: MethodSpec<Req = AuthLoginRequest, Resp = AuthLoginResponse>,
{
    type Error = JsonApiError;

    /// Handles the mounted sign-in request.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: AuthLoginRequest,
    ) -> Result<AuthLoginResponse, Self::Error> {
        let (audience, host) = login_surface::<M>(&request);
        self.0.sign_in(audience, host, body).await
    }
}

/// Resolves the audience and the tenant console host for pre-authentication routes.
fn login_surface<M: MethodSpec>(request: &HttpRequest) -> (Audience, Option<String>) {
    let audience = Audience::from_path_prefix(M::SURFACE.prefix()).expect("console login route");
    let host = if audience == Audience::Tenant {
        request_host(request)
    } else {
        None
    };
    (audience, host)
}
