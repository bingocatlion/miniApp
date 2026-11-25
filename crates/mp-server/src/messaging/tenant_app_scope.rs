//! Shared decode-before authorization boundary for tenant-scoped RPC handlers.

use std::future::Future;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::rpc_context::RpcContext;
use im_protocol::wire2::control::error_code;
use uuid::Uuid;

use crate::repository::{
    Pagination, RepositoryError, TenantAppMappingFilter, TenantAppMappingRepository,
};

/// Enforces the app already assigned to a platform-authenticated connection.
pub(crate) fn enforce_platform_app(context: &RpcContext, app_id: i64) -> ProtocolResult<()> {
    if context.tenant_id().is_some() && context.app_id() != Some(app_id) {
        return Err(ProtocolError::RpcError {
            code: error_code::PERMISSION_DENIED,
            message: "TENANT_APP_SCOPE_MISMATCH".to_string(),
        });
    }
    Ok(())
}

/// Requires an authenticated user and an app owned by the context tenant before payload decoding.
pub fn require_tenant_app_scope(
    context: &RpcContext,
    tenant_app_mappings: &dyn TenantAppMappingRepository,
) -> ProtocolResult<i64> {
    context
        .user_id()
        .filter(|user_id| *user_id > 0)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 401,
            message: "AUTH_KEY_UNREGISTERED".to_string(),
        })?;
    let app_id = context
        .app_id()
        .filter(|app_id| *app_id > 0)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "APP_ID_REQUIRED".to_string(),
        })?;
    let tenant_id = context
        .tenant_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("tenant required".to_string()))?
        .parse::<Uuid>()
        .map_err(|_| ProtocolError::AuthenticationFailed("invalid tenant".to_string()))?;
    let mappings = block_on_repo(tenant_app_mappings.list(
        TenantAppMappingFilter {
            tenant_id: Some(tenant_id),
            app_id: Some(app_id),
            search: None,
        },
        Pagination::new(1, 1),
    ))?;
    if mappings.items.is_empty() {
        return Err(ProtocolError::AuthenticationFailed(
            "TENANT_APP_SCOPE_MISMATCH".to_string(),
        ));
    }
    Ok(app_id)
}

/// Bridges synchronous RPC handlers to the repository async trait without nesting runtimes.
fn block_on_repo<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = Result<T, RepositoryError>> + Send,
    T: Send,
{
    let run = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| ProtocolError::InternalError(error.to_string()))?
            .block_on(future)
            .map_err(map_repository_error)
    };
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::scope(|scope| scope.spawn(run).join()).map_err(|_| {
            ProtocolError::InternalError("tenant-app repository bridge panicked".to_string())
        })?
    } else {
        run()
    }
}

/// Maps repository failures without converting an unavailable authorization source into success.
fn map_repository_error(error: RepositoryError) -> ProtocolError {
    match error {
        RepositoryError::NotFound(message) => ProtocolError::RpcError { code: 404, message },
        RepositoryError::Configuration(message) => ProtocolError::RpcError { code: 503, message },
        other => ProtocolError::InternalError(other.to_string()),
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::Arc;

    use async_trait::async_trait;
    use im_protocol::rpc_context::RpcContext;
    use uuid::Uuid;

    use crate::repository::{
        PagedResult, Pagination, RepositoryError, TenantAppMappingEntity, TenantAppMappingFilter,
        TenantAppMappingRepository,
    };

    pub(crate) struct TestTenantAppMappingRepository {
        pub(crate) mapped: bool,
    }

    #[async_trait]
    impl TenantAppMappingRepository for TestTenantAppMappingRepository {
        async fn list(
            &self,
            filter: TenantAppMappingFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<TenantAppMappingEntity>, RepositoryError> {
            let items = self
                .mapped
                .then(|| TenantAppMappingEntity {
                    tenant_id: filter.tenant_id.expect("test mapping tenant"),
                    tenant_name: "test".to_string(),
                    tenant_domain: "test.invalid".to_string(),
                    tenant_status: "active".to_string(),
                    app_id: filter.app_id.expect("test mapping app"),
                    label: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                })
                .into_iter()
                .collect();
            Ok(PagedResult::new(items, self.mapped as i64, &pagination))
        }

        async fn upsert(&self, _: Uuid, _: i64, _: Option<String>) -> Result<(), RepositoryError> {
            unreachable!("scope tests only read mappings")
        }

        async fn delete(&self, _: Uuid, _: i64) -> Result<usize, RepositoryError> {
            unreachable!("scope tests only read mappings")
        }

        async fn list_negative_app_ids(&self) -> Result<Vec<i64>, RepositoryError> {
            unreachable!("scope tests only read mappings")
        }
    }

    pub(crate) fn mappings(mapped: bool) -> Arc<dyn TenantAppMappingRepository> {
        Arc::new(TestTenantAppMappingRepository { mapped })
    }

    pub(crate) fn authenticated_tenant_context(method_id: i32, app_id: Option<i64>) -> RpcContext {
        RpcContext::builder()
            .connection_id("tenant-app-scope-test".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(1))
            .app_id(app_id)
            .tenant_id(Some(Uuid::new_v4().to_string()))
            .request_id(1)
            .method_id(method_id)
            .build()
    }
}
