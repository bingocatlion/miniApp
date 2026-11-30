//! Platform tenant mapping repository adapter for IM RPC scope validation.

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::rpc_context::RpcContext;

use crate::repository::{
    Pagination, RepositoryError, TenantAppMappingFilter, TenantAppMappingRepository,
};

/// Adapts the platform tenant mapping repository to the shared RPC scope check.
pub fn require_tenant_app_scope(
    context: &RpcContext,
    tenant_app_mappings: &dyn TenantAppMappingRepository,
) -> ProtocolResult<i64> {
    mp_im::routing::tenant_scope::require_tenant_app_scope(
        context,
        |tenant_id, app_id| async move {
            let mappings = tenant_app_mappings
                .list(
                    TenantAppMappingFilter {
                        tenant_id: Some(tenant_id),
                        app_id: Some(app_id),
                        search: None,
                    },
                    Pagination::new(1, 1),
                )
                .await
                .map_err(map_repository_error)?;
            Ok(!mappings.items.is_empty())
        },
    )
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
