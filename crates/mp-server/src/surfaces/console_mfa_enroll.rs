//! Console MFA enrollment entry.

use actix_web::{
    http::header::CACHE_CONTROL, middleware::DefaultHeaders, web, HttpMessage, HttpRequest,
};
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    AuthMfaEnrollAdmin, AuthMfaEnrollDev, AuthMfaEnrollTenant, MethodSpec, Surface,
};
use serde_json::Value;

use crate::{
    errors::{ErrorCode, JsonApiError},
    services::auth::console::Audience,
};

pub use crate::services::auth::console_mfa_enrollment::ConsoleMfaEnrollment;

use super::{console::ConsolePrincipal, Envelope};

/// Registers self-enrollment inside the protected scope of each console surface.
pub(super) fn mount(cfg: &mut web::ServiceConfig, surface: Surface, prefix: &str) {
    match surface {
        Surface::Dev => mount_enroll::<AuthMfaEnrollDev>(cfg, prefix),
        Surface::Tenant => mount_enroll::<AuthMfaEnrollTenant>(cfg, prefix),
        Surface::Admin => mount_enroll::<AuthMfaEnrollAdmin>(cfg, prefix),
        _ => {}
    }
}

/// Sets a no-store policy on enrollment responses that carry authenticator material.
fn mount_enroll<M>(cfg: &mut web::ServiceConfig, prefix: &str)
where
    M: MethodSpec<Req = Value, Resp = Value> + 'static,
{
    mount_scoped_resource::<M, _, _, _>(cfg, prefix, Enroll, Envelope, |resource| {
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
        let identity = req
            .extensions()
            .get::<ConsolePrincipal>()
            .and_then(|p| p.identity)
            .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        let runtime = req
            .app_data::<web::Data<ConsoleMfaEnrollment>>()
            .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        let audience = Audience::from_path_prefix(M::SURFACE.prefix())
            .expect("MFA enrollment is mounted only on console surfaces");
        let setup = runtime
            .begin(audience, identity)
            .await
            .map_err(JsonApiError::new)?;
        serde_json::to_value(setup).map_err(|_| JsonApiError::new(ErrorCode::General))
    }
}
