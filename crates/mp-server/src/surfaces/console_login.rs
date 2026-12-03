//! The three public password login endpoints.

use std::sync::Arc;

use actix_web::{
    http::header::CACHE_CONTROL, middleware::DefaultHeaders, web, HttpRequest, HttpResponse,
    ResponseError,
};
use mp_contract::{
    server::{mount_scoped_resource, Handle, Wrap},
    AuthLoginAdmin, AuthLoginDev, AuthLoginRequest, AuthLoginResponse, AuthLoginTenant, MethodSpec,
};
use serde::Serialize;

use crate::{
    errors::JsonApiError,
    services::auth::{console::Audience, console_login::ConsoleLogin},
};

use super::{issuer_host::request_host, Envelope};

/// Registers pre-authentication routes when a login service and its policy are available.
pub fn mount_login(cfg: &mut web::ServiceConfig, service: Arc<ConsoleLogin>) {
    mount::<AuthLoginDev>(cfg, service.clone());
    mount::<AuthLoginTenant>(cfg, service.clone());
    mount::<AuthLoginAdmin>(cfg, service);
}

/// Mounts an exact POST path before the protected console scope.
fn mount<M>(cfg: &mut web::ServiceConfig, service: Arc<ConsoleLogin>)
where
    M: MethodSpec<Req = AuthLoginRequest, Resp = AuthLoginResponse> + 'static,
{
    mount_scoped_resource::<M, _, _, _>(cfg, "", Login(service), LoginEnvelope, |resource| {
        resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
    });
}

/// Keeps credential payloads out of malformed-request diagnostics.
#[derive(Clone, Copy)]
struct LoginEnvelope;

impl Wrap for LoginEnvelope {
    fn wrap<T: Serialize>(&self, value: T) -> HttpResponse {
        Envelope.wrap(value)
    }

    fn invalid_input(&self, _reason: String) -> HttpResponse {
        JsonApiError::invalid_fields(&[("body", "invalid")]).error_response()
    }
}

#[derive(Clone)]
struct Login(Arc<ConsoleLogin>);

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
        let audience =
            Audience::from_path_prefix(M::SURFACE.prefix()).expect("console login route");
        let host = if audience == Audience::Tenant {
            request_host(&request)
        } else {
            None
        };
        self.0.sign_in(audience, host, body).await
    }
}
