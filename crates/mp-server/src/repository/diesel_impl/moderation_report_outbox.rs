//! Native transactional outbox for moderation report creation.

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Integer, Nullable, Text};
use uuid::Uuid;

use crate::db::DbPool;
use crate::repository::{
    validate_new_report, ModerationReportOutboxEntity, ModerationReportOutboxEventKind,
    ModerationReportOutboxPayload, ModerationReportOutboxRepository, ModerationReportOutboxStatus,
    NewReportEntity, ReportEntity, ReportStatus, RepositoryError,
};

#[derive(Debug, diesel::QueryableByName)]
struct ReportRow {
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
struct OutboxRow {
    #[diesel(sql_type = Text)]
    event_id: String,
    #[diesel(sql_type = Text)]
    tenant_id: String,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    report_id: i64,
    #[diesel(sql_type = Text)]
    event_kind: String,
    #[diesel(sql_type = Text)]
    target_type: String,
    #[diesel(sql_type = Nullable<Text>)]
    target_id: Option<String>,
    #[diesel(sql_type = Text)]
    report_status: String,
    #[diesel(sql_type = Text)]
    status: String,
    #[diesel(sql_type = Integer)]
    retry_count: i32,
    #[diesel(sql_type = BigInt)]
    next_attempt_at_ms: i64,
    #[diesel(sql_type = Nullable<Text>)]
    lease_owner: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    lease_token: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    lease_expires_at_ms: Option<i64>,
    #[diesel(sql_type = Nullable<Text>)]
    last_error: Option<String>,
    #[diesel(sql_type = BigInt)]
    created_at_ms: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    delivered_at_ms: Option<i64>,
}

pub struct DieselModerationReportOutboxRepository {
    pool: DbPool,
    dialect: ModerationReportOutboxSqlDialect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModerationReportOutboxSqlDialect {
    Postgres,
    MySql,
    Sqlite,
}

impl DieselModerationReportOutboxRepository {
    pub fn new_sqlite(pool: DbPool) -> Self {
        Self {
            pool,
            dialect: ModerationReportOutboxSqlDialect::Sqlite,
        }
    }

    pub fn new_postgres(pool: DbPool) -> Self {
        Self {
            pool,
            dialect: ModerationReportOutboxSqlDialect::Postgres,
        }
    }

    pub fn new_mysql(pool: DbPool) -> Self {
        Self {
            pool,
            dialect: ModerationReportOutboxSqlDialect::MySql,
        }
    }
}

#[async_trait]
impl ModerationReportOutboxRepository for DieselModerationReportOutboxRepository {
    async fn create_report_with_outbox(
        &self,
        report: NewReportEntity,
    ) -> Result<(ReportEntity, bool), RepositoryError> {
        validate_new_report(&report)?;
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            let create = |connection: &mut crate::db::DbConnection| {
                create_report_and_intent(connection, dialect, &report)
            };
            if dialect == ModerationReportOutboxSqlDialect::Sqlite {
                immediate(&mut connection, create)
            } else {
                connection.transaction::<(ReportEntity, bool), RepositoryError, _>(|connection| {
                    create(&mut *connection)
                })
            }
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
    }

    async fn list_by_report(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        report_id: i64,
    ) -> Result<Vec<ModerationReportOutboxEntity>, RepositoryError> {
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            let placeholders = placeholders(dialect, 3);
            diesel::sql_query(format!(
                "{} WHERE tenant_id = {} AND app_id = {} AND report_id = {} ORDER BY event_kind",
                outbox_select_sql(dialect),
                uuid_placeholder(dialect, &placeholders[0]),
                placeholders[1],
                placeholders[2],
            ))
            .bind::<Text, _>(tenant_id.to_string())
            .bind::<BigInt, _>(app_id)
            .bind::<BigInt, _>(report_id)
            .load::<OutboxRow>(&mut connection)?
            .into_iter()
            .map(outbox_entity)
            .collect()
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
    }

    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: std::time::Duration,
        limit: usize,
    ) -> Result<Vec<ModerationReportOutboxEntity>, RepositoryError> {
        if lease_owner.trim().is_empty() || limit == 0 {
            return Err(RepositoryError::Validation(
                "lease owner and limit are required".to_string(),
            ));
        }
        let pool = self.pool.clone();
        let dialect = self.dialect;
        let lease_owner = lease_owner.to_string();
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            let claim = |connection: &mut crate::db::DbConnection| {
                claim_due(
                    connection,
                    dialect,
                    &lease_owner,
                    now,
                    lease_duration,
                    limit,
                )
            };
            if dialect == ModerationReportOutboxSqlDialect::Sqlite {
                immediate(&mut connection, claim)
            } else {
                connection.transaction::<Vec<ModerationReportOutboxEntity>, RepositoryError, _>(
                    |connection| claim(&mut *connection),
                )
            }
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
    }

    async fn mark_delivery_failed(
        &self,
        app_id: i64,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        update_lease(
            &self.pool,
            self.dialect,
            app_id,
            event_id,
            lease_owner,
            lease_token,
            Some((bounded(error, 512), millis(next_attempt_at))),
            false,
        )
        .await
    }

    async fn mark_delivered(
        &self,
        app_id: i64,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), RepositoryError> {
        update_lease(
            &self.pool,
            self.dialect,
            app_id,
            event_id,
            lease_owner,
            lease_token,
            None,
            true,
        )
        .await
    }
}

fn ensure_schema(
    connection: &mut crate::db::DbConnection,
    dialect: ModerationReportOutboxSqlDialect,
) -> Result<(), RepositoryError> {
    if dialect != ModerationReportOutboxSqlDialect::Sqlite {
        return Ok(());
    }
    diesel::sql_query("PRAGMA busy_timeout = 1000").execute(connection)?;
    diesel::sql_query(
        "CREATE TABLE IF NOT EXISTS public.moderation_reports (\
         id INTEGER PRIMARY KEY AUTOINCREMENT, tenant_id TEXT NOT NULL, app_id INTEGER NOT NULL,\
         reporter_user_id INTEGER NOT NULL, idempotency_key TEXT NOT NULL, target_type TEXT NOT NULL,\
         target_id TEXT, reason TEXT, details TEXT, status TEXT NOT NULL DEFAULT 'open', reviewed_by TEXT,\
         review_reason TEXT, reviewed_at TEXT, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,\
         updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,\
         UNIQUE (tenant_id, app_id, reporter_user_id, idempotency_key))",
    )
    .execute(connection)?;
    diesel::sql_query(
        "CREATE TABLE IF NOT EXISTS public.moderation_report_outbox (\
         event_id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, app_id INTEGER NOT NULL, report_id INTEGER NOT NULL,\
         event_kind TEXT NOT NULL, target_type TEXT NOT NULL, target_id TEXT, report_status TEXT NOT NULL,\
         status TEXT NOT NULL, retry_count INTEGER NOT NULL, next_attempt_at_ms INTEGER NOT NULL,\
         lease_owner TEXT, lease_token TEXT, lease_expires_at_ms INTEGER, last_error TEXT,\
         created_at_ms INTEGER NOT NULL, delivered_at_ms INTEGER,\
         UNIQUE (tenant_id, app_id, report_id, event_kind))",
    )
    .execute(connection)?;
    diesel::sql_query(
        "CREATE INDEX IF NOT EXISTS idx_moderation_report_outbox_due \
         ON moderation_report_outbox (status, next_attempt_at_ms, lease_expires_at_ms)",
    )
    .execute(connection)?;
    Ok(())
}

fn create_report_and_intent(
    connection: &mut crate::db::DbConnection,
    dialect: ModerationReportOutboxSqlDialect,
    report: &NewReportEntity,
) -> Result<(ReportEntity, bool), RepositoryError> {
    let details = report.details.as_ref().map(serde_json::Value::to_string);
    let inserted = diesel::sql_query(report_insert_sql(dialect))
        .bind::<Text, _>(report.tenant_id.to_string())
        .bind::<BigInt, _>(report.app_id)
        .bind::<BigInt, _>(report.reporter_user_id.expect("validated reporter id"))
        .bind::<Text, _>(&report.idempotency_key)
        .bind::<Text, _>(&report.target_type)
        .bind::<Nullable<Text>, _>(report.target_id.as_deref())
        .bind::<Nullable<Text>, _>(report.reason.as_deref())
        .bind::<Nullable<Text>, _>(details.as_deref())
        .execute(connection)?;
    let row = load_report(connection, dialect, report)?.ok_or_else(|| {
        RepositoryError::NotFound("report missing after idempotent insert".to_string())
    })?;
    let entity = report_entity(row)?;
    if inserted == 1 {
        insert_intent(connection, dialect, &entity)?;
    }
    Ok((entity, inserted == 1))
}

fn load_report(
    connection: &mut crate::db::DbConnection,
    dialect: ModerationReportOutboxSqlDialect,
    report: &NewReportEntity,
) -> Result<Option<ReportRow>, RepositoryError> {
    let placeholders = placeholders(dialect, 4);
    diesel::sql_query(format!(
        "{} WHERE tenant_id = {} AND app_id = {} AND reporter_user_id = {} AND idempotency_key = {}",
        report_select_sql(dialect),
        uuid_placeholder(dialect, &placeholders[0]),
        placeholders[1],
        placeholders[2],
        placeholders[3],
    ))
    .bind::<Text, _>(report.tenant_id.to_string())
    .bind::<BigInt, _>(report.app_id)
    .bind::<BigInt, _>(report.reporter_user_id.expect("validated reporter id"))
    .bind::<Text, _>(&report.idempotency_key)
    .get_result::<ReportRow>(connection)
    .optional()
    .map_err(RepositoryError::from)
}

fn insert_intent(
    connection: &mut crate::db::DbConnection,
    dialect: ModerationReportOutboxSqlDialect,
    report: &ReportEntity,
) -> Result<(), RepositoryError> {
    let now = Utc::now();
    diesel::sql_query(outbox_insert_sql(dialect))
        .bind::<Text, _>(Uuid::new_v4().to_string())
        .bind::<Text, _>(report.tenant_id.to_string())
        .bind::<BigInt, _>(report.app_id)
        .bind::<BigInt, _>(report.id)
        .bind::<Text, _>(ModerationReportOutboxEventKind::ReportCreated.as_str())
        .bind::<Text, _>(&report.target_type)
        .bind::<Nullable<Text>, _>(report.target_id.as_deref())
        .bind::<Text, _>(report.status.to_string())
        .bind::<BigInt, _>(millis(now))
        .bind::<BigInt, _>(millis(now))
        .execute(connection)?;
    Ok(())
}

fn report_select_sql(dialect: ModerationReportOutboxSqlDialect) -> &'static str {
    match dialect {
        ModerationReportOutboxSqlDialect::Postgres => {
            "SELECT id, tenant_id::text AS tenant_id, app_id, reporter_user_id, idempotency_key, \
             target_type, target_id, reason, details::text AS details, status, reviewed_by, review_reason, \
             reviewed_at::text AS reviewed_at, created_at::text AS created_at, updated_at::text AS updated_at \
             FROM moderation_reports"
        }
        ModerationReportOutboxSqlDialect::MySql => {
            "SELECT id, tenant_id, app_id, reporter_user_id, idempotency_key, target_type, target_id, reason, \
             CAST(details AS CHAR) AS details, status, reviewed_by, review_reason, \
             CAST(reviewed_at AS CHAR) AS reviewed_at, CAST(created_at AS CHAR) AS created_at, \
             CAST(updated_at AS CHAR) AS updated_at FROM moderation_reports"
        }
        ModerationReportOutboxSqlDialect::Sqlite => {
            "SELECT id, tenant_id, app_id, reporter_user_id, idempotency_key, target_type, target_id, \
             reason, details, status, reviewed_by, review_reason, reviewed_at, created_at, updated_at \
             FROM moderation_reports"
        }
    }
}

fn report_insert_sql(dialect: ModerationReportOutboxSqlDialect) -> &'static str {
    match dialect {
        ModerationReportOutboxSqlDialect::Postgres => {
            "INSERT INTO moderation_reports \
             (tenant_id, app_id, reporter_user_id, idempotency_key, target_type, target_id, reason, details) \
             VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8::jsonb) \
             ON CONFLICT(tenant_id, app_id, reporter_user_id, idempotency_key) DO NOTHING"
        }
        ModerationReportOutboxSqlDialect::MySql => {
            "INSERT IGNORE INTO moderation_reports \
             (tenant_id, app_id, reporter_user_id, idempotency_key, target_type, target_id, reason, details) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)"
        }
        ModerationReportOutboxSqlDialect::Sqlite => {
            "INSERT INTO moderation_reports \
             (tenant_id, app_id, reporter_user_id, idempotency_key, target_type, target_id, reason, details) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(tenant_id, app_id, reporter_user_id, idempotency_key) DO NOTHING"
        }
    }
}

fn outbox_select_sql(dialect: ModerationReportOutboxSqlDialect) -> &'static str {
    match dialect {
        ModerationReportOutboxSqlDialect::Postgres => {
            "SELECT event_id::text AS event_id, tenant_id::text AS tenant_id, app_id, report_id, event_kind, \
             target_type, target_id, report_status, status, retry_count, next_attempt_at_ms, lease_owner, \
             lease_token::text AS lease_token, lease_expires_at_ms, last_error, created_at_ms, delivered_at_ms \
             FROM moderation_report_outbox"
        }
        ModerationReportOutboxSqlDialect::MySql => {
            "SELECT event_id, tenant_id, app_id, report_id, event_kind, target_type, target_id, report_status, \
             status, retry_count, next_attempt_at_ms, lease_owner, lease_token, lease_expires_at_ms, last_error, \
             created_at_ms, delivered_at_ms FROM moderation_report_outbox"
        }
        ModerationReportOutboxSqlDialect::Sqlite => {
            "SELECT event_id, tenant_id, app_id, report_id, event_kind, target_type, target_id, report_status, \
             status, retry_count, next_attempt_at_ms, lease_owner, lease_token, lease_expires_at_ms, last_error, \
             created_at_ms, delivered_at_ms FROM moderation_report_outbox"
        }
    }
}

fn outbox_insert_sql(dialect: ModerationReportOutboxSqlDialect) -> &'static str {
    match dialect {
        ModerationReportOutboxSqlDialect::Postgres => {
            "INSERT INTO moderation_report_outbox \
             (event_id, tenant_id, app_id, report_id, event_kind, target_type, target_id, report_status, \
             status, retry_count, next_attempt_at_ms, created_at_ms) \
             VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, $8, 'pending', 0, $9, $10)"
        }
        ModerationReportOutboxSqlDialect::MySql => {
            "INSERT INTO moderation_report_outbox \
             (event_id, tenant_id, app_id, report_id, event_kind, target_type, target_id, report_status, \
             status, retry_count, next_attempt_at_ms, created_at_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'pending', 0, ?, ?)"
        }
        ModerationReportOutboxSqlDialect::Sqlite => {
            "INSERT INTO moderation_report_outbox \
             (event_id, tenant_id, app_id, report_id, event_kind, target_type, target_id, report_status, \
             status, retry_count, next_attempt_at_ms, created_at_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'pending', 0, ?, ?)"
        }
    }
}

fn placeholders(dialect: ModerationReportOutboxSqlDialect, count: usize) -> Vec<String> {
    (1..=count)
        .map(|index| match dialect {
            ModerationReportOutboxSqlDialect::Postgres => format!("${index}"),
            ModerationReportOutboxSqlDialect::MySql | ModerationReportOutboxSqlDialect::Sqlite => {
                "?".to_string()
            }
        })
        .collect()
}

fn uuid_placeholder(dialect: ModerationReportOutboxSqlDialect, placeholder: &str) -> String {
    if dialect == ModerationReportOutboxSqlDialect::Postgres {
        format!("{placeholder}::uuid")
    } else {
        placeholder.to_string()
    }
}

fn claim_due(
    connection: &mut crate::db::DbConnection,
    dialect: ModerationReportOutboxSqlDialect,
    lease_owner: &str,
    now: DateTime<Utc>,
    lease_duration: std::time::Duration,
    limit: usize,
) -> Result<Vec<ModerationReportOutboxEntity>, RepositoryError> {
    let now_ms = millis(now);
    let expires_at_ms =
        now_ms.saturating_add(lease_duration.as_millis().min(i64::MAX as u128) as i64);
    let selection = match dialect {
        ModerationReportOutboxSqlDialect::Postgres => format!(
            "{} WHERE (status = 'pending' AND next_attempt_at_ms <= $1) OR \
             (status = 'leased' AND lease_expires_at_ms <= $2) ORDER BY created_at_ms LIMIT $3 \
             FOR UPDATE SKIP LOCKED",
            outbox_select_sql(dialect)
        ),
        ModerationReportOutboxSqlDialect::MySql => format!(
            "{} WHERE (status = 'pending' AND next_attempt_at_ms <= ?) OR \
             (status = 'leased' AND lease_expires_at_ms <= ?) ORDER BY created_at_ms LIMIT ? \
             FOR UPDATE SKIP LOCKED",
            outbox_select_sql(dialect)
        ),
        ModerationReportOutboxSqlDialect::Sqlite => format!(
            "{} WHERE (status = 'pending' AND next_attempt_at_ms <= ?) OR \
             (status = 'leased' AND lease_expires_at_ms <= ?) ORDER BY created_at_ms LIMIT ?",
            outbox_select_sql(dialect)
        ),
    };
    let rows = diesel::sql_query(selection)
        .bind::<BigInt, _>(now_ms)
        .bind::<BigInt, _>(now_ms)
        .bind::<BigInt, _>(limit.min(i64::MAX as usize) as i64)
        .load::<OutboxRow>(connection)?;
    let mut claimed = Vec::new();
    for row in rows {
        let token = Uuid::new_v4();
        let updated = diesel::sql_query(outbox_claim_update_sql(dialect))
            .bind::<Text, _>(lease_owner)
            .bind::<Text, _>(token.to_string())
            .bind::<BigInt, _>(expires_at_ms)
            .bind::<BigInt, _>(row.app_id)
            .bind::<Text, _>(&row.event_id)
            .bind::<BigInt, _>(now_ms)
            .bind::<BigInt, _>(now_ms)
            .execute(connection)?;
        if updated == 1 {
            let mut entity = outbox_entity(row)?;
            entity.status = ModerationReportOutboxStatus::Leased;
            entity.lease_owner = Some(lease_owner.to_string());
            entity.lease_token = Some(token);
            entity.lease_expires_at = Some(from_millis(expires_at_ms)?);
            claimed.push(entity);
        }
    }
    Ok(claimed)
}

fn outbox_claim_update_sql(dialect: ModerationReportOutboxSqlDialect) -> String {
    let placeholders = placeholders(dialect, 7);
    format!(
        "UPDATE moderation_report_outbox SET status = 'leased', lease_owner = {}, lease_token = {}, \
         lease_expires_at_ms = {} WHERE app_id = {} AND event_id = {} AND \
         ((status = 'pending' AND next_attempt_at_ms <= {}) OR \
         (status = 'leased' AND lease_expires_at_ms <= {}))",
        placeholders[0],
        uuid_placeholder(dialect, &placeholders[1]),
        placeholders[2],
        placeholders[3],
        uuid_placeholder(dialect, &placeholders[4]),
        placeholders[5],
        placeholders[6],
    )
}

fn outbox_mark_delivered_sql(dialect: ModerationReportOutboxSqlDialect) -> String {
    let placeholders = placeholders(dialect, 5);
    format!(
        "UPDATE moderation_report_outbox SET status = 'delivered', delivered_at_ms = {}, \
         lease_owner = NULL, lease_token = NULL, lease_expires_at_ms = NULL WHERE app_id = {} \
         AND event_id = {} AND status = 'leased' AND lease_owner = {} AND lease_token = {}",
        placeholders[0],
        placeholders[1],
        uuid_placeholder(dialect, &placeholders[2]),
        placeholders[3],
        uuid_placeholder(dialect, &placeholders[4]),
    )
}

fn outbox_mark_failed_sql(dialect: ModerationReportOutboxSqlDialect) -> String {
    let placeholders = placeholders(dialect, 6);
    format!(
        "UPDATE moderation_report_outbox SET status = 'pending', retry_count = retry_count + 1, \
         next_attempt_at_ms = {}, lease_owner = NULL, lease_token = NULL, lease_expires_at_ms = NULL, \
         last_error = {} WHERE app_id = {} AND event_id = {} AND status = 'leased' \
         AND lease_owner = {} AND lease_token = {}",
        placeholders[0],
        placeholders[1],
        placeholders[2],
        uuid_placeholder(dialect, &placeholders[3]),
        placeholders[4],
        uuid_placeholder(dialect, &placeholders[5]),
    )
}

// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
async fn update_lease(
    pool: &DbPool,
    dialect: ModerationReportOutboxSqlDialect,
    app_id: i64,
    event_id: Uuid,
    lease_owner: &str,
    lease_token: &str,
    failure: Option<(String, i64)>,
    delivered: bool,
) -> Result<(), RepositoryError> {
    let pool = pool.clone();
    let lease_owner = lease_owner.to_string();
    let lease_token = lease_token.to_string();
    tokio::task::spawn_blocking(move || {
        let mut connection = pool.get()?;
        ensure_schema(&mut connection, dialect)?;
        let changed = if delivered {
            diesel::sql_query(outbox_mark_delivered_sql(dialect))
                .bind::<BigInt, _>(millis(Utc::now()))
                .bind::<BigInt, _>(app_id)
                .bind::<Text, _>(event_id.to_string())
                .bind::<Text, _>(&lease_owner)
                .bind::<Text, _>(&lease_token)
                .execute(&mut connection)?
        } else {
            let (error, next_attempt_at_ms) = failure.expect("failure details required");
            diesel::sql_query(outbox_mark_failed_sql(dialect))
                .bind::<BigInt, _>(next_attempt_at_ms)
                .bind::<Text, _>(error)
                .bind::<BigInt, _>(app_id)
                .bind::<Text, _>(event_id.to_string())
                .bind::<Text, _>(&lease_owner)
                .bind::<Text, _>(&lease_token)
                .execute(&mut connection)?
        };
        if changed == 1 {
            Ok(())
        } else {
            Err(RepositoryError::NotFound(
                "leased moderation report outbox event was not found".to_string(),
            ))
        }
    })
    .await
    .map_err(|error| RepositoryError::Internal(error.to_string()))?
}

fn report_entity(row: ReportRow) -> Result<ReportEntity, RepositoryError> {
    Ok(ReportEntity {
        id: row.id,
        tenant_id: parse_uuid(&row.tenant_id)?,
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
        status: parse_report_status(&row.status)?,
        reviewed_by: row.reviewed_by,
        review_reason: row.review_reason,
        reviewed_at: row.reviewed_at.as_deref().map(parse_time).transpose()?,
        created_at: parse_time(&row.created_at)?,
        updated_at: parse_time(&row.updated_at)?,
    })
}

fn outbox_entity(row: OutboxRow) -> Result<ModerationReportOutboxEntity, RepositoryError> {
    Ok(ModerationReportOutboxEntity {
        event_id: parse_uuid(&row.event_id)?,
        tenant_id: parse_uuid(&row.tenant_id)?,
        app_id: row.app_id,
        report_id: row.report_id,
        event_kind: ModerationReportOutboxEventKind::parse(&row.event_kind)?,
        payload: ModerationReportOutboxPayload {
            target_type: row.target_type,
            target_id: row.target_id,
            report_status: row.report_status,
        },
        status: ModerationReportOutboxStatus::parse(&row.status)?,
        retry_count: u32::try_from(row.retry_count)
            .map_err(|_| RepositoryError::Serialization("negative retry count".to_string()))?,
        next_attempt_at: from_millis(row.next_attempt_at_ms)?,
        lease_owner: row.lease_owner,
        lease_token: row.lease_token.as_deref().map(parse_uuid).transpose()?,
        lease_expires_at: row.lease_expires_at_ms.map(from_millis).transpose()?,
        last_error: row.last_error,
        created_at: from_millis(row.created_at_ms)?,
        delivered_at: row.delivered_at_ms.map(from_millis).transpose()?,
    })
}

fn immediate<T>(
    connection: &mut crate::db::DbConnection,
    operation: impl Fn(&mut crate::db::DbConnection) -> Result<T, RepositoryError>,
) -> Result<T, RepositoryError> {
    diesel::sql_query("BEGIN IMMEDIATE").execute(connection)?;
    match operation(connection) {
        Ok(value) => {
            diesel::sql_query("COMMIT").execute(connection)?;
            Ok(value)
        }
        Err(error) => {
            let _ = diesel::sql_query("ROLLBACK").execute(connection);
            Err(error)
        }
    }
}

fn parse_report_status(value: &str) -> Result<ReportStatus, RepositoryError> {
    match value {
        "open" => Ok(ReportStatus::Open),
        "resolved" => Ok(ReportStatus::Resolved),
        "rejected" => Ok(ReportStatus::Rejected),
        _ => Err(RepositoryError::Serialization(format!(
            "invalid report status: {value}"
        ))),
    }
}

fn parse_uuid(value: &str) -> Result<Uuid, RepositoryError> {
    Uuid::parse_str(value).map_err(|error| RepositoryError::Serialization(error.to_string()))
}

fn millis(value: DateTime<Utc>) -> i64 {
    value.timestamp_millis()
}

fn from_millis(value: i64) -> Result<DateTime<Utc>, RepositoryError> {
    Utc.timestamp_millis_opt(value)
        .single()
        .ok_or_else(|| RepositoryError::Serialization("invalid timestamp milliseconds".to_string()))
}

fn parse_time(value: &str) -> Result<DateTime<Utc>, RepositoryError> {
    DateTime::parse_from_rfc3339(value)
        .map(|time| time.with_timezone(&Utc))
        .or_else(|_| {
            // PostgreSQL TIMESTAMPTZ::text uses a space separator and can
            // abbreviate a zero offset as `+00`.
            DateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f%#z")
                .map(|time| time.with_timezone(&Utc))
        })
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

fn bounded(value: &str, maximum: usize) -> String {
    value.chars().take(maximum).collect()
}
