use std::{fs, path::Path, sync::Mutex};

use duckdb::Connection;

use super::AnalyticsError;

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
    CREATE INDEX IF NOT EXISTS ix_events_tenant_ts ON events(tenant_id, ts);
";

/// File-backed analytics storage shared by the worker and its read connections.
pub struct DuckDbAnalyticsStore {
    database: Mutex<Connection>,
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
            database: Mutex::new(database),
        })
    }

    /// Probes the local analytics schema through a read-only transaction.
    pub fn health(&self) -> Result<(), AnalyticsError> {
        self.read(|conn| {
            conn.execute_batch("SELECT 1 FROM events LIMIT 0; SELECT 1 FROM _meta LIMIT 0")
        })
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
