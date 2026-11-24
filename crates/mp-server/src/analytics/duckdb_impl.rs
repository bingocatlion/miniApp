use std::{
    collections::{BTreeSet, HashSet},
    fs,
    path::Path,
    sync::{Arc, Mutex},
};

use duckdb::{
    params, params_from_iter,
    types::{TimeUnit, Value},
    Connection,
};

use super::{
    events::outbox_batch_bounds, AnalyticsError, AnalyticsOutboxEvent, NormalizedAnalyticsEvent,
};

mod metrics;
mod retention;
mod traits;
pub use retention::DuckDbMaintenance;

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS events (
        tenant_id UUID NOT NULL,
        ts TIMESTAMP NOT NULL,
        event VARCHAR NOT NULL,
        host_app_id UUID,
        app_id VARCHAR,
        version_code BIGINT,
        target_version_code BIGINT,
        device_hash VARCHAR,
        scene INTEGER,
        locale VARCHAR,
        reason VARCHAR,
        payload JSON,
        outbox_id BIGINT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS _meta (k VARCHAR PRIMARY KEY, v VARCHAR);
    CREATE TABLE IF NOT EXISTS _tenant_retention (
        tenant_id UUID PRIMARY KEY,
        cutoff_ms BIGINT NOT NULL,
        last_run_day INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS ix_events_tenant_ts ON events(tenant_id, ts);
    CREATE UNIQUE INDEX IF NOT EXISTS ix_events_outbox_id ON events(outbox_id);
";

/// File-backed analytics storage shared by the worker and its read connections.
#[derive(Clone)]
pub struct DuckDbAnalyticsStore {
    database: Arc<Mutex<Connection>>,
}

impl DuckDbAnalyticsStore {
    /// Opens the analytics file and initializes the schema.
    pub fn open(directory: &Path) -> Result<Self, AnalyticsError> {
        fs::create_dir_all(directory).map_err(|error| {
            AnalyticsError::Connection(format!("create DuckDB analytics directory: {error}"))
        })?;
        let mut database = Connection::open(directory.join("events.duckdb")).map_err(|error| {
            AnalyticsError::Connection(format!("open DuckDB analytics file: {error}"))
        })?;
        let schema_status = (|| {
            let transaction = database.transaction()?;
            transaction.execute_batch(SCHEMA)?;
            transaction.commit()
        })();
        schema_status.map_err(|error| {
            AnalyticsError::Connection(format!("initialize DuckDB analytics schema: {error}"))
        })?;
        tracing::debug!("DuckDB analytics storage initialized");
        Ok(Self {
            database: Arc::new(Mutex::new(database)),
        })
    }

    /// Probes the local analytics schema through a read-only transaction.
    pub fn health(&self) -> Result<(), AnalyticsError> {
        self.read(|conn| {
            conn.execute_batch("SELECT 1 FROM events LIMIT 0; SELECT 1 FROM _meta LIMIT 0; SELECT 1 FROM _tenant_retention LIMIT 0")
        })
    }

    /// Persists a batch from the typed mini-app compatibility entry point.
    pub fn write_batch_idempotent(
        &self,
        events: &[AnalyticsOutboxEvent],
    ) -> Result<(), AnalyticsError> {
        outbox_batch_bounds(events.iter().map(|event| event.outbox_id))?;
        let normalized: Vec<_> = events.iter().map(NormalizedAnalyticsEvent::from).collect();
        self.write_normalized_batch(&normalized)
    }

    /// Persists catalog events and the outbox checkpoint in one transaction.
    fn write_normalized_batch(
        &self,
        events: &[NormalizedAnalyticsEvent],
    ) -> Result<(), AnalyticsError> {
        let Some((first_id, last_id)) =
            outbox_batch_bounds(events.iter().map(|event| event.outbox_id))?
        else {
            return Ok(());
        };
        tracing::debug!(
            first_id,
            last_id,
            event_count = events.len(),
            "write DuckDB analytics batch"
        );
        let mut database = self
            .database
            .lock()
            .map_err(|_| AnalyticsError::Write("DuckDB analytics writer lock poisoned".into()))?;
        let write_result = (|| {
            let transaction = database.transaction()?;
            let watermark: i64 = transaction.query_row(
                "SELECT COALESCE((SELECT v::BIGINT FROM _meta WHERE k = 'last_flush_id'), 0)",
                [],
                |row| row.get(0),
            )?;
            // A PostgreSQL sequence ID can become visible after a larger ID has been flushed.
            let overlap = events.partition_point(|event| event.outbox_id <= watermark);
            let mut saved_ids = HashSet::<i64>::new();
            if overlap > 0 {
                let placeholders = vec!["?"; overlap].join(", ");
                let mut statement = transaction.prepare(&format!(
                    "SELECT outbox_id FROM events WHERE outbox_id IN ({placeholders})"
                ))?;
                let ids = events[..overlap].iter().map(|event| event.outbox_id);
                saved_ids = statement
                    .query_map(params_from_iter(ids), |row| row.get(0))?
                    .collect::<duckdb::Result<_>>()?;
            }

            let mut expired = 0;
            if saved_ids.len() < events.len() {
                let tenants = events
                    .iter()
                    .map(|event| event.tenant_id.to_string())
                    .collect::<BTreeSet<_>>();
                let progress = retention::load_progress(
                    &transaction,
                    tenants.into_iter().collect::<Vec<_>>().join(",").as_str(),
                )?;
                let mut appender = transaction.appender("events")?;
                for event in events
                    .iter()
                    .filter(|event| !saved_ids.contains(&event.outbox_id))
                {
                    let tenant_id = event.tenant_id.to_string();
                    let timestamp_ms = event.timestamp.timestamp_millis();
                    if progress
                        .get(&tenant_id)
                        .is_some_and(|state| timestamp_ms < state.cutoff_ms)
                    {
                        expired += 1;
                        continue;
                    }
                    let fields = &event.fields;
                    appender.append_row(params![
                        tenant_id,
                        Value::Timestamp(TimeUnit::Microsecond, timestamp_ms * 1000),
                        fields.name,
                        fields.host_app_id.map(|host| host.to_string()),
                        fields.app_id.map(|app| app.to_string()),
                        fields.version_code,
                        fields.target_version_code,
                        fields.device_hash.map(hex::encode),
                        fields.scene.map(i32::from),
                        fields.locale.as_deref(),
                        fields.reason,
                        fields.payload.as_deref(),
                        event.outbox_id,
                    ])?;
                }
                appender.flush()?;
            }

            if last_id > watermark {
                transaction.execute(
                    "INSERT INTO _meta VALUES ('last_flush_id', ?) ON CONFLICT (k) DO UPDATE SET v = excluded.v",
                    [last_id.to_string()],
                )?;
            }
            transaction.commit()?;
            Ok::<_, duckdb::Error>((saved_ids.len(), expired))
        })();
        let (replayed, expired) = write_result.map_err(|_| {
            AnalyticsError::Write("DuckDB analytics batch transaction failed".into())
        })?;
        tracing::debug!(
            first_id,
            last_id,
            appended = events.len() - replayed - expired,
            replayed,
            expired,
            "committed DuckDB analytics batch"
        );
        Ok(())
    }

    /// Runs an operation on a separate connection in a read-only transaction.
    fn read<T>(
        &self,
        query: impl FnOnce(&Connection) -> duckdb::Result<T>,
    ) -> Result<T, AnalyticsError> {
        // DuckDB shares one file configuration across connections. The transaction
        // enforces read-only behavior on a separate connection to that instance.
        let connection = self
            .database
            .lock()
            .map_err(|_| AnalyticsError::Connection("DuckDB writer lock poisoned".into()))?
            .try_clone()
            .map_err(|_| AnalyticsError::Connection("open DuckDB reader connection".into()))?;
        connection
            .execute_batch("BEGIN TRANSACTION READ ONLY")
            .map_err(|_| AnalyticsError::Query("begin DuckDB read-only transaction".into()))?;

        let result = query(&connection);
        connection
            .execute_batch("ROLLBACK")
            .map_err(|_| AnalyticsError::Query("end DuckDB read-only transaction".into()))?;
        result.map_err(|_| AnalyticsError::Query("DuckDB read query failed".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analytics::{AnalyticsUpdateFailure, AnalyticsWriter, MiniAppAnalyticsKind};
    use chrono::DateTime;
    use uuid::Uuid;

    /// Writes a console record through the same sink as mini-app events without raw identifiers.
    #[tokio::test]
    async fn persists_normalized_console_events_with_null_device_columns() {
        let temp = tempfile::tempdir().unwrap();
        let store = DuckDbAnalyticsStore::open(temp.path()).unwrap();
        let writer: &dyn AnalyticsWriter = &store;
        let hash = "ef".repeat(32);
        let row = NormalizedAnalyticsEvent::from_outbox_payload(
            1,
            Uuid::from_u128(33),
            chrono::Utc::now(),
            7.try_into().unwrap(),
            "ConsoleLogin",
            serde_json::json!({
                "aud":"mp-ops", "uid_hash":hash, "ip":"MP_SENTINEL_IP", "uid":"MP_SENTINEL_UID"
            }),
        )
        .unwrap();
        writer
            .write_batch_idempotent(std::slice::from_ref(&row))
            .await
            .unwrap();
        writer.write_batch_idempotent(&[row]).await.unwrap();
        let (count, payload): (u64, String) = store
            .read(|conn| {
                conn.query_row(
                    "SELECT count(*), max(payload::VARCHAR) FROM events WHERE event='ConsoleLogin'
             AND device_hash IS NULL AND host_app_id IS NULL AND app_id IS NULL",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
            })
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&payload).unwrap(),
            serde_json::json!({"aud":"mp-ops", "uid_hash":hash})
        );
    }

    /// Creates a launch event with stable IDs and UTC event time.
    fn row(outbox_id: i64) -> AnalyticsOutboxEvent {
        AnalyticsOutboxEvent {
            outbox_id,
            tenant_id: Uuid::from_u128(1),
            timestamp: DateTime::from_timestamp_millis(1_791_000_000_123).unwrap(),
            host_app_id: Uuid::from_u128(2),
            app_id: Uuid::from_u128(3),
            version_code: 7,
            device_hash: [0xAB; 32],
            retention_days: 7.try_into().unwrap(),
            kind: MiniAppAnalyticsKind::Launch { scene: Some(1001) },
        }
    }

    /// Reopening after a backend commit must not duplicate a replay, including an overlap.
    #[test]
    fn replays_committed_batches_without_losing_late_ids() {
        let temp = tempfile::tempdir().unwrap();
        let original = [row(3), row(7)];
        {
            let store = DuckDbAnalyticsStore::open(temp.path()).unwrap();
            store.write_batch_idempotent(&original).unwrap();
        }

        let store = DuckDbAnalyticsStore::open(temp.path()).unwrap();
        store.write_batch_idempotent(&original).unwrap();
        store.write_batch_idempotent(&[row(7), row(9)]).unwrap();
        store.write_batch_idempotent(&[row(4)]).unwrap();
        store.write_batch_idempotent(&[row(4)]).unwrap();
        let ids = store
            .read(|conn| {
                conn.prepare("SELECT outbox_id FROM events ORDER BY outbox_id")?
                    .query_map([], |row| row.get::<_, i64>(0))?
                    .collect::<duckdb::Result<Vec<_>>>()
            })
            .unwrap();
        assert_eq!(ids, [3, 4, 7, 9]);
        let watermark = store
            .read(|conn| {
                conn.query_row("SELECT v FROM _meta WHERE k = 'last_flush_id'", [], |row| {
                    row.get::<_, String>(0)
                })
            })
            .unwrap();
        assert_eq!(watermark, "9");
        store
            .read(|conn| {
                conn.query_row(
                    "SELECT tenant_id::VARCHAR, epoch_ms(ts), event, host_app_id::VARCHAR,
                        app_id, version_code, device_hash, scene FROM events WHERE outbox_id = 3",
                    [],
                    |saved| {
                        let launch = row(3);
                        assert_eq!(saved.get::<_, String>(0)?, launch.tenant_id.to_string());
                        assert_eq!(saved.get::<_, i64>(1)?, launch.timestamp.timestamp_millis());
                        assert_eq!(saved.get::<_, String>(2)?, "MiniAppLaunch");
                        assert_eq!(saved.get::<_, String>(3)?, launch.host_app_id.to_string());
                        assert_eq!(saved.get::<_, String>(4)?, launch.app_id.to_string());
                        assert_eq!(saved.get::<_, i64>(5)?, launch.version_code);
                        assert_eq!(saved.get::<_, String>(6)?, "ab".repeat(32));
                        assert_eq!(saved.get::<_, i32>(7)?, 1001);
                        Ok(())
                    },
                )
            })
            .unwrap();
    }

    /// A failed checkpoint must roll back even the rows already flushed by Appender.
    #[test]
    fn checkpoint_failure_rolls_back_appended_rows() {
        let temp = tempfile::tempdir().unwrap();
        let store = DuckDbAnalyticsStore::open(temp.path()).unwrap();
        store
            .database
            .lock()
            .unwrap()
            .execute_batch(
                "DROP TABLE _meta;
             CREATE TABLE _meta (k VARCHAR PRIMARY KEY, v VARCHAR CHECK (v = '1'));
             INSERT INTO _meta VALUES ('last_flush_id', '1');",
            )
            .unwrap();

        assert!(matches!(
            store.write_batch_idempotent(&[row(2), row(3)]),
            Err(AnalyticsError::Write(_))
        ));
        drop(store);

        let store = DuckDbAnalyticsStore::open(temp.path()).unwrap();
        let state = store
            .read(|conn| {
                conn.query_row(
                    "SELECT (SELECT count(*) FROM events), v FROM _meta WHERE k = 'last_flush_id'",
                    [],
                    |row| Ok((row.get::<_, u64>(0)?, row.get::<_, String>(1)?)),
                )
            })
            .unwrap();
        assert_eq!(state, (0, "1".into()));
    }

    /// The event columns and JSON retain the typed update dimensions.
    #[test]
    fn writes_typed_update_fields() {
        let temp = tempfile::tempdir().unwrap();
        let store = DuckDbAnalyticsStore::open(temp.path()).unwrap();
        let kinds = [
            MiniAppAnalyticsKind::UpdateCheck,
            MiniAppAnalyticsKind::UpdateDownloaded {
                target_version_code: 8,
                duration_ms: 420,
            },
            MiniAppAnalyticsKind::UpdateApplied {
                target_version_code: 8,
            },
            MiniAppAnalyticsKind::UpdateFailed {
                target_version_code: 8,
                reason: AnalyticsUpdateFailure::ShaMismatch,
            },
        ];
        let events = kinds
            .into_iter()
            .enumerate()
            .map(|(offset, kind)| AnalyticsOutboxEvent {
                kind,
                ..row(offset as i64 + 1)
            })
            .collect::<Vec<_>>();
        store.write_batch_idempotent(&events).unwrap();
        let actual = store.read(|conn| conn.prepare(
            "SELECT event, target_version_code, reason, json_extract_string(payload, '$.duration_ms')
             FROM events ORDER BY outbox_id",
        )?.query_map([], |event| Ok((event.get::<_, String>(0)?, event.get::<_, Option<i64>>(1)?,
            event.get::<_, Option<String>>(2)?, event.get::<_, Option<String>>(3)?)))?
            .collect::<duckdb::Result<Vec<_>>>()).unwrap();
        assert_eq!(
            actual,
            [
                ("UpdateCheck".into(), None, None, None),
                ("UpdateDownloaded".into(), Some(8), None, Some("420".into())),
                ("UpdateApplied".into(), Some(8), None, None),
                (
                    "UpdateFailed".into(),
                    Some(8),
                    Some("sha_mismatch".into()),
                    None
                ),
            ]
        );
    }

    /// Invalid bounds are rejected and empty batches do not create a checkpoint.
    #[test]
    fn rejects_invalid_batches_before_writing() {
        let temp = tempfile::tempdir().unwrap();
        let store = DuckDbAnalyticsStore::open(temp.path()).unwrap();
        store.write_batch_idempotent(&[]).unwrap();
        for invalid in [&[row(0)][..], &[row(2), row(1)], &[row(1), row(1)]] {
            assert!(matches!(
                store.write_batch_idempotent(invalid),
                Err(AnalyticsError::Write(_))
            ));
        }
        let oversized = (1..=1001).map(row).collect::<Vec<_>>();
        assert!(matches!(
            store.write_batch_idempotent(&oversized),
            Err(AnalyticsError::Write(_))
        ));
        let counts = store
            .read(|conn| {
                conn.query_row(
                    "SELECT (SELECT count(*) FROM events), (SELECT count(*) FROM _meta)",
                    [],
                    |row| Ok((row.get::<_, u64>(0)?, row.get::<_, u64>(1)?)),
                )
            })
            .unwrap();
        assert_eq!(counts, (0, 0));
    }

    /// The on-disk schema is idempotent and readable while the writer remains open.
    #[test]
    fn opens_schema_idempotently_and_enforces_read_only_transactions() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("analytics");
        let store = DuckDbAnalyticsStore::open(&directory).unwrap();
        assert!(directory.join("events.duckdb").is_file());
        store.health().unwrap();

        store
            .database
            .lock()
            .unwrap()
            .execute("INSERT INTO _meta VALUES ('last_flush_id', '7')", [])
            .unwrap();
        let high_watermark = |store: &DuckDbAnalyticsStore| {
            store.read(|conn| {
                conn.query_row("SELECT v FROM _meta WHERE k = 'last_flush_id'", [], |row| {
                    row.get::<_, String>(0)
                })
            })
        };
        assert_eq!(high_watermark(&store).unwrap(), "7");
        assert!(matches!(
            store.read(|conn| conn.execute("UPDATE _meta SET v = '8'", [])),
            Err(AnalyticsError::Query(_))
        ));
        assert_eq!(high_watermark(&store).unwrap(), "7");

        drop(store);
        let reopened = DuckDbAnalyticsStore::open(&directory).unwrap();
        assert_eq!(high_watermark(&reopened).unwrap(), "7");
        assert_eq!(
            reopened
                .read(|conn| conn.query_row(
                    "SELECT count(*) FROM duckdb_indexes() WHERE index_name = 'ix_events_tenant_ts'",
                    [],
                    |row| row.get::<_, u64>(0),
                ))
                .unwrap(),
            1
        );
    }

    /// An incompatible existing table must leave the file intact after a failed schema setup.
    #[test]
    fn rolls_back_schema_setup_when_index_creation_fails() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("events.duckdb");
        {
            let connection = Connection::open(&path).unwrap();
            connection
                .execute_batch("CREATE TABLE events (id BIGINT); INSERT INTO events VALUES (7)")
                .unwrap();
        }

        assert!(matches!(
            DuckDbAnalyticsStore::open(temp.path()),
            Err(AnalyticsError::Connection(_))
        ));
        let existing = Connection::open(&path).unwrap();
        assert_eq!(
            existing
                .query_row("SELECT id FROM events", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            7
        );
        assert_eq!(
            existing
                .query_row(
                    "SELECT count(*) FROM duckdb_tables() WHERE table_name = '_meta'",
                    [],
                    |row| row.get::<_, u64>(0),
                )
                .unwrap(),
            0
        );
    }

    /// Invalid directories surface a connection error before opening the database.
    #[test]
    fn rejects_files_used_as_the_analytics_directory() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(matches!(
            DuckDbAnalyticsStore::open(file.path()),
            Err(AnalyticsError::Connection(_))
        ));
    }
}
