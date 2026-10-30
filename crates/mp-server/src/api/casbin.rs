//! Casbin 权限管理 API
//!
//! 提供 RESTful 接口管理策略、角色和权限验证。
//!
//! ## API 端点
//!
//! ### 策略管理
//! - `GET /api/v1/policies` - 获取策略列表
//! - `POST /api/v1/policies` - 添加策略
//! - `DELETE /api/v1/policies` - 删除策略
//! - `POST /api/v1/policies/batch` - 批量添加策略
//! - `POST /api/v1/policies/reload` - 重新加载策略
//!
//! ### 角色管理
//! - `GET /api/v1/roles` - 获取角色列表
//! - `POST /api/v1/roles` - 新增角色
//! - `PUT /api/v1/roles/status` - 启用/禁用角色
//! - `POST /api/v1/roles/assign` - 为用户分配角色
//! - `DELETE /api/v1/roles/assign` - 移除用户角色
//! - `GET /api/v1/roles/user/:user_id` - 获取用户角色
//! - `POST /api/v1/roles/inherit` - 添加角色继承
//! - `DELETE /api/v1/roles/inherit` - 删除角色继承
//!
//! ### 权限验证
//! - `POST /api/v1/permissions/check` - 检查权限
//! - `POST /api/v1/permissions/batch-check` - 批量检查权限

use actix_web::{web, HttpResponse, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::OnceLock;
use tokio::sync::RwLock;

use crate::middleware::{AuthenticatedUser, Permission};
use crate::repository::{CasbinFilter, CasbinRepository};
use crate::services::casbin::{
    AddPolicyRequest, CasbinService, CreateRoleRequest, PermissionCheckRequest,
    RemovePolicyRequest, RoleAssignmentRequest, RoleInheritanceRequest, UpdateRoleStatusRequest,
};

/// 通用 API 响应
#[derive(Debug, Serialize)]
struct ApiResponse<T: Serialize> {
    success: bool,
    message: String,
    data: Option<T>,
}

impl<T: Serialize> ApiResponse<T> {
    fn success(data: T) -> Self {
        Self {
            success: true,
            message: "OK".to_string(),
            data: Some(data),
        }
    }

    fn success_msg(message: &str, data: T) -> Self {
        Self {
            success: true,
            message: message.to_string(),
            data: Some(data),
        }
    }
}

impl ApiResponse<()> {
    fn ok(message: &str) -> Self {
        Self {
            success: true,
            message: message.to_string(),
            data: None,
        }
    }

    fn error(message: &str) -> Self {
        Self {
            success: false,
            message: message.to_string(),
            data: None,
        }
    }
}

/// 策略查询参数
#[derive(Debug, Deserialize)]
pub struct PolicyQueryParams {
    /// 策略类型 (p, g, g2)
    pub ptype: Option<String>,
    /// 主体
    pub subject: Option<String>,
    /// 域
    pub domain: Option<String>,
    /// 资源
    pub object: Option<String>,
    /// 操作
    pub action: Option<String>,
}

/// 权限检查响应
#[derive(Debug, Serialize)]
struct PermissionCheckResponse {
    allowed: bool,
}

/// 批量权限检查请求
#[derive(Debug, Deserialize)]
pub struct BatchPermissionCheckRequest {
    checks: Vec<PermissionCheckRequest>,
}

/// 批量权限检查响应
#[derive(Debug, Serialize)]
struct BatchPermissionCheckResponse {
    results: Vec<PermissionCheckResult>,
}

#[derive(Debug, Serialize)]
struct PermissionCheckResult {
    subject: String,
    domain: String,
    object: String,
    action: String,
    allowed: bool,
}

/// 可用于 Casbin object 选择的后端接口资源
#[derive(Debug, Clone, Serialize, Eq, PartialEq)]
struct PermissionResourceItem {
    /// HTTP 方法
    method: String,
    /// 原始路由路径（含参数模板）
    path: String,
    /// 推荐 object（将 {id} 等动态段转为 *）
    object: String,
    /// 推荐通配 object（用于一组接口授权）
    wildcard_object: String,
}

#[derive(Debug, Serialize)]
struct PermissionResourcesResponse {
    resources: Vec<PermissionResourceItem>,
}

#[derive(Debug, Deserialize)]
pub struct CreateDomainRequest {
    pub domain: String,
    pub title: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateDomainTitleRequest {
    pub domain: String,
    pub title: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateRoleTitleRequest {
    pub role: String,
    pub domain: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize)]
struct DomainItemPayload {
    domain: String,
    title: String,
}

#[derive(Debug, Serialize)]
struct DomainListResponse {
    domains: Vec<String>,
    items: Vec<DomainItemPayload>,
    total: usize,
}

fn parse_route_attribute(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    let attr = trimmed.strip_prefix("#[")?.strip_suffix(']')?;
    let open_idx = attr.find("(\"")?;
    let raw_method = attr[..open_idx].trim();
    let method = raw_method.rsplit("::").next()?.trim().to_lowercase();
    if !matches!(method.as_str(), "get" | "post" | "put" | "delete" | "patch") {
        return None;
    }

    let path_part = &attr[open_idx + 2..];
    let close_idx = path_part.find('"')?;
    let path = path_part[..close_idx].trim().to_string();
    if !path.starts_with('/') {
        return None;
    }

    Some((method.to_uppercase(), path))
}

fn parse_scope_prefix(line: &str) -> Option<String> {
    let scope_idx = line.find("web::scope(\"")?;
    let start = scope_idx + "web::scope(\"".len();
    let rest = &line[start..];
    let end = rest.find('"')?;
    let prefix = rest[..end].trim();
    if prefix.is_empty() || !prefix.starts_with('/') {
        return None;
    }
    Some(prefix.trim_end_matches('/').to_string())
}

fn parse_route_builder_block(block: &str, scope_prefix: &str) -> Option<(String, String)> {
    let path_start = block.find('"')? + 1;
    let path_rest = &block[path_start..];
    let path_end = path_rest.find('"')?;
    let mut path = path_rest[..path_end].trim().to_string();
    if path.is_empty() {
        return None;
    }

    if !path.starts_with('/') {
        return None;
    }

    if !scope_prefix.is_empty() && !path.starts_with("/api/v1/") {
        path = format!("{}{}", scope_prefix, path);
    }

    let method = if block.contains("web::get(") {
        "GET"
    } else if block.contains("web::post(") {
        "POST"
    } else if block.contains("web::put(") {
        "PUT"
    } else if block.contains("web::delete(") {
        "DELETE"
    } else if block.contains("web::patch(") {
        "PATCH"
    } else {
        return None;
    };

    Some((method.to_string(), path))
}

fn normalize_casbin_object(path: &str) -> String {
    let segments = path
        .trim()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| {
            if segment.starts_with('{') && segment.ends_with('}') {
                "*"
            } else {
                segment
            }
        })
        .collect::<Vec<_>>();
    format!("/{}", segments.join("/"))
}

fn build_wildcard_object(path: &str) -> String {
    let normalized = normalize_casbin_object(path);
    if normalized.ends_with("/**") || normalized == "/**" {
        return normalized;
    }
    if normalized == "/" {
        return "/**".to_string();
    }
    format!("{}/**", normalized.trim_end_matches('/'))
}

/// API source files whose routes are compiled into this build, relative to `src/api/`. Files that stay on disk
/// but are not mounted (`assistant.rs` / `billing.rs`, compiled for IM code only) or belong to the IM stack in a
/// non-`im` build must not contribute permission resources (backend-copy-plan §2.2).
fn mounted_api_source_files() -> Vec<&'static str> {
    #[allow(unused_mut)]
    let mut files = vec![
        "admin.rs",
        "admin_impl/admin_analytics.rs",
        "admin_impl/admin_analytics_stub.rs",
        "admin_impl/admin_operations.rs",
        "admin_impl/admin_users.rs",
        "analytics.rs",
        "auth.rs",
        "casbin.rs",
        "file.rs",
        "menu.rs",
        "tenant.rs",
        "user.rs",
    ];
    #[cfg(feature = "im")]
    files.extend([
        "admin_impl/admin_chats.rs",
        "admin_impl/admin_messages.rs",
        "admin_impl/admin_moderation.rs",
        "admin_impl/admin_protocol.rs",
        "admin_impl/admin_reports.rs",
        "messages.rs",
    ]);
    files
}

fn load_api_sources_from_fs() -> Vec<String> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("api");
    mounted_api_source_files()
        .into_iter()
        .filter_map(|file| fs::read_to_string(base.join(file)).ok())
        .collect::<Vec<_>>()
}

fn api_sources_fallback() -> Vec<String> {
    #[allow(unused_mut)]
    let mut sources = vec![
        include_str!("admin.rs"),
        include_str!("admin_impl/admin_analytics.rs"),
        include_str!("admin_impl/admin_analytics_stub.rs"),
        include_str!("admin_impl/admin_operations.rs"),
        include_str!("admin_impl/admin_users.rs"),
        include_str!("analytics.rs"),
        include_str!("auth.rs"),
        include_str!("casbin.rs"),
        include_str!("file.rs"),
        include_str!("menu.rs"),
        include_str!("tenant.rs"),
        include_str!("user.rs"),
    ];
    // IM 运营路由只在 feature `im` 下存在（backend-copy-plan §2.2）
    #[cfg(feature = "im")]
    sources.extend([
        include_str!("admin_impl/admin_chats.rs"),
        include_str!("admin_impl/admin_messages.rs"),
        include_str!("admin_impl/admin_moderation.rs"),
        include_str!("admin_impl/admin_protocol.rs"),
        include_str!("admin_impl/admin_reports.rs"),
        include_str!("messages.rs"),
    ]);

    sources
        .iter()
        .map(|source| (*source).to_string())
        .collect::<Vec<_>>()
}

fn collect_permission_resources_from_sources(sources: Vec<String>) -> Vec<PermissionResourceItem> {
    let mut seen = HashSet::new();
    let mut resources = Vec::new();

    for source in sources {
        let lines = source.lines().collect::<Vec<_>>();
        let mut scope_prefix = String::new();

        for line in &lines {
            if let Some(prefix) = parse_scope_prefix(line) {
                scope_prefix = prefix;
                break;
            }
        }

        for line in source.lines() {
            let Some((method, path)) = parse_route_attribute(line) else {
                continue;
            };
            let object = normalize_casbin_object(&path);
            let dedupe_key = format!("{} {}", method, path);
            if !seen.insert(dedupe_key) {
                continue;
            }
            resources.push(PermissionResourceItem {
                wildcard_object: build_wildcard_object(&path),
                method,
                object,
                path,
            });
        }

        for index in 0..lines.len() {
            if !lines[index].contains(".route(") {
                continue;
            }

            // `.route(` 通常跨 3-5 行定义，这里取一个保守窗口拼接后解析
            let mut block = String::new();
            for offset in 0..8 {
                if let Some(line) = lines.get(index + offset) {
                    block.push_str(line);
                    block.push(' ');
                }
            }

            let Some((method, path)) = parse_route_builder_block(&block, &scope_prefix) else {
                continue;
            };
            let object = normalize_casbin_object(&path);
            let dedupe_key = format!("{} {}", method, path);
            if !seen.insert(dedupe_key) {
                continue;
            }
            resources.push(PermissionResourceItem {
                wildcard_object: build_wildcard_object(&path),
                method,
                object,
                path,
            });
        }
    }

    resources.sort_by(|left, right| {
        left.object
            .cmp(&right.object)
            .then_with(|| left.method.cmp(&right.method))
            .then_with(|| left.path.cmp(&right.path))
    });
    resources
}

fn collect_permission_resources_uncached() -> Vec<PermissionResourceItem> {
    let fs_sources = load_api_sources_from_fs();
    if fs_sources.is_empty() {
        collect_permission_resources_from_sources(api_sources_fallback())
    } else {
        collect_permission_resources_from_sources(fs_sources)
    }
}

fn collect_permission_resources() -> Vec<PermissionResourceItem> {
    static CACHE: OnceLock<Vec<PermissionResourceItem>> = OnceLock::new();
    CACHE
        .get_or_init(collect_permission_resources_uncached)
        .clone()
}

/// 用户角色查询参数
#[derive(Debug, Deserialize)]
pub struct UserRoleParams {
    domain: String,
}

// ============================================================================
// 策略管理 API
// ============================================================================

/// 获取策略列表
/// GET /api/v1/policies
pub async fn list_policies<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    query: web::Query<PolicyQueryParams>,
    _user: AuthenticatedUser, // 需要认证
    _permission: Permission,
) -> Result<HttpResponse> {
    let filter = if query.ptype.is_some()
        || query.subject.is_some()
        || query.domain.is_some()
        || query.object.is_some()
        || query.action.is_some()
    {
        Some(CasbinFilter {
            ptype: query.ptype.clone(),
            subject: query.subject.clone(),
            domain: query.domain.clone(),
            object: query.object.clone(),
            action: query.action.clone(),
        })
    } else {
        None
    };

    let service = casbin_service.read().await;
    match service.list_policies(filter).await {
        Ok(response) => Ok(HttpResponse::Ok().json(ApiResponse::success(response))),
        Err(_) => Ok(HttpResponse::InternalServerError()
            .json(ApiResponse::<()>::error("Failed to list policies"))),
    }
}

/// 添加策略
/// POST /api/v1/policies
pub async fn add_policy<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    body: web::Json<AddPolicyRequest>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let service = casbin_service.read().await;
    match service.add_policy(body.into_inner()).await {
        Ok(added) => {
            if added {
                Ok(HttpResponse::Created()
                    .json(ApiResponse::<bool>::success_msg("Policy added", true)))
            } else {
                Ok(HttpResponse::Ok().json(ApiResponse::<bool>::success_msg(
                    "Policy already exists",
                    false,
                )))
            }
        }
        Err(_) => Ok(HttpResponse::InternalServerError()
            .json(ApiResponse::<()>::error("Failed to add policy"))),
    }
}

/// 删除策略
/// DELETE /api/v1/policies
pub async fn remove_policy<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    body: web::Json<RemovePolicyRequest>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let service = casbin_service.read().await;
    match service.remove_policy(body.into_inner()).await {
        Ok(removed) => {
            if removed {
                Ok(HttpResponse::Ok()
                    .json(ApiResponse::<bool>::success_msg("Policy removed", true)))
            } else {
                Ok(HttpResponse::Ok()
                    .json(ApiResponse::<bool>::success_msg("Policy not found", false)))
            }
        }
        Err(_) => Ok(HttpResponse::InternalServerError()
            .json(ApiResponse::<()>::error("Failed to remove policy"))),
    }
}

/// 批量添加策略
/// POST /api/v1/policies/batch
pub async fn add_policies_batch<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    body: web::Json<Vec<AddPolicyRequest>>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let service = casbin_service.read().await;
    match service.add_policies(body.into_inner()).await {
        Ok(added) => {
            Ok(HttpResponse::Created()
                .json(ApiResponse::<bool>::success_msg("Policies added", added)))
        }
        Err(_) => Ok(HttpResponse::InternalServerError()
            .json(ApiResponse::<()>::error("Failed to add policies"))),
    }
}

/// 重新加载策略
/// POST /api/v1/policies/reload
pub async fn reload_policies<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let service = casbin_service.read().await;
    match service.reload_policies().await {
        Ok(()) => Ok(HttpResponse::Ok().json(ApiResponse::<()>::ok("Policies reloaded"))),
        Err(_) => Ok(HttpResponse::InternalServerError()
            .json(ApiResponse::<()>::error("Failed to reload policies"))),
    }
}

// ============================================================================
// 角色管理 API
// ============================================================================

/// 获取角色列表
/// GET /api/v1/roles?domain=xxx
pub async fn list_roles<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    query: web::Query<UserRoleParams>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let service = casbin_service.read().await;
    match service.list_roles(&query.domain).await {
        Ok(response) => Ok(HttpResponse::Ok().json(ApiResponse::success(response))),
        Err(_) => Ok(HttpResponse::InternalServerError()
            .json(ApiResponse::<()>::error("Failed to list roles"))),
    }
}

/// 新增角色
/// POST /api/v1/roles
pub async fn create_role<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    body: web::Json<CreateRoleRequest>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let service = casbin_service.read().await;
    match service.create_role(body.into_inner()).await {
        Ok(true) => Ok(
            HttpResponse::Created().json(ApiResponse::<bool>::success_msg("Role created", true))
        ),
        Ok(false) => Ok(HttpResponse::Ok().json(ApiResponse::<bool>::success_msg(
            "Role already exists",
            false,
        ))),
        Err(err) => {
            if err == crate::errors::ErrorCode::InvalidParams {
                Ok(HttpResponse::BadRequest()
                    .json(ApiResponse::<()>::error("Invalid role or domain")))
            } else {
                Ok(HttpResponse::InternalServerError()
                    .json(ApiResponse::<()>::error("Failed to create role")))
            }
        }
    }
}

/// 启用/禁用角色
/// PUT /api/v1/roles/status
pub async fn update_role_status<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    body: web::Json<UpdateRoleStatusRequest>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let payload = body.into_inner();
    let disabled = payload.disabled;
    let service = casbin_service.read().await;
    match service.update_role_status(payload).await {
        Ok(changed) => {
            let message = if disabled {
                if changed {
                    "Role disabled"
                } else {
                    "Role already disabled"
                }
            } else if changed {
                "Role enabled"
            } else {
                "Role already enabled"
            };
            Ok(HttpResponse::Ok().json(ApiResponse::<bool>::success_msg(message, changed)))
        }
        Err(err) => {
            if err == crate::errors::ErrorCode::InvalidParams {
                Ok(HttpResponse::BadRequest()
                    .json(ApiResponse::<()>::error("Invalid role or domain")))
            } else {
                Ok(HttpResponse::InternalServerError()
                    .json(ApiResponse::<()>::error("Failed to update role status")))
            }
        }
    }
}

/// 为用户分配角色
/// POST /api/v1/roles/assign
pub async fn assign_role<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    body: web::Json<RoleAssignmentRequest>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let service = casbin_service.read().await;
    match service.assign_role(body.into_inner()).await {
        Ok(added) => {
            if added {
                Ok(HttpResponse::Created()
                    .json(ApiResponse::<bool>::success_msg("Role assigned", true)))
            } else {
                Ok(HttpResponse::Ok().json(ApiResponse::<bool>::success_msg(
                    "Role already assigned",
                    false,
                )))
            }
        }
        Err(err) => {
            if err == crate::errors::ErrorCode::InvalidParams {
                Ok(HttpResponse::BadRequest().json(ApiResponse::<()>::error(
                    "Role is disabled or params are invalid",
                )))
            } else {
                Ok(HttpResponse::InternalServerError()
                    .json(ApiResponse::<()>::error("Failed to assign role")))
            }
        }
    }
}

/// 移除用户角色
/// DELETE /api/v1/roles/assign
pub async fn remove_role<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    body: web::Json<RoleAssignmentRequest>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let service = casbin_service.read().await;
    match service.remove_role(body.into_inner()).await {
        Ok(removed) => {
            if removed {
                Ok(HttpResponse::Ok().json(ApiResponse::<bool>::success_msg("Role removed", true)))
            } else {
                Ok(HttpResponse::Ok()
                    .json(ApiResponse::<bool>::success_msg("Role not found", false)))
            }
        }
        Err(_) => Ok(HttpResponse::InternalServerError()
            .json(ApiResponse::<()>::error("Failed to remove role"))),
    }
}

/// 获取用户角色
/// GET /api/v1/roles/user/{user_id}?domain=xxx
pub async fn get_user_roles<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    path: web::Path<i64>,
    query: web::Query<UserRoleParams>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let user_id = path.into_inner();
    let service = casbin_service.read().await;
    match service.get_user_roles(user_id, &query.domain).await {
        Ok(response) => Ok(HttpResponse::Ok().json(ApiResponse::success(response))),
        Err(_) => Ok(HttpResponse::InternalServerError()
            .json(ApiResponse::<()>::error("Failed to get user roles"))),
    }
}

/// 添加角色继承
/// POST /api/v1/roles/inherit
pub async fn add_role_inheritance<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    body: web::Json<RoleInheritanceRequest>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let service = casbin_service.read().await;
    match service.add_role_inheritance(body.into_inner()).await {
        Ok(_) => Ok(HttpResponse::Created().json(ApiResponse::<()>::ok("Role inheritance added"))),
        Err(_) => Ok(HttpResponse::InternalServerError()
            .json(ApiResponse::<()>::error("Failed to add role inheritance"))),
    }
}

/// 删除角色继承
/// DELETE /api/v1/roles/inherit
pub async fn remove_role_inheritance<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    body: web::Json<RoleInheritanceRequest>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let service = casbin_service.read().await;
    match service.remove_role_inheritance(body.into_inner()).await {
        Ok(_) => Ok(HttpResponse::Ok().json(ApiResponse::<()>::ok("Role inheritance removed"))),
        Err(_) => Ok(
            HttpResponse::InternalServerError().json(ApiResponse::<()>::error(
                "Failed to remove role inheritance",
            )),
        ),
    }
}

// ============================================================================
// 权限验证 API
// ============================================================================

/// 检查权限
/// POST /api/v1/permissions/check
pub async fn check_permission<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    body: web::Json<PermissionCheckRequest>,
    _permission: Permission,
) -> Result<HttpResponse> {
    let req = body.into_inner();
    let service = casbin_service.read().await;
    match service
        .check_permission(&req.subject, &req.domain, &req.object, &req.action)
        .await
    {
        Ok(allowed) => {
            Ok(HttpResponse::Ok().json(ApiResponse::success(PermissionCheckResponse { allowed })))
        }
        Err(_) => Ok(HttpResponse::InternalServerError()
            .json(ApiResponse::<()>::error("Failed to check permission"))),
    }
}

/// 批量检查权限
/// POST /api/v1/permissions/batch-check
pub async fn batch_check_permission<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    body: web::Json<BatchPermissionCheckRequest>,
    _permission: Permission,
) -> Result<HttpResponse> {
    let checks = body.into_inner().checks;
    let checks_clone = checks.clone();

    let service = casbin_service.read().await;
    match service.check_permissions(checks).await {
        Ok(results) => {
            let response: Vec<PermissionCheckResult> = checks_clone
                .into_iter()
                .zip(results.into_iter())
                .map(|(check, allowed)| PermissionCheckResult {
                    subject: check.subject,
                    domain: check.domain,
                    object: check.object,
                    action: check.action,
                    allowed,
                })
                .collect();

            Ok(
                HttpResponse::Ok().json(ApiResponse::success(BatchPermissionCheckResponse {
                    results: response,
                })),
            )
        }
        Err(_) => Ok(HttpResponse::InternalServerError()
            .json(ApiResponse::<()>::error("Failed to check permissions"))),
    }
}

/// 获取可用于权限配置的后端接口资源列表
/// GET /api/v1/permissions/resources
pub async fn list_permission_resources(
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let resources = collect_permission_resources();
    Ok(
        HttpResponse::Ok().json(ApiResponse::success(PermissionResourcesResponse {
            resources,
        })),
    )
}

/// 获取权限域列表
/// GET /api/v1/domains
pub async fn list_domains<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let service = casbin_service.read().await;
    match service.list_domain_items().await {
        Ok(items) => {
            let domains = items
                .iter()
                .map(|item| item.domain.clone())
                .collect::<Vec<_>>();
            let payload_items = items
                .into_iter()
                .map(|item| DomainItemPayload {
                    domain: item.domain,
                    title: item.title,
                })
                .collect::<Vec<_>>();
            Ok(
                HttpResponse::Ok().json(ApiResponse::success(DomainListResponse {
                    total: payload_items.len(),
                    domains,
                    items: payload_items,
                })),
            )
        }
        Err(_) => Ok(HttpResponse::InternalServerError()
            .json(ApiResponse::<()>::error("Failed to list domains"))),
    }
}

/// 新增权限域并初始化默认策略
/// POST /api/v1/domains
pub async fn create_domain<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    body: web::Json<CreateDomainRequest>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let payload = body.into_inner();
    let service = casbin_service.read().await;
    match service
        .create_domain(&payload.domain, payload.title.as_deref())
        .await
    {
        Ok(true) => {
            Ok(HttpResponse::Created()
                .json(ApiResponse::<bool>::success_msg("Domain created", true)))
        }
        Ok(false) => Ok(HttpResponse::Ok().json(ApiResponse::<bool>::success_msg(
            "Domain already exists",
            false,
        ))),
        Err(_) => Ok(HttpResponse::BadRequest().json(ApiResponse::<()>::error("Invalid domain"))),
    }
}

/// 更新域标题
/// PUT /api/v1/domains/title
pub async fn update_domain_title<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    body: web::Json<UpdateDomainTitleRequest>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let payload = body.into_inner();
    let service = casbin_service.read().await;
    match service
        .update_domain_title(&payload.domain, &payload.title)
        .await
    {
        Ok(true) => Ok(HttpResponse::Ok().json(ApiResponse::<bool>::success_msg(
            "Domain title updated",
            true,
        ))),
        Ok(false) => Ok(HttpResponse::Ok().json(ApiResponse::<bool>::success_msg(
            "Domain title unchanged",
            false,
        ))),
        Err(_) => Ok(
            HttpResponse::BadRequest().json(ApiResponse::<()>::error("Invalid domain or title"))
        ),
    }
}

/// 更新角色标题
/// PUT /api/v1/roles/title
pub async fn update_role_title<R: CasbinRepository + 'static>(
    casbin_service: web::Data<Arc<RwLock<CasbinService<R>>>>,
    body: web::Json<UpdateRoleTitleRequest>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> Result<HttpResponse> {
    let payload = body.into_inner();
    let service = casbin_service.read().await;
    match service
        .update_role_title(&payload.role, &payload.domain, &payload.title)
        .await
    {
        Ok(true) => {
            Ok(HttpResponse::Ok()
                .json(ApiResponse::<bool>::success_msg("Role title updated", true)))
        }
        Ok(false) => Ok(HttpResponse::Ok().json(ApiResponse::<bool>::success_msg(
            "Role title unchanged",
            false,
        ))),
        Err(_) => Ok(HttpResponse::BadRequest()
            .json(ApiResponse::<()>::error("Invalid role, domain or title"))),
    }
}

// ============================================================================
// 路由配置
// ============================================================================

/// 配置 Casbin API 路由
pub fn configure(cfg: &mut web::ServiceConfig) {
    use crate::repository::DelegatingCasbinRepository;

    cfg.service(
        web::scope("/api/v1")
            // 策略管理
            .route(
                "/policies",
                web::get().to(list_policies::<DelegatingCasbinRepository>),
            )
            .route(
                "/policies",
                web::post().to(add_policy::<DelegatingCasbinRepository>),
            )
            .route(
                "/policies",
                web::delete().to(remove_policy::<DelegatingCasbinRepository>),
            )
            .route(
                "/policies/batch",
                web::post().to(add_policies_batch::<DelegatingCasbinRepository>),
            )
            .route(
                "/policies/reload",
                web::post().to(reload_policies::<DelegatingCasbinRepository>),
            )
            // 角色管理
            .route(
                "/roles",
                web::get().to(list_roles::<DelegatingCasbinRepository>),
            )
            .route(
                "/roles",
                web::post().to(create_role::<DelegatingCasbinRepository>),
            )
            .route(
                "/roles/status",
                web::put().to(update_role_status::<DelegatingCasbinRepository>),
            )
            .route(
                "/roles/title",
                web::put().to(update_role_title::<DelegatingCasbinRepository>),
            )
            .route(
                "/roles/assign",
                web::post().to(assign_role::<DelegatingCasbinRepository>),
            )
            .route(
                "/roles/assign",
                web::delete().to(remove_role::<DelegatingCasbinRepository>),
            )
            .route(
                "/roles/user/{user_id}",
                web::get().to(get_user_roles::<DelegatingCasbinRepository>),
            )
            .route(
                "/roles/inherit",
                web::post().to(add_role_inheritance::<DelegatingCasbinRepository>),
            )
            .route(
                "/roles/inherit",
                web::delete().to(remove_role_inheritance::<DelegatingCasbinRepository>),
            )
            // 权限验证
            .route(
                "/permissions/check",
                web::post().to(check_permission::<DelegatingCasbinRepository>),
            )
            .route(
                "/permissions/batch-check",
                web::post().to(batch_check_permission::<DelegatingCasbinRepository>),
            )
            .route(
                "/permissions/resources",
                web::get().to(list_permission_resources),
            )
            .route(
                "/domains",
                web::get().to(list_domains::<DelegatingCasbinRepository>),
            )
            .route(
                "/domains",
                web::post().to(create_domain::<DelegatingCasbinRepository>),
            )
            .route(
                "/domains/title",
                web::put().to(update_domain_title::<DelegatingCasbinRepository>),
            ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_permission_resources_covers_mounted_control_plane_routes() {
        let resources = collect_permission_resources_uncached();
        let has = |path: &str| resources.iter().any(|item| item.path == path);
        // Always mounted (admin_operations.rs, backend-copy-plan §2.2 keep).
        for path in [
            "/api/v1/admin/event-bus/dlq",
            "/api/v1/admin/cluster/nodes",
            "/api/v1/admin/cluster/failover",
        ] {
            assert!(has(path), "expected {path} in permission resources");
        }
        // IM operations routes exist only with feature `im` (backend-copy-plan §2.2 gate im).
        for path in [
            "/api/v1/admin/messages/search",
            "/api/v1/admin/protocol/methods",
            "/api/v1/admin/reports/export",
        ] {
            assert_eq!(
                has(path),
                cfg!(feature = "im"),
                "{path} must be a permission resource exactly when feature `im` is enabled"
            );
        }
        // Deleted features (backend-copy-plan §2.2: admin_feed.rs deleted; billing.rs is never mounted) must not
        // be exposed as permission resources.
        for prefix in ["/api/v1/admin/feed", "/api/v1/admin/billing"] {
            assert!(
                !resources.iter().any(|item| item.path.starts_with(prefix)),
                "removed {prefix} routes must not be exposed as permission resources"
            );
        }
        // User decision 2026-10-27: cross-server federation admin routes were removed.
        assert!(
            !resources
                .iter()
                .any(|item| item.path.starts_with("/api/v1/admin/federation")),
            "removed federation admin routes must not be exposed as permission resources"
        );
        assert!(
            resources.iter().any(|item| item.path == "/api/v1/tenants"),
            "expected tenant route in permission resources"
        );
        assert!(
            resources.iter().any(|item| item.path == "/api/v1/policies"),
            "expected casbin policy route in permission resources"
        );
        assert!(
            resources
                .iter()
                .any(|item| item.path == "/api/v1/permissions/resources"),
            "expected permissions resources route in permission resources"
        );
        // Migration S2 (UX-26/Q13): the legacy mock-identity `/ws` route was removed;
        // authenticated WebSocket entry is `/ws/integrated` (messaging::integration).
        assert!(
            !resources.iter().any(|item| item.path == "/ws"),
            "legacy mock-auth /ws route must not be exposed as a permission resource"
        );
    }

    #[test]
    fn parse_route_attribute_accepts_api_v1_route() {
        let parsed = parse_route_attribute(r#"#[get("/api/v1/admin/cluster/nodes")]"#);
        assert_eq!(
            parsed,
            Some(("GET".to_string(), "/api/v1/admin/cluster/nodes".to_string()))
        );
    }

    // IM 运营路由（feed 路由随 admin_feed.rs 删除，backend-copy-plan §2.2）
    #[cfg(feature = "im")]
    #[test]
    fn permission_resources_fallback_covers_new_admin_control_plane_routes() {
        let resources = collect_permission_resources_from_sources(api_sources_fallback());
        for expected_path in [
            "/api/v1/admin/messages/search",
            "/api/v1/admin/messages/history",
            "/api/v1/admin/messages/delivery",
            "/api/v1/admin/protocol/methods",
            "/api/v1/admin/protocol/updates",
            "/api/v1/admin/event-bus/dlq",
            "/api/v1/admin/event-bus/dlq/replay",
            "/api/v1/admin/cluster/nodes",
            "/api/v1/admin/cluster/shards",
            "/api/v1/admin/cluster/failover",
        ] {
            assert!(
                resources.iter().any(|item| item.path == expected_path),
                "expected fallback permission resources to include {expected_path}"
            );
        }
    }
}
