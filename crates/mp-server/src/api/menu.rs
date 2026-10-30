//! 菜单 API (迁移自 controller/menu.go)
//!
//! 菜单管理接口，支持多租户隔离

use actix_web::{delete, get, post, put, web, HttpRequest, HttpResponse};
use casbin::Enforcer;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::errors::{ErrorCode, ErrorResponse, PagedResponse, SuccessResponse};
use crate::i18n::I18n;
use crate::middleware::i18n::get_locale;
use crate::middleware::{AuthenticatedUser, Permission, TenantContext};
use crate::models::{NewRouter, Router, RouterQuery, UpdateRouter};
use crate::repository::{CasbinFilter, DelegatingCasbinRepository};
use crate::services::casbin::{AddPolicyRequest, CasbinService, RemovePolicyRequest};
use crate::services::{MenuService, TenantService};

mod seeds;

fn normalize_menu_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return "/".to_string();
    }

    let with_leading = if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        format!("/{}", trimmed)
    };

    let compact = with_leading
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    format!("/{}", compact)
}

fn resolve_menu_full_paths(menus: &[Router]) -> HashMap<i32, String> {
    let index: HashMap<i32, &Router> = menus.iter().map(|item| (item.id, item)).collect();
    let mut cache = HashMap::<i32, String>::new();

    fn resolve_node_path(
        menu_id: i32,
        index: &HashMap<i32, &Router>,
        cache: &mut HashMap<i32, String>,
        visiting: &mut HashSet<i32>,
    ) -> String {
        if let Some(path) = cache.get(&menu_id) {
            return path.clone();
        }

        let Some(current) = index.get(&menu_id) else {
            return "/".to_string();
        };

        if !visiting.insert(menu_id) {
            // 出现循环父子关系时，降级为当前路径，避免递归爆栈。
            let fallback = normalize_menu_path(&current.path);
            cache.insert(menu_id, fallback.clone());
            return fallback;
        }

        let current_path = current.path.trim();
        let resolved = if current.parent_id == 0 || current_path.starts_with('/') {
            normalize_menu_path(current_path)
        } else {
            let parent_path = resolve_node_path(current.parent_id, index, cache, visiting);
            if parent_path == "/" {
                normalize_menu_path(&format!("/{}", current_path))
            } else {
                normalize_menu_path(&format!("{}/{}", parent_path, current_path))
            }
        };

        visiting.remove(&menu_id);
        cache.insert(menu_id, resolved.clone());
        resolved
    }

    for menu in menus {
        let mut visiting = HashSet::new();
        let _ = resolve_node_path(menu.id, &index, &mut cache, &mut visiting);
    }

    cache
}

#[derive(Debug, Deserialize)]
pub struct SyncMenuPoliciesBody {
    pub action: Option<String>,
    pub domain: Option<String>,
    pub remove_stale: Option<bool>,
    pub status: Option<i32>,
    pub subject: String,
    pub tenant_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct SyncMenuPoliciesResult {
    pub action: String,
    pub added: usize,
    pub domain: String,
    pub existing: usize,
    pub remove_stale: bool,
    pub removed: usize,
    pub status: i32,
    pub subject: String,
    pub total_menu_resources: usize,
}

#[derive(Debug, Deserialize, Default)]
pub struct SyncAdminFeatureMenusBody {
    pub overwrite: Option<bool>,
    pub tenant_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct SyncAdminFeatureMenusResult {
    pub created: usize,
    pub overwrite: bool,
    pub skipped: usize,
    pub tenant_id: Option<Uuid>,
    pub total_defined: usize,
    pub updated: usize,
}

/// GET /api/v1/menu/tree - 获取用户菜单树 (对应 cMenu.All)
#[get("/api/v1/menu/tree")]
pub async fn get_menu_tree(
    req: HttpRequest,
    menu_service: web::Data<Arc<MenuService>>,
    i18n: web::Data<I18n>,
    enforcer: web::Data<Arc<RwLock<Enforcer>>>,
    user: AuthenticatedUser,
    tenant_ctx: TenantContext,
) -> HttpResponse {
    let locale = get_locale(&req);

    // 获取 enforcer 读锁
    let enforcer_guard = enforcer.read().await;

    match menu_service
        .get_user_menu_tree(
            user.user_id,
            if tenant_ctx.is_system_admin {
                None
            } else {
                Some(tenant_ctx.tenant_id)
            },
            &tenant_ctx.tenant_domain,
            &enforcer_guard,
        )
        .await
    {
        Ok(tree) => {
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), tree))
        }
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
    }
}

/// GET /api/v1/menu/all - 获取用户菜单 (前端 getAllMenusApi 使用)
///
/// 这是 /menu/tree 的别名，用于兼容前端 vue-vben-admin 的 API 调用
#[get("/api/v1/menu/all")]
pub async fn get_all_menus(
    req: HttpRequest,
    menu_service: web::Data<Arc<MenuService>>,
    i18n: web::Data<I18n>,
    enforcer: web::Data<Arc<RwLock<Enforcer>>>,
    user: AuthenticatedUser,
    tenant_ctx: TenantContext,
) -> HttpResponse {
    let locale = get_locale(&req);

    // 获取 enforcer 读锁
    let enforcer_guard = enforcer.read().await;

    match menu_service
        .get_user_menu_tree(
            user.user_id,
            if tenant_ctx.is_system_admin {
                None
            } else {
                Some(tenant_ctx.tenant_id)
            },
            &tenant_ctx.tenant_domain,
            &enforcer_guard,
        )
        .await
    {
        Ok(tree) => {
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), tree))
        }
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
    }
}

/// GET /api/v1/menu/list - 获取菜单列表 (管理接口)
///
/// 普通用户只能查看本租户菜单，系统管理员可查看所有菜单
#[get("/api/v1/menu/list")]
pub async fn list_menus(
    req: HttpRequest,
    menu_service: web::Data<Arc<MenuService>>,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    query: web::Query<RouterQuery>,
) -> HttpResponse {
    let locale = get_locale(&req);

    // 使用租户上下文进行数据隔离
    let tenant_filter = if tenant_ctx.is_system_admin {
        query.tenant_id // 系统管理员可指定租户，或查看全部
    } else {
        Some(tenant_ctx.tenant_id) // 普通用户只能查看本租户
    };

    match menu_service.list_menus(tenant_filter, &query).await {
        Ok((menus, total)) => {
            let page = query.page.unwrap_or(1);
            let page_size = query.page_size.unwrap_or(100);
            HttpResponse::Ok().json(PagedResponse::new(
                "success".to_string(),
                menus,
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

/// POST /api/v1/menu - 创建菜单
///
/// 系统管理员可以创建任意租户菜单，普通用户只能创建本租户菜单
#[post("/api/v1/menu")]
pub async fn create_menu(
    req: HttpRequest,
    menu_service: web::Data<Arc<MenuService>>,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    body: web::Json<NewRouter>,
) -> HttpResponse {
    let locale = get_locale(&req);

    // 如果非系统管理员尝试为其他租户创建菜单，拒绝
    if !tenant_ctx.is_system_admin {
        if let Some(menu_tenant_id) = body.tenant_id {
            if menu_tenant_id != tenant_ctx.tenant_id {
                let code = ErrorCode::TenantAccessDenied;
                let msg = i18n.error(&locale, code.i18n_key());
                return ErrorResponse::new(code, msg).to_response(code.http_status());
            }
        }
    }

    match menu_service.create_menu(body.into_inner()).await {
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

/// PUT /api/v1/menu/{id} - 更新菜单
#[put("/api/v1/menu/{id}")]
pub async fn update_menu(
    req: HttpRequest,
    menu_service: web::Data<Arc<MenuService>>,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    path: web::Path<i32>,
    body: web::Json<UpdateRouter>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let menu_id = path.into_inner();

    // 检查菜单是否属于当前租户（非系统管理员）
    if !tenant_ctx.is_system_admin {
        if let Ok(menu) = menu_service.get_menu(menu_id).await {
            if let Some(menu_tenant_id) = menu.tenant_id {
                if menu_tenant_id != tenant_ctx.tenant_id {
                    let code = ErrorCode::TenantAccessDenied;
                    let msg = i18n.error(&locale, code.i18n_key());
                    return ErrorResponse::new(code, msg).to_response(code.http_status());
                }
            }
        }
    }

    match menu_service.update_menu(menu_id, body.into_inner()).await {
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

/// DELETE /api/v1/menu/{id} - 删除菜单
#[delete("/api/v1/menu/{id}")]
pub async fn delete_menu(
    req: HttpRequest,
    menu_service: web::Data<Arc<MenuService>>,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    path: web::Path<i32>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let menu_id = path.into_inner();

    // 检查菜单是否属于当前租户（非系统管理员）
    if !tenant_ctx.is_system_admin {
        if let Ok(menu) = menu_service.get_menu(menu_id).await {
            if let Some(menu_tenant_id) = menu.tenant_id {
                if menu_tenant_id != tenant_ctx.tenant_id {
                    let code = ErrorCode::TenantAccessDenied;
                    let msg = i18n.error(&locale, code.i18n_key());
                    return ErrorResponse::new(code, msg).to_response(code.http_status());
                }
            }
        }
    }

    match menu_service.delete_menu(menu_id).await {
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

/// POST /api/v1/menu/sync-policies
///
/// 将指定租户菜单同步为 Casbin 资源策略（数据库）。
#[post("/api/v1/menu/sync-policies")]
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
pub async fn sync_menu_policies(
    req: HttpRequest,
    menu_service: web::Data<Arc<MenuService>>,
    tenant_service: web::Data<Arc<TenantService>>,
    casbin_service: web::Data<Arc<RwLock<CasbinService<DelegatingCasbinRepository>>>>,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    _permission: Permission,
    body: web::Json<SyncMenuPoliciesBody>,
) -> HttpResponse {
    let locale = get_locale(&req);

    let target_tenant_id = if tenant_ctx.is_system_admin {
        body.tenant_id.unwrap_or(tenant_ctx.tenant_id)
    } else {
        if let Some(tenant_id) = body.tenant_id {
            if tenant_id != tenant_ctx.tenant_id {
                let code = ErrorCode::TenantAccessDenied;
                let msg = i18n.error(&locale, code.i18n_key());
                return ErrorResponse::new(code, msg).to_response(code.http_status());
            }
        }
        tenant_ctx.tenant_id
    };

    let subject = body.subject.trim();
    if subject.is_empty() {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    let action = body.action.as_deref().unwrap_or("read").trim().to_string();
    if action.is_empty() {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    let status = body.status.unwrap_or(1);
    let remove_stale = body.remove_stale.unwrap_or(false);

    let domain = {
        let from_body = body.domain.as_deref().unwrap_or("").trim().to_string();
        if !from_body.is_empty() {
            from_body
        } else {
            match tenant_service.get_tenant(target_tenant_id).await {
                Ok(tenant) if !tenant.domain.trim().is_empty() => tenant.domain,
                _ => tenant_ctx.tenant_domain.clone(),
            }
        }
    };

    let menus = match menu_service.get_all_menus(Some(target_tenant_id)).await {
        Ok(items) => items,
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
    };

    let full_paths = resolve_menu_full_paths(&menus);
    let resources: Vec<String> = menus
        .iter()
        .filter(|item| item.status == status)
        .filter_map(|item| full_paths.get(&item.id).cloned())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    let mut resources = resources;
    resources.sort();

    let service = casbin_service.read().await;

    let mut added = 0usize;
    let mut existing = 0usize;
    for object in &resources {
        match service
            .add_policy(AddPolicyRequest {
                subject: subject.to_string(),
                domain: domain.clone(),
                object: object.clone(),
                action: action.clone(),
            })
            .await
        {
            Ok(true) => added += 1,
            Ok(false) => existing += 1,
            Err(_) => {
                return HttpResponse::InternalServerError().json(ErrorResponse::new(
                    ErrorCode::General,
                    "同步菜单策略失败".to_string(),
                ));
            }
        }
    }

    let mut removed = 0usize;
    if remove_stale {
        let filter = CasbinFilter {
            ptype: Some("p".to_string()),
            subject: Some(subject.to_string()),
            domain: Some(domain.clone()),
            object: None,
            action: Some(action.clone()),
        };

        match service.list_policies(Some(filter)).await {
            Ok(result) => {
                let resources_set: HashSet<String> = resources.iter().cloned().collect();
                for item in result.policies {
                    let object = item.object.trim().to_string();
                    if object.is_empty() {
                        continue;
                    }
                    // 仅清理“菜单路径策略”，避免误删 API 资源策略。
                    if object.starts_with("/api/") {
                        continue;
                    }
                    if !resources_set.contains(&object) {
                        match service
                            .remove_policy(RemovePolicyRequest {
                                subject: subject.to_string(),
                                domain: domain.clone(),
                                object,
                                action: action.clone(),
                            })
                            .await
                        {
                            Ok(true) => removed += 1,
                            Ok(false) => {}
                            Err(_) => {
                                return HttpResponse::InternalServerError().json(
                                    ErrorResponse::new(
                                        ErrorCode::General,
                                        "清理过期菜单策略失败".to_string(),
                                    ),
                                );
                            }
                        }
                    }
                }
            }
            Err(_) => {
                return HttpResponse::InternalServerError().json(ErrorResponse::new(
                    ErrorCode::General,
                    "读取现有策略失败".to_string(),
                ));
            }
        }
    }

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        SyncMenuPoliciesResult {
            action,
            added,
            domain,
            existing,
            remove_stale,
            removed,
            status,
            subject: subject.to_string(),
            total_menu_resources: resources.len(),
        },
    ))
}

/// POST /api/v1/menu/sync-admin-features
///
/// 将管理后台功能菜单路径写入菜单管理列表（幂等 upsert）。
#[post("/api/v1/menu/sync-admin-features")]
pub async fn sync_admin_feature_menus(
    req: HttpRequest,
    menu_service: web::Data<Arc<MenuService>>,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    _permission: Permission,
    body: web::Json<SyncAdminFeatureMenusBody>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let body = body.into_inner();
    let overwrite = body.overwrite.unwrap_or(true);

    let target_tenant_id = if tenant_ctx.is_system_admin {
        match body.tenant_id {
            Some(tenant_id) if tenant_id != Uuid::nil() => Some(tenant_id),
            _ => None,
        }
    } else {
        if let Some(tenant_id) = body.tenant_id {
            if tenant_id != tenant_ctx.tenant_id {
                let code = ErrorCode::TenantAccessDenied;
                let msg = i18n.error(&locale, code.i18n_key());
                return ErrorResponse::new(code, msg).to_response(code.http_status());
            }
        }
        Some(tenant_ctx.tenant_id)
    };

    let lookup_tenant_id = target_tenant_id.unwrap_or(Uuid::nil());
    let list_query = RouterQuery {
        page: Some(1),
        page_size: Some(5000),
        status: None,
        parent_id: None,
        tenant_id: None,
    };
    let (existing, _) = match menu_service
        .list_menus(Some(lookup_tenant_id), &list_query)
        .await
    {
        Ok(result) => result,
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
    };

    let mut existing_by_path = HashMap::new();
    let mut path_to_id = HashMap::<String, i32>::new();
    for item in existing {
        let key = normalize_menu_path(&item.path);
        path_to_id.insert(key.clone(), item.id);
        existing_by_path.insert(key, item);
    }

    let mut seeds = seeds::admin_feature_menu_seeds();
    seeds.sort_by(|a, b| {
        let a_depth = a
            .path
            .split('/')
            .filter(|segment| !segment.is_empty())
            .count();
        let b_depth = b
            .path
            .split('/')
            .filter(|segment| !segment.is_empty())
            .count();
        a_depth
            .cmp(&b_depth)
            .then(a.order_no.cmp(&b.order_no))
            .then(a.path.cmp(&b.path))
    });

    let total_defined = seeds.len();
    let mut created = 0usize;
    let mut updated = 0usize;
    let mut skipped = 0usize;

    for seed in seeds {
        let path = normalize_menu_path(&seed.path);
        let parent_id = seed
            .parent_path
            .as_deref()
            .map(normalize_menu_path)
            .and_then(|parent_path| path_to_id.get(&parent_path).copied())
            .unwrap_or(0);

        if let Some(existing_menu) = existing_by_path.get(&path).cloned() {
            path_to_id.insert(path.clone(), existing_menu.id);
            if !overwrite {
                skipped += 1;
                continue;
            }

            let update = UpdateRouter {
                parent_id: Some(parent_id),
                path: Some(path.clone()),
                name: Some(seed.name.clone()),
                component: seed.component.clone(),
                redirect: seed.redirect.clone(),
                title: Some(seed.title.clone()),
                icon: seed.icon.clone(),
                order_no: Some(seed.order_no),
                status: Some(seed.status),
                hide_menu: Some(seed.hide_menu),
                hide_breadcrumb: Some(false),
                hide_children_in_menu: Some(false),
                affix: Some(false),
                frame_src: None,
                permission_code: seed.permission_code.clone(),
                updated_at: None,
            };
            if let Err(code) = menu_service.update_menu(existing_menu.id, update).await {
                let msg = i18n.error(&locale, code.i18n_key());
                return ErrorResponse::new(code, msg).to_response(code.http_status());
            }
            updated += 1;
            continue;
        }

        let new_menu = NewRouter {
            tenant_id: target_tenant_id,
            parent_id,
            path: path.clone(),
            name: seed.name.clone(),
            component: seed.component.clone(),
            redirect: seed.redirect.clone(),
            title: seed.title.clone(),
            icon: seed.icon.clone(),
            order_no: seed.order_no,
            status: seed.status,
            hide_menu: seed.hide_menu,
            hide_breadcrumb: false,
            hide_children_in_menu: false,
            affix: false,
            frame_src: None,
            permission_code: seed.permission_code.clone(),
        };
        let id = match menu_service.create_menu(new_menu).await {
            Ok(value) => value,
            Err(code) => {
                let msg = i18n.error(&locale, code.i18n_key());
                return ErrorResponse::new(code, msg).to_response(code.http_status());
            }
        };
        created += 1;
        path_to_id.insert(path, id);
    }

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        SyncAdminFeatureMenusResult {
            created,
            overwrite,
            skipped,
            tenant_id: target_tenant_id,
            total_defined,
            updated,
        },
    ))
}

/// 配置菜单路由
pub fn configure(cfg: &mut web::ServiceConfig) {
    seeds::preload_admin_feature_menu_seeds();
    cfg.service(get_menu_tree)
        .service(get_all_menus)
        .service(list_menus)
        .service(create_menu)
        .service(update_menu)
        .service(delete_menu)
        .service(sync_menu_policies)
        .service(sync_admin_feature_menus);
}
