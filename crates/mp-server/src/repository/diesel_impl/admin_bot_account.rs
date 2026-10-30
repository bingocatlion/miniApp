//! SQL admin bot account repository.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use uuid::Uuid;

use crate::db::DbPool;
use crate::repository::{
    admin_bot_account_repository_slow_query_threshold,
    log_admin_bot_account_repository_slow_operation, AdminBotAccountEntity, AdminBotAccountFilter,
    AdminBotAccountRepository, PagedResult, Pagination, RepositoryError,
};

#[derive(Debug, diesel::QueryableByName)]
struct AdminBotAccountSqlRow {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    id: i64,
    #[diesel(sql_type = diesel::sql_types::Text)]
    username: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    display_name: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Text)]
    tenant_id: String,
    #[diesel(sql_type = diesel::sql_types::Bool)]
    active: bool,
    #[diesel(sql_type = diesel::sql_types::Text)]
    capabilities: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    created_at: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    updated_at: String,
}

/// SQL dialect selected by the runtime database backend.
#[derive(Debug, Clone, Copy)]
pub enum AdminBotAccountSqlDialect {
    Postgres,
    MySql,
    Sqlite,
}

/// SQL-backed admin bot account repository.
pub struct DieselAdminBotAccountRepository {
    pool: DbPool,
    dialect: AdminBotAccountSqlDialect,
}

impl DieselAdminBotAccountRepository {
    pub fn new(pool: DbPool) -> Self {
        Self::new_with_dialect(pool, AdminBotAccountSqlDialect::Postgres)
    }

    pub fn new_mysql(pool: DbPool) -> Self {
        Self::new_with_dialect(pool, AdminBotAccountSqlDialect::MySql)
    }

    pub fn new_sqlite(pool: DbPool) -> Self {
        Self::new_with_dialect(pool, AdminBotAccountSqlDialect::Sqlite)
    }

    fn new_with_dialect(pool: DbPool, dialect: AdminBotAccountSqlDialect) -> Self {
        Self { pool, dialect }
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_admin_bot_account_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            admin_bot_account_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl AdminBotAccountRepository for DieselAdminBotAccountRepository {
    async fn list(
        &self,
        filter: AdminBotAccountFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<AdminBotAccountEntity>, RepositoryError> {
        self.observe_slow_query("admin_bot_account_repository.diesel.list", async move {
            let pool = self.pool.clone();
            let dialect = self.dialect;
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                ensure_schema(&mut conn, dialect)?;
                let rows = diesel::sql_query(select_sql(dialect))
                    .load::<AdminBotAccountSqlRow>(&mut conn)?;
                let mut items = rows
                    .into_iter()
                    .map(row_to_entity)
                    .collect::<Result<Vec<_>, _>>()?;
                apply_filter(&mut items, filter);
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
            .map_err(|err| RepositoryError::Internal(err.to_string()))?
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
        self.observe_slow_query("admin_bot_account_repository.diesel.upsert", async move {
            let pool = self.pool.clone();
            let dialect = self.dialect;
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                ensure_schema(&mut conn, dialect)?;
                let capabilities_json = serde_json::to_string(&capabilities)?;
                let tenant = tenant_id.to_string();
                let rows = diesel::sql_query(select_sql(dialect))
                    .load::<AdminBotAccountSqlRow>(&mut conn)?;
                let existing_id = rows
                    .iter()
                    .find(|row| row.tenant_id == tenant && row.username == username)
                    .map(|row| row.id);

                if let Some(id) = existing_id {
                    diesel::sql_query(update_sql(dialect))
                        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(
                            display_name,
                        )
                        .bind::<diesel::sql_types::Bool, _>(active)
                        .bind::<diesel::sql_types::Text, _>(capabilities_json)
                        .bind::<diesel::sql_types::BigInt, _>(id)
                        .execute(&mut conn)?;
                } else {
                    diesel::sql_query(insert_sql(dialect))
                        .bind::<diesel::sql_types::Text, _>(username.clone())
                        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(
                            display_name,
                        )
                        .bind::<diesel::sql_types::Text, _>(tenant.clone())
                        .bind::<diesel::sql_types::Bool, _>(active)
                        .bind::<diesel::sql_types::Text, _>(capabilities_json)
                        .execute(&mut conn)?;
                }

                let rows = diesel::sql_query(select_sql(dialect))
                    .load::<AdminBotAccountSqlRow>(&mut conn)?;
                rows.into_iter()
                    .find(|row| row.tenant_id == tenant && row.username == username)
                    .ok_or_else(|| {
                        RepositoryError::NotFound(
                            "bot account was not found after upsert".to_string(),
                        )
                    })
                    .and_then(row_to_entity)
            })
            .await
            .map_err(|err| RepositoryError::Internal(err.to_string()))?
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
            "admin_bot_account_repository.diesel.update_status",
            async move {
                let pool = self.pool.clone();
                let dialect = self.dialect;
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    ensure_schema(&mut conn, dialect)?;
                    let rows = diesel::sql_query(select_sql(dialect))
                        .load::<AdminBotAccountSqlRow>(&mut conn)?;
                    let Some(existing) = rows.into_iter().find(|row| row.id == id) else {
                        return Ok(None);
                    };
                    if let Some(tenant_id) = tenant_id {
                        if existing.tenant_id != tenant_id.to_string() {
                            return Ok(None);
                        }
                    }
                    diesel::sql_query(status_sql(dialect))
                        .bind::<diesel::sql_types::Bool, _>(active)
                        .bind::<diesel::sql_types::BigInt, _>(id)
                        .execute(&mut conn)?;
                    let rows = diesel::sql_query(select_sql(dialect))
                        .load::<AdminBotAccountSqlRow>(&mut conn)?;
                    rows.into_iter()
                        .find(|row| row.id == id)
                        .map(row_to_entity)
                        .transpose()
                })
                .await
                .map_err(|err| RepositoryError::Internal(err.to_string()))?
            },
        )
        .await
    }
}

fn ensure_schema(
    conn: &mut crate::db::DbConnection,
    dialect: AdminBotAccountSqlDialect,
) -> Result<(), RepositoryError> {
    diesel::sql_query(create_sql(dialect)).execute(conn)?;
    Ok(())
}

fn create_sql(dialect: AdminBotAccountSqlDialect) -> &'static str {
    match dialect {
        AdminBotAccountSqlDialect::Postgres => {
            "CREATE TABLE IF NOT EXISTS public.admin_bot_accounts (\
            id BIGSERIAL PRIMARY KEY,\
            username VARCHAR(128) NOT NULL,\
            display_name TEXT NULL,\
            tenant_id TEXT NOT NULL,\
            active BOOLEAN NOT NULL DEFAULT TRUE,\
            capabilities TEXT NOT NULL,\
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
            UNIQUE(tenant_id, username)\
        )"
        }
        AdminBotAccountSqlDialect::MySql => {
            "CREATE TABLE IF NOT EXISTS public.admin_bot_accounts (\
            id BIGINT PRIMARY KEY AUTO_INCREMENT,\
            username VARCHAR(128) NOT NULL,\
            display_name TEXT NULL,\
            tenant_id TEXT NOT NULL,\
            active BOOLEAN NOT NULL DEFAULT TRUE,\
            capabilities TEXT NOT NULL,\
            created_at DATETIME(6) NOT NULL DEFAULT CURRENT_TIMESTAMP(6),\
            updated_at DATETIME(6) NOT NULL DEFAULT CURRENT_TIMESTAMP(6),\
            UNIQUE KEY uniq_admin_bot_tenant_username (tenant_id(191), username)\
        )"
        }
        AdminBotAccountSqlDialect::Sqlite => {
            "CREATE TABLE IF NOT EXISTS public.admin_bot_accounts (\
            id INTEGER PRIMARY KEY AUTOINCREMENT,\
            username VARCHAR(128) NOT NULL,\
            display_name TEXT NULL,\
            tenant_id TEXT NOT NULL,\
            active BOOLEAN NOT NULL DEFAULT TRUE,\
            capabilities TEXT NOT NULL,\
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,\
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,\
            UNIQUE(tenant_id, username)\
        )"
        }
    }
}

fn select_sql(dialect: AdminBotAccountSqlDialect) -> &'static str {
    match dialect {
        AdminBotAccountSqlDialect::Postgres | AdminBotAccountSqlDialect::Sqlite => "SELECT id AS id,        username AS username,        display_name AS display_name,        tenant_id AS tenant_id,        active AS active,        capabilities AS capabilities,        CAST(created_at AS TEXT) AS created_at,        CAST(updated_at AS TEXT) AS updated_at      FROM admin_bot_accounts      ORDER BY updated_at DESC, id DESC",
        AdminBotAccountSqlDialect::MySql => "SELECT id AS id,        username AS username,        display_name AS display_name,        tenant_id AS tenant_id,        active AS active,        capabilities AS capabilities,        CAST(created_at AS CHAR) AS created_at,        CAST(updated_at AS CHAR) AS updated_at      FROM admin_bot_accounts      ORDER BY updated_at DESC, id DESC",
    }
}

fn insert_sql(dialect: AdminBotAccountSqlDialect) -> &'static str {
    match dialect {
        AdminBotAccountSqlDialect::Postgres => {
            "INSERT INTO admin_bot_accounts \
            (username, display_name, tenant_id, active, capabilities) \
            VALUES ($1, $2, $3, $4, $5)"
        }
        AdminBotAccountSqlDialect::MySql | AdminBotAccountSqlDialect::Sqlite => {
            "INSERT INTO admin_bot_accounts \
            (username, display_name, tenant_id, active, capabilities) \
            VALUES (?, ?, ?, ?, ?)"
        }
    }
}

fn update_sql(dialect: AdminBotAccountSqlDialect) -> &'static str {
    match dialect {
        AdminBotAccountSqlDialect::Postgres => {
            "UPDATE admin_bot_accounts SET \
            display_name = $1,\
            active = $2,\
            capabilities = $3,\
            updated_at = NOW() \
            WHERE id = $4"
        }
        AdminBotAccountSqlDialect::MySql => {
            "UPDATE admin_bot_accounts SET \
            display_name = ?,\
            active = ?,\
            capabilities = ?,\
            updated_at = CURRENT_TIMESTAMP(6) \
            WHERE id = ?"
        }
        AdminBotAccountSqlDialect::Sqlite => {
            "UPDATE admin_bot_accounts SET \
            display_name = ?,\
            active = ?,\
            capabilities = ?,\
            updated_at = CURRENT_TIMESTAMP \
            WHERE id = ?"
        }
    }
}

fn status_sql(dialect: AdminBotAccountSqlDialect) -> &'static str {
    match dialect {
        AdminBotAccountSqlDialect::Postgres => {
            "UPDATE admin_bot_accounts SET active = $1, updated_at = NOW() WHERE id = $2"
        }
        AdminBotAccountSqlDialect::MySql => {
            "UPDATE admin_bot_accounts SET active = ?, updated_at = CURRENT_TIMESTAMP(6) WHERE id = ?"
        }
        AdminBotAccountSqlDialect::Sqlite => {
            "UPDATE admin_bot_accounts SET active = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?"
        }
    }
}

fn row_to_entity(row: AdminBotAccountSqlRow) -> Result<AdminBotAccountEntity, RepositoryError> {
    Ok(AdminBotAccountEntity {
        id: row.id,
        tenant_id: Uuid::parse_str(&row.tenant_id)
            .map_err(|err| RepositoryError::Serialization(err.to_string()))?,
        username: row.username,
        display_name: row.display_name,
        active: row.active,
        capabilities: serde_json::from_str(&row.capabilities)?,
        created_at: parse_time(&row.created_at)?,
        updated_at: parse_time(&row.updated_at)?,
    })
}

fn apply_filter(items: &mut Vec<AdminBotAccountEntity>, filter: AdminBotAccountFilter) {
    if let Some(tenant_id) = filter.tenant_id {
        items.retain(|item| item.tenant_id == tenant_id);
    }
    if let Some(active) = filter.active {
        items.retain(|item| item.active == active);
    }
    let Some(keyword) = filter.keyword.map(|value| value.to_ascii_lowercase()) else {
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

/// Parse timestamps returned as text: RFC 3339, PostgreSQL `timestamptz::text` (`+00` offsets) or naive UTC.
fn parse_time(value: &str) -> Result<DateTime<Utc>, RepositoryError> {
    DateTime::parse_from_rfc3339(value)
        .map(|dt| dt.with_timezone(&Utc))
        .or_else(|_| {
            DateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f%#z")
                .map(|dt| dt.with_timezone(&Utc))
        })
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f")
                .map(|dt| dt.and_utc())
        })
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S").map(|dt| dt.and_utc())
        })
        .map_err(|err| RepositoryError::Serialization(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_limits_by_tenant_status_and_keyword() {
        let tenant_a = Uuid::new_v4();
        let tenant_b = Uuid::new_v4();
        let now = Utc::now();
        let mut items = vec![
            AdminBotAccountEntity {
                id: 1,
                tenant_id: tenant_a,
                username: "alpha_bot".to_string(),
                display_name: Some("Alpha".to_string()),
                active: true,
                capabilities: vec!["assistant".to_string()],
                created_at: now,
                updated_at: now,
            },
            AdminBotAccountEntity {
                id: 2,
                tenant_id: tenant_b,
                username: "beta_bot".to_string(),
                display_name: Some("Beta".to_string()),
                active: true,
                capabilities: vec!["moderation".to_string()],
                created_at: now,
                updated_at: now,
            },
            AdminBotAccountEntity {
                id: 3,
                tenant_id: tenant_a,
                username: "archived_bot".to_string(),
                display_name: Some("Archive".to_string()),
                active: false,
                capabilities: vec!["assistant".to_string()],
                created_at: now,
                updated_at: now,
            },
        ];

        apply_filter(
            &mut items,
            AdminBotAccountFilter {
                tenant_id: Some(tenant_a),
                keyword: Some("alpha".to_string()),
                active: Some(true),
            },
        );

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].username, "alpha_bot");
    }

    /// Migration S2 (port of the SQLite contract test to PostgreSQL) exposed that the PostgreSQL
    /// `CAST(timestamptz AS TEXT)` form ("2026-10-26 08:00:00.123456+00") was not parsed.
    #[test]
    fn parse_time_accepts_postgres_timestamptz_text_offsets() {
        let parsed =
            parse_time("2026-10-26 08:00:00.123456+00").expect("postgres timestamptz text");
        assert_eq!(parsed.to_rfc3339(), "2026-10-26T08:00:00.123456+00:00");
        let shifted = parse_time("2026-10-26 10:00:00+02").expect("non-UTC offset");
        assert_eq!(shifted.to_rfc3339(), "2026-10-26T08:00:00+00:00");
    }
}
