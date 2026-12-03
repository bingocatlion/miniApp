//! Revocation of the signed actor's current console session.

use actix_web::{web, HttpMessage, HttpRequest};
use mp_contract::{
    server::Handle, AuthLogoutAdmin, AuthLogoutDev, AuthLogoutRequest, AuthLogoutResponse,
    AuthLogoutTenant, MethodSpec, Surface,
};

use crate::{
    errors::{ErrorCode, JsonApiError},
    repository::diesel_impl::console_sessions::PgConsoleSessions,
    services::auth::console::Audience,
};

use super::{console::ConsolePrincipal, mount_method};

/// Mounts logout inside the protected scope for the selected console.
pub(super) fn mount(cfg: &mut web::ServiceConfig, surface: Surface, prefix: &str) {
    match surface {
        Surface::Dev => mount_method::<AuthLogoutDev, _>(cfg, prefix, Logout),
        Surface::Tenant => mount_method::<AuthLogoutTenant, _>(cfg, prefix, Logout),
        Surface::Admin => mount_method::<AuthLogoutAdmin, _>(cfg, prefix, Logout),
        _ => {}
    }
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
        let identity = req
            .extensions()
            .get::<ConsolePrincipal>()
            .and_then(|actor| actor.identity)
            .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        let sessions = req
            .app_data::<web::Data<PgConsoleSessions>>()
            .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        let audience =
            Audience::from_path_prefix(M::SURFACE.prefix()).expect("console logout route");
        sessions
            .logout(audience, identity)
            .await
            .map_err(JsonApiError::new)?;
        Ok(serde_json::json!({}))
    }
}
