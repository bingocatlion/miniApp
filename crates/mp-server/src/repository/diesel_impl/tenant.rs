//! Diesel Tenant Repository 实现

use async_trait::async_trait;
use diesel::prelude::*;
use uuid::Uuid;

use super::like_utils::escape_like_contains_pattern;
use super::tenant_tx::{SystemScope, TenantTx};
use crate::db::DbPool;
use crate::models::{NewTenant, Tenant, UpdateTenant};
use crate::repository::{
    log_tenant_repository_slow_operation, tenant_repository_slow_query_threshold, NewTenantEntity,
    PagedResult, Pagination, RepositoryError, TenantEntity, TenantFilter, TenantRepository,
    UpdateTenantEntity,
};
use crate::schema::tenants;

/// Diesel 租户 Repository
pub struct DieselTenantRepository {
    pool: DbPool,
}

impl DieselTenantRepository {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }

    /// Applies the optional catalog in the same transaction as the new tenant.
    async fn create_tenant(
        &self,
        tenant: NewTenantEntity,
        with_policy: bool,
    ) -> Result<TenantEntity, RepositoryError> {
        self.observe_slow_query("tenant_repository.diesel.create", async move {
            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_id = crate::db_types::as_db_uuid(tenant.id);
                let new_tenant = NewTenant {
                    name: tenant.name,
                    domain: tenant.domain,
                    config: tenant.config,
                    status: tenant.status,
                };
                TenantTx::run(&mut conn, tenant.id, |conn| {
                    let created = diesel::insert_into(tenants::table)
                        .values((tenants::id.eq(db_id), &new_tenant))
                        .returning(Tenant::as_returning())
                        .get_result(conn)?;
                    if with_policy {
                        super::casbin::insert_policy_batch(
                            conn,
                            &crate::repository::casbin_catalog::rules(&tenant.id.to_string()),
                        )?;
                    }
                    Ok(TenantEntity::from(created))
                })
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_tenant_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            tenant_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl TenantRepository for DieselTenantRepository {
    async fn find_by_id(&self, id: Uuid) -> Result<Option<TenantEntity>, RepositoryError> {
        self.observe_slow_query("tenant_repository.diesel.find_by_id", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_id = crate::db_types::as_db_uuid(id);

                // tenants.id is the tenant key: read inside that tenant's transaction (RLS class B).
                let tenant = TenantTx::run(&mut conn, id, |c| {
                    Ok(tenants::table
                        .find(db_id)
                        .select(Tenant::as_select())
                        .first(c)
                        .optional()?)
                })?;

                Ok(tenant.map(TenantEntity::from))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn find_by_domain(&self, domain: &str) -> Result<Option<TenantEntity>, RepositoryError> {
        self.observe_slow_query("tenant_repository.diesel.find_by_domain", async move {
            let pool = self.pool.clone();
            let domain = domain.to_string();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                // Domain → tenant resolution happens before a tenant is known: system read.
                let tenant = TenantTx::run_system(&mut conn, SystemScope::OpsReadonly, |c| {
                    Ok(tenants::table
                        .filter(tenants::domain.eq(&domain))
                        .select(Tenant::as_select())
                        .first(c)
                        .optional()?)
                })?;

                Ok(tenant.map(TenantEntity::from))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn create(&self, tenant: NewTenantEntity) -> Result<TenantEntity, RepositoryError> {
        self.create_tenant(tenant, false).await
    }

    async fn create_with_policy_catalog(
        &self,
        tenant: NewTenantEntity,
    ) -> Result<TenantEntity, RepositoryError> {
        self.create_tenant(tenant, true).await
    }

    async fn update(
        &self,
        id: Uuid,
        update: UpdateTenantEntity,
    ) -> Result<TenantEntity, RepositoryError> {
        self.observe_slow_query("tenant_repository.diesel.update", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_id = crate::db_types::as_db_uuid(id);

                let diesel_update = UpdateTenant {
                    name: update.name,
                    domain: update.domain,
                    config: update.config,
                    status: update.status,
                };

                let updated: Tenant = TenantTx::run(&mut conn, id, |c| {
                    Ok(diesel::update(tenants::table.find(db_id))
                        .set(&diesel_update)
                        .returning(Tenant::as_returning())
                        .get_result(c)?)
                })?;

                Ok(TenantEntity::from(updated))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn delete(&self, id: Uuid) -> Result<(), RepositoryError> {
        self.observe_slow_query("tenant_repository.diesel.delete", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_id = crate::db_types::as_db_uuid(id);

                TenantTx::run(&mut conn, id, |c| {
                    Ok(diesel::delete(tenants::table.find(db_id)).execute(c)?)
                })?;

                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn list(
        &self,
        filter: TenantFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<TenantEntity>, RepositoryError> {
        self.observe_slow_query("tenant_repository.diesel.list", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let mut query = tenants::table.into_boxed();
                let mut count_query = tenants::table.into_boxed();

                if let Some(ref name) = filter.name {
                    let pattern = format!("%{}%", escape_like_contains_pattern(name));
                    query = query.filter(tenants::name.like(pattern.clone()).escape('\\'));
                    count_query = count_query.filter(tenants::name.like(pattern).escape('\\'));
                }

                if let Some(ref domain) = filter.domain {
                    let pattern = format!("%{}%", escape_like_contains_pattern(domain));
                    query = query.filter(tenants::domain.like(pattern.clone()).escape('\\'));
                    count_query = count_query.filter(tenants::domain.like(pattern).escape('\\'));
                }

                if let Some(ref search) = filter.search {
                    let pattern = format!("%{}%", escape_like_contains_pattern(search));
                    query = query.filter(
                        tenants::name
                            .like(pattern.clone())
                            .escape('\\')
                            .or(tenants::domain.like(pattern.clone()).escape('\\')),
                    );
                    count_query = count_query.filter(
                        tenants::name
                            .like(pattern.clone())
                            .escape('\\')
                            .or(tenants::domain.like(pattern).escape('\\')),
                    );
                }

                if let Some(ref status) = filter.status {
                    query = query.filter(tenants::status.eq(Some(status.clone())));
                    count_query = count_query.filter(tenants::status.eq(Some(status.clone())));
                }

                // Cross-tenant listing (operators): system read.
                let (total, tenants_list) =
                    TenantTx::run_system(&mut conn, SystemScope::OpsReadonly, |c| {
                        let total: i64 = count_query.count().get_result(c)?;
                        let tenants_list: Vec<Tenant> = query
                            .order(tenants::created_at.desc())
                            .offset(pagination.offset() as i64)
                            .limit(pagination.page_size as i64)
                            .select(Tenant::as_select())
                            .load(c)?;
                        Ok((total, tenants_list))
                    })?;

                let items: Vec<TenantEntity> =
                    tenants_list.into_iter().map(TenantEntity::from).collect();

                Ok(PagedResult::new(items, total, &pagination))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }
}
