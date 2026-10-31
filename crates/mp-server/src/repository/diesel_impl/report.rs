//! Diesel Report Repository 实现

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use uuid::Uuid;

use crate::db::DbPool;
use crate::repository::chat_channel_entities::{
    validate_new_report, NewReportEntity, ReportEntity, ReportFilter, ReportStatus,
};
use crate::repository::chat_channel_traits::ReportRepository;
use crate::repository::traits::{PagedResult, Pagination};
use crate::repository::RepositoryError;
use crate::schema::moderation_reports;

// Selected by column name: the ab_im baseline (ADR-0007) orders columns as pg_dump does.
#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = moderation_reports)]
struct ReportRow {
    pub id: i64,
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub reporter_user_id: i64,
    pub idempotency_key: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub reason: Option<String>,
    pub details: Option<serde_json::Value>,
    pub status: String,
    pub reviewed_by: Option<String>,
    pub review_reason: Option<String>,
    pub reviewed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

// SQLite stores moderation_reports.details as ordinary JSON text. The shared
// Diesel schema uses Jsonb for PostgreSQL, so SQLite management reads must not
// deserialize the text column through that PostgreSQL-specific representation.
#[derive(Debug, diesel::QueryableByName)]
struct SqliteReportRow {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Text)]
    tenant_id: String,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    reporter_user_id: i64,
    #[diesel(sql_type = Text)]
    idempotency_key: String,
    #[diesel(sql_type = Text)]
    target_type: String,
    #[diesel(sql_type = Nullable<Text>)]
    target_id: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    reason: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    details: Option<String>,
    #[diesel(sql_type = Text)]
    status: String,
    #[diesel(sql_type = Nullable<Text>)]
    reviewed_by: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    review_reason: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    reviewed_at: Option<String>,
    #[diesel(sql_type = Text)]
    created_at: String,
    #[diesel(sql_type = Text)]
    updated_at: String,
}

#[derive(Debug, diesel::QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = moderation_reports)]
struct NewReportRow {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub reporter_user_id: Option<i64>,
    pub idempotency_key: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub reason: Option<String>,
    pub details: Option<serde_json::Value>,
    pub status: String,
    pub reviewed_by: Option<String>,
    pub review_reason: Option<String>,
    pub reviewed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, AsChangeset, Default)]
#[diesel(table_name = moderation_reports)]
struct UpdateReportStatusRow {
    pub status: Option<String>,
    pub reviewed_by: Option<String>,
    pub review_reason: Option<String>,
    pub reviewed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

fn status_to_db(status: ReportStatus) -> String {
    status.to_string()
}

fn status_from_db(raw: &str) -> Result<ReportStatus, RepositoryError> {
    match raw {
        "open" => Ok(ReportStatus::Open),
        "resolved" => Ok(ReportStatus::Resolved),
        "rejected" => Ok(ReportStatus::Rejected),
        _ => Err(RepositoryError::Serialization(format!(
            "invalid report status in db: {}",
            raw
        ))),
    }
}

fn to_entity(row: ReportRow) -> Result<ReportEntity, RepositoryError> {
    Ok(ReportEntity {
        id: row.id,
        tenant_id: row.tenant_id,
        app_id: row.app_id,
        reporter_user_id: Some(row.reporter_user_id),
        idempotency_key: row.idempotency_key,
        target_type: row.target_type,
        target_id: row.target_id,
        reason: row.reason,
        details: row.details,
        status: status_from_db(&row.status)?,
        reviewed_by: row.reviewed_by,
        review_reason: row.review_reason,
        reviewed_at: row.reviewed_at,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

fn sqlite_to_entity(row: SqliteReportRow) -> Result<ReportEntity, RepositoryError> {
    Ok(ReportEntity {
        id: row.id,
        tenant_id: Uuid::parse_str(&row.tenant_id)
            .map_err(|error| RepositoryError::Serialization(error.to_string()))?,
        app_id: row.app_id,
        reporter_user_id: Some(row.reporter_user_id),
        idempotency_key: row.idempotency_key,
        target_type: row.target_type,
        target_id: row.target_id,
        reason: row.reason,
        details: row
            .details
            .map(|value| serde_json::from_str(&value))
            .transpose()?,
        status: status_from_db(&row.status)?,
        reviewed_by: row.reviewed_by,
        review_reason: row.review_reason,
        reviewed_at: row
            .reviewed_at
            .as_deref()
            .map(parse_sqlite_time)
            .transpose()?,
        created_at: parse_sqlite_time(&row.created_at)?,
        updated_at: parse_sqlite_time(&row.updated_at)?,
    })
}

fn parse_sqlite_time(value: &str) -> Result<DateTime<Utc>, RepositoryError> {
    DateTime::parse_from_rfc3339(value)
        .map(|time| time.with_timezone(&Utc))
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f")
                .map(|time| time.and_utc())
        })
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
                .map(|time| time.and_utc())
        })
        .map_err(|error| RepositoryError::Serialization(error.to_string()))
}

pub struct DieselReportRepository {
    pool: DbPool,
    dialect: ReportSqlDialect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReportSqlDialect {
    Postgres,
    MySql,
    Sqlite,
}

impl DieselReportRepository {
    pub fn new(pool: DbPool) -> Self {
        Self {
            pool,
            dialect: ReportSqlDialect::Postgres,
        }
    }

    pub fn new_mysql(pool: DbPool) -> Self {
        Self {
            pool,
            dialect: ReportSqlDialect::MySql,
        }
    }

    pub fn new_sqlite(pool: DbPool) -> Self {
        Self {
            pool,
            dialect: ReportSqlDialect::Sqlite,
        }
    }
}

#[async_trait]
impl ReportRepository for DieselReportRepository {
    async fn find_by_id(
        &self,
        tenant_id_value: Uuid,
        app_id_value: i64,
        id_value: i64,
    ) -> Result<Option<ReportEntity>, RepositoryError> {
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            if dialect == ReportSqlDialect::Sqlite {
                return load_sqlite_report_by_id(
                    &mut conn,
                    tenant_id_value,
                    app_id_value,
                    id_value,
                );
            }
            let db_tenant_id = crate::db_types::as_db_uuid(tenant_id_value);
            let row = moderation_reports::table
                .filter(moderation_reports::tenant_id.eq(db_tenant_id))
                .filter(moderation_reports::app_id.eq(app_id_value))
                .filter(moderation_reports::id.eq(id_value))
                .select(ReportRow::as_select())
                .first(&mut conn)
                .optional()?;
            row.map(to_entity).transpose()
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn create(&self, entity: NewReportEntity) -> Result<ReportEntity, RepositoryError> {
        self.create_or_get(entity).await.map(|(report, _)| report)
    }

    async fn create_or_get(
        &self,
        entity: NewReportEntity,
    ) -> Result<(ReportEntity, bool), RepositoryError> {
        validate_new_report(&entity)?;
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            ensure_report_schema(&mut conn, dialect)?;
            let details = entity.details.as_ref().map(serde_json::Value::to_string);
            let inserted = diesel::sql_query(report_insert_ignore_sql(dialect))
                .bind::<Text, _>(entity.tenant_id.to_string())
                .bind::<BigInt, _>(entity.app_id)
                .bind::<BigInt, _>(entity.reporter_user_id.unwrap_or_default())
                .bind::<Text, _>(&entity.idempotency_key)
                .bind::<Text, _>(&entity.target_type)
                .bind::<diesel::sql_types::Nullable<Text>, _>(entity.target_id.as_deref())
                .bind::<diesel::sql_types::Nullable<Text>, _>(entity.reason.as_deref())
                .bind::<diesel::sql_types::Nullable<Text>, _>(details.as_deref())
                .execute(&mut conn)?;
            let row = load_report_by_idempotency(
                &mut conn,
                entity.tenant_id,
                entity.app_id,
                entity.reporter_user_id.unwrap_or_default(),
                &entity.idempotency_key,
            )?
            .ok_or_else(|| {
                RepositoryError::NotFound(
                    "report was not found after idempotent insert".to_string(),
                )
            })?;
            Ok((to_entity(row)?, inserted == 1))
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn search(
        &self,
        tenant_id_value: Uuid,
        filter: ReportFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ReportEntity>, RepositoryError> {
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            if dialect == ReportSqlDialect::Sqlite {
                return search_sqlite_reports(&mut conn, tenant_id_value, filter, pagination);
            }
            let db_tenant_id = crate::db_types::as_db_uuid(tenant_id_value);
            let mut query = moderation_reports::table
                .filter(moderation_reports::tenant_id.eq(db_tenant_id))
                .into_boxed();
            let mut total_query = moderation_reports::table
                .filter(moderation_reports::tenant_id.eq(db_tenant_id))
                .into_boxed();

            if let Some(app_id) = filter.app_id {
                query = query.filter(moderation_reports::app_id.eq(app_id));
                total_query = total_query.filter(moderation_reports::app_id.eq(app_id));
            }

            if let Some(status) = filter.status {
                let value = status_to_db(status);
                query = query.filter(moderation_reports::status.eq(value.clone()));
                total_query = total_query.filter(moderation_reports::status.eq(value));
            }

            if let Some(reporter_user_id) = filter.reporter_user_id {
                query = query.filter(moderation_reports::reporter_user_id.eq(reporter_user_id));
                total_query =
                    total_query.filter(moderation_reports::reporter_user_id.eq(reporter_user_id));
            }

            if let Some(target_type) = filter.target_type {
                let normalized = target_type.trim().to_string();
                query = query.filter(moderation_reports::target_type.eq(normalized.clone()));
                total_query = total_query.filter(moderation_reports::target_type.eq(normalized));
            }

            let total = total_query.count().get_result::<i64>(&mut conn)?;
            let rows = query
                .order((
                    moderation_reports::created_at.desc(),
                    moderation_reports::id.desc(),
                ))
                .offset(pagination.offset() as i64)
                .limit(pagination.page_size as i64)
                .select(ReportRow::as_select())
                .load(&mut conn)?;
            let items = rows
                .into_iter()
                .map(to_entity)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(PagedResult::new(items, total, &pagination))
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn update_status(
        &self,
        tenant_id_value: Uuid,
        app_id_value: i64,
        id_value: i64,
        status: ReportStatus,
        reviewed_by: Option<String>,
        review_reason: Option<String>,
    ) -> Result<ReportEntity, RepositoryError> {
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let now = Utc::now();
            let db_tenant_id = crate::db_types::as_db_uuid(tenant_id_value);
            let update = UpdateReportStatusRow {
                status: Some(status_to_db(status)),
                reviewed_by,
                review_reason,
                reviewed_at: Some(now),
                updated_at: Some(now),
            };

            if dialect == ReportSqlDialect::Sqlite {
                let updated = diesel::sql_query(
                    "UPDATE moderation_reports SET status = ?, reviewed_by = ?, review_reason = ?, \
                     reviewed_at = ?, updated_at = ? WHERE tenant_id = ? AND app_id = ? AND id = ?",
                )
                .bind::<Text, _>(status_to_db(status))
                .bind::<Nullable<Text>, _>(update.reviewed_by.as_deref())
                .bind::<Nullable<Text>, _>(update.review_reason.as_deref())
                .bind::<Text, _>(now.to_rfc3339())
                .bind::<Text, _>(now.to_rfc3339())
                .bind::<Text, _>(tenant_id_value.to_string())
                .bind::<BigInt, _>(app_id_value)
                .bind::<BigInt, _>(id_value)
                .execute(&mut conn)?;
                if updated == 0 {
                    return Err(RepositoryError::NotFound(format!(
                        "report {} not found",
                        id_value
                    )));
                }
                return load_sqlite_report_by_id(
                    &mut conn,
                    tenant_id_value,
                    app_id_value,
                    id_value,
                )?
                .ok_or_else(|| {
                    RepositoryError::NotFound(format!("report {} not found", id_value))
                });
            }

            {
                let row = diesel::update(
                    moderation_reports::table
                        .filter(moderation_reports::tenant_id.eq(db_tenant_id))
                        .filter(moderation_reports::app_id.eq(app_id_value))
                        .filter(moderation_reports::id.eq(id_value)),
                )
                .set(update)
                .returning(ReportRow::as_returning())
                .get_result(&mut conn)
                .optional()?
                .ok_or_else(|| {
                    RepositoryError::NotFound(format!("report {} not found", id_value))
                })?;
                to_entity(row)
            }
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }
}

fn sqlite_report_select_sql() -> &'static str {
    "SELECT id, tenant_id, app_id, reporter_user_id, idempotency_key, target_type, target_id, reason, \
     details, status, reviewed_by, review_reason, reviewed_at, created_at, updated_at FROM moderation_reports"
}

fn load_sqlite_report_by_id(
    conn: &mut crate::db::DbConnection,
    tenant_id: Uuid,
    app_id: i64,
    id: i64,
) -> Result<Option<ReportEntity>, RepositoryError> {
    diesel::sql_query(format!(
        "{} WHERE tenant_id = ? AND app_id = ? AND id = ?",
        sqlite_report_select_sql()
    ))
    .bind::<Text, _>(tenant_id.to_string())
    .bind::<BigInt, _>(app_id)
    .bind::<BigInt, _>(id)
    .get_result::<SqliteReportRow>(conn)
    .optional()?
    .map(sqlite_to_entity)
    .transpose()
}

fn search_sqlite_reports(
    conn: &mut crate::db::DbConnection,
    tenant_id: Uuid,
    filter: ReportFilter,
    pagination: Pagination,
) -> Result<PagedResult<ReportEntity>, RepositoryError> {
    let app_id = filter.app_id;
    let status = filter.status.map(status_to_db);
    let reporter_user_id = filter.reporter_user_id;
    let target_type = filter.target_type.map(|value| value.trim().to_string());
    let count = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM moderation_reports WHERE tenant_id = ? \
         AND (? IS NULL OR app_id = ?) \
         AND (? IS NULL OR status = ?) \
         AND (? IS NULL OR reporter_user_id = ?) \
         AND (? IS NULL OR target_type = ?)",
    )
    .bind::<Text, _>(tenant_id.to_string())
    .bind::<Nullable<BigInt>, _>(app_id)
    .bind::<Nullable<BigInt>, _>(app_id)
    .bind::<Nullable<Text>, _>(status.as_deref())
    .bind::<Nullable<Text>, _>(status.as_deref())
    .bind::<Nullable<BigInt>, _>(reporter_user_id)
    .bind::<Nullable<BigInt>, _>(reporter_user_id)
    .bind::<Nullable<Text>, _>(target_type.as_deref())
    .bind::<Nullable<Text>, _>(target_type.as_deref())
    .get_result::<CountRow>(conn)?
    .count;
    let rows = diesel::sql_query(format!(
        "{} WHERE tenant_id = ? \
         AND (? IS NULL OR app_id = ?) \
         AND (? IS NULL OR status = ?) \
         AND (? IS NULL OR reporter_user_id = ?) \
         AND (? IS NULL OR target_type = ?) \
         ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?",
        sqlite_report_select_sql()
    ))
    .bind::<Text, _>(tenant_id.to_string())
    .bind::<Nullable<BigInt>, _>(app_id)
    .bind::<Nullable<BigInt>, _>(app_id)
    .bind::<Nullable<Text>, _>(status.as_deref())
    .bind::<Nullable<Text>, _>(status.as_deref())
    .bind::<Nullable<BigInt>, _>(reporter_user_id)
    .bind::<Nullable<BigInt>, _>(reporter_user_id)
    .bind::<Nullable<Text>, _>(target_type.as_deref())
    .bind::<Nullable<Text>, _>(target_type.as_deref())
    .bind::<BigInt, _>(pagination.page_size as i64)
    .bind::<BigInt, _>(pagination.offset() as i64)
    .load::<SqliteReportRow>(conn)?;
    let items = rows
        .into_iter()
        .map(sqlite_to_entity)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PagedResult::new(items, count, &pagination))
}

fn ensure_report_schema(
    conn: &mut crate::db::DbConnection,
    dialect: ReportSqlDialect,
) -> Result<(), RepositoryError> {
    if dialect == ReportSqlDialect::Sqlite {
        diesel::sql_query("PRAGMA busy_timeout = 1000").execute(conn)?;
    }
    diesel::sql_query(report_schema_sql(dialect)).execute(conn)?;
    if dialect != ReportSqlDialect::MySql {
        diesel::sql_query(
            "CREATE UNIQUE INDEX IF NOT EXISTS uq_moderation_reports_idempotency \
             ON moderation_reports (tenant_id, app_id, reporter_user_id, idempotency_key)",
        )
        .execute(conn)?;
        diesel::sql_query(
            "CREATE INDEX IF NOT EXISTS idx_moderation_reports_scope_created \
             ON moderation_reports (tenant_id, app_id, created_at DESC, id DESC)",
        )
        .execute(conn)?;
    }
    Ok(())
}

fn report_schema_sql(dialect: ReportSqlDialect) -> &'static str {
    match dialect {
        ReportSqlDialect::Postgres => "CREATE TABLE IF NOT EXISTS public.moderation_reports (\
            id BIGSERIAL PRIMARY KEY, tenant_id UUID NOT NULL, app_id BIGINT NOT NULL,\
            reporter_user_id BIGINT NOT NULL, idempotency_key VARCHAR(64) NOT NULL,\
            target_type VARCHAR(64) NOT NULL, target_id VARCHAR(255), reason TEXT, details JSONB,\
            status VARCHAR(32) NOT NULL DEFAULT 'open', reviewed_by VARCHAR(64), review_reason TEXT,\
            reviewed_at TIMESTAMPTZ, created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
            UNIQUE (tenant_id, app_id, reporter_user_id, idempotency_key))",
        ReportSqlDialect::MySql => "CREATE TABLE IF NOT EXISTS moderation_reports (\
            id BIGINT AUTO_INCREMENT PRIMARY KEY, tenant_id CHAR(36) NOT NULL, app_id BIGINT NOT NULL,\
            reporter_user_id BIGINT NOT NULL, idempotency_key VARCHAR(64) NOT NULL,\
            target_type VARCHAR(64) NOT NULL, target_id VARCHAR(255), reason TEXT, details JSON,\
            status VARCHAR(32) NOT NULL DEFAULT 'open', reviewed_by VARCHAR(64), review_reason TEXT,\
            reviewed_at DATETIME(6), created_at DATETIME(6) NOT NULL DEFAULT CURRENT_TIMESTAMP(6),\
            updated_at DATETIME(6) NOT NULL DEFAULT CURRENT_TIMESTAMP(6),\
            UNIQUE KEY uq_moderation_reports_idempotency (tenant_id, app_id, reporter_user_id, idempotency_key),\
            KEY idx_moderation_reports_scope_created (tenant_id, app_id, created_at, id))",
        ReportSqlDialect::Sqlite => "CREATE TABLE IF NOT EXISTS moderation_reports (\
            id INTEGER PRIMARY KEY AUTOINCREMENT, tenant_id TEXT NOT NULL, app_id INTEGER NOT NULL,\
            reporter_user_id INTEGER NOT NULL, idempotency_key TEXT NOT NULL, target_type TEXT NOT NULL,\
            target_id TEXT, reason TEXT, details TEXT, status TEXT NOT NULL DEFAULT 'open', reviewed_by TEXT,\
            review_reason TEXT, reviewed_at TEXT, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,\
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,\
            UNIQUE (tenant_id, app_id, reporter_user_id, idempotency_key))",
    }
}

fn report_insert_ignore_sql(dialect: ReportSqlDialect) -> &'static str {
    match dialect {
        ReportSqlDialect::Postgres => "INSERT INTO moderation_reports \
            (tenant_id, app_id, reporter_user_id, idempotency_key, target_type, target_id, reason, details) \
            VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8::jsonb) \
            ON CONFLICT (tenant_id, app_id, reporter_user_id, idempotency_key) DO NOTHING",
        ReportSqlDialect::MySql => "INSERT IGNORE INTO moderation_reports \
            (tenant_id, app_id, reporter_user_id, idempotency_key, target_type, target_id, reason, details) \
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        ReportSqlDialect::Sqlite => "INSERT INTO moderation_reports \
            (tenant_id, app_id, reporter_user_id, idempotency_key, target_type, target_id, reason, details) \
            VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
            ON CONFLICT(tenant_id, app_id, reporter_user_id, idempotency_key) DO NOTHING",
    }
}

fn load_report_by_idempotency(
    conn: &mut crate::db::DbConnection,
    tenant_id: Uuid,
    app_id: i64,
    reporter_user_id: i64,
    idempotency_key: &str,
) -> Result<Option<ReportRow>, RepositoryError> {
    moderation_reports::table
        .filter(moderation_reports::tenant_id.eq(crate::db_types::as_db_uuid(tenant_id)))
        .filter(moderation_reports::app_id.eq(app_id))
        .filter(moderation_reports::reporter_user_id.eq(reporter_user_id))
        .filter(moderation_reports::idempotency_key.eq(idempotency_key))
        .select(ReportRow::as_select())
        .first(conn)
        .optional()
        .map_err(RepositoryError::from)
}
