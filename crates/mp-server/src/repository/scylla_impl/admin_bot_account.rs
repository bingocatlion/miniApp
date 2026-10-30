//! ScyllaDB admin bot account repository.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use std::sync::Arc;
use uuid::Uuid;

use crate::repository::{
    admin_bot_account_repository_slow_query_threshold,
    log_admin_bot_account_repository_slow_operation, AdminBotAccountEntity, AdminBotAccountFilter,
    AdminBotAccountRepository, PagedResult, Pagination, RepositoryError,
};

type BotRow = (
    i64,
    Uuid,
    String,
    Option<String>,
    bool,
    String,
    DateTime<Utc>,
    DateTime<Utc>,
);

/// ScyllaDB-backed admin bot account repository.
pub struct ScyllaAdminBotAccountRepository {
    session: Arc<Session>,
}

impl ScyllaAdminBotAccountRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS admin_bot_accounts (\
                    tenant_id uuid,\
                    username text,\
                    id bigint,\
                    display_name text,\
                    active boolean,\
                    capabilities text,\
                    created_at timestamp,\
                    updated_at timestamp,\
                    PRIMARY KEY ((tenant_id), username)\
                )",
                &[],
            )
            .await
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS admin_bot_accounts_by_id (\
                    id bigint PRIMARY KEY,\
                    tenant_id uuid,\
                    username text\
                )",
                &[],
            )
            .await
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS admin_bot_accounts_all (\
                    bucket tinyint,\
                    id bigint,\
                    tenant_id uuid,\
                    username text,\
                    PRIMARY KEY ((bucket), id)\
                )",
                &[],
            )
            .await
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        Ok(())
    }

    async fn load_by_username(
        &self,
        tenant_id: Uuid,
        username: &str,
    ) -> Result<Option<AdminBotAccountEntity>, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT id, tenant_id, username, display_name, active, capabilities, created_at, updated_at \
                 FROM admin_bot_accounts WHERE tenant_id = ? AND username = ?",
                (tenant_id, username),
            )
            .await
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        rows.maybe_first_row::<BotRow>()
            .map_err(|err| RepositoryError::Query(err.to_string()))?
            .map(row_to_entity)
            .transpose()
    }

    async fn load_identity_by_id(
        &self,
        id: i64,
    ) -> Result<Option<(Uuid, String)>, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT tenant_id, username FROM admin_bot_accounts_by_id WHERE id = ?",
                (id,),
            )
            .await
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        rows.maybe_first_row::<(Uuid, String)>()
            .map_err(|err| RepositoryError::Query(err.to_string()))
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_admin_bot_account_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            admin_bot_account_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl AdminBotAccountRepository for ScyllaAdminBotAccountRepository {
    async fn list(
        &self,
        filter: AdminBotAccountFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<AdminBotAccountEntity>, RepositoryError> {
        self.observe_slow_query("admin_bot_account_repository.scylladb.list", async move {
            self.init_schema().await?;
            let mut items = Vec::new();
            if let Some(tenant_id) = filter.tenant_id {
                let result = self
                    .session
                    .query_unpaged(
                        "SELECT id, tenant_id, username, display_name, active, capabilities, created_at, updated_at \
                         FROM admin_bot_accounts WHERE tenant_id = ?",
                        (tenant_id,),
                    )
                    .await
                    .map_err(|err| RepositoryError::Query(err.to_string()))?;
                let rows = result
                    .into_rows_result()
                    .map_err(|err| RepositoryError::Query(err.to_string()))?;
                for row in rows
                    .rows::<BotRow>()
                    .map_err(|err| RepositoryError::Query(err.to_string()))?
                {
                    items.push(row_to_entity(
                        row.map_err(|err| RepositoryError::Query(err.to_string()))?,
                    )?);
                }
            } else {
                let result = self
                    .session
                    .query_unpaged(
                        "SELECT tenant_id, username FROM admin_bot_accounts_all WHERE bucket = ?",
                        (0i8,),
                    )
                    .await
                    .map_err(|err| RepositoryError::Query(err.to_string()))?;
                let rows = result
                    .into_rows_result()
                    .map_err(|err| RepositoryError::Query(err.to_string()))?;
                for row in rows
                    .rows::<(Uuid, String)>()
                    .map_err(|err| RepositoryError::Query(err.to_string()))?
                {
                    let (tenant_id, username) =
                        row.map_err(|err| RepositoryError::Query(err.to_string()))?;
                    if let Some(entity) = self.load_by_username(tenant_id, &username).await? {
                        items.push(entity);
                    }
                }
            }
            apply_bot_filter(&mut items, filter.keyword, filter.active);
            items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(b.id.cmp(&a.id)));
            let total = items.len() as i64;
            let items = items
                .into_iter()
                .skip(pagination.offset() as usize)
                .take(pagination.page_size as usize)
                .collect();
            Ok(PagedResult::new(items, total, &pagination))
        })
        .await
    }

    async fn upsert(
        &self,
        tenant_id: Uuid,
        username: String,
        display_name: Option<String>,
        active: bool,
        capabilities: Vec<String>,
    ) -> Result<AdminBotAccountEntity, RepositoryError> {
        self.observe_slow_query("admin_bot_account_repository.scylladb.upsert", async move {
            self.init_schema().await?;
            let now = Utc::now();
            let existing = self.load_by_username(tenant_id, &username).await?;
            let id = existing
                .as_ref()
                .map(|item| item.id)
                .unwrap_or_else(next_id);
            let created_at = existing.as_ref().map(|item| item.created_at).unwrap_or(now);
            let entity = AdminBotAccountEntity {
                id,
                tenant_id,
                username,
                display_name,
                active,
                capabilities,
                created_at,
                updated_at: now,
            };
            let capabilities_json = serde_json::to_string(&entity.capabilities)?;
            self.session
                .query_unpaged(
                    "INSERT INTO admin_bot_accounts \
                     (tenant_id, username, id, display_name, active, capabilities, created_at, updated_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    (
                        entity.tenant_id,
                        entity.username.as_str(),
                        entity.id,
                        entity.display_name.as_deref(),
                        entity.active,
                        capabilities_json.as_str(),
                        entity.created_at,
                        entity.updated_at,
                    ),
                )
                .await
                .map_err(|err| RepositoryError::Query(err.to_string()))?;
            self.session
                .query_unpaged(
                    "INSERT INTO admin_bot_accounts_by_id (id, tenant_id, username) VALUES (?, ?, ?)",
                    (entity.id, entity.tenant_id, entity.username.as_str()),
                )
                .await
                .map_err(|err| RepositoryError::Query(err.to_string()))?;
            self.session
                .query_unpaged(
                    "INSERT INTO admin_bot_accounts_all (bucket, id, tenant_id, username) VALUES (?, ?, ?, ?)",
                    (0i8, entity.id, entity.tenant_id, entity.username.as_str()),
                )
                .await
                .map_err(|err| RepositoryError::Query(err.to_string()))?;
            Ok(entity)
        })
        .await
    }

    async fn update_status(
        &self,
        id: i64,
        tenant_id: Option<Uuid>,
        active: bool,
    ) -> Result<Option<AdminBotAccountEntity>, RepositoryError> {
        self.observe_slow_query(
            "admin_bot_account_repository.scylladb.update_status",
            async move {
                self.init_schema().await?;
                let Some((resolved_tenant_id, username)) = self.load_identity_by_id(id).await?
                else {
                    return Ok(None);
                };
                if let Some(tenant_id) = tenant_id {
                    if tenant_id != resolved_tenant_id {
                        return Ok(None);
                    }
                }
                let Some(mut entity) = self.load_by_username(resolved_tenant_id, &username).await?
                else {
                    return Ok(None);
                };
                entity.active = active;
                entity.updated_at = Utc::now();
                let capabilities_json = serde_json::to_string(&entity.capabilities)?;
                self.session
                    .query_unpaged(
                        "INSERT INTO admin_bot_accounts \
                         (tenant_id, username, id, display_name, active, capabilities, created_at, updated_at) \
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                        (
                            entity.tenant_id,
                            entity.username.as_str(),
                            entity.id,
                            entity.display_name.as_deref(),
                            entity.active,
                            capabilities_json.as_str(),
                            entity.created_at,
                            entity.updated_at,
                        ),
                    )
                    .await
                    .map_err(|err| RepositoryError::Query(err.to_string()))?;
                Ok(Some(entity))
            },
        )
        .await
    }
}

fn next_id() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as i64
}

fn row_to_entity(row: BotRow) -> Result<AdminBotAccountEntity, RepositoryError> {
    Ok(AdminBotAccountEntity {
        id: row.0,
        tenant_id: row.1,
        username: row.2,
        display_name: row.3,
        active: row.4,
        capabilities: serde_json::from_str(&row.5)?,
        created_at: row.6,
        updated_at: row.7,
    })
}

fn apply_bot_filter(
    items: &mut Vec<AdminBotAccountEntity>,
    keyword: Option<String>,
    active: Option<bool>,
) {
    if let Some(active) = active {
        items.retain(|item| item.active == active);
    }
    let Some(keyword) = keyword.map(|value| value.to_ascii_lowercase()) else {
        return;
    };
    items.retain(|item| {
        item.username.to_ascii_lowercase().contains(&keyword)
            || item
                .display_name
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .contains(&keyword)
            || item.id.to_string().contains(&keyword)
    });
}
