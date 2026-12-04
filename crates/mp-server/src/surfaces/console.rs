//! Console surfaces `/api/v1/{dev,tenant,admin}` (`services/mp-server.md` §5, `http-surface` spec
//! 「控制台面中间件执行顺序」).
//!
//! Execution order inside the scope, after the app-level Cors → TracingLogger → HttpObservability →
//! RequestId → IP rate limit → I18n: [`ConsoleAuth`] (aud by prefix) → [`ConsoleTenant`] (tenant
//! status, `X-Tenant-Id` on admin only) → [`super::idempotent::Idempotency`] (f2 task 9.2; TenantRateLimit
//! joins in group 12) → Casbin.
//!
//! Casbin runs as [`Guarded`], a decorator around the method handler: actix scope middleware runs
//! before route matching, so only the handler side knows the mounted method id that is the Casbin
//! `obj` (`services/mp-identity.md` §5). It is still the last check before the handler.
//!
//! Token verification, tenant lookup and policy evaluation are traits; f3 supplies the real JWT
//! verifier and policy seeds, tests use doubles.

use crate::errors::{ErrorCode, JsonApiError};
use crate::middleware::auth::AuthenticatedUser;
use crate::middleware::i18n::refine_locale;
use crate::middleware::tenant::{tenant_status, TenantContext, SYSTEM_ADMIN_TENANT_ID};
use crate::services::auth::console::{Audience, ConsoleIdentity, ConsoleJwt, ConsoleSessionAccess};
use actix_web::{
    body::EitherBody,
    dev::{Service, ServiceRequest, ServiceResponse, Transform},
    http::{header::AUTHORIZATION, Method},
    Error, HttpMessage, HttpRequest,
};
use futures_util::future::LocalBoxFuture;
use mp_contract::server::Handle;
use mp_contract::{
    AuthLogoutDev, AuthMfaDisableDev, AuthMfaEnrollDev, AuthMfaVerifyDev, AuthUserInfoDev,
    MethodSpec, Surface,
};
use mp_kernel::ids::PublicIdKind;
use std::future::{ready, Ready};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use uuid::Uuid;

/// Casbin `act` for every method (the method id already names the action).
pub const CASBIN_ACT: &str = "call";
/// Casbin domain of platform roles in the system tenant.
pub const PLATFORM_DOMAIN: &str = "*";

static CASBIN_DECISIONS: AtomicU64 = AtomicU64::new(0);

/// Number of Casbin decisions taken by [`Guarded`] in this process (exported as a metric).
pub fn casbin_decisions() -> u64 {
    CASBIN_DECISIONS.load(Ordering::Relaxed)
}

/// Expected JWT `aud` of a console surface; `None` for other surfaces.
pub fn expected_aud(surface: Surface) -> Option<&'static str> {
    Audience::from_path_prefix(surface.prefix()).map(Audience::as_str)
}

/// Identity a console token resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsolePrincipal {
    pub user_id: i64,
    pub tenant_id: Uuid,
    /// `aud` claim of the token.
    pub aud: String,
    /// `users.locale`, used to refine the response language.
    pub locale: Option<String>,
    /// The credential may only be used for MFA and essential account routes.
    pub mfa_restricted: bool,
    /// Signed session claims for handlers that operate on the current session.
    pub identity: Option<ConsoleIdentity>,
}

/// Verifies a console bearer token (signature, expiry, session); f3 implements it per aud.
pub trait ConsoleTokenVerifier: Send + Sync + 'static {
    /// `Err` carries the error code to return (1101 expired, 1102 invalid, 1003 unavailable).
    fn verify(
        &self,
        audience: Audience,
        token: &str,
    ) -> LocalBoxFuture<'static, Result<ConsolePrincipal, ErrorCode>>;
}

/// Resolves an active session and its current access policy for a verified console JWT.
pub trait ConsoleSessionLookup: Send + Sync + 'static {
    /// Checks the session, account and tenant together under the verified audience.
    fn require_active(
        &self,
        audience: Audience,
        identity: &ConsoleIdentity,
    ) -> LocalBoxFuture<'static, Result<ConsoleSessionAccess, ErrorCode>>;
}

#[cfg(feature = "diesel-backend")]
impl ConsoleSessionLookup for crate::repository::diesel_impl::console_sessions::PgConsoleSessions {
    fn require_active(
        &self,
        audience: Audience,
        identity: &ConsoleIdentity,
    ) -> LocalBoxFuture<'static, Result<ConsoleSessionAccess, ErrorCode>> {
        let directory = self.clone();
        let identity = *identity;
        Box::pin(async move { directory.active_access(audience, &identity).await })
    }
}

/// Authenticates console JWTs against an authoritative session directory.
pub struct JwtConsoleTokens {
    jwt: Arc<ConsoleJwt>,
    sessions: Arc<dyn ConsoleSessionLookup>,
}

impl JwtConsoleTokens {
    /// Pairs the JWT codec with a session authority.
    pub fn new(jwt: impl Into<Arc<ConsoleJwt>>, sessions: Arc<dyn ConsoleSessionLookup>) -> Self {
        Self {
            jwt: jwt.into(),
            sessions,
        }
    }
}

impl ConsoleTokenVerifier for JwtConsoleTokens {
    /// Verifies the expected audience before consulting the session authority.
    fn verify(
        &self,
        audience: Audience,
        token: &str,
    ) -> LocalBoxFuture<'static, Result<ConsolePrincipal, ErrorCode>> {
        let identity = self.jwt.validate_access(audience, token);
        let sessions = self.sessions.clone();
        Box::pin(async move {
            let identity = identity?;
            let access = sessions.require_active(audience, &identity).await?;
            Ok(ConsolePrincipal {
                user_id: identity.user_id,
                tenant_id: identity.tenant_id,
                aud: audience.as_str().into(),
                locale: access.locale,
                mfa_restricted: access.mfa_restricted
                    || (audience == Audience::Ops && !identity.mfa),
                identity: Some(identity),
            })
        })
    }
}

/// Tenant facts the console chain needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantInfo {
    pub tenant_id: Uuid,
    /// `tenants.state`: `pending`, `active`, `suspended` or `tombstoned`.
    pub status: String,
    pub default_locale: Option<String>,
    /// Requests allowed per rolling minute by the tenant's assigned plan.
    pub rate_limit_rpm: u32,
}

/// Looks tenants up by id (`TenantService` in production).
pub trait TenantDirectory: Send + Sync + 'static {
    /// `Err(TenantNotFound)` when absent; other codes pass through.
    fn lookup(&self, tenant_id: Uuid) -> LocalBoxFuture<'static, Result<TenantInfo, ErrorCode>>;
}

/// Evaluates Casbin `(sub, dom, obj, act)`.
pub trait PermissionChecker: Send + Sync + 'static {
    fn allowed(
        &self,
        sub: String,
        dom: String,
        obj: &'static str,
        act: &'static str,
    ) -> LocalBoxFuture<'static, Result<bool, ErrorCode>>;
}

impl PermissionChecker for Arc<tokio::sync::RwLock<casbin::Enforcer>> {
    fn allowed(
        &self,
        sub: String,
        dom: String,
        obj: &'static str,
        act: &'static str,
    ) -> LocalBoxFuture<'static, Result<bool, ErrorCode>> {
        use casbin::CoreApi;
        let enforcer = self.clone();
        Box::pin(async move {
            enforcer
                .read()
                .await
                .enforce((&sub, &dom, obj, act))
                .map_err(|e| {
                    tracing::error!(error = %e, "casbin enforce failed");
                    ErrorCode::ServiceUnavailable
                })
        })
    }
}

/// Collaborators of the console chain.
#[derive(Clone)]
pub struct ConsoleDeps {
    pub verifier: Arc<dyn ConsoleTokenVerifier>,
    pub tenants: Arc<dyn TenantDirectory>,
    pub permissions: Arc<dyn PermissionChecker>,
}

/// Verifier used until f3 wires the console JWT verifier: every token is rejected with 1102.
pub struct RejectAllTokens;

impl ConsoleTokenVerifier for RejectAllTokens {
    fn verify(
        &self,
        _audience: Audience,
        _token: &str,
    ) -> LocalBoxFuture<'static, Result<ConsolePrincipal, ErrorCode>> {
        Box::pin(ready(Err(ErrorCode::TokenInvalid)))
    }
}

/// Tenant directory with no backend: every lookup is 1003.
pub struct NoTenantDirectory;

impl TenantDirectory for NoTenantDirectory {
    fn lookup(&self, _tenant_id: Uuid) -> LocalBoxFuture<'static, Result<TenantInfo, ErrorCode>> {
        Box::pin(ready(Err(ErrorCode::ServiceUnavailable)))
    }
}

/// Permission checker that denies everything.
pub struct DenyAll;

impl PermissionChecker for DenyAll {
    fn allowed(
        &self,
        _sub: String,
        _dom: String,
        _obj: &'static str,
        _act: &'static str,
    ) -> LocalBoxFuture<'static, Result<bool, ErrorCode>> {
        Box::pin(ready(Ok(false)))
    }
}

fn system_tenant() -> Uuid {
    Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid system tenant id")
}

/// Allows system operators to inspect and adjudicate tenant approvals during a suspension.
fn allows_suspended_target(req: &ServiceRequest, code: ErrorCode) -> bool {
    cfg!(all(feature = "diesel-backend", feature = "redis-cache"))
        && code == ErrorCode::TenantSuspended
        && match *req.method() {
            Method::POST => super::idempotent::matches_tenant_approval_write(req.path()),
            Method::GET => {
                req.path().strip_prefix(Surface::Admin.prefix())
                    == Some(mp_contract::AdminApprovalsList::PATH)
            }
            _ => false,
        }
}

/// Short-circuits with the error envelope (rendered inside the request context, so it carries
/// the request id and the negotiated language).
fn reject<B>(
    req: ServiceRequest,
    code: ErrorCode,
) -> Result<ServiceResponse<EitherBody<B>>, Error> {
    use actix_web::ResponseError;
    tracing::debug!(code = code.code(), path = %req.path(), "console chain rejected request");
    let response = JsonApiError::new(code).error_response();
    Ok(req.into_response(response).map_into_right_body())
}

// ---------------------------------------------------------------------------------------------
// Auth
// ---------------------------------------------------------------------------------------------

/// Bearer token → [`ConsolePrincipal`]; the token's `aud` must match the surface (else 1102).
pub struct ConsoleAuth {
    audience: Audience,
    prefix: &'static str,
    verifier: Arc<dyn ConsoleTokenVerifier>,
}

impl ConsoleAuth {
    pub fn new(surface: Surface, verifier: Arc<dyn ConsoleTokenVerifier>) -> Self {
        let audience = Audience::from_path_prefix(surface.prefix())
            .expect("console authentication requires a console surface");
        Self {
            audience,
            prefix: surface.prefix(),
            verifier,
        }
    }
}

impl<S, B> Transform<S, ServiceRequest> for ConsoleAuth
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Transform = ConsoleAuthService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, ()>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(ConsoleAuthService {
            service: Rc::new(service),
            audience: self.audience,
            prefix: self.prefix,
            verifier: self.verifier.clone(),
        }))
    }
}

pub struct ConsoleAuthService<S> {
    service: Rc<S>,
    audience: Audience,
    prefix: &'static str,
    verifier: Arc<dyn ConsoleTokenVerifier>,
}

impl<S, B> Service<ServiceRequest> for ConsoleAuthService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    actix_web::dev::forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        let token = req
            .headers()
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|h| h.strip_prefix("Bearer "))
            .map(str::to_owned);
        let service = self.service.clone();
        let verifier = self.verifier.clone();
        let audience = self.audience;
        let prefix = self.prefix;
        Box::pin(async move {
            let Some(token) = token else {
                return reject(req, ErrorCode::TokenInvalid);
            };
            let principal = match verifier.verify(audience, &token).await {
                Ok(p) => p,
                Err(code) => return reject(req, code),
            };
            if principal.aud != audience.as_str() {
                tracing::debug!(expected = audience.as_str(), got = %principal.aud, "aud mismatch");
                return reject(req, ErrorCode::TokenInvalid);
            }
            refine_locale(&req, principal.locale.as_deref(), None);
            if principal.mfa_restricted && !allowed_during_mfa(&req, prefix) {
                return reject(req, ErrorCode::PermissionDenied);
            }
            req.extensions_mut().insert(AuthenticatedUser {
                user_id: principal.user_id,
                tenant_id: principal.tenant_id,
            });
            req.extensions_mut().insert(principal);
            Ok(service.call(req).await?.map_into_left_body())
        })
    }
}

/// Matches the shared console MFA and account routes at their exact method and path.
fn allowed_during_mfa(req: &ServiceRequest, prefix: &str) -> bool {
    let Some(path) = req.path().strip_prefix(prefix) else {
        return false;
    };
    match *req.method() {
        Method::GET => path == AuthUserInfoDev::PATH,
        Method::POST => [
            AuthMfaEnrollDev::PATH,
            AuthMfaVerifyDev::PATH,
            AuthMfaDisableDev::PATH,
            AuthLogoutDev::PATH,
        ]
        .contains(&path),
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------------
// Tenant isolation
// ---------------------------------------------------------------------------------------------

/// Resolves [`TenantContext`] for the principal. Non-active tenants are refused (1300 / 1301 /
/// 1303). On the admin surface a system-tenant operator may target a tenant with `X-Tenant-Id`;
/// the header is ignored on every other surface.
pub struct ConsoleTenant {
    surface: Surface,
    tenants: Arc<dyn TenantDirectory>,
}

impl ConsoleTenant {
    pub fn new(surface: Surface, tenants: Arc<dyn TenantDirectory>) -> Self {
        Self { surface, tenants }
    }
}

impl<S, B> Transform<S, ServiceRequest> for ConsoleTenant
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Transform = ConsoleTenantService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, ()>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(ConsoleTenantService {
            service: Rc::new(service),
            admin: self.surface == Surface::Admin,
            tenants: self.tenants.clone(),
        }))
    }
}

pub struct ConsoleTenantService<S> {
    service: Rc<S>,
    admin: bool,
    tenants: Arc<dyn TenantDirectory>,
}

impl<S, B> Service<ServiceRequest> for ConsoleTenantService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    actix_web::dev::forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        let user = req.extensions().get::<AuthenticatedUser>().cloned();
        let service = self.service.clone();
        let tenants = self.tenants.clone();
        let admin = self.admin;
        Box::pin(async move {
            let Some(user) = user else {
                return reject(req, ErrorCode::TokenInvalid);
            };
            let is_system = user.tenant_id == system_tenant();
            let tenant_id = match (admin && is_system, req.headers().get("X-Tenant-Id")) {
                (true, Some(header)) => {
                    let target = header.to_str().ok().map(str::trim).and_then(|value| {
                        PublicIdKind::Tenant
                            .decode(value)
                            .map(Uuid::from_u128)
                            .or_else(|| Uuid::parse_str(value).ok())
                    });
                    let Some(target) = target else {
                        return reject(req, ErrorCode::InvalidParams);
                    };
                    target
                }
                _ => user.tenant_id,
            };
            let (ctx, rate_limit_rpm) = if is_system && tenant_id == user.tenant_id {
                (
                    TenantContext {
                        tenant_id,
                        tenant_domain: "system".into(),
                        tenant_status: tenant_status::ACTIVE.into(),
                        is_system_admin: true,
                    },
                    600,
                )
            } else {
                let info = match tenants.lookup(tenant_id).await {
                    Ok(info) => info,
                    Err(code) => return reject(req, code),
                };
                if let Some(code) = crate::surfaces::tenancy::status_refusal(
                    &info.status,
                    crate::surfaces::tenancy::TenantCheckSurface::Console,
                ) {
                    if !(admin && is_system && allows_suspended_target(&req, code)) {
                        return reject(req, code);
                    }
                }
                let principal_locale = req
                    .extensions()
                    .get::<ConsolePrincipal>()
                    .and_then(|p| p.locale.clone());
                refine_locale(
                    &req,
                    principal_locale.as_deref(),
                    info.default_locale.as_deref(),
                );
                let rpm = info.rate_limit_rpm;
                (
                    TenantContext {
                        tenant_id,
                        tenant_domain: tenant_id.to_string(),
                        tenant_status: info.status,
                        is_system_admin: is_system,
                    },
                    rpm,
                )
            };
            req.extensions_mut().insert(ctx);
            req.extensions_mut()
                .insert(crate::middleware::TenantRateLimitQuota {
                    tenant_id,
                    requests_per_minute: rate_limit_rpm,
                });
            Ok(service.call(req).await?.map_into_left_body())
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Casbin
// ---------------------------------------------------------------------------------------------

/// Casbin request for the current principal: `sub = u:{id}`, `dom` = tenant UUID, or `*` for
/// system-tenant operators.
pub fn casbin_subject(req: &HttpRequest) -> Option<(String, String)> {
    let ext = req.extensions();
    let user = ext.get::<AuthenticatedUser>()?;
    let ctx = ext.get::<TenantContext>()?;
    let dom = if ctx.is_system_admin {
        PLATFORM_DOMAIN.to_string()
    } else {
        ctx.tenant_id.to_string()
    };
    Some((format!("u:{}", user.user_id), dom))
}

/// Handler decorator enforcing Casbin with `obj` = the mounted method id.
#[derive(Clone)]
pub struct Guarded<H> {
    inner: H,
    permissions: Arc<dyn PermissionChecker>,
}

impl<H> Guarded<H> {
    pub fn new(inner: H, permissions: Arc<dyn PermissionChecker>) -> Self {
        Self { inner, permissions }
    }
}

impl<M, H> Handle<M> for Guarded<H>
where
    M: MethodSpec + 'static,
    H: Handle<M, Error = JsonApiError>,
{
    type Error = JsonApiError;

    async fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        body: M::Req,
    ) -> Result<M::Resp, JsonApiError> {
        let (sub, dom) =
            casbin_subject(&req).ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        CASBIN_DECISIONS.fetch_add(1, Ordering::Relaxed);
        let allowed = self
            .permissions
            .allowed(sub.clone(), dom.clone(), M::ID, CASBIN_ACT)
            .await
            .map_err(JsonApiError::new)?;
        tracing::debug!(%sub, %dom, obj = M::ID, allowed, "casbin decision");
        if !allowed {
            return Err(JsonApiError::new(ErrorCode::PermissionDenied));
        }
        self.inner.handle(req, path, body).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aud_per_console_prefix() {
        assert_eq!(expected_aud(Surface::Dev), Some("mp-dev"));
        assert_eq!(expected_aud(Surface::Tenant), Some("mp-tenant"));
        assert_eq!(expected_aud(Surface::Admin), Some("mp-ops"));
        assert_eq!(expected_aud(Surface::Dist), None);
    }

    #[actix_web::test]
    async fn reject_all_tokens_returns_1102() {
        assert_eq!(
            RejectAllTokens.verify(Audience::Dev, "x").await,
            Err(ErrorCode::TokenInvalid)
        );
    }
}
