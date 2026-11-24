//! Database audit backend on `mp_audit.audit_log` (ADR-0002: the upstream `audit_logs` table is not built).
//!
//! Column mapping of the legacy [`AuditLog`] (f2 task 6.15; f4 adds field validation and scrubbing on top):
//!
//! | `AuditLog` | `mp_audit.audit_log` |
//! |---|---|
//! | `tenant_id` | `tenant_id` |
//! | — | `surface = 'console'`, `actor_kind = 'user'` |
//! | `user_id` | `actor_id` (decimal text) |
//! | `action` | `action` |
//! | `resource_type`, `resource_id` | `resource_ref = '<type>:<id>'` (or `<type>`) |
//! | `ip_address` | `ip` (inet; dropped when not an IP address) |
//! | `user_agent` | `ua` |
//! | `id`, `platform_id`, `resource_type`, `resource_id`, `success`, `details`, `error_message` | `after` (jsonb) |
//! | `created_at` | `created_at` (partition key) |

use super::mirror::{self, AuditMirrorTarget};
use crate::audit::{AuditAction, AuditLog, AuditLogError, AuditLogQuery, AuditLogger};
use crate::db::DbPool;
use crate::repository::{diesel_impl::TenantTx, RepositoryError};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::pg::Pg;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Jsonb, Nullable, Text, Timestamptz, Uuid as SqlUuid};
use tokio::task;

/// `surface` written for legacy console audit rows.
const LEGACY_SURFACE: &str = "console";
/// `actor_kind` written for legacy audit rows (always a console user id).
const LEGACY_ACTOR_KIND: &str = "user";

const INSERT_SQL: &str = "INSERT INTO mp_audit.audit_log \
    (id, tenant_id, surface, actor_kind, actor_id, action, resource_ref, after, ip, ua, created_at) \
    VALUES (COALESCE($1, nextval('mp_audit.audit_log_id_seq')), $2, $3, $4, $5, $6, $7, $8, $9::inet, $10, $11)";

/// `resource_ref` of a legacy log.
fn resource_ref(log: &AuditLog) -> String {
    match &log.resource_id {
        Some(id) => format!("{}:{}", log.resource_type, id),
        None => log.resource_type.clone(),
    }
}

/// Legacy fields kept in `after` so [`DatabaseAuditLogger::query`] can rebuild the [`AuditLog`].
fn legacy_after(log: &AuditLog) -> serde_json::Value {
    serde_json::json!({
        "log_id": log.id,
        "platform_id": log.platform_id,
        "resource_type": log.resource_type,
        "resource_id": log.resource_id,
        "success": log.success,
        "details": log.details,
        "error_message": log.error_message,
    })
}

/// Only a parseable IP address reaches the inet column; anything else is dropped.
fn inet_text(ip: Option<&str>) -> Option<String> {
    ip.map(str::trim)
        .filter(|v| v.parse::<std::net::IpAddr>().is_ok())
        .map(str::to_owned)
}

fn action_from_str(s: &str) -> AuditAction {
    match s {
        "login" => AuditAction::Login,
        "logout" => AuditAction::Logout,
        "register" => AuditAction::Register,
        "create" => AuditAction::Create,
        "read" => AuditAction::Read,
        "update" => AuditAction::Update,
        "delete" => AuditAction::Delete,
        "permission_change" => AuditAction::PermissionChange,
        "config_change" => AuditAction::ConfigChange,
        "export" => AuditAction::Export,
        "import" => AuditAction::Import,
        "api_call" => AuditAction::ApiCall,
        _ => AuditAction::Other,
    }
}

/// Appends a legacy event and its optional durable job within a tenant-scoped transaction.
fn insert_one(
    conn: &mut PgConnection,
    log: &AuditLog,
    target: Option<AuditMirrorTarget>,
) -> Result<(), RepositoryError> {
    TenantTx::run(conn, log.tenant_id, |conn| {
        let audit_id = target.map(|_| mirror::reserve_id(conn)).transpose()?;
        diesel::sql_query(INSERT_SQL)
            .bind::<Nullable<BigInt>, _>(audit_id)
            .bind::<SqlUuid, _>(log.tenant_id)
            .bind::<Text, _>(LEGACY_SURFACE)
            .bind::<Text, _>(LEGACY_ACTOR_KIND)
            .bind::<Text, _>(log.user_id.to_string())
            .bind::<Text, _>(log.action.as_str())
            .bind::<Text, _>(resource_ref(log))
            .bind::<Jsonb, _>(legacy_after(log))
            .bind::<Nullable<Text>, _>(inet_text(log.ip_address.as_deref()))
            .bind::<Nullable<Text>, _>(log.user_agent.as_deref())
            .bind::<Timestamptz, _>(log.created_at)
            .execute(conn)?;
        if let Some((target, id)) = target.zip(audit_id) {
            mirror::enqueue(conn, log.tenant_id, id, log.created_at, target)?;
        }
        Ok(())
    })
}

/// Applies the requested tenant context on a pooled reader and resets it at transaction end.
fn scoped_read<T>(
    conn: &mut PgConnection,
    tenant: Option<uuid::Uuid>,
    fetch: impl FnOnce(&mut PgConnection) -> QueryResult<T>,
) -> Result<T, AuditLogError> {
    let result = match tenant {
        Some(tenant) => TenantTx::run_with(conn, tenant, fetch),
        None => fetch(conn),
    };
    result.map_err(|e| AuditLogError::Query(e.to_string()))
}
/// One bind value of the dynamic WHERE clause.
enum Bind {
    Uuid(uuid::Uuid),
    Text(String),
    Bool(bool),
    Ts(DateTime<Utc>),
}

/// WHERE clause and its binds for an [`AuditLogQuery`] (placeholders `$1…`).
fn where_clause(q: &AuditLogQuery) -> (String, Vec<Bind>) {
    let mut clauses: Vec<String> = Vec::new();
    let mut binds: Vec<Bind> = Vec::new();
    let mut push = |sql: &str, b: Bind| {
        binds.push(b);
        clauses.push(sql.replace('?', &format!("${}", binds.len())));
    };
    if let Some(t) = q.tenant_id {
        push("tenant_id = ?", Bind::Uuid(t));
    }
    if let Some(p) = &q.platform_id {
        push("after->>'platform_id' = ?", Bind::Text(p.clone()));
    }
    if let Some(u) = q.user_id {
        push("actor_id = ?", Bind::Text(u.to_string()));
    }
    if let Some(a) = &q.action {
        push("action = ?", Bind::Text(a.as_str().to_string()));
    }
    if let Some(rt) = &q.resource_type {
        push("after->>'resource_type' = ?", Bind::Text(rt.clone()));
    }
    if let Some(rid) = &q.resource_id {
        push("after->>'resource_id' = ?", Bind::Text(rid.clone()));
    }
    if let Some(s) = q.success {
        push("(after->>'success')::boolean = ?", Bind::Bool(s));
    }
    if let Some(start) = q.start_time {
        push("created_at >= ?", Bind::Ts(start));
    }
    if let Some(end) = q.end_time {
        push("created_at <= ?", Bind::Ts(end));
    }
    let sql = if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    };
    (sql, binds)
}

fn bind_all<'a>(
    mut query: diesel::query_builder::BoxedSqlQuery<'a, Pg, diesel::query_builder::SqlQuery>,
    binds: Vec<Bind>,
) -> diesel::query_builder::BoxedSqlQuery<'a, Pg, diesel::query_builder::SqlQuery> {
    for b in binds {
        query = match b {
            Bind::Uuid(v) => query.bind::<SqlUuid, _>(v),
            Bind::Text(v) => query.bind::<Text, _>(v),
            Bind::Bool(v) => query.bind::<Bool, _>(v),
            Bind::Ts(v) => query.bind::<Timestamptz, _>(v),
        };
    }
    query
}

#[derive(QueryableByName)]
struct AuditLogRow {
    #[diesel(sql_type = SqlUuid)]
    tenant_id: uuid::Uuid,
    #[diesel(sql_type = Text)]
    actor_id: String,
    #[diesel(sql_type = Text)]
    action: String,
    #[diesel(sql_type = Text)]
    resource_ref: String,
    #[diesel(sql_type = Nullable<Jsonb>)]
    after: Option<serde_json::Value>,
    #[diesel(sql_type = Nullable<Text>)]
    ip: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    ua: Option<String>,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
}

impl AuditLogRow {
    /// Rebuilds the legacy [`AuditLog`]; rows written by other writers fall back to `resource_ref`.
    fn into_log(self) -> AuditLog {
        let after = self.after.unwrap_or(serde_json::Value::Null);
        let text = |k: &str| after.get(k).and_then(|v| v.as_str()).map(str::to_owned);
        let (ref_type, ref_id) = match self.resource_ref.split_once(':') {
            Some((t, i)) => (t.to_string(), Some(i.to_string())),
            None => (self.resource_ref.clone(), None),
        };
        AuditLog {
            id: text("log_id")
                .and_then(|v| uuid::Uuid::parse_str(&v).ok())
                .unwrap_or_else(uuid::Uuid::nil),
            tenant_id: self.tenant_id,
            platform_id: text("platform_id"),
            user_id: self.actor_id.parse().unwrap_or(0),
            action: action_from_str(&self.action),
            resource_type: text("resource_type").unwrap_or(ref_type),
            resource_id: text("resource_id").or(ref_id),
            success: after
                .get("success")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            ip_address: self.ip,
            user_agent: self.ua,
            details: after.get("details").filter(|v| !v.is_null()).cloned(),
            error_message: text("error_message"),
            created_at: self.created_at,
        }
    }
}

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

/// Effective append permissions of the pooled connection without doing an insert.
#[derive(QueryableByName)]
struct AuditWritable {
    #[diesel(sql_type = Bool)]
    writable: bool,
}

pub struct DatabaseAuditLogger {
    pool: DbPool,
    mirror: Option<AuditMirrorTarget>,
}

impl DatabaseAuditLogger {
    pub fn new(pool: DbPool) -> Self {
        Self { pool, mirror: None }
    }

    /// Uses PostgreSQL as the authority and queues an optional secondary projection.
    pub(super) fn with_mirror(pool: DbPool, mirror: Option<AuditMirrorTarget>) -> Self {
        Self { pool, mirror }
    }

    /// Runs `f` on a pooled connection off the async runtime.
    async fn blocking<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut PgConnection) -> Result<T, AuditLogError> + Send + 'static,
    ) -> Result<T, AuditLogError> {
        let pool = self.pool.clone();
        task::spawn_blocking(move || {
            let mut conn = pool
                .get()
                .map_err(|e| AuditLogError::Connection(e.to_string()))?;
            f(&mut conn)
        })
        .await
        .map_err(|e| AuditLogError::Write(format!("Task execution failed: {}", e)))?
    }
}

#[async_trait]
impl AuditLogger for DatabaseAuditLogger {
    /// Checks access to the table and the ability to use its default ID sequence.
    async fn health_check(&self) -> Result<(), AuditLogError> {
        self.blocking(|conn| {
            diesel::sql_query("SELECT 1 FROM mp_audit.audit_log LIMIT 1")
                .execute(conn)
                .map_err(|e| AuditLogError::Connection(format!("audit_log health check: {e}")))?;
            let check: AuditWritable = diesel::sql_query(
                "SELECT has_table_privilege('mp_audit.audit_log', 'INSERT')
                    AND COALESCE(has_sequence_privilege(
                        pg_get_serial_sequence('mp_audit.audit_log', 'id'), 'USAGE, UPDATE'
                    ), false)
                    AND current_setting('transaction_read_only') = 'off' AS writable",
            )
            .get_result(conn)
            .map_err(|e| AuditLogError::Connection(format!("audit_log append check: {e}")))?;
            tracing::debug!(writable = check.writable, "database audit health checked");
            if check.writable {
                Ok(())
            } else {
                Err(AuditLogError::Connection(
                    "audit_log is not writable".into(),
                ))
            }
        })
        .await
    }

    async fn write(&self, log: &AuditLog) -> Result<(), AuditLogError> {
        let log = log.redacted();
        let target = self.mirror;
        tracing::debug!(tenant_id = %log.tenant_id, action = log.action.as_str(), "audit write");
        self.blocking(move |conn| {
            insert_one(conn, &log, target).map_err(|e| AuditLogError::Write(e.to_string()))
        })
        .await
    }

    async fn write_batch(&self, logs: &[AuditLog]) -> Result<(), AuditLogError> {
        let logs: Vec<_> = logs.iter().map(AuditLog::redacted).collect();
        let target = self.mirror;
        self.blocking(move |conn| {
            conn.transaction::<_, RepositoryError, _>(|conn| {
                for log in &logs {
                    insert_one(conn, log, target)?;
                }
                Ok(())
            })
            .map_err(|e| AuditLogError::Write(e.to_string()))
        })
        .await
    }

    async fn query(&self, query: &AuditLogQuery) -> Result<Vec<AuditLog>, AuditLogError> {
        let q = query.clone();
        self.blocking(move |conn| {
            let (where_sql, binds) = where_clause(&q);
            let mut sql = format!(
                "SELECT tenant_id, actor_id, action, resource_ref, after, host(ip) AS ip, ua, created_at \
                 FROM mp_audit.audit_log{where_sql} ORDER BY created_at DESC"
            );
            if let Some(page_size) = q.page_size {
                let page = q.page.unwrap_or(1).max(1);
                let limit = i64::from(page_size);
                sql.push_str(&format!(
                    " LIMIT {limit} OFFSET {}",
                    i64::from(page - 1) * limit
                ));
            }
            let rows: Vec<AuditLogRow> = scoped_read(conn, q.tenant_id, |conn| {
                bind_all(diesel::sql_query(sql).into_boxed(), binds).load(conn)
            })?;
            Ok(rows.into_iter().map(AuditLogRow::into_log).collect())
        })
        .await
    }

    async fn count(&self, query: &AuditLogQuery) -> Result<u64, AuditLogError> {
        let q = query.clone();
        self.blocking(move |conn| {
            let (where_sql, binds) = where_clause(&q);
            let sql = format!("SELECT count(*) AS n FROM mp_audit.audit_log{where_sql}");
            let row: CountRow = scoped_read(conn, q.tenant_id, |conn| {
                bind_all(diesel::sql_query(sql).into_boxed(), binds).get_result(conn)
            })?;
            Ok(row.n.max(0) as u64)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> AuditLog {
        AuditLog::new(
            uuid::Uuid::from_u128(1),
            42,
            AuditAction::Update,
            "menu".into(),
            Some("7".into()),
        )
    }

    #[test]
    fn resource_ref_joins_type_and_id() {
        assert_eq!(resource_ref(&sample()), "menu:7");
        let mut log = sample();
        log.resource_id = None;
        assert_eq!(resource_ref(&log), "menu");
    }

    #[test]
    fn inet_text_keeps_only_ip_addresses() {
        assert_eq!(inet_text(Some("10.0.0.1")).as_deref(), Some("10.0.0.1"));
        assert_eq!(inet_text(Some("::1")).as_deref(), Some("::1"));
        assert_eq!(inet_text(Some("unknown")), None);
        assert_eq!(inet_text(None), None);
    }

    #[test]
    fn where_clause_numbers_placeholders_in_order() {
        let q = AuditLogQuery {
            tenant_id: Some(uuid::Uuid::nil()),
            user_id: Some(42),
            success: Some(false),
            ..Default::default()
        };
        let (sql, binds) = where_clause(&q);
        assert_eq!(
            sql,
            " WHERE tenant_id = $1 AND actor_id = $2 AND (after->>'success')::boolean = $3"
        );
        assert_eq!(binds.len(), 3);
    }

    #[test]
    fn row_round_trips_legacy_fields() {
        let log = sample().with_platform_id(Some("p1".into()));
        let row = AuditLogRow {
            tenant_id: log.tenant_id,
            actor_id: "42".into(),
            action: "update".into(),
            resource_ref: resource_ref(&log),
            after: Some(legacy_after(&log)),
            ip: None,
            ua: None,
            created_at: log.created_at,
        };
        let back = row.into_log();
        assert_eq!(back.id, log.id);
        assert_eq!(back.user_id, 42);
        assert_eq!(back.platform_id.as_deref(), Some("p1"));
        assert_eq!(back.resource_id.as_deref(), Some("7"));
        assert!(matches!(back.action, AuditAction::Update));
    }
}
