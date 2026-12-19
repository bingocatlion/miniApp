//! Operations tenant directory. The catalog permission is required before the read-only query.

use std::collections::HashMap;

use actix_web::{web, HttpMessage, HttpRequest};
use mp_contract::{
    server::{mount_scoped, Handle, RawJson},
    AdminTenantsList, AdminTenantsListRequest,
};
use mp_kernel::ids::PublicIdKind;
use serde_json::{json, Value};

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError, PagedResponse},
    middleware::TenantContext,
    pagination::{CreatedAtOnly, PageParams},
    repository::{diesel_impl::ops_tenants, RepositoryError},
};

use super::{
    console::{Guarded, PermissionChecker},
    success_message,
};

/// Mounts the tenant directory behind the existing admin catalog permission.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped::<AdminTenantsList, _, _>(cfg, prefix, TenantDirectory, RawJson);
}

#[derive(Clone, Copy)]
struct TenantDirectory;

impl Handle<AdminTenantsList> for TenantDirectory {
    type Error = JsonApiError;

    /// Applies the scope's catalog authorizer before reading the directory.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: AdminTenantsListRequest,
    ) -> Result<Value, JsonApiError> {
        let permissions = request
            .app_data::<web::Data<dyn PermissionChecker>>()
            .cloned()
            .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        Guarded::new(ListTenants, permissions.into_inner())
            .handle(request, path, body)
            .await
    }
}

#[derive(Clone, Copy)]
struct ListTenants;

impl Handle<AdminTenantsList> for ListTenants {
    type Error = JsonApiError;

    /// Returns public tenant references and their display names in a paginated envelope.
    async fn handle(
        &self,
        request: HttpRequest,
        _: Vec<String>,
        _: AdminTenantsListRequest,
    ) -> Result<Value, JsonApiError> {
        if !request
            .extensions()
            .get::<TenantContext>()
            .is_some_and(|context| context.is_system_admin)
        {
            return Err(JsonApiError::new(ErrorCode::PermissionDenied));
        }
        let query = web::Query::<HashMap<String, String>>::from_query(request.query_string())
            .map_err(|_| JsonApiError::invalid_fields(&[("query", "invalid")]))?;
        let params = PageParams::<CreatedAtOnly>::parse(&query)?;
        let page = i32::try_from(params.page)
            .map_err(|_| JsonApiError::invalid_fields(&[("page", "out_of_range")]))?;
        let page_size = params.page_size as i32;
        let state = query.get("state").cloned();
        if state
            .as_deref()
            .is_some_and(|s| !matches!(s, "pending" | "active" | "suspended" | "tombstoned"))
        {
            return Err(JsonApiError::invalid_fields(&[("state", "invalid")]));
        }
        let pool = request
            .app_data::<web::Data<DbPool>>()
            .cloned()
            .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        tracing::debug!(
            page,
            page_size,
            ?state,
            "listing operations tenant directory"
        );
        let (rows, total) = web::block(move || {
            let mut conn = pool.get()?;
            ops_tenants::list(&mut conn, params, state.as_deref())
        })
        .await
        .map_err(|error| directory_error(RepositoryError::Internal(error.to_string())))?
        .map_err(directory_error)?;
        let items: Vec<_> = rows
            .into_iter()
            .map(|row| {
                json!({
                    "tenant_ref": PublicIdKind::Tenant.encode(row.id.as_u128()),
                    "name": row.name,
                    "state": row.state,
                })
            })
            .collect();
        tracing::debug!(
            count = items.len(),
            total,
            "listed operations tenant directory"
        );
        Ok(json!(PagedResponse::new(
            success_message(),
            items,
            page,
            page_size,
            total
        )))
    }
}

/// Logs database failures without returning connection details to the caller.
fn directory_error(error: RepositoryError) -> JsonApiError {
    tracing::error!(%error, "operations tenant directory unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
