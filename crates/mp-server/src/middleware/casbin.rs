#![allow(dead_code)]

//! Casbin 权限验证中间件
//!
//! 提供路由级别的权限验证，支持动态资源匹配和多租户隔离。
//!
//! ## 使用方式
//!
//! ```rust,ignore
//! use actix_web::{web, App, HttpServer};
//! use crate::middleware::casbin::{CasbinGuard, Permission};
//!
//! // 方式1: 使用中间件包装单个路由
//! web::resource("/users")
//!     .route(web::get().to(list_users))
//!     .wrap(CasbinGuard::new(enforcer.clone()));
//!
//! // 方式2: 使用 Permission extractor
//! async fn protected_handler(
//!     user: AuthenticatedUser,
//!     permission: Permission,
//! ) -> HttpResponse {
//!     // permission 会自动验证，失败则返回 403
//!     HttpResponse::Ok().finish()
//! }
//! ```

use actix_web::{
    dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform},
    error::ErrorForbidden,
    http::Method,
    Error, FromRequest, HttpMessage, HttpRequest,
};
use casbin::{CoreApi, Enforcer};
use futures_util::future::{ok, LocalBoxFuture, Ready};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::errors::JsonApiError;
use crate::middleware::AuthenticatedUser;
use crate::repository::{casbin_catalog, DatabaseBackend};
use crate::services::TenantService;

/// 操作类型映射
fn method_to_action(method: &Method) -> &'static str {
    match *method {
        Method::GET | Method::HEAD | Method::OPTIONS => "read",
        Method::POST => "write",
        Method::PUT | Method::PATCH => "write",
        Method::DELETE => "delete",
        _ => "read",
    }
}

fn request_to_action(method: &Method, path: &str) -> &'static str {
    match path {
        "/api/v1/permissions/check" | "/api/v1/permissions/batch-check" => "read",
        _ => method_to_action(method),
    }
}

/// Whether the mounted policy store uses the PostgreSQL domain migration.
pub(crate) fn uses_tenant_uuid(req: &HttpRequest) -> bool {
    req.app_data::<web::Data<DatabaseBackend>>()
        .is_some_and(|backend| *backend.get_ref() == DatabaseBackend::Diesel)
}

/// Resolves the domain for the configured policy store.
async fn resolve_casbin_domain(
    use_uuid: bool,
    tenant_service: Option<&web::Data<Arc<TenantService>>>,
    tenant_id: uuid::Uuid,
) -> String {
    if use_uuid {
        return tenant_id.to_string();
    }
    if let Some(service) = tenant_service {
        match service.get_tenant(tenant_id).await {
            Ok(tenant) if !tenant.domain.trim().is_empty() => return tenant.domain,
            Ok(_) => {}
            Err(err) => {
                log::warn!(
                    "resolve tenant domain failed for tenant_id={}, fallback to tenant_id: {:?}",
                    tenant_id,
                    err
                );
            }
        }
    }
    tenant_id.to_string()
}

/// 权限验证结果 (Extractor)
///
/// 可以作为处理函数的参数，自动验证当前用户是否有权限访问当前路由。
#[derive(Debug, Clone)]
pub struct Permission {
    pub user_id: String,
    pub domain: String,
    pub resource: String,
    pub action: String,
    pub allowed: bool,
}

impl FromRequest for Permission {
    type Error = Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self, Self::Error>>>>;

    fn from_request(req: &HttpRequest, _payload: &mut actix_web::dev::Payload) -> Self::Future {
        let req = req.clone();

        Box::pin(async move {
            // 获取已认证用户
            let user = req
                .extensions()
                .get::<AuthenticatedUser>()
                .cloned()
                .ok_or_else(|| JsonApiError::unauthorized("Authentication required"))?;

            // 获取 Enforcer
            let enforcer = req
                .app_data::<web::Data<Arc<RwLock<Enforcer>>>>()
                .ok_or_else(|| {
                    log::error!("Casbin enforcer not found in app data");
                    ErrorForbidden("Permission check unavailable")
                })?;

            let use_uuid = uses_tenant_uuid(&req);
            let user_id = casbin_catalog::account_subject(user.user_id, use_uuid);
            let tenant_service = req.app_data::<web::Data<Arc<TenantService>>>();
            let domain = resolve_casbin_domain(use_uuid, tenant_service, user.tenant_id).await;
            let resource = req.path().to_string();
            let action = request_to_action(req.method(), &resource).to_string();

            // 执行权限检查
            let enforcer_guard = enforcer.read().await;
            let allowed = enforcer_guard
                .enforce((&user_id, &domain, &resource, &action))
                .unwrap_or(false);

            if !allowed {
                log::warn!(
                    "Permission denied: user={}, domain={}, resource={}, action={}",
                    user_id,
                    domain,
                    resource,
                    action
                );
                return Err(ErrorForbidden("Permission denied"));
            }

            Ok(Permission {
                user_id,
                domain,
                resource,
                action,
                allowed,
            })
        })
    }
}

use actix_web::web;

/// Casbin 权限守卫中间件
///
/// 自动从请求中提取用户信息和资源路径，验证权限。
pub struct CasbinGuard {
    enforcer: Arc<RwLock<Enforcer>>,
    /// 是否跳过未认证请求 (允许匿名访问)
    skip_unauthenticated: bool,
    /// 自定义操作类型 (覆盖 HTTP 方法推断)
    custom_action: Option<String>,
}

impl CasbinGuard {
    /// 创建新的权限守卫
    pub fn new(enforcer: Arc<RwLock<Enforcer>>) -> Self {
        Self {
            enforcer,
            skip_unauthenticated: false,
            custom_action: None,
        }
    }

    /// 允许未认证请求通过 (不检查权限)
    pub fn allow_anonymous(mut self) -> Self {
        self.skip_unauthenticated = true;
        self
    }

    /// 设置自定义操作类型
    pub fn with_action(mut self, action: &str) -> Self {
        self.custom_action = Some(action.to_string());
        self
    }
}

impl<S, B> Transform<S, ServiceRequest> for CasbinGuard
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type Transform = CasbinGuardMiddleware<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, Self::InitError>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ok(CasbinGuardMiddleware {
            service,
            enforcer: self.enforcer.clone(),
            skip_unauthenticated: self.skip_unauthenticated,
            custom_action: self.custom_action.clone(),
        })
    }
}

pub struct CasbinGuardMiddleware<S> {
    service: S,
    enforcer: Arc<RwLock<Enforcer>>,
    skip_unauthenticated: bool,
    custom_action: Option<String>,
}

impl<S, B> Service<ServiceRequest> for CasbinGuardMiddleware<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        let enforcer = self.enforcer.clone();
        let skip_unauthenticated = self.skip_unauthenticated;
        let custom_action = self.custom_action.clone();

        // 获取用户信息
        let user = req.extensions().get::<AuthenticatedUser>().cloned();
        let use_uuid = uses_tenant_uuid(req.request());
        let tenant_service = req.app_data::<web::Data<Arc<TenantService>>>().cloned();

        // 获取资源路径和操作
        let resource = req.path().to_string();
        let action =
            custom_action.unwrap_or_else(|| request_to_action(req.method(), &resource).to_string());

        let fut = self.service.call(req);

        Box::pin(async move {
            // 如果没有用户信息
            let user = match user {
                Some(u) => u,
                None => {
                    if skip_unauthenticated {
                        // 允许匿名访问
                        return fut.await;
                    } else {
                        return Err(JsonApiError::unauthorized("Authentication required").into());
                    }
                }
            };

            let user_id = casbin_catalog::account_subject(user.user_id, use_uuid);
            let domain =
                resolve_casbin_domain(use_uuid, tenant_service.as_ref(), user.tenant_id).await;

            // 执行权限检查
            let enforcer_guard = enforcer.read().await;
            let allowed = enforcer_guard
                .enforce((&user_id, &domain, &resource, &action))
                .unwrap_or(false);

            drop(enforcer_guard);

            if !allowed {
                log::warn!(
                    "CasbinGuard: Permission denied - user={}, domain={}, resource={}, action={}",
                    user_id,
                    domain,
                    resource,
                    action
                );
                return Err(ErrorForbidden("Permission denied"));
            }

            log::debug!(
                "CasbinGuard: Permission granted - user={}, resource={}, action={}",
                user_id,
                resource,
                action
            );

            fut.await
        })
    }
}

/// 权限检查辅助函数
///
/// 用于在处理函数内部手动检查权限。
pub async fn check_permission(
    enforcer: &Arc<RwLock<Enforcer>>,
    user_id: &str,
    domain: &str,
    resource: &str,
    action: &str,
) -> bool {
    let enforcer_guard = enforcer.read().await;
    enforcer_guard
        .enforce((user_id, domain, resource, action))
        .unwrap_or(false)
}

/// 权限检查宏
///
/// 用于简化权限检查代码。
#[macro_export]
macro_rules! require_permission {
    ($enforcer:expr, $user:expr, $resource:expr, $action:expr) => {{
        let allowed = $crate::middleware::casbin::check_permission(
            $enforcer,
            &$user.user_id.to_string(),
            &$user.tenant_id.to_string(),
            $resource,
            $action,
        )
        .await;

        if !allowed {
            return Err(actix_web::error::ErrorForbidden("Permission denied"));
        }
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_method_to_action() {
        assert_eq!(method_to_action(&Method::GET), "read");
        assert_eq!(method_to_action(&Method::POST), "write");
        assert_eq!(method_to_action(&Method::PUT), "write");
        assert_eq!(method_to_action(&Method::DELETE), "delete");
        assert_eq!(method_to_action(&Method::HEAD), "read");
        assert_eq!(method_to_action(&Method::OPTIONS), "read");
    }

    #[test]
    fn permission_diagnostic_posts_are_read_actions() {
        assert_eq!(
            request_to_action(&Method::POST, "/api/v1/permissions/check"),
            "read"
        );
        assert_eq!(
            request_to_action(&Method::POST, "/api/v1/permissions/batch-check"),
            "read"
        );
        assert_eq!(
            request_to_action(&Method::POST, "/api/v1/policies"),
            "write"
        );
    }
}
