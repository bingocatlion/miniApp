//! Platform dead-letter storage selection and PostgreSQL adapter.

use std::sync::{Arc, OnceLock};

#[cfg(feature = "diesel-backend")]
use crate::updates::types::{decode_event_msgpack, encode_event_msgpack, UpdatesStorageError};
#[cfg(feature = "diesel-backend")]
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};

pub use mp_im::updates::event_bus::dead_letter_store::{
    now_unix_ts, DeadLetterRecord, DeadLetterStatus, DeadLetterStore, InMemoryDeadLetterStore,
};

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
