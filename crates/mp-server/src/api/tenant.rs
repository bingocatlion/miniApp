//! 租户 API
//!
//! 租户管理接口，仅系统管理员可访问

use actix_web::{delete, get, post, put, web, HttpRequest, HttpResponse};
use std::sync::Arc;
use uuid::Uuid;

use crate::errors::{ErrorCode, ErrorResponse, PagedResponse, SuccessResponse};
use crate::i18n::I18n;
use crate::middleware::i18n::get_locale;
use crate::middleware::TenantContext;
use crate::models::{NewTenant, TenantQuery, UpdateTenant};
use crate::services::TenantService;

/// 检查是否为系统管理员
fn require_system_admin(tenant_ctx: &TenantContext) -> Result<(), ErrorCode> {
    if tenant_ctx.is_system_admin {
        Ok(())
    } else {
        Err(ErrorCode::PermissionDenied)
    }
}

/// GET /api/v1/tenants - 获取租户列表（仅系统管理员）
#[get("/api/v1/tenants")]
pub async fn list_tenants(
    req: HttpRequest,
    tenant_service: web::Data<Arc<TenantService>>,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    query: web::Query<TenantQuery>,
) -> HttpResponse {
    let locale = get_locale(&req);

    // 检查权限
    if let Err(code) = require_system_admin(&tenant_ctx) {
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    match tenant_service.list_tenants(&query).await {
        Ok((tenants, total)) => {
            let page = query.page.unwrap_or(1);
            let page_size = query.page_size.unwrap_or(20);
            HttpResponse::Ok().json(PagedResponse::new(
                "success".to_string(),
                tenants,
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

/// GET /api/v1/tenants/{id} - 获取单个租户
///
/// 系统管理员可查看任意租户，普通用户只能查看自己的租户
#[get("/api/v1/tenants/{id}")]
pub async fn get_tenant(
    req: HttpRequest,
    tenant_service: web::Data<Arc<TenantService>>,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    path: web::Path<Uuid>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let tenant_id = path.into_inner();

    // 检查权限：系统管理员或本租户用户
    if !tenant_ctx.can_access_tenant(tenant_id) {
        let code = ErrorCode::TenantAccessDenied;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    match tenant_service.get_tenant(tenant_id).await {
        Ok(tenant) => {
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), tenant))
        }
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
    }
}

/// POST /api/v1/tenants - 创建租户（仅系统管理员）
#[post("/api/v1/tenants")]
pub async fn create_tenant(
    req: HttpRequest,
    tenant_service: web::Data<Arc<TenantService>>,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    body: web::Json<NewTenant>,
) -> HttpResponse {
    let locale = get_locale(&req);

    // 检查权限
    if let Err(code) = require_system_admin(&tenant_ctx) {
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    match tenant_service.create_tenant(body.into_inner()).await {
        Ok(id) => {
            let msg = i18n.success(&locale, "create");
            HttpResponse::Created().json(SuccessResponse::with_data(
                msg,
                serde_json::json!({"id": id}),
            ))
        }
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
    }
}

/// PUT /api/v1/tenants/{id} - 更新租户（仅系统管理员）
#[put("/api/v1/tenants/{id}")]
pub async fn update_tenant(
    req: HttpRequest,
    tenant_service: web::Data<Arc<TenantService>>,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    path: web::Path<Uuid>,
    body: web::Json<UpdateTenant>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let tenant_id = path.into_inner();

    // 检查权限
    if let Err(code) = require_system_admin(&tenant_ctx) {
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    match tenant_service
        .update_tenant(tenant_id, body.into_inner())
        .await
    {
        Ok(()) => {
            let msg = i18n.success(&locale, "update");
            HttpResponse::Ok().json(SuccessResponse::<()>::ok(msg))
        }
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
    }
}

/// DELETE /api/v1/tenants/{id} - 删除租户（仅系统管理员）
#[delete("/api/v1/tenants/{id}")]
pub async fn delete_tenant(
    req: HttpRequest,
    tenant_service: web::Data<Arc<TenantService>>,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    path: web::Path<Uuid>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let tenant_id = path.into_inner();

    // 检查权限
    if let Err(code) = require_system_admin(&tenant_ctx) {
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    match tenant_service.delete_tenant(tenant_id).await {
        Ok(()) => {
            let msg = i18n.success(&locale, "delete");
            HttpResponse::Ok().json(SuccessResponse::<()>::ok(msg))
        }
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
    }
}

/// 配置租户路由
pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(list_tenants)
        .service(get_tenant)
        .service(create_tenant)
        .service(update_tenant)
        .service(delete_tenant);
}
