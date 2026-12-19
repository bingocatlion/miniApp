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
    AuthMfaVerifyAdmin, AuthMfaVerifyDev, AuthMfaVerifyTenant, AuthRefreshAdmin, AuthRefreshDev,
    AuthRefreshRequest, AuthRefreshResponse, AuthRefreshTenant, MethodSpec,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    audit::console as audit,
    errors::{ErrorCode, JsonApiError},
    services::auth::{
        console::Audience,
        console_login::{ConsoleLogin, LoginMfaCode},
    },
};

use super::{issuer_host::request_host, Envelope};

/// Registers console credential routes that are authenticated by their own request payloads.
pub fn mount_login(cfg: &mut web::ServiceConfig, service: Arc<ConsoleLogin>) {
    cfg.app_data(web::Data::from(service));
    mount_routes(cfg);
}

/// Registers the credential resources from the catalog, including for offline route inventory.
pub(super) fn mount_routes(cfg: &mut web::ServiceConfig) {
    mount::<AuthLoginDev>(cfg);
    mount::<AuthLoginTenant>(cfg);
    mount::<AuthLoginAdmin>(cfg);
    mount_refresh::<AuthRefreshDev>(cfg);
    mount_refresh::<AuthRefreshTenant>(cfg);
    mount_refresh::<AuthRefreshAdmin>(cfg);
    mount_challenge::<AuthMfaVerifyDev>(cfg);
    mount_challenge::<AuthMfaVerifyTenant>(cfg);
    mount_challenge::<AuthMfaVerifyAdmin>(cfg);
}

/// Mounts an exact refresh resource outside bearer-authenticated scopes.
fn mount_refresh<M>(cfg: &mut web::ServiceConfig)
where
    M: MethodSpec<Req = AuthRefreshRequest, Resp = AuthRefreshResponse> + 'static,
{
    mount_scoped_resource::<M, _, _, _>(cfg, "", Refresh, CredentialEnvelope, |resource| {
        resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
    });
}

/// Routes bearer-free MFA verification to the login challenge flow.
fn mount_challenge<M>(cfg: &mut web::ServiceConfig)
where
    M: MethodSpec<Req = Value, Resp = Value> + 'static,
{
    mount_scoped_resource::<M, _, _, _>(
        cfg,
        "",
        VerifyLoginChallenge,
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
fn mount<M>(cfg: &mut web::ServiceConfig)
where
    M: MethodSpec<Req = AuthLoginRequest, Resp = AuthLoginResponse> + 'static,
{
    mount_scoped_resource::<M, _, _, _>(cfg, "", Login, CredentialEnvelope, |resource| {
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

/// Reads a secret-bearing MFA body after validating the SDK's optional request metadata.
pub(super) fn parse_mfa_body<T: DeserializeOwned>(mut body: Value) -> Result<T, JsonApiError> {
    let invalid = || JsonApiError::invalid_fields(&[("body", "invalid")]);
    let fields = body.as_object_mut().ok_or_else(invalid)?;
    if let Some(value) = fields.remove("request_id") {
        if value
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
            .is_none()
        {
            return Err(invalid());
        }
    }
    serde_json::from_value(body).map_err(|_| invalid())
}

#[derive(Clone, Copy)]
struct Login;

#[derive(Clone, Copy)]
struct Refresh;

#[derive(Clone, Copy)]
struct VerifyLoginChallenge;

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
        let input: VerifyLoginInput = parse_mfa_body(body)?;
        let totp = input.totp.map(Zeroizing::new);
        let recovery = input.recovery_code.map(Zeroizing::new);
        let code = match (totp, recovery) {
            (Some(code), None) => LoginMfaCode::Totp(code),
            (None, Some(code)) => LoginMfaCode::Recovery(code),
            _ => return Err(JsonApiError::invalid_fields(&[("factor", "expected_one")])),
        };
        let (audience, host) = login_surface::<M>(&request);
        let service = login_service(&request)?;
        let grant = audit::scope(
            &request,
            service.verify_challenge(audience, host, input.challenge_id, code),
        )
        .await?;
        serde_json::to_value(grant).map_err(|_| JsonApiError::new(ErrorCode::General))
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
        audit::scope(
            &request,
            login_service(&request)?.sign_in(audience, host, body),
        )
        .await
    }
}

impl<M> Handle<M> for Refresh
where
    M: MethodSpec<Req = AuthRefreshRequest, Resp = AuthRefreshResponse>,
{
    type Error = JsonApiError;

    /// Exchanges the presented refresh credential without requiring a valid access token.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: AuthRefreshRequest,
    ) -> Result<AuthRefreshResponse, Self::Error> {
        let audience =
            Audience::from_path_prefix(M::SURFACE.prefix()).expect("console refresh route");
        let grant = audit::scope(
            &request,
            login_service(&request)?.refresh(audience, Zeroizing::new(body.refresh_token)),
        )
        .await?;
        serde_json::to_value(grant).map_err(|_| JsonApiError::new(ErrorCode::General))
    }
}

/// Retrieves the console login runtime installed by the server composition root.
fn login_service(request: &HttpRequest) -> Result<&ConsoleLogin, JsonApiError> {
    request
        .app_data::<web::Data<ConsoleLogin>>()
        .map(web::Data::get_ref)
        .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))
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
