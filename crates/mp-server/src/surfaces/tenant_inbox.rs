//! Tenant-console inbox reads and acknowledgements.

use std::{collections::HashMap, sync::Arc};

use actix_web::{web, HttpMessage, HttpRequest};
use diesel::PgConnection;
use mp_contract::{
    server::{mount_scoped, Handle, RawJson},
    TenantInboxList, TenantInboxListRequest, TenantInboxMarkRead,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError, PagedResponse},
    middleware::TenantContext,
    pagination::{CreatedAtOnly, PageParams, SortDir},
    repository::{diesel_impl::tenant_inbox::Recipient, RepositoryError},
};

use super::{
    console::{ConsolePrincipal, Guarded, PermissionChecker},
    mount_method, success_message,
};

/// Mounts the tenant inbox catalog methods behind their respective Casbin checks.
pub(super) fn mount(
    cfg: &mut web::ServiceConfig,
    prefix: &str,
    permissions: Arc<dyn PermissionChecker>,
) {
    mount_scoped::<TenantInboxList, _, _>(
        cfg,
        prefix,
        Guarded::new(ListInbox, permissions.clone()),
        RawJson,
    );
    mount_method::<TenantInboxMarkRead, _>(cfg, prefix, Guarded::new(MarkInboxRead, permissions));
}

#[derive(Clone, Copy)]
struct ListInbox;

impl Handle<TenantInboxList> for ListInbox {
    type Error = JsonApiError;

    /// Returns a page and its total, optionally restricted to unread notifications.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        _body: TenantInboxListRequest,
    ) -> Result<Value, JsonApiError> {
        let query = web::Query::<HashMap<String, String>>::from_query(request.query_string())
            .map_err(|_| JsonApiError::invalid_fields(&[("query", "invalid")]))?;
        let params = PageParams::<CreatedAtOnly>::parse(&query)?;
        let page = i32::try_from(params.page)
            .map_err(|_| JsonApiError::invalid_fields(&[("page", "out_of_range")]))?;
        let page_size = params.page_size as i32;
        let unread = query
            .get("unread")
            .map(|value| value.parse::<bool>())
            .transpose()
            .map_err(|_| JsonApiError::invalid_fields(&[("unread", "invalid")]))?
            .unwrap_or(false);
        tracing::debug!(page, page_size, unread, "listing tenant inbox");
        let result = run(&request, move |recipient, conn| {
            recipient.list(
                conn,
                unread,
                params.sort.dir == SortDir::Desc,
                i64::from(params.page_size),
                params.offset() as i64,
            )
        })
        .await?;
        tracing::debug!(
            items = result.items.len(),
            total = result.total,
            "tenant inbox listed"
        );
        Ok(json!(PagedResponse::new(
            success_message(),
            result.items,
            page,
            page_size,
            result.total,
        )))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MarkSelection {
    ids: Option<Vec<i64>>,
    all: Option<bool>,
}

#[derive(Clone, Copy)]
struct MarkInboxRead;

impl Handle<TenantInboxMarkRead> for MarkInboxRead {
    type Error = JsonApiError;

    /// Marks the current recipient's items as read and returns the number changed.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: Value,
    ) -> Result<Value, JsonApiError> {
        let selection: MarkSelection = serde_json::from_value(body)
            .map_err(|_| JsonApiError::invalid_fields(&[("body", "invalid")]))?;
        let ids = match (selection.ids, selection.all) {
            (Some(ids), None) if !ids.is_empty() && ids.iter().all(|id| *id > 0) => Some(ids),
            (None, Some(true)) => None,
            _ => return Err(JsonApiError::invalid_fields(&[("body", "invalid")])),
        };
        tracing::debug!(
            selected = ids.as_ref().map(Vec::len),
            "marking tenant inbox items as read"
        );
        let updated = run(&request, move |recipient, conn| {
            recipient.mark_read(conn, ids)
        })
        .await?;
        tracing::debug!(updated, "tenant inbox items marked as read");
        Ok(json!({ "updated": updated }))
    }
}

/// Resolves the recipient from trusted extensions and runs the blocking PostgreSQL operation.
async fn run<T: Send + 'static>(
    request: &HttpRequest,
    operation: impl FnOnce(Recipient, &mut PgConnection) -> Result<T, RepositoryError> + Send + 'static,
) -> Result<T, JsonApiError> {
    let recipient = {
        let extensions = request.extensions();
        let principal = extensions
            .get::<ConsolePrincipal>()
            .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        let tenant = extensions
            .get::<TenantContext>()
            .filter(|tenant| !tenant.is_system_admin && tenant.tenant_id == principal.tenant_id)
            .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
        if principal.user_id <= 0 {
            return Err(JsonApiError::new(ErrorCode::TokenInvalid));
        }
        Recipient {
            tenant_id: tenant.tenant_id,
            user_id: principal.user_id,
        }
    };
    let pool = request
        .app_data::<web::Data<DbPool>>()
        .map(|pool| pool.get_ref().clone())
        .ok_or_else(|| unavailable("runtime"))?;
    web::block(move || {
        let mut conn = pool.get().map_err(RepositoryError::from)?;
        operation(recipient, &mut conn)
    })
    .await
    .map_err(|_| unavailable("database task"))?
    .map_err(|_| unavailable("database"))
}

/// Logs the dependency stage without exposing notification data.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "tenant inbox dependency unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
