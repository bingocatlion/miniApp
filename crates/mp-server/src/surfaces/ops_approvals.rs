//! Approval history scoped by the authenticated operations request.

use std::collections::HashMap;

use actix_web::{web, HttpMessage, HttpRequest};
use mp_contract::{
    server::{mount_scoped, Handle, RawJson},
    AdminApprovalsList, AdminApprovalsListRequest,
};
use serde_json::{json, Value};

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError, PagedResponse},
    middleware::TenantContext,
    pagination::{CreatedAtOnly, PageParams},
    repository::{diesel_impl::ops_approvals, RepositoryError},
};

use super::{
    console::{Guarded, PermissionChecker},
    success_message,
};

/// Mounts the operations catalog method with its normal scope middleware.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped::<AdminApprovalsList, _, _>(cfg, prefix, ApprovalDirectory, RawJson);
}

#[derive(Clone, Copy)]
struct ApprovalDirectory;

impl Handle<AdminApprovalsList> for ApprovalDirectory {
    type Error = JsonApiError;

    /// Requires the ADR-0006 approval-list permission before looking up any records.
    async fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        body: AdminApprovalsListRequest,
    ) -> Result<Value, JsonApiError> {
        let permissions = req
            .app_data::<web::Data<dyn PermissionChecker>>()
            .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        Guarded::new(ListApprovals, permissions.clone().into_inner())
            .handle(req, path, body)
            .await
    }
}

#[derive(Clone, Copy)]
struct ListApprovals;

impl Handle<AdminApprovalsList> for ListApprovals {
    type Error = JsonApiError;

    /// Lists public fields within the tenant selection validated by middleware.
    async fn handle(
        &self,
        req: HttpRequest,
        _: Vec<String>,
        _: AdminApprovalsListRequest,
    ) -> Result<Value, JsonApiError> {
        let scope = {
            let extensions = req.extensions();
            let context = extensions
                .get::<TenantContext>()
                .filter(|context| context.is_system_admin)
                .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
            req.headers()
                .contains_key("X-Tenant-Id")
                .then_some(context.tenant_id)
        };
        let query = web::Query::<HashMap<String, String>>::from_query(req.query_string())
            .map_err(|_| JsonApiError::invalid_fields(&[("query", "invalid")]))?;
        let params = PageParams::<CreatedAtOnly>::parse(&query)?;
        let page = i32::try_from(params.page)
            .map_err(|_| JsonApiError::invalid_fields(&[("page", "out_of_range")]))?;
        let page_size = params.page_size as i32;
        let pool = req
            .app_data::<web::Data<DbPool>>()
            .cloned()
            .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        tracing::debug!(?scope, page, page_size, "listing operations approvals");
        let (rows, total) = web::block(move || {
            let mut conn = pool.get()?;
            ops_approvals::list(&mut conn, scope, params)
        })
        .await
        .map_err(|error| directory_error(RepositoryError::Internal(error.to_string())))?
        .map_err(directory_error)?;
        tracing::debug!(count = rows.len(), total, "listed operations approvals");
        Ok(json!(PagedResponse::new(
            success_message(),
            rows,
            page,
            page_size,
            total
        )))
    }
}

/// Keeps infrastructure failures out of the returned approval envelope.
fn directory_error(error: RepositoryError) -> JsonApiError {
    tracing::error!(%error, "operations approval history unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
