//! PostgreSQL persistence for the Updates dead-letter queue.

use std::sync::Arc;

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::r2d2::{ConnectionManager, Pool, PooledConnection};
use diesel::sql_types::{Array, BigInt, Bool, Nullable, Text};

use super::dead_letter_store::{
    DeadLetterRecord, DeadLetterReplayLease, DeadLetterReplayOutcome, DeadLetterStatus,
    DeadLetterStore,
};
use crate::tenancy;
use crate::updates::types::{decode_event_msgpack, encode_event_msgpack, UpdatesStorageError};

type PgPool = Pool<ConnectionManager<PgConnection>>;
type PgPooledConn = PooledConnection<ConnectionManager<PgConnection>>;

/// PostgreSQL persistence for Updates dead-letter records.
#[derive(Debug)]
pub struct SqlDeadLetterStore {
    pool: PgPool,
}

#[derive(QueryableByName)]
struct DeadLetterRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    event_payload: String,
    #[diesel(sql_type = BigInt)]
    retry_count: i64,
    #[diesel(sql_type = Text)]
    reason: String,
    #[diesel(sql_type = BigInt)]
    created_at: i64,
    #[diesel(sql_type = Text)]
    status: String,
    #[diesel(sql_type = BigInt)]
    attempt_count: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    last_attempt_at: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    next_retry_at: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    resolved_at: Option<i64>,
    #[diesel(sql_type = Nullable<Text>)]
    last_error: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    claim_status: Option<String>,
    #[diesel(sql_type = Bool)]
    watermark_may_have_advanced: bool,
    #[diesel(sql_type = Bool)]
    delivery_seq_may_have_advanced: bool,
    #[diesel(sql_type = Nullable<Text>)]
    replayed_from_event_id: Option<String>,
}

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

impl SqlDeadLetterStore {
    /// Opens the dead-letter store on the table installed by IM migrations.
    pub fn new(pool: PgPool) -> Result<Self, UpdatesStorageError> {
        let store = Self { pool };
        diesel::sql_query(format!(
            "SELECT {}, app_id, tenant_id FROM ab_im.updates_dead_letters LIMIT 0",
            Self::selected_columns_sql()
        ))
        .execute(&mut store.connection()?)
        .map_err(|error| {
            UpdatesStorageError::QueryFailed(format!("check IM dead-letter migration: {error}"))
        })?;
        Ok(store)
    }

    /// Borrows a connection from the IM database pool.
    fn connection(&self) -> Result<PgPooledConn, UpdatesStorageError> {
        self.pool.get().map_err(|error| {
            UpdatesStorageError::Unavailable(format!("dlq sql connection failed: {error}"))
        })
    }

    /// Grants the replay worker access across tenant partitions for one transaction.
    fn with_replay_connection<T>(
        &self,
        operation: &str,
        query: impl FnOnce(&mut PgConnection) -> QueryResult<T>,
    ) -> Result<T, UpdatesStorageError> {
        let mut conn = self.connection()?;
        conn.transaction(|conn| {
            tenancy::enter_im_worker_role(conn)?;
            query(conn)
        })
        .map_err(|error| UpdatesStorageError::QueryFailed(format!("{operation}: {error}")))
    }

    /// Keeps the projection in sync with the dead-letter row decoder.
    fn selected_columns_sql() -> &'static str {
        "id, event_payload, retry_count, reason, created_at, status, attempt_count, \
         last_attempt_at, next_retry_at, resolved_at, last_error, claim_status, \
         watermark_may_have_advanced, delivery_seq_may_have_advanced, replayed_from_event_id"
    }

    /// Decodes a persisted payload and replay state.
    fn decode_record(row: DeadLetterRow) -> Result<DeadLetterRecord, UpdatesStorageError> {
        let payload = BASE64_STANDARD.decode(row.event_payload).map_err(|e| {
            UpdatesStorageError::Codec(format!("dlq payload base64 decode failed: {e}"))
        })?;
        let event = decode_event_msgpack(&payload)?;
        Ok(DeadLetterRecord {
            id: row.id,
            event,
            retry_count: row.retry_count.max(0) as usize,
            reason: row.reason,
            created_at: row.created_at,
            status: Self::decode_status(&row.status),
            attempt_count: row.attempt_count.max(0).min(u32::MAX as i64) as u32,
            last_attempt_at: row.last_attempt_at,
            next_retry_at: row.next_retry_at,
            resolved_at: row.resolved_at,
            last_error: row.last_error,
            claim_status: row.claim_status,
            watermark_may_have_advanced: row.watermark_may_have_advanced,
            delivery_seq_may_have_advanced: row.delivery_seq_may_have_advanced,
            replayed_from_event_id: row.replayed_from_event_id,
        })
    }

    /// Encodes the lifecycle state used in PostgreSQL.
    fn encode_status(status: DeadLetterStatus) -> &'static str {
        match status {
            DeadLetterStatus::Pending => "pending",
            DeadLetterStatus::Retrying => "retrying",
            DeadLetterStatus::Resolved => "resolved",
            DeadLetterStatus::Terminal => "terminal",
        }
    }

    /// Decodes the stored lifecycle state.
    fn decode_status(status: &str) -> DeadLetterStatus {
        match status {
            "retrying" => DeadLetterStatus::Retrying,
            "resolved" => DeadLetterStatus::Resolved,
            "terminal" => DeadLetterStatus::Terminal,
            _ => DeadLetterStatus::Pending,
        }
    }

    /// Reports an update that could not find the requested record.
    fn ensure_updated(changed: usize, id: &str) -> Result<(), UpdatesStorageError> {
        if changed == 0 {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "dead letter record not found: {id}"
            )));
        }
        Ok(())
    }

    /// Reads eligible records in deadline order under the replay role.
    fn list_due_records(
        &self,
        statuses: &[&str],
        now: i64,
        limit: usize,
    ) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError> {
        let rows: Vec<DeadLetterRow> =
            self.with_replay_connection("list due dead letters failed", |conn| {
                diesel::sql_query(format!(
                    "SELECT {} FROM ab_im.updates_dead_letters
                     WHERE status = ANY($1) AND next_retry_at <= $2
                     ORDER BY next_retry_at, created_at, id LIMIT $3",
                    Self::selected_columns_sql()
                ))
                .bind::<Array<Text>, _>(statuses)
                .bind::<BigInt, _>(now)
                .bind::<BigInt, _>(limit.max(1) as i64)
                .load(conn)
            })?;
        rows.into_iter().map(Self::decode_record).collect()
    }
}

impl DeadLetterStore for SqlDeadLetterStore {
    fn save(&self, record: DeadLetterRecord) -> Result<(), UpdatesStorageError> {
        let payload = encode_event_msgpack(&record.event)?;
        let payload_b64 = BASE64_STANDARD.encode(payload);
        let mut conn = self.connection()?;

        let app_id = record.event.app_id();
        tenancy::run_for_app(&mut conn, app_id, |_| diesel::result::Error::NotFound, |conn, _| {
            diesel::sql_query(
                "INSERT INTO ab_im.updates_dead_letters \
                 (id, event_payload, retry_count, reason, created_at, status, attempt_count, \
                  last_attempt_at, next_retry_at, resolved_at, last_error, claim_status, \
                  watermark_may_have_advanced, delivery_seq_may_have_advanced, replayed_from_event_id, app_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16) \
                 ON CONFLICT (id) DO UPDATE SET \
                     event_payload = EXCLUDED.event_payload, \
                     retry_count = EXCLUDED.retry_count, \
                     reason = EXCLUDED.reason, \
                     created_at = EXCLUDED.created_at, \
                     status = EXCLUDED.status, \
                     attempt_count = EXCLUDED.attempt_count, \
                     last_attempt_at = EXCLUDED.last_attempt_at, \
                     next_retry_at = EXCLUDED.next_retry_at, \
                     resolved_at = EXCLUDED.resolved_at, \
                     last_error = EXCLUDED.last_error, \
                     claim_status = EXCLUDED.claim_status, \
                     watermark_may_have_advanced = EXCLUDED.watermark_may_have_advanced, \
                     delivery_seq_may_have_advanced = EXCLUDED.delivery_seq_may_have_advanced, \
                     replayed_from_event_id = EXCLUDED.replayed_from_event_id",
            )
            .bind::<Text, _>(&record.id)
            .bind::<Text, _>(&payload_b64)
            .bind::<BigInt, _>(record.retry_count as i64)
            .bind::<Text, _>(&record.reason)
            .bind::<BigInt, _>(record.created_at)
            .bind::<Text, _>(Self::encode_status(record.status))
            .bind::<BigInt, _>(record.attempt_count as i64)
            .bind::<Nullable<BigInt>, _>(record.last_attempt_at)
            .bind::<Nullable<BigInt>, _>(record.next_retry_at)
            .bind::<Nullable<BigInt>, _>(record.resolved_at)
            .bind::<Nullable<Text>, _>(record.last_error.as_deref())
            .bind::<Nullable<Text>, _>(record.claim_status.as_deref())
            .bind::<Bool, _>(record.watermark_may_have_advanced)
            .bind::<Bool, _>(record.delivery_seq_may_have_advanced)
            .bind::<Nullable<Text>, _>(record.replayed_from_event_id.as_deref())
            // S4-C12: app binding of the dead letter; ab_im.derive_tenant_id() derives tenant_id from it.
            .bind::<BigInt, _>(app_id)
            .execute(conn)
        })
        .map_err(|error| {
            UpdatesStorageError::QueryFailed(format!("insert dead letter for app {app_id}: {error}"))
        })?;

        Ok(())
    }

    fn list(&self, limit: usize) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError> {
        let mut conn = self.connection()?;

        let rows: Vec<DeadLetterRow> = diesel::sql_query(format!(
            "SELECT {} FROM ab_im.updates_dead_letters ORDER BY created_at DESC LIMIT $1",
            Self::selected_columns_sql()
        ))
        .bind::<BigInt, _>(limit.max(1) as i64)
        .load(&mut conn)
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("list dead letters failed: {e}")))?;

        rows.into_iter().map(Self::decode_record).collect()
    }

    fn take(&self, id: &str) -> Result<Option<DeadLetterRecord>, UpdatesStorageError> {
        let mut conn = self.connection()?;

        let rows: Vec<DeadLetterRow> = diesel::sql_query(format!(
            "SELECT {} FROM ab_im.updates_dead_letters WHERE id = $1 LIMIT 1",
            Self::selected_columns_sql()
        ))
        .bind::<Text, _>(id)
        .load(&mut conn)
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("query dead letter failed: {e}")))?;

        let record = rows
            .into_iter()
            .next()
            .map(Self::decode_record)
            .transpose()?;
        if record.is_none() {
            return Ok(None);
        }

        diesel::sql_query("DELETE FROM ab_im.updates_dead_letters WHERE id = $1")
            .bind::<Text, _>(id)
            .execute(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("delete dead letter failed: {e}"))
            })?;

        Ok(record)
    }

    fn purge_older_than(&self, unix_ts: i64) -> Result<usize, UpdatesStorageError> {
        let mut conn = self.connection()?;

        let deleted =
            diesel::sql_query("DELETE FROM ab_im.updates_dead_letters WHERE created_at < $1")
                .bind::<BigInt, _>(unix_ts)
                .execute(&mut conn)
                .map_err(|e| {
                    UpdatesStorageError::QueryFailed(format!("purge dead letters failed: {e}"))
                })?;

        Ok(deleted)
    }

    fn len(&self) -> Result<usize, UpdatesStorageError> {
        let mut conn = self.connection()?;

        let rows: Vec<CountRow> =
            diesel::sql_query("SELECT COUNT(*) AS count FROM ab_im.updates_dead_letters")
                .load(&mut conn)
                .map_err(|e| {
                    UpdatesStorageError::QueryFailed(format!("count dead letters failed: {e}"))
                })?;

        Ok(rows.first().map(|r| r.count.max(0) as usize).unwrap_or(0))
    }

    fn list_due(
        &self,
        now_unix_seconds: i64,
        limit: usize,
    ) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError> {
        self.list_due_records(&["pending"], now_unix_seconds, limit)
    }

    fn list_replay_due(
        &self,
        now: i64,
        limit: usize,
    ) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError> {
        self.list_due_records(&["pending", "retrying"], now, limit)
    }

    fn claim_replay(
        &self,
        candidate: &DeadLetterRecord,
        now: i64,
        expires_at: i64,
    ) -> Result<Option<DeadLetterReplayLease>, UpdatesStorageError> {
        let Some(lease) = DeadLetterReplayLease::from_candidate(candidate, now, expires_at) else {
            return Ok(None);
        };
        let changed = self.with_replay_connection("claim dead letter for replay", |conn| {
            diesel::sql_query(
                "UPDATE ab_im.updates_dead_letters
                 SET status = 'retrying', attempt_count = $1, retry_count = $1,
                     last_attempt_at = $2, next_retry_at = $3
                 WHERE id = $4 AND app_id = $5 AND created_at = $6
                   AND status = $7 AND attempt_count = $8 AND next_retry_at = $9",
            )
            .bind::<BigInt, _>(i64::from(lease.attempt_count))
            .bind::<BigInt, _>(now)
            .bind::<BigInt, _>(lease.expires_at)
            .bind::<Text, _>(&lease.id)
            .bind::<BigInt, _>(lease.app_id)
            .bind::<BigInt, _>(lease.created_at)
            .bind::<Text, _>(Self::encode_status(candidate.status))
            .bind::<BigInt, _>(i64::from(candidate.attempt_count))
            .bind::<Nullable<BigInt>, _>(candidate.next_retry_at)
            .execute(conn)
        })?;
        Ok((changed == 1).then_some(lease))
    }

    fn finish_replay(
        &self,
        lease: &DeadLetterReplayLease,
        outcome: DeadLetterReplayOutcome<'_>,
    ) -> Result<bool, UpdatesStorageError> {
        let (status, resolved_at, retry_at, last_error, attempt_count) = outcome.transition(lease);
        let changed = self.with_replay_connection("finish dead letter replay", |conn| {
            diesel::sql_query(
                "UPDATE ab_im.updates_dead_letters
                 SET status = $1, resolved_at = $2, next_retry_at = $3,
                     last_error = COALESCE($4, last_error), attempt_count = $5, retry_count = $5
                 WHERE id = $6 AND app_id = $7 AND created_at = $8
                   AND status = 'retrying' AND attempt_count = $9 AND next_retry_at = $10",
            )
            .bind::<Text, _>(Self::encode_status(status))
            .bind::<Nullable<BigInt>, _>(resolved_at)
            .bind::<Nullable<BigInt>, _>(retry_at)
            .bind::<Nullable<Text>, _>(last_error)
            .bind::<BigInt, _>(i64::from(attempt_count))
            .bind::<Text, _>(&lease.id)
            .bind::<BigInt, _>(lease.app_id)
            .bind::<BigInt, _>(lease.created_at)
            .bind::<BigInt, _>(i64::from(lease.attempt_count))
            .bind::<BigInt, _>(lease.expires_at)
            .execute(conn)
        })?;
        Ok(changed == 1)
    }

    fn mark_retrying(
        &self,
        id: &str,
        attempt: u32,
        next_retry_at: i64,
    ) -> Result<(), UpdatesStorageError> {
        let changed = self.with_replay_connection("mark dead letter retrying failed", |conn| {
            diesel::sql_query(
                "UPDATE ab_im.updates_dead_letters \
             SET status = $1, attempt_count = $2, retry_count = $3, \
                 last_attempt_at = $4, next_retry_at = $5 \
             WHERE id = $6",
            )
            .bind::<Text, _>(Self::encode_status(DeadLetterStatus::Retrying))
            .bind::<BigInt, _>(attempt as i64)
            .bind::<BigInt, _>(attempt as i64)
            .bind::<BigInt, _>(next_retry_at)
            .bind::<BigInt, _>(next_retry_at)
            .bind::<Text, _>(id)
            .execute(conn)
        })?;

        Self::ensure_updated(changed, id)
    }

    fn mark_resolved(&self, id: &str, resolved_at: i64) -> Result<(), UpdatesStorageError> {
        let changed = self.with_replay_connection("mark dead letter resolved failed", |conn| {
            diesel::sql_query(
                "UPDATE ab_im.updates_dead_letters \
             SET status = $1, resolved_at = $2, next_retry_at = NULL \
             WHERE id = $3",
            )
            .bind::<Text, _>(Self::encode_status(DeadLetterStatus::Resolved))
            .bind::<BigInt, _>(resolved_at)
            .bind::<Text, _>(id)
            .execute(conn)
        })?;

        Self::ensure_updated(changed, id)
    }

    fn mark_terminal(&self, id: &str, reason: &str) -> Result<(), UpdatesStorageError> {
        let changed = self.with_replay_connection("mark dead letter terminal failed", |conn| {
            diesel::sql_query(
                "UPDATE ab_im.updates_dead_letters \
             SET status = $1, next_retry_at = NULL, last_error = $2 \
             WHERE id = $3",
            )
            .bind::<Text, _>(Self::encode_status(DeadLetterStatus::Terminal))
            .bind::<Text, _>(reason)
            .bind::<Text, _>(id)
            .execute(conn)
        })?;

        Self::ensure_updated(changed, id)
    }

    fn append_attempt(
        &self,
        id: &str,
        last_error: &str,
        next_retry_at: Option<i64>,
    ) -> Result<(), UpdatesStorageError> {
        let changed = self.with_replay_connection("append dead letter attempt failed", |conn| {
            diesel::sql_query(
                "UPDATE ab_im.updates_dead_letters \
             SET status = $1, attempt_count = attempt_count + 1, retry_count = retry_count + 1, \
                 last_attempt_at = $2, next_retry_at = $3, last_error = $4 \
             WHERE id = $5",
            )
            .bind::<Text, _>(Self::encode_status(DeadLetterStatus::Pending))
            .bind::<Nullable<BigInt>, _>(next_retry_at)
            .bind::<Nullable<BigInt>, _>(next_retry_at)
            .bind::<Text, _>(last_error)
            .bind::<Text, _>(id)
            .execute(conn)
        })?;

        Self::ensure_updated(changed, id)
    }
}

/// Builds a PostgreSQL dead-letter store for an Updates consumer or replay worker.
pub fn new_sql_store(pool: PgPool) -> Result<Arc<dyn DeadLetterStore>, UpdatesStorageError> {
    let store = SqlDeadLetterStore::new(pool)?;
    Ok(Arc::new(store))
}
