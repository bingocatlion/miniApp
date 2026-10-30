#![allow(dead_code)]

//! 租户隔离中间件
//!
//! 提供多租户数据隔离功能：
//! - 从认证用户中提取 tenant_id
//! - 验证租户状态（是否活跃）
//! - 提供租户上下文给后续请求使用
//! - 支持系统管理员跨租户访问

use actix_web::{
    dev::{Service, ServiceRequest, ServiceResponse, Transform},
    error::ErrorForbidden,
    web, Error, FromRequest, HttpMessage, HttpRequest,
};
use futures_util::future::{ok, LocalBoxFuture, Ready};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};
use uuid::Uuid;

use super::auth::AuthenticatedUser;
use crate::errors::JsonApiError;
use crate::services::TenantService;
use std::sync::Arc;

/// 租户状态常量
pub mod tenant_status {
    pub const ACTIVE: &str = "active";
    pub const SUSPENDED: &str = "suspended";
    pub const PENDING: &str = "pending";
}

/// 系统管理员标识（特殊租户ID，表示超级管理员）
pub const SYSTEM_ADMIN_TENANT_ID: &str = "00000000-0000-0000-0000-000000000000";

/// 租户上下文 - 存储当前请求的租户信息
#[derive(Debug, Clone)]
pub struct TenantContext {
    /// 租户ID
    pub tenant_id: Uuid,
    /// 租户域名
    pub tenant_domain: String,
    /// 租户状态
    pub tenant_status: String,
    /// 是否为系统管理员
    pub is_system_admin: bool,
}

impl TenantContext {
    /// 判断是否为活跃租户
    pub fn is_active(&self) -> bool {
        self.tenant_status == tenant_status::ACTIVE
    }

    /// 判断是否可以访问指定租户的资源
    pub fn can_access_tenant(&self, target_tenant_id: Uuid) -> bool {
        self.is_system_admin || self.tenant_id == target_tenant_id
    }
}

/// FromRequest 实现，允许在处理函数中直接获取 TenantContext
impl FromRequest for TenantContext {
    type Error = Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self, Self::Error>>>>;

    fn from_request(req: &HttpRequest, _payload: &mut actix_web::dev::Payload) -> Self::Future {
        let req = req.clone();

        Box::pin(async move {
            req.extensions()
                .get::<TenantContext>()
                .cloned()
                .ok_or_else(|| JsonApiError::unauthorized("Tenant context not available").into())
        })
    }
}

/// 租户隔离中间件
///
/// 此中间件应在 AuthMiddleware 之后应用，用于：
/// 1. 验证用户所属租户的状态
/// 2. 将租户上下文注入请求中
pub struct TenantIsolationMiddleware;

impl<S, B> Transform<S, ServiceRequest> for TenantIsolationMiddleware
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type Transform = TenantIsolationMiddlewareService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, Self::InitError>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ok(TenantIsolationMiddlewareService {
            service: Rc::new(service),
        })
    }
}

pub struct TenantIsolationMiddlewareService<S> {
    service: Rc<S>,
}

impl<S, B> Service<ServiceRequest> for TenantIsolationMiddlewareService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    fn poll_ready(&self, ctx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.service.poll_ready(ctx)
    }

    fn call(&self, req: ServiceRequest) -> Self::Future {
        // 尝试获取已认证用户
        let auth_user = req.extensions().get::<AuthenticatedUser>().cloned();

        // 尝试获取租户服务
        let tenant_service = req.app_data::<web::Data<Arc<TenantService>>>().cloned();

        // 如果没有认证用户，跳过租户检查（公开接口）
        let Some(user) = auth_user else {
            let fut = self.service.clone().call(req);
            return Box::pin(async move { fut.await });
        };

        // 如果没有租户服务，返回错误
        let Some(tenant_service) = tenant_service else {
            return Box::pin(async move { Err(ErrorForbidden("Tenant service not available")) });
        };

        // 检查是否为系统管理员
        let system_admin_id = Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).unwrap();
        let is_system_admin = user.tenant_id == system_admin_id;

        // 系统管理员特殊处理
        if is_system_admin {
            req.extensions_mut().insert(TenantContext {
                tenant_id: user.tenant_id,
                tenant_domain: "system".to_string(),
                tenant_status: tenant_status::ACTIVE.to_string(),
                is_system_admin: true,
            });

            let fut = self.service.clone().call(req);
            return Box::pin(async move { fut.await });
        }

        let service = self.service.clone();

        Box::pin(async move {
            match tenant_service.get_tenant(user.tenant_id).await {
                Ok(tenant) => {
                    let status = tenant
                        .status
                        .clone()
                        .unwrap_or_else(|| tenant_status::ACTIVE.to_string());

                    // 检查租户状态
                    if status != tenant_status::ACTIVE {
                        return Err(ErrorForbidden(format!("Tenant is {}", status)));
                    }

                    // 注入租户上下文
                    req.extensions_mut().insert(TenantContext {
                        tenant_id: tenant.id,
                        tenant_domain: tenant.domain.clone(),
                        tenant_status: status,
                        is_system_admin: false,
                    });

                    let fut = service.call(req);
                    fut.await
                }
                Err(_) => Err(ErrorForbidden("Tenant not found or inactive").into()),
            }
        })
    }
}

/// 租户数据过滤器 trait
/// 用于在服务层自动添加租户过滤条件
pub trait TenantFilter {
    /// 获取租户ID
    fn tenant_id(&self) -> Uuid;

    /// 检查是否可以访问指定租户的数据
    fn can_access(&self, target_tenant_id: Uuid) -> bool;
}

impl TenantFilter for TenantContext {
    fn tenant_id(&self) -> Uuid {
        self.tenant_id
    }

    fn can_access(&self, target_tenant_id: Uuid) -> bool {
        self.can_access_tenant(target_tenant_id)
    }
}

/// 可选的租户上下文 - 用于公开接口，租户信息可选
#[derive(Debug, Clone)]
pub struct OptionalTenantContext(pub Option<TenantContext>);

impl FromRequest for OptionalTenantContext {
    type Error = Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self, Self::Error>>>>;

    fn from_request(req: &HttpRequest, _payload: &mut actix_web::dev::Payload) -> Self::Future {
        let req = req.clone();

        Box::pin(async move {
            let context = req.extensions().get::<TenantContext>().cloned();
            Ok(OptionalTenantContext(context))
        })
    }
}

/// 辅助宏：创建带租户过滤的查询
#[macro_export]
macro_rules! tenant_filtered_query {
    ($table:ident, $tenant_ctx:expr) => {{
        use diesel::prelude::*;
        if $tenant_ctx.is_system_admin {
            $table.into_boxed()
        } else {
            $table
                .filter(crate::schema::$table::tenant_id.eq($tenant_ctx.tenant_id))
                .into_boxed()
        }
    }};
}

/// 辅助函数：验证资源是否属于当前租户
pub fn verify_tenant_access(
    tenant_ctx: &TenantContext,
    resource_tenant_id: Uuid,
) -> Result<(), actix_web::Error> {
    if tenant_ctx.can_access_tenant(resource_tenant_id) {
        Ok(())
    } else {
        Err(ErrorForbidden(
            "Access denied: resource belongs to another tenant",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tenant_context_is_active() {
        let ctx = TenantContext {
            tenant_id: Uuid::new_v4(),
            tenant_domain: "test.example.com".to_string(),
            tenant_status: tenant_status::ACTIVE.to_string(),
            is_system_admin: false,
        };
        assert!(ctx.is_active());
    }

    #[test]
    fn test_tenant_context_not_active() {
        let ctx = TenantContext {
            tenant_id: Uuid::new_v4(),
            tenant_domain: "test.example.com".to_string(),
            tenant_status: tenant_status::SUSPENDED.to_string(),
            is_system_admin: false,
        };
        assert!(!ctx.is_active());
    }

    #[test]
    fn test_can_access_own_tenant() {
        let tenant_id = Uuid::new_v4();
        let ctx = TenantContext {
            tenant_id,
            tenant_domain: "test.example.com".to_string(),
            tenant_status: tenant_status::ACTIVE.to_string(),
            is_system_admin: false,
        };
        assert!(ctx.can_access_tenant(tenant_id));
    }

    #[test]
    fn test_cannot_access_other_tenant() {
        let ctx = TenantContext {
            tenant_id: Uuid::new_v4(),
            tenant_domain: "test.example.com".to_string(),
            tenant_status: tenant_status::ACTIVE.to_string(),
            is_system_admin: false,
        };
        assert!(!ctx.can_access_tenant(Uuid::new_v4()));
    }

    #[test]
    fn test_system_admin_can_access_any_tenant() {
        let ctx = TenantContext {
            tenant_id: Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).unwrap(),
            tenant_domain: "system".to_string(),
            tenant_status: tenant_status::ACTIVE.to_string(),
            is_system_admin: true,
        };
        assert!(ctx.can_access_tenant(Uuid::new_v4()));
    }
}
