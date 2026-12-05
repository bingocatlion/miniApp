//! Search route authorization before any engine or fallback request.

mod console_queries;
mod distribution_queries;
pub use console_queries::ConsoleSearchRuntime;
pub use distribution_queries::DistSearchRuntime;

use std::sync::Arc;

use actix_web::{middleware::from_fn, web, HttpMessage, HttpRequest, HttpResponse, ResponseError};
use mp_contract::{
    server::{mount_scoped, mount_scoped_resource, Handle, Wrap},
    DevSearch, DevSearchRequest, DevSearchResponse, DevSearchResponsePagination, DistSearch,
    DistSearchRequest, DistSearchResponse, TenantSearch, TenantSearchRequest, TenantSearchResponse,
};
use serde::Serialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    middleware::{rate_limit::dist_rate_limit::DistRateLimit, TenantContext},
    pagination::{DEFAULT_LIMIT, DEFAULT_PAGE_SIZE, MAX_LIMIT, MAX_PAGE_SIZE},
    repository::{diesel_impl::search_scope, RepositoryError},
};

use super::{
    console::{ConsolePrincipal, Guarded, PermissionChecker},
    host_signature::{verify_configured, HostContext},
    success_message, Envelope,
};

/// Current developer search scope created by the guarded search route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeveloperSearchScope {
    pub tenant_id: Uuid,
    pub org_ids: Vec<Uuid>,
}

/// Mounts the developer search route and applies its membership guard.
pub fn mount_dev<H>(
    cfg: &mut web::ServiceConfig,
    prefix: &str,
    pool: DbPool,
    permissions: Arc<dyn PermissionChecker>,
    handler: H,
) where
    H: Handle<DevSearch, Error = JsonApiError>,
{
    mount_dev_with_pool(cfg, prefix, Some(pool), permissions, handler);
}

/// Shares route construction with the dependency-free catalog inspector.
fn mount_dev_with_pool<H>(
    cfg: &mut web::ServiceConfig,
    prefix: &str,
    pool: Option<DbPool>,
    permissions: Arc<dyn PermissionChecker>,
    handler: H,
) where
    H: Handle<DevSearch, Error = JsonApiError>,
{
    mount_scoped::<DevSearch, _, _>(
        cfg,
        prefix,
        Guarded::new(Developer { pool, handler }, permissions),
        ConsolePage,
    );
}

/// Mounts tenant search inside the bound console tenant scope.
pub fn mount_tenant<H>(
    cfg: &mut web::ServiceConfig,
    prefix: &str,
    permissions: Arc<dyn PermissionChecker>,
    handler: H,
) where
    H: Handle<TenantSearch, Error = JsonApiError>,
{
    mount_scoped::<TenantSearch, _, _>(
        cfg,
        prefix,
        Guarded::new(Tenant(handler), permissions),
        ConsolePage,
    );
}

/// Mounts distribution search behind the host signature and per-host quota.
pub fn mount_dist<H>(cfg: &mut web::ServiceConfig, prefix: &str, handler: H)
where
    H: Handle<DistSearch, Error = JsonApiError>,
{
    mount_scoped_resource::<DistSearch, _, _, _>(
        cfg,
        prefix,
        Distribution(handler),
        Envelope,
        |resource| resource.wrap(from_fn(verify_configured)),
    );
}

#[derive(Clone)]
struct Distribution<H>(H);

impl<H> Handle<DistSearch> for Distribution<H>
where
    H: Handle<DistSearch, Error = JsonApiError>,
{
    type Error = JsonApiError;

    /// Checks the signed host reference and typed inputs before executing a search.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        mut query: DistSearchRequest,
    ) -> Result<DistSearchResponse, JsonApiError> {
        let host_id = {
            let extensions = request.extensions();
            let host = extensions
                .get::<HostContext>()
                .filter(|host| host.matches_signing_key(&query.host))
                .ok_or_else(|| JsonApiError::new(ErrorCode::SignatureInvalid))?;
            host.host_app_id
        };
        normalize_keyword(&mut query.q)?;
        let limit = query.limit.unwrap_or(i64::from(DEFAULT_LIMIT));
        if !(1..=i64::from(MAX_LIMIT)).contains(&limit) {
            return Err(JsonApiError::invalid_fields(&[("limit", "out_of_range")]));
        }
        query.limit = Some(limit);
        let limiter = request
            .app_data::<web::Data<DistRateLimit>>()
            .cloned()
            .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        DistRateLimit::check_search(limiter, &request, host_id).await?;
        self.0.handle(request, path, query).await
    }
}

#[derive(Clone)]
struct Developer<H> {
    pool: Option<DbPool>,
    handler: H,
}

#[derive(Clone)]
struct Tenant<H>(H);

impl<H> Handle<TenantSearch> for Tenant<H>
where
    H: Handle<TenantSearch, Error = JsonApiError>,
{
    type Error = JsonApiError;

    /// Allows search only after the console chain binds the principal to its tenant.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        mut query: TenantSearchRequest,
    ) -> Result<TenantSearchResponse, JsonApiError> {
        console_scope(&request)?;
        let (page, page_size) = console_keyword(&mut query.q, query.page, query.page_size)?;
        (query.page, query.page_size) = (Some(page), Some(page_size));
        self.0.handle(request, path, query).await
    }
}

impl<H> Handle<DevSearch> for Developer<H>
where
    H: Handle<DevSearch, Error = JsonApiError>,
{
    type Error = JsonApiError;

    /// Binds the current database membership before invoking the catalog handler.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        mut query: DevSearchRequest,
    ) -> Result<DevSearchResponse, JsonApiError> {
        let (tenant_id, actor) = console_scope(&request)?;
        let (page, page_size) = console_keyword(&mut query.q, query.page, query.page_size)?;
        (query.page, query.page_size) = (Some(page), Some(page_size));
        let pool = self.pool.clone().ok_or_else(unavailable)?;
        let org_ids = web::block(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            search_scope::developer_orgs(&mut conn, tenant_id, actor)
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;
        if org_ids.is_empty() {
            return Ok(DevSearchResponse {
                items: Vec::new(),
                fallback: false,
                pagination: DevSearchResponsePagination {
                    page,
                    page_size,
                    total: 0,
                    total_pages: 0,
                    estimated: None,
                },
            });
        }
        request
            .extensions_mut()
            .insert(DeveloperSearchScope { tenant_id, org_ids });
        self.handler.handle(request, path, query).await
    }
}

/// Resolves the principal and tenant context produced by the console chain.
fn console_scope(request: &HttpRequest) -> Result<(Uuid, i64), JsonApiError> {
    let extensions = request.extensions();
    let principal = extensions
        .get::<ConsolePrincipal>()
        .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
    let tenant = extensions
        .get::<TenantContext>()
        .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
    if tenant.tenant_id != principal.tenant_id || tenant.is_system_admin {
        return Err(JsonApiError::new(ErrorCode::PermissionDenied));
    }
    Ok((tenant.tenant_id, principal.user_id))
}

/// Validates the console page window and normalizes the query before calling any dependency.
fn console_keyword(
    q: &mut String,
    page: Option<i64>,
    page_size: Option<i64>,
) -> Result<(i64, i64), JsonApiError> {
    normalize_keyword(q)?;
    let page = page.unwrap_or(1);
    if !(1..=i64::from(i32::MAX)).contains(&page) {
        return Err(JsonApiError::invalid_fields(&[("page", "out_of_range")]));
    }
    let page_size = page_size.unwrap_or(i64::from(DEFAULT_PAGE_SIZE));
    if !(1..=i64::from(MAX_PAGE_SIZE)).contains(&page_size) {
        return Err(JsonApiError::invalid_fields(&[(
            "page_size",
            "out_of_range",
        )]));
    }
    Ok((page, page_size))
}

/// Validates the trimmed Unicode keyword shared by the search surfaces.
fn normalize_keyword(q: &mut String) -> Result<(), JsonApiError> {
    let trimmed = q.trim();
    let count = trimmed.chars().count();
    if !(1..=64).contains(&count) || trimmed.contains('\0') {
        return Err(JsonApiError::invalid_fields(&[("q", "invalid")]));
    }
    if trimmed.len() != q.len() {
        *q = trimmed.to_owned();
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct ConsolePage;

impl Wrap for ConsolePage {
    /// Moves only the typed pagination from the SDK response to the wire envelope.
    fn wrap<T: Serialize>(&self, value: T) -> HttpResponse {
        if let Ok(Value::Object(mut data)) = serde_json::to_value(value) {
            if let Some(pagination) = data.remove("pagination") {
                return HttpResponse::Ok().json(json!({"code": 0, "message": success_message(), "data": data, "pagination": pagination}));
            }
        }
        tracing::error!("invalid console search response shape");
        JsonApiError::new(ErrorCode::General).error_response()
    }

    /// Returns the standard invalid input envelope for malformed query values.
    fn invalid_input(&self, reason: String) -> HttpResponse {
        Envelope.invalid_input(reason)
    }
}

/// Reports unavailability of the organization directory without database diagnostics.
fn unavailable() -> JsonApiError {
    tracing::warn!("developer search scope unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
