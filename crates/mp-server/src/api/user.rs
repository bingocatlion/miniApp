//! 用户 API

use actix_web::{get, web, HttpRequest, HttpResponse};
use casbin::Enforcer;
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::errors::{ErrorResponse, PagedResponse, SuccessResponse};
use crate::i18n::I18n;
use crate::middleware::i18n::get_locale;
use crate::middleware::{AuthenticatedUser, TenantContext};
use crate::models::UserQuery;
use crate::services::{TenantService, UserService};

/// GET /api/v1/user/info - 获取当前用户信息 (对应 cUser.Info)
#[get("/api/v1/user/info")]
pub async fn get_info(
    req: HttpRequest,
    user_service: web::Data<Arc<UserService>>,
    tenant_service: web::Data<Arc<TenantService>>,
    i18n: web::Data<I18n>,
    enforcer: web::Data<Arc<RwLock<Enforcer>>>,
    user: AuthenticatedUser,
) -> HttpResponse {
    let locale = get_locale(&req);

    // 获取租户 domain
    let tenant_domain = match tenant_service.get_tenant(user.tenant_id).await {
        Ok(tenant) => tenant.domain,
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
    };

    let mut enforcer_guard = enforcer.write().await;

    match user_service
        .get_info_with_roles(user.user_id, &tenant_domain, &mut *enforcer_guard)
        .await
    {
        Ok(info) => {
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), info))
        }
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
    }
}

/// GET /api/v1/user/access-codes - 获取用户权限码 (对应 cUser.AccessCodes)
#[get("/api/v1/user/access-codes")]
pub async fn get_access_codes(
    req: HttpRequest,
    user_service: web::Data<Arc<UserService>>,
    tenant_service: web::Data<Arc<TenantService>>,
    i18n: web::Data<I18n>,
    enforcer: web::Data<Arc<RwLock<Enforcer>>>,
    user: AuthenticatedUser,
) -> HttpResponse {
    let locale = get_locale(&req);

    // 获取租户 domain
    let tenant_domain = match tenant_service.get_tenant(user.tenant_id).await {
        Ok(tenant) => tenant.domain,
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
    };

    // 获取 enforcer 写锁（隐式权限查询需要可变引用）
    let mut enforcer_guard = enforcer.write().await;

    match user_service
        .get_access_codes(user.user_id, &tenant_domain, &mut *enforcer_guard)
        .await
    {
        Ok(codes) => {
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), codes))
        }
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
    }
}

/// GET /api/v1/users - 获取用户列表 (管理接口)
///
/// 租户隔离：普通用户只能查看本租户用户，系统管理员可查看所有用户
#[get("/api/v1/users")]
pub async fn list_users(
    req: HttpRequest,
    user_service: web::Data<Arc<UserService>>,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    query: web::Query<UserQuery>,
) -> HttpResponse {
    let locale = get_locale(&req);

    // 使用租户上下文进行数据隔离
    let tenant_id = if tenant_ctx.is_system_admin {
        // 系统管理员可以查看指定租户的用户，或所有用户
        query.tenant_id.unwrap_or(tenant_ctx.tenant_id)
    } else {
        // 普通用户只能查看本租户用户
        tenant_ctx.tenant_id
    };

    match user_service.list_users(tenant_id, &query).await {
        Ok((users, total)) => {
            let page = query.page.unwrap_or(1);
            let page_size = query.page_size.unwrap_or(20);
            HttpResponse::Ok().json(PagedResponse::new(
                "success".to_string(),
                users,
                page,
                page_size,
                total,
            ))
        }
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
    }
}

/// 配置用户路由
pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(get_info)
        .service(get_access_codes)
        .service(list_users);
}
