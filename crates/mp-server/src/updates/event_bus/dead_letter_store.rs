//! Dead letter queue persistence store for updates event bus.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};

use crate::updates::types::{
    decode_event_msgpack, encode_event_msgpack, UpdatesEvent, UpdatesStorageError,
};

/// Dead-letter replay lifecycle status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadLetterStatus {
    Pending,
    Retrying,
    Resolved,
    Terminal,
}

/// Persistent dead-letter record.
#[derive(Debug, Clone)]
pub struct DeadLetterRecord {
    pub id: String,
    pub event: UpdatesEvent,
    pub retry_count: usize,
    pub reason: String,
    pub created_at: i64,
    pub status: DeadLetterStatus,
    pub attempt_count: u32,
    pub last_attempt_at: Option<i64>,
    pub next_retry_at: Option<i64>,
    pub resolved_at: Option<i64>,
    pub last_error: Option<String>,
    pub claim_status: Option<String>,
    pub watermark_may_have_advanced: bool,
    pub delivery_seq_may_have_advanced: bool,
    pub replayed_from_event_id: Option<String>,
}

impl DeadLetterRecord {
    pub fn pending(
        id: String,
        event: UpdatesEvent,
        retry_count: usize,
        reason: String,
        created_at: i64,
    ) -> Self {
        let attempt_count = retry_count.min(u32::MAX as usize) as u32;
        Self {
            id,
            event,
            retry_count,
            reason: reason.clone(),
            created_at,
            status: DeadLetterStatus::Pending,
            attempt_count,
            last_attempt_at: None,
            next_retry_at: Some(created_at),
            resolved_at: None,
            last_error: Some(reason),
            claim_status: None,
            watermark_may_have_advanced: false,
            delivery_seq_may_have_advanced: false,
            replayed_from_event_id: None,
        }
    }
}

/// DLQ storage trait.
pub trait DeadLetterStore: Send + Sync {
    fn save(&self, record: DeadLetterRecord) -> Result<(), UpdatesStorageError>;
    fn list(&self, limit: usize) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError>;
    fn take(&self, id: &str) -> Result<Option<DeadLetterRecord>, UpdatesStorageError>;
    fn purge_older_than(&self, unix_ts: i64) -> Result<usize, UpdatesStorageError>;
    fn len(&self) -> Result<usize, UpdatesStorageError>;
    fn is_empty(&self) -> Result<bool, UpdatesStorageError> {
        Ok(self.len()? == 0)
    }
    fn list_due(
        &self,
        _now_unix_seconds: i64,
        _limit: usize,
    ) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "dead letter lifecycle list_due is not implemented for this backend".to_string(),
        ))
    }

    fn mark_retrying(
        &self,
        _id: &str,
        _attempt: u32,
        _next_retry_at: i64,
    ) -> Result<(), UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "dead letter lifecycle mark_retrying is not implemented for this backend".to_string(),
        ))
    }

    fn mark_resolved(&self, _id: &str, _resolved_at: i64) -> Result<(), UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "dead letter lifecycle mark_resolved is not implemented for this backend".to_string(),
        ))
    }

    fn mark_terminal(&self, _id: &str, _reason: &str) -> Result<(), UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "dead letter lifecycle mark_terminal is not implemented for this backend".to_string(),
        ))
    }

    fn append_attempt(
        &self,
        _id: &str,
        _last_error: &str,
        _next_retry_at: Option<i64>,
    ) -> Result<(), UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "dead letter lifecycle append_attempt is not implemented for this backend".to_string(),
        ))
    }
}

/// In-memory DLQ store (default/fallback).
#[derive(Debug)]
pub struct InMemoryDeadLetterStore {
    max_records: usize,
    records: Mutex<VecDeque<DeadLetterRecord>>,
}

impl InMemoryDeadLetterStore {
    pub fn new(max_records: usize) -> Self {
        Self {
            max_records: max_records.max(1),
            records: Mutex::new(VecDeque::new()),
        }
    }
}

impl DeadLetterStore for InMemoryDeadLetterStore {
    fn save(&self, record: DeadLetterRecord) -> Result<(), UpdatesStorageError> {
        let mut guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        guard.push_back(record);
        while guard.len() > self.max_records {
            guard.pop_front();
        }
        Ok(())
    }

    fn list(&self, limit: usize) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError> {
        let guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        let take = limit.max(1);
        Ok(guard.iter().rev().take(take).cloned().collect())
    }

    fn take(&self, id: &str) -> Result<Option<DeadLetterRecord>, UpdatesStorageError> {
        let mut guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        if let Some(index) = guard.iter().position(|r| r.id == id) {
            Ok(guard.remove(index))
        } else {
            Ok(None)
        }
    }

    fn purge_older_than(&self, unix_ts: i64) -> Result<usize, UpdatesStorageError> {
        let mut guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        let before = guard.len();
        guard.retain(|r| r.created_at >= unix_ts);
        Ok(before.saturating_sub(guard.len()))
    }

    fn len(&self) -> Result<usize, UpdatesStorageError> {
        let guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        Ok(guard.len())
    }

    fn list_due(
        &self,
        now_unix_seconds: i64,
        limit: usize,
    ) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError> {
        let guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        Ok(guard
            .iter()
            .filter(|record| {
                record.status == DeadLetterStatus::Pending
                    && record
                        .next_retry_at
                        .is_some_and(|ts| ts <= now_unix_seconds)
            })
            .take(limit.max(1))
            .cloned()
            .collect())
    }

    fn mark_retrying(
        &self,
        id: &str,
        attempt: u32,
        next_retry_at: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.update_record(id, |record| {
            record.status = DeadLetterStatus::Retrying;
            record.attempt_count = attempt;
            record.retry_count = attempt as usize;
            record.last_attempt_at = Some(next_retry_at);
            record.next_retry_at = Some(next_retry_at);
        })
    }

    fn mark_resolved(&self, id: &str, resolved_at: i64) -> Result<(), UpdatesStorageError> {
        self.update_record(id, |record| {
            record.status = DeadLetterStatus::Resolved;
            record.resolved_at = Some(resolved_at);
            record.next_retry_at = None;
        })
    }

    fn mark_terminal(&self, id: &str, reason: &str) -> Result<(), UpdatesStorageError> {
        self.update_record(id, |record| {
            record.status = DeadLetterStatus::Terminal;
            record.next_retry_at = None;
            record.last_error = Some(reason.to_string());
        })
    }

    fn append_attempt(
        &self,
        id: &str,
        last_error: &str,
        next_retry_at: Option<i64>,
    ) -> Result<(), UpdatesStorageError> {
        self.update_record(id, |record| {
            record.status = DeadLetterStatus::Pending;
            record.attempt_count = record.attempt_count.saturating_add(1);
            record.retry_count = record.attempt_count as usize;
            record.last_attempt_at = next_retry_at;
            record.next_retry_at = next_retry_at;
            record.last_error = Some(last_error.to_string());
        })
    }
}

impl InMemoryDeadLetterStore {
    fn update_record<F>(&self, id: &str, update: F) -> Result<(), UpdatesStorageError>
    where
        F: FnOnce(&mut DeadLetterRecord),
    {
        let mut guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        let Some(record) = guard.iter_mut().find(|record| record.id == id) else {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "dead letter record not found: {id}"
            )));
        };
        update(record);
        Ok(())
    }
}

#[cfg(feature = "diesel-backend")]
mod sql_store {
    use diesel::prelude::*;
    use diesel::sql_types::{BigInt, Bool, Nullable, Text};

    use super::*;
    use crate::db::DbPool;

    #[derive(Debug)]
    pub struct SqlDeadLetterStore {
        pool: DbPool,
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
        pub fn new(pool: DbPool) -> Result<Self, UpdatesStorageError> {
            let this = Self { pool };
            this.ensure_schema()?;
            Ok(this)
        }

        pub(super) fn create_table_sql() -> &'static str {
            #[cfg(feature = "diesel-backend")]
            {
                return "CREATE TABLE IF NOT EXISTS updates_dead_letters (\
                 id TEXT PRIMARY KEY,\
                 event_payload TEXT NOT NULL,\
                 retry_count BIGINT NOT NULL,\
                 reason TEXT NOT NULL,\
                 created_at BIGINT NOT NULL,\
                 status TEXT NOT NULL DEFAULT 'pending',\
                 attempt_count BIGINT NOT NULL DEFAULT 0,\
                 last_attempt_at BIGINT NULL,\
                 next_retry_at BIGINT NULL,\
                 resolved_at BIGINT NULL,\
                 last_error TEXT NULL,\
                 claim_status TEXT NULL,\
                 watermark_may_have_advanced BOOLEAN NOT NULL DEFAULT FALSE,\
                 delivery_seq_may_have_advanced BOOLEAN NOT NULL DEFAULT FALSE,\
                 replayed_from_event_id TEXT NULL,\
                 app_id BIGINT NOT NULL\
                 )";
            }

            #[allow(unreachable_code)]
            ""
        }

        pub(super) fn create_due_index_sql() -> &'static str {
            #[cfg(feature = "diesel-backend")]
            {
                return "CREATE INDEX IF NOT EXISTS idx_updates_dead_letters_due \
                 ON updates_dead_letters (status, next_retry_at, created_at)";
            }

            #[allow(unreachable_code)]
            ""
        }

        fn ensure_schema(&self) -> Result<(), UpdatesStorageError> {
            let mut conn = self.pool.get().map_err(|e| {
                UpdatesStorageError::Unavailable(format!("dlq sql connection failed: {e}"))
            })?;

            diesel::sql_query(Self::create_table_sql())
                .execute(&mut conn)
                .map_err(|e| {
                    UpdatesStorageError::QueryFailed(format!(
                        "create updates_dead_letters failed: {e}"
                    ))
                })?;

            #[cfg(feature = "diesel-backend")]
            {
                diesel::sql_query(Self::create_due_index_sql())
                    .execute(&mut conn)
                    .map_err(|e| {
                        UpdatesStorageError::QueryFailed(format!(
                            "create updates_dead_letters due index failed: {e}"
                        ))
                    })?;
            }

            Ok(())
        }

        fn selected_columns_sql() -> &'static str {
            "id, event_payload, retry_count, reason, created_at, status, attempt_count, \
             last_attempt_at, next_retry_at, resolved_at, last_error, claim_status, \
             watermark_may_have_advanced, delivery_seq_may_have_advanced, replayed_from_event_id"
        }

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

        fn encode_status(status: DeadLetterStatus) -> &'static str {
            match status {
                DeadLetterStatus::Pending => "pending",
                DeadLetterStatus::Retrying => "retrying",
                DeadLetterStatus::Resolved => "resolved",
                DeadLetterStatus::Terminal => "terminal",
            }
        }

        fn decode_status(status: &str) -> DeadLetterStatus {
            match status {
                "retrying" => DeadLetterStatus::Retrying,
                "resolved" => DeadLetterStatus::Resolved,
                "terminal" => DeadLetterStatus::Terminal,
                _ => DeadLetterStatus::Pending,
            }
        }

        fn ensure_updated(changed: usize, id: &str) -> Result<(), UpdatesStorageError> {
            if changed == 0 {
                return Err(UpdatesStorageError::QueryFailed(format!(
                    "dead letter record not found: {id}"
                )));
            }
            Ok(())
        }
    }

    impl DeadLetterStore for SqlDeadLetterStore {
        fn save(&self, record: DeadLetterRecord) -> Result<(), UpdatesStorageError> {
            let payload = encode_event_msgpack(&record.event)?;
            let payload_b64 = BASE64_STANDARD.encode(payload);
            let mut conn = self.pool.get().map_err(|e| {
                UpdatesStorageError::Unavailable(format!("dlq sql connection failed: {e}"))
            })?;

            #[cfg(feature = "diesel-backend")]
            {
                diesel::sql_query(
                    "INSERT INTO updates_dead_letters \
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
                .bind::<BigInt, _>(record.event.app_id())
                .execute(&mut conn)
                .map_err(|e| UpdatesStorageError::QueryFailed(format!("insert dead letter failed: {e}")))?;
            }

            Ok(())
        }

        fn list(&self, limit: usize) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError> {
            let mut conn = self.pool.get().map_err(|e| {
                UpdatesStorageError::Unavailable(format!("dlq sql connection failed: {e}"))
            })?;

            #[cfg(feature = "diesel-backend")]
            let rows: Vec<DeadLetterRow> = diesel::sql_query(format!(
                "SELECT {} FROM updates_dead_letters ORDER BY created_at DESC LIMIT $1",
                Self::selected_columns_sql()
            ))
            .bind::<BigInt, _>(limit.max(1) as i64)
            .load(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("list dead letters failed: {e}"))
            })?;

            rows.into_iter().map(Self::decode_record).collect()
        }

        fn take(&self, id: &str) -> Result<Option<DeadLetterRecord>, UpdatesStorageError> {
            let mut conn = self.pool.get().map_err(|e| {
                UpdatesStorageError::Unavailable(format!("dlq sql connection failed: {e}"))
            })?;

            #[cfg(feature = "diesel-backend")]
            let rows: Vec<DeadLetterRow> = diesel::sql_query(format!(
                "SELECT {} FROM updates_dead_letters WHERE id = $1 LIMIT 1",
                Self::selected_columns_sql()
            ))
            .bind::<Text, _>(id)
            .load(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("query dead letter failed: {e}"))
            })?;

            let record = rows
                .into_iter()
                .next()
                .map(Self::decode_record)
                .transpose()?;
            if record.is_none() {
                return Ok(None);
            }

            #[cfg(feature = "diesel-backend")]
            {
                diesel::sql_query("DELETE FROM updates_dead_letters WHERE id = $1")
                    .bind::<Text, _>(id)
                    .execute(&mut conn)
                    .map_err(|e| {
                        UpdatesStorageError::QueryFailed(format!("delete dead letter failed: {e}"))
                    })?;
            }

            Ok(record)
        }

        fn purge_older_than(&self, unix_ts: i64) -> Result<usize, UpdatesStorageError> {
            let mut conn = self.pool.get().map_err(|e| {
                UpdatesStorageError::Unavailable(format!("dlq sql connection failed: {e}"))
            })?;

            #[cfg(feature = "diesel-backend")]
            let deleted =
                diesel::sql_query("DELETE FROM updates_dead_letters WHERE created_at < $1")
                    .bind::<BigInt, _>(unix_ts)
                    .execute(&mut conn)
                    .map_err(|e| {
                        UpdatesStorageError::QueryFailed(format!("purge dead letters failed: {e}"))
                    })?;

            Ok(deleted)
        }

        fn len(&self) -> Result<usize, UpdatesStorageError> {
            let mut conn = self.pool.get().map_err(|e| {
                UpdatesStorageError::Unavailable(format!("dlq sql connection failed: {e}"))
            })?;

            let rows: Vec<CountRow> =
                diesel::sql_query("SELECT COUNT(*) AS count FROM updates_dead_letters")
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
            let mut conn = self.pool.get().map_err(|e| {
                UpdatesStorageError::Unavailable(format!("dlq sql connection failed: {e}"))
            })?;

            #[cfg(feature = "diesel-backend")]
            let rows: Vec<DeadLetterRow> = diesel::sql_query(format!(
                "SELECT {} FROM updates_dead_letters \
                 WHERE status = $1 AND next_retry_at IS NOT NULL AND next_retry_at <= $2 \
                 ORDER BY next_retry_at ASC, created_at ASC \
                 LIMIT $3",
                Self::selected_columns_sql()
            ))
            .bind::<Text, _>(Self::encode_status(DeadLetterStatus::Pending))
            .bind::<BigInt, _>(now_unix_seconds)
            .bind::<BigInt, _>(limit.max(1) as i64)
            .load(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("list due dead letters failed: {e}"))
            })?;

            rows.into_iter().map(Self::decode_record).collect()
        }

        fn mark_retrying(
            &self,
            id: &str,
            attempt: u32,
            next_retry_at: i64,
        ) -> Result<(), UpdatesStorageError> {
            let mut conn = self.pool.get().map_err(|e| {
                UpdatesStorageError::Unavailable(format!("dlq sql connection failed: {e}"))
            })?;

            #[cfg(feature = "diesel-backend")]
            let changed = diesel::sql_query(
                "UPDATE updates_dead_letters \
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
            .execute(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("mark dead letter retrying failed: {e}"))
            })?;

            Self::ensure_updated(changed, id)
        }

        fn mark_resolved(&self, id: &str, resolved_at: i64) -> Result<(), UpdatesStorageError> {
            let mut conn = self.pool.get().map_err(|e| {
                UpdatesStorageError::Unavailable(format!("dlq sql connection failed: {e}"))
            })?;

            #[cfg(feature = "diesel-backend")]
            let changed = diesel::sql_query(
                "UPDATE updates_dead_letters \
                 SET status = $1, resolved_at = $2, next_retry_at = NULL \
                 WHERE id = $3",
            )
            .bind::<Text, _>(Self::encode_status(DeadLetterStatus::Resolved))
            .bind::<BigInt, _>(resolved_at)
            .bind::<Text, _>(id)
            .execute(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("mark dead letter resolved failed: {e}"))
            })?;

            Self::ensure_updated(changed, id)
        }

        fn mark_terminal(&self, id: &str, reason: &str) -> Result<(), UpdatesStorageError> {
            let mut conn = self.pool.get().map_err(|e| {
                UpdatesStorageError::Unavailable(format!("dlq sql connection failed: {e}"))
            })?;

            #[cfg(feature = "diesel-backend")]
            let changed = diesel::sql_query(
                "UPDATE updates_dead_letters \
                 SET status = $1, next_retry_at = NULL, last_error = $2 \
                 WHERE id = $3",
            )
            .bind::<Text, _>(Self::encode_status(DeadLetterStatus::Terminal))
            .bind::<Text, _>(reason)
            .bind::<Text, _>(id)
            .execute(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("mark dead letter terminal failed: {e}"))
            })?;

            Self::ensure_updated(changed, id)
        }

        fn append_attempt(
            &self,
            id: &str,
            last_error: &str,
            next_retry_at: Option<i64>,
        ) -> Result<(), UpdatesStorageError> {
            let mut conn = self.pool.get().map_err(|e| {
                UpdatesStorageError::Unavailable(format!("dlq sql connection failed: {e}"))
            })?;

            #[cfg(feature = "diesel-backend")]
            let changed = diesel::sql_query(
                "UPDATE updates_dead_letters \
                 SET status = $1, attempt_count = attempt_count + 1, retry_count = retry_count + 1, \
                     last_attempt_at = $2, next_retry_at = $3, last_error = $4 \
                 WHERE id = $5",
            )
            .bind::<Text, _>(Self::encode_status(DeadLetterStatus::Pending))
            .bind::<Nullable<BigInt>, _>(next_retry_at)
            .bind::<Nullable<BigInt>, _>(next_retry_at)
            .bind::<Text, _>(last_error)
            .bind::<Text, _>(id)
            .execute(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("append dead letter attempt failed: {e}"))
            })?;

            Self::ensure_updated(changed, id)
        }
    }

    pub fn new_sql_store(pool: DbPool) -> Result<Arc<dyn DeadLetterStore>, UpdatesStorageError> {
        let store = SqlDeadLetterStore::new(pool)?;
        Ok(Arc::new(store))
    }
}

#[cfg(feature = "diesel-backend")]
pub use sql_store::new_sql_store;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadLetterStoreBackend {
    Memory,
    Sql,
}

impl DeadLetterStoreBackend {
    pub fn from_env() -> Self {
        match std::env::var("EVENT_BUS_DLQ_BACKEND")
            .ok()
            .map(|v| v.to_lowercase())
            .as_deref()
        {
            Some("sql") | Some("database") | Some("db") => Self::Sql,
            _ => Self::Memory,
        }
    }
}

fn dlq_max_records_from_env() -> usize {
    std::env::var("EVENT_BUS_DLQ_MAX_RECORDS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(2000)
}

fn build_default_store() -> Arc<dyn DeadLetterStore> {
    let backend = DeadLetterStoreBackend::from_env();
    match backend {
        DeadLetterStoreBackend::Memory => {
            Arc::new(InMemoryDeadLetterStore::new(dlq_max_records_from_env()))
        }
        DeadLetterStoreBackend::Sql => {
            #[cfg(feature = "diesel-backend")]
            {
                match crate::db::establish_connection_pool() {
                    Ok(pool) => match new_sql_store(pool) {
                        Ok(store) => {
                            log::info!("DLQ store initialized with SQL backend");
                            store
                        }
                        Err(e) => {
                            log::warn!("DLQ SQL store init failed, fallback to memory: {}", e);
                            Arc::new(InMemoryDeadLetterStore::new(dlq_max_records_from_env()))
                        }
                    },
                    Err(e) => {
                        log::warn!("DLQ SQL pool init failed, fallback to memory: {}", e);
                        Arc::new(InMemoryDeadLetterStore::new(dlq_max_records_from_env()))
                    }
                }
            }
            #[cfg(not(feature = "diesel-backend"))]
            {
                log::warn!("EVENT_BUS_DLQ_BACKEND=sql ignored: no SQL feature enabled");
                Arc::new(InMemoryDeadLetterStore::new(dlq_max_records_from_env()))
            }
        }
    }
}

static GLOBAL_DLQ_STORE: OnceLock<Arc<dyn DeadLetterStore>> = OnceLock::new();

pub fn global_dead_letter_store() -> Arc<dyn DeadLetterStore> {
    Arc::clone(GLOBAL_DLQ_STORE.get_or_init(build_default_store))
}

pub fn now_unix_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::UkUpdate;

    fn write_pts_event(event_id: &str) -> UpdatesEvent {
        UpdatesEvent::WritePts(crate::updates::types::UpdateMessage {
            app_id: 9,
            channel_id: None,
            user_id: 42,
            device_id: 3,
            pts: 1,
            qts: 0,
            seq: 1,
            pts_count: 1,
            qts_count: 0,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
            event_id: Some(event_id.to_string()),
            update: UkUpdate { kind: None },
        })
    }

    fn pending_dead_letter(id: &str, next_retry_at: i64) -> DeadLetterRecord {
        DeadLetterRecord {
            id: id.to_string(),
            event: write_pts_event(id),
            retry_count: 0,
            reason: "PTS_STORE_DOWN".to_string(),
            created_at: 1_000,
            status: DeadLetterStatus::Pending,
            attempt_count: 0,
            last_attempt_at: None,
            next_retry_at: Some(next_retry_at),
            resolved_at: None,
            last_error: Some("PTS_STORE_DOWN".to_string()),
            claim_status: Some("claimed".to_string()),
            watermark_may_have_advanced: true,
            delivery_seq_may_have_advanced: false,
            replayed_from_event_id: None,
        }
    }

    #[test]
    fn memory_dead_letter_store_lists_due_and_marks_states() {
        let store = InMemoryDeadLetterStore::new(10);
        store
            .save(pending_dead_letter("due", 100))
            .expect("save due record");
        store
            .save(pending_dead_letter("future", 900))
            .expect("save future record");

        let due = store.list_due(200, 10).expect("list due");
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, "due");
        assert_eq!(due[0].status, DeadLetterStatus::Pending);
        assert_eq!(due[0].attempt_count, 0);
        assert_eq!(due[0].next_retry_at, Some(100));
        assert_eq!(due[0].claim_status.as_deref(), Some("claimed"));
        assert!(due[0].watermark_may_have_advanced);
        assert!(!due[0].delivery_seq_may_have_advanced);

        store.mark_retrying("due", 1, 300).expect("mark retrying");
        assert!(
            store
                .list_due(400, 10)
                .expect("retrying not due")
                .is_empty(),
            "retrying records must not be returned as due"
        );

        store
            .append_attempt("due", "PTS_STILL_DOWN", Some(450))
            .expect("append attempt");
        let retry_due = store.list_due(500, 10).expect("rescheduled due");
        assert_eq!(retry_due.len(), 1);
        assert_eq!(retry_due[0].id, "due");
        assert_eq!(retry_due[0].status, DeadLetterStatus::Pending);
        assert_eq!(retry_due[0].attempt_count, 2);
        assert_eq!(retry_due[0].last_error.as_deref(), Some("PTS_STILL_DOWN"));
        assert_eq!(
            retry_due[0].reason, "PTS_STORE_DOWN",
            "append_attempt must not overwrite the original reason"
        );

        store.mark_resolved("due", 600).expect("mark resolved");
        let records = store.list(10).expect("list records");
        let resolved = records
            .iter()
            .find(|record| record.id == "due")
            .expect("resolved record exists");
        assert_eq!(resolved.status, DeadLetterStatus::Resolved);
        assert_eq!(resolved.resolved_at, Some(600));
        assert!(store
            .list_due(700, 10)
            .expect("resolved not due")
            .is_empty());

        store
            .mark_terminal("future", "manual_review_required")
            .expect("mark terminal");
        let records = store.list(10).expect("list terminal");
        let terminal = records
            .iter()
            .find(|record| record.id == "future")
            .expect("terminal record exists");
        assert_eq!(terminal.status, DeadLetterStatus::Terminal);
        assert_eq!(
            terminal.last_error.as_deref(),
            Some("manual_review_required")
        );
        assert!(store
            .list_due(800, 10)
            .expect("terminal not due")
            .is_empty());
    }
}

#[cfg(all(test, feature = "diesel-backend"))]
mod sql_tests {
    use super::sql_store::SqlDeadLetterStore;

    #[test]
    fn sql_dead_letter_schema_contains_lifecycle_fields_and_due_index() {
        let table_sql = SqlDeadLetterStore::create_table_sql();
        for required in [
            "status",
            "attempt_count",
            "last_attempt_at",
            "next_retry_at",
            "resolved_at",
            "last_error",
            "claim_status",
            "watermark_may_have_advanced",
            "delivery_seq_may_have_advanced",
            "replayed_from_event_id",
        ] {
            assert!(
                table_sql.contains(required),
                "updates_dead_letters schema missing lifecycle field: {required}"
            );
        }

        let due_index_sql = SqlDeadLetterStore::create_due_index_sql();
        assert!(due_index_sql.contains("idx_updates_dead_letters_due"));
        assert!(due_index_sql.contains("status"));
        assert!(due_index_sql.contains("next_retry_at"));
    }
}
