//! 中间件模块

pub mod auth;
pub mod casbin;
pub mod i18n;
pub mod observability;
pub mod rate_limit;
pub mod request_id;
pub mod security_headers;
pub mod tenant;

pub use auth::{AuthMiddleware, AuthenticatedSession, AuthenticatedUser};
#[allow(unused_imports)]
pub use casbin::{check_permission, CasbinGuard, Permission};
pub use observability::HttpObservabilityMiddleware;
pub use rate_limit::{
    credential_rate_limit_policy, CredentialKind, CredentialRateLimitPolicy,
    CredentialRateLimitRule, HttpRateLimitBackend, HttpRateLimitConfig, HttpRateLimiter,
    KeyStrategy, RateLimitBackendResult, RateLimitCredential, TenantRateLimitQuota,
    TenantRateLimiter,
};
pub use request_id::{RequestId, RequestIdMiddleware};
pub use security_headers::{CorsConfig, SecurityHeaders, SurfaceCors};
#[allow(unused_imports)]
pub use tenant::{
    tenant_status, verify_tenant_access, OptionalTenantContext, TenantContext, TenantFilter,
    TenantIsolationMiddleware, SYSTEM_ADMIN_TENANT_ID,
};
