//! ScyllaDB AdminLog repository (native)

use async_trait::async_trait;
use chrono::Utc;
use scylla::client::session::Session;
use std::sync::Arc;

use crate::repository::chat_channel_entities::{AdminLogEventEntity, NewAdminLogEventEntity};
use crate::repository::chat_channel_traits::{
    admin_log_repository_slow_query_threshold, log_admin_log_repository_slow_operation,
    AdminLogRepository,
};
use crate::repository::traits::{PagedResult, Pagination};
use crate::repository::RepositoryError;

type AdminLogRow = (
    i64,                           // id
    i64,                           // app_id
    i64,                           // peer_id
    String,                        // peer_type
    i64,                           // admin_id
    String,                        // action
    Option<String>,                // action_data (JSON)
    chrono::DateTime<chrono::Utc>, // created_at
);

fn row_to_entity(row: AdminLogRow) -> Result<AdminLogEventEntity, RepositoryError> {
    let action_data = row
        .6
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|e| RepositoryError::Serialization(e.to_string()))?;
    Ok(AdminLogEventEntity {
        id: row.0,
        peer_id: row.2,
        peer_type: row.3,
        admin_id: row.4,
        action: row.5,
        action_data,
        created_at: row.7,
    })
}

#[derive(Clone)]
pub struct ScyllaAdminLogRepository {
    session: Arc<Session>,
}

impl ScyllaAdminLogRepository {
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
        log_admin_log_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            admin_log_repository_slow_query_threshold(),
        );
        result
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS admin_logs (\
                    app_id bigint,\
                    peer_id bigint,\
                    peer_type text,\
                    id bigint,\
                    admin_id bigint,\
                    action text,\
                    action_data text,\
                    created_at timestamp,\
                    PRIMARY KEY ((app_id, peer_id, peer_type), id)\
                ) WITH CLUSTERING ORDER BY (id DESC)",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
    }

    fn next_id() -> i64 {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_micros() as i64
    }
}

#[async_trait]
impl AdminLogRepository for ScyllaAdminLogRepository {
    async fn create(
        &self,
        event: NewAdminLogEventEntity,
    ) -> Result<AdminLogEventEntity, RepositoryError> {
        self.observe_slow_query("admin_log_repository.scylladb.create", async move {
            self.init_schema().await?;
            let app_id = crate::config::get_default_app_id();
            let id = Self::next_id();
            let now = Utc::now();
            let action_data_str = event.action_data.as_ref().map(|v| v.to_string());

            self.session
                .query_unpaged(
                    "INSERT INTO admin_logs (app_id, peer_id, peer_type, id, admin_id, action, action_data, created_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    (
                        app_id, event.peer_id, &event.peer_type, id,
                        event.admin_id, &event.action, &action_data_str, now,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let action_data_val = event.action_data.clone();
            Ok(AdminLogEventEntity {
                id,
                peer_id: event.peer_id,
                peer_type: event.peer_type,
                admin_id: event.admin_id,
                action: event.action,
                action_data: action_data_val,
                created_at: now,
            })
        })
        .await
    }

    async fn list_by_peer(
        &self,
        peer_id: i64,
        peer_type: &str,
        pagination: Pagination,
    ) -> Result<PagedResult<AdminLogEventEntity>, RepositoryError> {
        self.observe_slow_query("admin_log_repository.scylladb.list_by_peer", async move {
            self.init_schema().await?;
            let app_id = crate::config::get_default_app_id();

            let result = self
                .session
                .query_unpaged(
                    "SELECT id, app_id, peer_id, peer_type, admin_id, action, action_data, created_at \
                     FROM admin_logs WHERE app_id = ? AND peer_id = ? AND peer_type = ?",
                    (app_id, peer_id, peer_type),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows_result = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let mut all: Vec<AdminLogEventEntity> = rows_result
                .rows::<AdminLogRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
                .filter_map(|r| r.ok())
                .filter_map(|r| row_to_entity(r).ok())
                .collect();

            // Already ordered DESC by schema, but ensure consistent ordering.
            all.sort_by_key(|item| std::cmp::Reverse(item.id));

            let total = all.len() as i64;
            let page = pagination.page.max(1);
            let page_size = pagination.page_size.max(1);
            let offset = ((page - 1) * page_size) as usize;
            let items = all
                .into_iter()
                .skip(offset)
                .take(page_size as usize)
                .collect();

            Ok(PagedResult {
                items,
                total,
                page,
                page_size,
            })
        })
        .await
    }
}
