//! ScyllaDB Tenant Repository 实现

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use std::sync::Arc;
use uuid::Uuid;

use crate::repository::{
    log_tenant_repository_slow_operation, tenant_repository_slow_query_threshold, NewTenantEntity,
    PagedResult, Pagination, RepositoryError, TenantEntity, TenantFilter, TenantRepository,
    UpdateTenantEntity,
};

/// ScyllaDB 租户 Repository
pub struct ScyllaTenantRepository {
    session: Arc<Session>,
}

type TenantRow = (
    Uuid,
    String,
    String,
    Option<String>,
    Option<String>,
    DateTime<Utc>,
    DateTime<Utc>,
);

impl ScyllaTenantRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    fn row_to_entity(row: TenantRow) -> TenantEntity {
        let (id, name, domain, config_str, status, created_at, updated_at) = row;
        let config = config_str.and_then(|s| serde_json::from_str(&s).ok());

        TenantEntity {
            id,
            name,
            domain,
            config,
            status,
            created_at,
            updated_at,
        }
    }

    fn matches_filter(entity: &TenantEntity, filter: &TenantFilter) -> bool {
        if let Some(name) = &filter.name {
            let keyword = name.to_lowercase();
            if !entity.name.to_lowercase().contains(&keyword) {
                return false;
            }
        }

        if let Some(domain) = &filter.domain {
            let keyword = domain.to_lowercase();
            if !entity.domain.to_lowercase().contains(&keyword) {
                return false;
            }
        }

        if let Some(search) = &filter.search {
            let keyword = search.to_lowercase();
            if !entity.name.to_lowercase().contains(&keyword)
                && !entity.domain.to_lowercase().contains(&keyword)
            {
                return false;
            }
        }

        if let Some(status) = &filter.status {
            if entity.status.as_deref() != Some(status.as_str()) {
                return false;
            }
        }

        true
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_tenant_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            tenant_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl TenantRepository for ScyllaTenantRepository {
    async fn find_by_id(&self, id: Uuid) -> Result<Option<TenantEntity>, RepositoryError> {
        self.observe_slow_query("tenant_repository.scylladb.find_by_id", async move {
            let query = "SELECT id, name, domain, config, status, created_at, updated_at FROM tenants WHERE id = ?";

            let result = self
                .session
                .query_unpaged(query, (id,))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows_result = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            if let Some(row) = rows_result
                .maybe_first_row::<TenantRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                return Ok(Some(Self::row_to_entity(row)));
            }

            Ok(None)
        })
        .await
    }

    async fn find_by_domain(&self, domain: &str) -> Result<Option<TenantEntity>, RepositoryError> {
        self.observe_slow_query("tenant_repository.scylladb.find_by_domain", async move {
            let query = "SELECT id, name, domain, config, status, created_at, updated_at FROM tenants WHERE domain = ? ALLOW FILTERING";

            let result = self
                .session
                .query_unpaged(query, (domain,))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows_result = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            if let Some(row) = rows_result
                .maybe_first_row::<TenantRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                return Ok(Some(Self::row_to_entity(row)));
            }

            Ok(None)
        })
        .await
    }

    async fn create(&self, tenant: NewTenantEntity) -> Result<TenantEntity, RepositoryError> {
        self.observe_slow_query("tenant_repository.scylladb.create", async move {
            let now = Utc::now();
            let config_str = tenant
                .config
                .as_ref()
                .map(|c| serde_json::to_string(c).unwrap_or_default());

            let query = r#"
            INSERT INTO tenants (id, name, domain, config, status, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, ?)
        "#;

            self.session
                .query_unpaged(
                    query,
                    (
                        tenant.id,
                        &tenant.name,
                        &tenant.domain,
                        &config_str,
                        &tenant.status,
                        now,
                        now,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(TenantEntity {
                id: tenant.id,
                name: tenant.name,
                domain: tenant.domain,
                config: tenant.config,
                status: tenant.status,
                created_at: now,
                updated_at: now,
            })
        })
        .await
    }

    async fn update(
        &self,
        id: Uuid,
        update: UpdateTenantEntity,
    ) -> Result<TenantEntity, RepositoryError> {
        self.observe_slow_query("tenant_repository.scylladb.update", async move {
            let existing = self
                .find_by_id(id)
                .await?
                .ok_or_else(|| RepositoryError::NotFound("Tenant not found".to_string()))?;

            let now = Utc::now();
            let new_name = update.name.unwrap_or(existing.name);
            let new_domain = update.domain.unwrap_or(existing.domain);
            let new_config = update.config.or(existing.config);
            let new_status = update.status.or(existing.status);
            let config_str = new_config
                .as_ref()
                .map(|c| serde_json::to_string(c).unwrap_or_default());

            let query = "UPDATE tenants SET name = ?, domain = ?, config = ?, status = ?, updated_at = ? WHERE id = ?";

            self.session
                .query_unpaged(
                    query,
                    (&new_name, &new_domain, &config_str, &new_status, now, id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(TenantEntity {
                id,
                name: new_name,
                domain: new_domain,
                config: new_config,
                status: new_status,
                created_at: existing.created_at,
                updated_at: now,
            })
        })
        .await
    }

    async fn delete(&self, id: Uuid) -> Result<(), RepositoryError> {
        self.observe_slow_query("tenant_repository.scylladb.delete", async move {
            let query = "DELETE FROM tenants WHERE id = ?";

            self.session
                .query_unpaged(query, (id,))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(())
        })
        .await
    }

    async fn list(
        &self,
        filter: TenantFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<TenantEntity>, RepositoryError> {
        self.observe_slow_query("tenant_repository.scylladb.list", async move {
            let query =
                "SELECT id, name, domain, config, status, created_at, updated_at FROM tenants";

            let result = self
                .session
                .query_unpaged(query, &[])
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let mut items = Vec::new();

            let rows_result = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            for row in rows_result
                .rows::<TenantRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                let entity = Self::row_to_entity(row);
                if Self::matches_filter(&entity, &filter) {
                    items.push(entity);
                }
            }

            items.sort_by_key(|item| std::cmp::Reverse(item.created_at));

            let total = items.len() as i64;
            let offset = pagination.offset() as usize;
            let paged_items = if offset < items.len() {
                items
                    .into_iter()
                    .skip(offset)
                    .take(pagination.page_size as usize)
                    .collect()
            } else {
                Vec::new()
            };

            Ok(PagedResult::new(paged_items, total, &pagination))
        })
        .await
    }
}
