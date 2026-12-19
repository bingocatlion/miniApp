//! Console account and session operations for the signed actor.

use actix_web::{
    http::header::CACHE_CONTROL, middleware::DefaultHeaders, web, HttpMessage, HttpRequest,
};
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    AuthLogoutAdmin, AuthLogoutDev, AuthLogoutRequest, AuthLogoutResponse, AuthLogoutTenant,
    AuthPasswordChangeAdmin, AuthPasswordChangeDev, AuthPasswordChangeRequest,
    AuthPasswordChangeResponse, AuthPasswordChangeTenant, MethodSpec, Surface,
};
use zeroize::Zeroizing;

use crate::{
    audit::console as audit,
    errors::{ErrorCode, JsonApiError},
    repository::diesel_impl::console_sessions::PgConsoleSessions,
    services::auth::console::{Audience, ConsoleIdentity},
};

use super::{console::ConsolePrincipal, console_login::CredentialEnvelope, mount_method};

const MIN_PASSWORD_CHARS: usize = 6;

/// Mounts authenticated account operations for the selected console.
pub(super) fn mount(cfg: &mut web::ServiceConfig, surface: Surface, prefix: &str) {
    match surface {
        Surface::Dev => {
            mount_method::<AuthLogoutDev, _>(cfg, prefix, Logout);
            mount_password_change::<AuthPasswordChangeDev>(cfg, prefix);
        }
        Surface::Tenant => {
            mount_method::<AuthLogoutTenant, _>(cfg, prefix, Logout);
            mount_password_change::<AuthPasswordChangeTenant>(cfg, prefix);
        }
        Surface::Admin => {
            mount_method::<AuthLogoutAdmin, _>(cfg, prefix, Logout);
            mount_password_change::<AuthPasswordChangeAdmin>(cfg, prefix);
        }
        _ => {}
    }
}

/// Prevents secret exposure in malformed request diagnostics or cached authentication responses.
fn mount_password_change<M>(cfg: &mut web::ServiceConfig, prefix: &str)
where
    M: MethodSpec<Req = AuthPasswordChangeRequest, Resp = AuthPasswordChangeResponse> + 'static,
{
    mount_scoped_resource::<M, _, _, _>(
        cfg,
        prefix,
        ChangePassword,
        CredentialEnvelope,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
}

#[derive(Clone, Copy)]
struct Logout;

impl<M> Handle<M> for Logout
where
    M: MethodSpec<Req = AuthLogoutRequest, Resp = AuthLogoutResponse>,
{
    type Error = JsonApiError;

    /// Revokes the signed session regardless of any tenant selected for console routing.
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        _body: AuthLogoutRequest,
    ) -> Result<AuthLogoutResponse, JsonApiError> {
        let (sessions, audience, identity) = account_context::<M>(&req)?;
        audit::scope(&req, sessions.logout(audience, identity))
            .await
            .map_err(JsonApiError::new)?;
        Ok(serde_json::json!({}))
    }
}

#[derive(Clone, Copy)]
struct ChangePassword;

impl<M> Handle<M> for ChangePassword
where
    M: MethodSpec<Req = AuthPasswordChangeRequest, Resp = AuthPasswordChangeResponse>,
{
    type Error = JsonApiError;

    /// Replaces the actor's password after validating the current credential.
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        body: AuthPasswordChangeRequest,
    ) -> Result<AuthPasswordChangeResponse, JsonApiError> {
        let old = Zeroizing::new(body.old);
        let new = Zeroizing::new(body.new);
        if new.chars().take(MIN_PASSWORD_CHARS).count() < MIN_PASSWORD_CHARS {
            return Err(JsonApiError::invalid_fields(&[("new", "too_short")]));
        }
        let (sessions, audience, identity) = account_context::<M>(&req)?;
        sessions
            .change_password(audience, identity, old, new)
            .await
            .map_err(JsonApiError::new)?;
        Ok(serde_json::json!({}))
    }
}

/// Uses the signed actor for account changes even if an operator is routing to a different tenant.
fn account_context<M: MethodSpec>(
    req: &HttpRequest,
) -> Result<(&PgConsoleSessions, Audience, ConsoleIdentity), JsonApiError> {
    let identity = req
        .extensions()
        .get::<ConsolePrincipal>()
        .and_then(|actor| actor.identity)
        .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
    let sessions = req
        .app_data::<web::Data<PgConsoleSessions>>()
        .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
    let audience = Audience::from_path_prefix(M::SURFACE.prefix()).expect("console account route");
    Ok((sessions.get_ref(), audience, identity))
}
