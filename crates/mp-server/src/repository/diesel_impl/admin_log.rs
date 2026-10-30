//! Diesel AdminLog Repository 实现

use async_trait::async_trait;
use chrono::Utc;
use diesel::prelude::*;

use crate::db::DbPool;
use crate::repository::chat_channel_entities::{AdminLogEventEntity, NewAdminLogEventEntity};
use crate::repository::chat_channel_traits::{
    admin_log_repository_slow_query_threshold, log_admin_log_repository_slow_operation,
    AdminLogRepository,
};
use crate::repository::traits::{PagedResult, Pagination};
use crate::repository::RepositoryError;
use crate::schema::admin_logs;

#[derive(Debug, Clone, Queryable)]
struct AdminLogRow {
    pub id: i64,
    pub app_id: i64,
    pub peer_id: i64,
    pub peer_type: String,
    pub admin_id: i64,
    pub action: String,
    pub action_data: Option<serde_json::Value>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = admin_logs)]
struct NewAdminLogRow {
    pub app_id: i64,
    pub peer_id: i64,
    pub peer_type: String,
    pub admin_id: i64,
    pub action: String,
    pub action_data: Option<serde_json::Value>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl From<AdminLogRow> for AdminLogEventEntity {
    fn from(row: AdminLogRow) -> Self {
        Self {
            id: row.id,
            peer_id: row.peer_id,
            peer_type: row.peer_type,
            admin_id: row.admin_id,
            action: row.action,
            action_data: row.action_data,
            created_at: row.created_at,
        }
    }
}

/// Diesel AdminLog Repository
pub struct DieselAdminLogRepository {
    pool: DbPool,
}

impl DieselAdminLogRepository {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_admin_log_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            admin_log_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl AdminLogRepository for DieselAdminLogRepository {
    async fn create(
        &self,
        event: NewAdminLogEventEntity,
    ) -> Result<AdminLogEventEntity, RepositoryError> {
        let pool = self.pool.clone();

        self.observe_slow_query("admin_log_repository.diesel.create", async move {
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let now = Utc::now();

                let row = NewAdminLogRow {
                    app_id: crate::config::get_default_app_id(),
                    peer_id: event.peer_id,
                    peer_type: event.peer_type,
                    admin_id: event.admin_id,
                    action: event.action,
                    action_data: event.action_data,
                    created_at: now,
                };

                #[cfg(feature = "diesel-backend")]
                let inserted: AdminLogRow = diesel::insert_into(admin_logs::table)
                    .values(&row)
                    .get_result(&mut conn)?;

                Ok(AdminLogEventEntity::from(inserted))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn list_by_peer(
        &self,
        peer_id: i64,
        peer_type: &str,
        pagination: Pagination,
    ) -> Result<PagedResult<AdminLogEventEntity>, RepositoryError> {
        let pool = self.pool.clone();
        let peer_type = peer_type.to_string();

        self.observe_slow_query("admin_log_repository.diesel.list_by_peer", async move {
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let app_id = crate::config::get_default_app_id();

                let total: i64 = admin_logs::table
                    .filter(admin_logs::app_id.eq(app_id))
                    .filter(admin_logs::peer_id.eq(peer_id))
                    .filter(admin_logs::peer_type.eq(&peer_type))
                    .count()
                    .get_result(&mut conn)?;

                let offset = ((pagination.page.max(1) - 1) * pagination.page_size) as i64;
                let limit = pagination.page_size as i64;

                let rows: Vec<AdminLogRow> = admin_logs::table
                    .filter(admin_logs::app_id.eq(app_id))
                    .filter(admin_logs::peer_id.eq(peer_id))
                    .filter(admin_logs::peer_type.eq(&peer_type))
                    .order(admin_logs::id.desc())
                    .offset(offset)
                    .limit(limit)
                    .load(&mut conn)?;

                let items: Vec<AdminLogEventEntity> =
                    rows.into_iter().map(AdminLogEventEntity::from).collect();

                Ok(PagedResult {
                    items,
                    total,
                    page: pagination.page,
                    page_size: pagination.page_size,
                })
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }
}
