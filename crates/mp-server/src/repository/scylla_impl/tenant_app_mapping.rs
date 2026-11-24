//! ScyllaDB tenant app mapping repository.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use std::sync::Arc;
use uuid::Uuid;

use crate::repository::{
    log_tenant_app_mapping_repository_slow_operation,
    tenant_app_mapping_repository_slow_query_threshold, PagedResult, Pagination, RepositoryError,
    TenantAppMappingEntity, TenantAppMappingFilter, TenantAppMappingRepository, TenantEntity,
};

type MappingRow = (
    Uuid,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    DateTime<Utc>,
    DateTime<Utc>,
);

type TenantRow = (
    Uuid,
    String,
    String,
    Option<String>,
    Option<String>,
    DateTime<Utc>,
    DateTime<Utc>,
);

const NEGATIVE_APP_ID_SCOPE: &str = "tenant-local";

/// ScyllaDB-backed tenant app mapping repository.
pub struct ScyllaTenantAppMappingRepository {
    session: Arc<Session>,
}

impl ScyllaTenantAppMappingRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_tenant_app_mapping_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            tenant_app_mapping_repository_slow_query_threshold(),
        );
        result
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS tenant_app_id_mappings (\
                    tenant_id uuid,\
                    app_id bigint,\
                    label text,\
                    tenant_name text,\
                    tenant_domain text,\
                    tenant_status text,\
                    created_at timestamp,\
                    updated_at timestamp,\
                    PRIMARY KEY ((tenant_id), app_id)\
                )",
                &[],
            )
            .await
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS tenant_app_negative_app_ids (\
                    scope text,\
                    app_id bigint,\
                    tenant_id uuid,\
                    updated_at timestamp,\
                    PRIMARY KEY ((scope), app_id, tenant_id)\
                )",
                &[],
            )
            .await
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        Ok(())
    }

    async fn load_tenant(&self, tenant_id: Uuid) -> Result<Option<TenantEntity>, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT id, name, domain, config, status, created_at, updated_at FROM tenants WHERE id = ?",
                (tenant_id,),
            )
            .await
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        let Some(row) = rows
            .maybe_first_row::<TenantRow>()
            .map_err(|err| RepositoryError::Query(err.to_string()))?
        else {
            return Ok(None);
        };
        Ok(Some(tenant_row_to_entity(row)))
    }

    async fn hydrate_entity(
        &self,
        mut entity: TenantAppMappingEntity,
    ) -> Result<Option<TenantAppMappingEntity>, RepositoryError> {
        let Some(tenant) = self.load_tenant(entity.tenant_id).await? else {
            return Ok(None);
        };
        entity.tenant_name = tenant.name;
        entity.tenant_domain = tenant.domain;
        entity.tenant_status = tenant.status.unwrap_or_else(|| "active".to_string());
        Ok(Some(entity))
    }

    async fn load_mapping(
        &self,
        tenant_id: Uuid,
        app_id: i64,
    ) -> Result<Option<TenantAppMappingEntity>, RepositoryError> {
        let result = self
            .session
            .query_unpaged(select_by_identity_sql(), (tenant_id, app_id))
            .await
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        let Some(row) = rows
            .maybe_first_row::<MappingRow>()
            .map_err(|err| RepositoryError::Query(err.to_string()))?
        else {
            return Ok(None);
        };
        Ok(Some(row_to_entity(row)))
    }

    async fn insert_negative_app_id_index(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        updated_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        if app_id >= 0 {
            return Ok(());
        }
        self.session
            .query_unpaged(
                "INSERT INTO tenant_app_negative_app_ids (scope, app_id, tenant_id, updated_at) \
                 VALUES (?, ?, ?, ?)",
                (NEGATIVE_APP_ID_SCOPE, app_id, tenant_id, updated_at),
            )
            .await
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        Ok(())
    }

    async fn delete_negative_app_id_index(
        &self,
        tenant_id: Uuid,
        app_id: i64,
    ) -> Result<(), RepositoryError> {
        if app_id >= 0 {
            return Ok(());
        }
        self.session
            .query_unpaged(
                "DELETE FROM tenant_app_negative_app_ids \
                 WHERE scope = ? AND app_id = ? AND tenant_id = ?",
                (NEGATIVE_APP_ID_SCOPE, app_id, tenant_id),
            )
            .await
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        Ok(())
    }
}

#[async_trait]
impl TenantAppMappingRepository for ScyllaTenantAppMappingRepository {
    async fn list(
        &self,
        filter: TenantAppMappingFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<TenantAppMappingEntity>, RepositoryError> {
        self.observe_slow_query("tenant_app_mapping_repository.scylladb.list", async move {
            self.init_schema().await?;
            let query = if let Some(tenant_id) = filter.tenant_id {
                self.session
                    .query_unpaged(select_by_tenant_sql(), (tenant_id,))
                    .await
            } else {
                self.session.query_unpaged(select_all_sql(), &[]).await
            }
            .map_err(|err| RepositoryError::Query(err.to_string()))?;

            let rows = query
                .into_rows_result()
                .map_err(|err| RepositoryError::Query(err.to_string()))?;
            let items = rows
                .rows::<MappingRow>()
                .map_err(|err| RepositoryError::Query(err.to_string()))?
                .map(|row| row.map_err(|err| RepositoryError::Query(err.to_string())))
                .map(|row| row.map(row_to_entity))
                .collect::<Result<Vec<_>, _>>()?;
            let mut hydrated_items = Vec::new();
            for item in items {
                if let Some(entity) = self.hydrate_entity(item).await? {
                    hydrated_items.push(entity);
                }
            }
            let mut items = hydrated_items;
            apply_filter(&mut items, filter);
            items.sort_by_key(|item| std::cmp::Reverse(item.updated_at));

            let total = items.len() as i64;
            let items = items
                .into_iter()
                .skip(pagination.offset() as usize)
                .take(pagination.page_size as usize)
                .collect::<Vec<_>>();
            Ok(PagedResult::new(items, total, &pagination))
        })
        .await
    }

    async fn upsert(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        label: Option<String>,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query("tenant_app_mapping_repository.scylladb.upsert", async move {
            self.init_schema().await?;
            let tenant = self
                .load_tenant(tenant_id)
                .await?
                .ok_or_else(|| RepositoryError::NotFound("Tenant not found".to_string()))?;
            let now = Utc::now();
            let created_at = self
                .load_mapping(tenant_id, app_id)
                .await?
                .map(|existing| existing.created_at)
                .unwrap_or(now);
            self.session
                .query_unpaged(
                    "INSERT INTO tenant_app_id_mappings (\
                    tenant_id, app_id, label, tenant_name, tenant_domain, tenant_status, created_at, updated_at\
                 ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    (
                        tenant_id,
                        app_id,
                        label,
                        tenant.name,
                        tenant.domain,
                        tenant.status.unwrap_or_else(|| "active".to_string()),
                        created_at,
                        now,
                    ),
                )
                .await
                .map_err(|err| RepositoryError::Query(err.to_string()))?;
            self.insert_negative_app_id_index(tenant_id, app_id, now)
                .await?;
            Ok(())
        })
        .await
    }

    async fn delete(&self, tenant_id: Uuid, app_id: i64) -> Result<usize, RepositoryError> {
        self.observe_slow_query(
            "tenant_app_mapping_repository.scylladb.delete",
            async move {
                self.init_schema().await?;
                let existed = self.load_mapping(tenant_id, app_id).await?.is_some();
                self.session
                    .query_unpaged(
                        "DELETE FROM tenant_app_id_mappings WHERE tenant_id = ? AND app_id = ?",
                        (tenant_id, app_id),
                    )
                    .await
                    .map_err(|err| RepositoryError::Query(err.to_string()))?;
                if existed {
                    self.delete_negative_app_id_index(tenant_id, app_id).await?;
                }
                Ok(usize::from(existed))
            },
        )
        .await
    }

    async fn list_negative_app_ids(&self) -> Result<Vec<i64>, RepositoryError> {
        self.observe_slow_query(
            "tenant_app_mapping_repository.scylladb.list_negative_app_ids",
            async move {
                self.init_schema().await?;
                let result = self
                    .session
                    .query_unpaged(
                        "SELECT app_id FROM tenant_app_negative_app_ids WHERE scope = ?",
                        (NEGATIVE_APP_ID_SCOPE,),
                    )
                    .await
                    .map_err(|err| RepositoryError::Query(err.to_string()))?;
                let rows = result
                    .into_rows_result()
                    .map_err(|err| RepositoryError::Query(err.to_string()))?;
                let mut app_ids = Vec::new();
                for row in rows
                    .rows::<(i64,)>()
                    .map_err(|err| RepositoryError::Query(err.to_string()))?
                {
                    let (app_id,) = row.map_err(|err| RepositoryError::Query(err.to_string()))?;
                    if app_id < 0 {
                        app_ids.push(app_id);
                    }
                }
                Ok(dedupe_nonzero_app_ids(app_ids))
            },
        )
        .await
    }
}

fn select_all_sql() -> &'static str {
    "SELECT tenant_id, app_id, label, tenant_name, tenant_domain, tenant_status, created_at, updated_at \
     FROM tenant_app_id_mappings"
}

fn select_by_tenant_sql() -> &'static str {
    "SELECT tenant_id, app_id, label, tenant_name, tenant_domain, tenant_status, created_at, updated_at \
     FROM tenant_app_id_mappings WHERE tenant_id = ?"
}

fn select_by_identity_sql() -> &'static str {
    "SELECT tenant_id, app_id, label, tenant_name, tenant_domain, tenant_status, created_at, updated_at \
     FROM tenant_app_id_mappings WHERE tenant_id = ? AND app_id = ?"
}

fn row_to_entity(row: MappingRow) -> TenantAppMappingEntity {
    TenantAppMappingEntity {
        tenant_id: row.0,
        app_id: row.1,
        label: row.2,
        tenant_name: row.3.unwrap_or_default(),
        tenant_domain: row.4.unwrap_or_default(),
        tenant_status: row.5.unwrap_or_else(|| "active".to_string()),
        created_at: row.6,
        updated_at: row.7,
    }
}

fn tenant_row_to_entity(row: TenantRow) -> TenantEntity {
    TenantEntity {
        id: row.0,
        name: row.1,
        domain: row.2,
        config: row.3.and_then(|value| serde_json::from_str(&value).ok()),
        status: row.4,
        created_at: row.5,
        updated_at: row.6,
    }
}

fn apply_filter(items: &mut Vec<TenantAppMappingEntity>, filter: TenantAppMappingFilter) {
    if let Some(app_id) = filter.app_id {
        items.retain(|item| item.app_id == app_id);
    }
    if let Some(search) = filter.search {
        let keyword = search.to_ascii_lowercase();
        items.retain(|item| {
            item.tenant_name.to_ascii_lowercase().contains(&keyword)
                || item.tenant_domain.to_ascii_lowercase().contains(&keyword)
                || item
                    .label
                    .as_deref()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .contains(&keyword)
        });
    }
}

fn dedupe_nonzero_app_ids<I>(app_ids: I) -> Vec<i64>
where
    I: IntoIterator<Item = i64>,
{
    app_ids.into_iter().fold(Vec::new(), |mut ids, app_id| {
        if app_id != 0 && !ids.contains(&app_id) {
            ids.push(app_id);
        }
        ids
    })
}
