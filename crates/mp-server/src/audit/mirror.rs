//! Durable mirror intents in the platform's existing asynchronous job table.

use crate::repository::RepositoryError;
use chrono::{DateTime, Utc};
use diesel::pg::PgConnection;
use diesel::sql_types::{BigInt, Text, Timestamptz, Uuid as SqlUuid};
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use uuid::Uuid;

/// Optional asynchronous destination for a committed audit row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditMirrorTarget {
    File,
    Quickwit,
}

impl AuditMirrorTarget {
    /// Canonical backend label shared by configuration and durable jobs.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Quickwit => "quickwit",
        }
    }
}

/// Reserves the identity of an audit row without requiring SELECT on the audit table.
pub(super) fn reserve_id(conn: &mut PgConnection) -> Result<i64, RepositoryError> {
    #[derive(QueryableByName)]
    struct AuditId {
        #[diesel(sql_type = BigInt)]
        id: i64,
    }

    let row: AuditId =
        sql_query("SELECT nextval('mp_audit.audit_log_id_seq') AS id").get_result(conn)?;
    Ok(row.id)
}

/// Records the queued pointer on the same connection that appended the audit row.
pub(super) fn enqueue(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    audit_id: i64,
    created_at: DateTime<Utc>,
    target: AuditMirrorTarget,
) -> Result<(), RepositoryError> {
    let backend = target.as_str();
    sql_query("SELECT mp_audit.enqueue_mirror($1, $2, $3, $4)")
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<BigInt, _>(audit_id)
        .bind::<Timestamptz, _>(created_at)
        .bind::<Text, _>(backend)
        .execute(conn)?;
    tracing::debug!(target: "audit.mirror", %tenant_id, audit_id, backend, "queued transactional audit mirror");
    Ok(())
}
