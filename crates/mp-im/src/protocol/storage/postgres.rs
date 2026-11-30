//! PostgreSQL adapter for the migrated and legacy protocol relations.

use std::sync::Arc;

use async_trait::async_trait;
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::r2d2::{ConnectionManager, CustomizeConnection, Pool};
use diesel::QueryableByName;
use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::server::{DeviceRecord, RandomRecord, ServerStorage, StorageStats};

use super::{log_protocol_storage_slow_operation, protocol_storage_slow_query_threshold};

/// Detects the platform IM migration namespace even when the caller's search path omits it.
pub fn im_schema_installed(conn: &mut PgConnection) -> diesel::QueryResult<bool> {
    use diesel::{sql_types::Bool, RunQueryDsl};

    #[derive(diesel::QueryableByName)]
    struct SchemaPresent {
        #[diesel(sql_type = Bool)]
        present: bool,
    }

    Ok(
        diesel::sql_query("SELECT pg_catalog.to_regnamespace('ab_im') IS NOT NULL AS present")
            .get_result::<SchemaPresent>(conn)?
            .present,
    )
}

#[derive(Clone)]
pub(super) struct PostgresServerStorageAdapter {
    pool: Arc<Pool<ConnectionManager<PgConnection>>>,
}

/// Pins all checkouts of the dedicated protocol pool to the migrated relations.
#[derive(Debug)]
struct ImProtocolSearchPath;

impl CustomizeConnection<PgConnection, diesel::r2d2::Error> for ImProtocolSearchPath {
    fn on_acquire(&self, conn: &mut PgConnection) -> Result<(), diesel::r2d2::Error> {
        use diesel::connection::SimpleConnection;

        conn.batch_execute("SET search_path = pg_catalog, ab_im")
            .map_err(diesel::r2d2::Error::QueryError)
    }
}

impl PostgresServerStorageAdapter {
    /// Selects migrated relations when present and preserves the legacy standalone schema otherwise.
    pub(super) fn new(database_url: &str) -> ProtocolResult<Self> {
        let migrated = {
            let mut probe = PgConnection::establish(database_url)
                .map_err(|error| ProtocolError::InternalError(error.to_string()))?;
            im_schema_installed(&mut probe)
                .map_err(|error| ProtocolError::InternalError(error.to_string()))?
        };
        Self::open(database_url, migrated)
    }

    /// Opens and validates the migrated relations directly.
    pub(super) fn open_migrated(database_url: &str) -> ProtocolResult<Self> {
        Self::open(database_url, true)
    }

    /// Opens the dedicated pool and prepares the selected storage schema.
    fn open(database_url: &str, migrated: bool) -> ProtocolResult<Self> {
        let manager = ConnectionManager::<PgConnection>::new(database_url.to_string());
        let mut builder = Pool::builder().max_size(10).min_idle(Some(1));
        if migrated {
            builder = builder.connection_customizer(Box::new(ImProtocolSearchPath));
        }
        let pool = builder
            .build(manager)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        let storage = Self {
            pool: Arc::new(pool),
        };
        if migrated {
            storage.validate_migrated_schema()?;
        } else {
            storage.init()?;
        }
        tracing::debug!(migrated, "PostgreSQL IM protocol storage ready");
        Ok(storage)
    }

    /// Checks the migrated relations with the same restricted connection used by runtime operations.
    fn validate_migrated_schema(&self) -> ProtocolResult<()> {
        let mut conn = self
            .pool
            .get()
            .map_err(|error| ProtocolError::InternalError(error.to_string()))?;
        for statement in [
            "SELECT device_id, created_at, updated_at FROM ab_im.device_ids LIMIT 0",
            "SELECT device_id, symmetric_key, expires_at FROM ab_im.device_records LIMIT 0",
            "SELECT random_key, random_value, expires_at FROM ab_im.randoms LIMIT 0",
        ] {
            diesel::sql_query(statement)
                .execute(&mut conn)
                .map_err(|error| {
                    ProtocolError::InternalError(format!(
                        "migrated IM protocol storage unavailable: {error}"
                    ))
                })?;
        }
        Ok(())
    }

    fn init(&self) -> ProtocolResult<()> {
        let mut conn = self
            .pool
            .get()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        let statements = [
            "CREATE TABLE IF NOT EXISTS device_ids (device_id BIGINT PRIMARY KEY, created_at BIGINT NOT NULL, updated_at BIGINT NOT NULL)",
            "CREATE INDEX IF NOT EXISTS idx_device_ids_updated_at ON device_ids(updated_at)",
            "CREATE TABLE IF NOT EXISTS device_records (device_id BIGINT PRIMARY KEY, symmetric_key BYTEA NOT NULL, device_info TEXT, user_id BIGINT, created_at BIGINT NOT NULL, expires_at BIGINT NOT NULL)",
            "CREATE INDEX IF NOT EXISTS idx_device_records_user_id ON device_records(user_id)",
            "CREATE INDEX IF NOT EXISTS idx_device_records_expires_at ON device_records(expires_at)",
            "CREATE TABLE IF NOT EXISTS randoms (random_key TEXT PRIMARY KEY, random_value BYTEA NOT NULL, device_id BIGINT, created_at BIGINT NOT NULL, expires_at BIGINT NOT NULL)",
            "CREATE INDEX IF NOT EXISTS idx_randoms_device_id ON randoms(device_id)",
            "CREATE INDEX IF NOT EXISTS idx_randoms_expires_at ON randoms(expires_at)",
        ];

        for statement in statements {
            let started_at = std::time::Instant::now();
            diesel::sql_query(statement)
                .execute(&mut conn)
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
            log_protocol_storage_slow_operation(
                "postgres",
                "protocol_storage.postgres.init",
                started_at.elapsed(),
                protocol_storage_slow_query_threshold(),
            );
        }

        Ok(())
    }

    fn now_ts() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64
    }

    async fn run_blocking<T, F>(&self, op_name: &'static str, op: F) -> ProtocolResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut PgConnection) -> ProtocolResult<T> + Send + 'static,
    {
        let pool = Arc::clone(&self.pool);
        let started_at = std::time::Instant::now();
        let result = tokio::task::spawn_blocking(move || {
            let mut conn = pool
                .get()
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
            op(&mut conn)
        })
        .await
        .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        log_protocol_storage_slow_operation(
            "postgres",
            op_name,
            started_at.elapsed(),
            protocol_storage_slow_query_threshold(),
        );

        result
    }
}

#[async_trait]
impl ServerStorage for PostgresServerStorageAdapter {
    async fn device_id_exists(&self, device_id: i64) -> ProtocolResult<bool> {
        #[derive(QueryableByName)]
        struct ExistsRow {
            #[diesel(sql_type = diesel::sql_types::Bool)]
            exists: bool,
        }

        self.run_blocking("protocol_storage.postgres.device_id_exists", move |conn| {
            let row = diesel::sql_query(
                "SELECT EXISTS(SELECT 1 FROM device_ids WHERE device_id = $1) AS exists",
            )
            .bind::<diesel::sql_types::BigInt, _>(device_id)
            .get_result::<ExistsRow>(conn)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
            Ok(row.exists)
        })
        .await
    }

    async fn store_device_id(&self, device_id: i64) -> ProtocolResult<()> {
        let now = Self::now_ts();
        self.run_blocking("protocol_storage.postgres.store_device_id", move |conn| {
            diesel::sql_query(
                "INSERT INTO device_ids (device_id, created_at, updated_at) VALUES ($1, $2, $2) \
                 ON CONFLICT (device_id) DO UPDATE SET updated_at = EXCLUDED.updated_at",
            )
            .bind::<diesel::sql_types::BigInt, _>(device_id)
            .bind::<diesel::sql_types::BigInt, _>(now)
            .execute(conn)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
            Ok(())
        })
        .await
    }

    async fn get_all_device_ids(&self) -> ProtocolResult<Vec<i64>> {
        #[derive(QueryableByName)]
        struct DeviceIdRow {
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            device_id: i64,
        }

        self.run_blocking(
            "protocol_storage.postgres.get_all_device_ids",
            move |conn| {
                let rows = diesel::sql_query(
                    "SELECT device_id FROM device_ids ORDER BY updated_at DESC, device_id DESC",
                )
                .load::<DeviceIdRow>(conn)
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
                Ok(rows.into_iter().map(|row| row.device_id).collect())
            },
        )
        .await
    }

    async fn store_device_record(&self, record: DeviceRecord) -> ProtocolResult<()> {
        let now = Self::now_ts();
        self.run_blocking("protocol_storage.postgres.store_device_record", move |conn| {
            diesel::sql_query(
                "INSERT INTO device_ids (device_id, created_at, updated_at) VALUES ($1, $2, $3) \
                 ON CONFLICT (device_id) DO UPDATE SET updated_at = EXCLUDED.updated_at",
            )
            .bind::<diesel::sql_types::BigInt, _>(record.device_id)
            .bind::<diesel::sql_types::BigInt, _>(now)
            .bind::<diesel::sql_types::BigInt, _>(now)
            .execute(conn)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

            diesel::sql_query(
                "INSERT INTO device_records (device_id, symmetric_key, device_info, user_id, created_at, expires_at) \
                 VALUES ($1, $2, $3, $4, $5, $6) \
                 ON CONFLICT (device_id) DO UPDATE \
                 SET symmetric_key = EXCLUDED.symmetric_key, \
                     device_info = EXCLUDED.device_info, \
                     user_id = EXCLUDED.user_id, \
                     created_at = EXCLUDED.created_at, \
                     expires_at = EXCLUDED.expires_at",
            )
            .bind::<diesel::sql_types::BigInt, _>(record.device_id)
            .bind::<diesel::sql_types::Binary, _>(record.symmetric_key)
            .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(record.device_info)
            .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(record.user_id)
            .bind::<diesel::sql_types::BigInt, _>(record.created_at)
            .bind::<diesel::sql_types::BigInt, _>(record.expires_at)
            .execute(conn)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

            Ok(())
        })
        .await
    }

    async fn get_device_record(&self, device_id: i64) -> ProtocolResult<Option<DeviceRecord>> {
        #[derive(QueryableByName)]
        struct DeviceRecordRow {
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            device_id: i64,
            #[diesel(sql_type = diesel::sql_types::Binary)]
            symmetric_key: Vec<u8>,
            #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
            device_info: Option<String>,
            #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
            user_id: Option<i64>,
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            created_at: i64,
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            expires_at: i64,
        }

        let now = Self::now_ts();
        self.run_blocking("protocol_storage.postgres.get_device_record", move |conn| {
            let query = diesel::sql_query(
                "SELECT device_id, symmetric_key, device_info, user_id, created_at, expires_at \
                 FROM device_records WHERE device_id = $1 AND expires_at > $2",
            )
            .bind::<diesel::sql_types::BigInt, _>(device_id)
            .bind::<diesel::sql_types::BigInt, _>(now)
            .get_result::<DeviceRecordRow>(conn);

            match query {
                Ok(row) => Ok(Some(DeviceRecord {
                    device_id: row.device_id,
                    symmetric_key: row.symmetric_key,
                    device_info: row.device_info,
                    user_id: row.user_id,
                    created_at: row.created_at,
                    expires_at: row.expires_at,
                })),
                Err(diesel::result::Error::NotFound) => Ok(None),
                Err(e) => Err(ProtocolError::InternalError(e.to_string())),
            }
        })
        .await
    }

    async fn delete_device_record(&self, device_id: i64) -> ProtocolResult<()> {
        self.run_blocking(
            "protocol_storage.postgres.delete_device_record",
            move |conn| {
                diesel::sql_query("DELETE FROM device_records WHERE device_id = $1")
                    .bind::<diesel::sql_types::BigInt, _>(device_id)
                    .execute(conn)
                    .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
                Ok(())
            },
        )
        .await
    }

    async fn get_all_device_records(&self) -> ProtocolResult<Vec<DeviceRecord>> {
        #[derive(QueryableByName)]
        struct DeviceRecordRow {
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            device_id: i64,
            #[diesel(sql_type = diesel::sql_types::Binary)]
            symmetric_key: Vec<u8>,
            #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
            device_info: Option<String>,
            #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
            user_id: Option<i64>,
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            created_at: i64,
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            expires_at: i64,
        }

        let now = Self::now_ts();
        self.run_blocking(
            "protocol_storage.postgres.get_all_device_records",
            move |conn| {
                let rows = diesel::sql_query(
                "SELECT device_id, symmetric_key, device_info, user_id, created_at, expires_at \
                 FROM device_records WHERE expires_at > $1 ORDER BY created_at DESC",
            )
            .bind::<diesel::sql_types::BigInt, _>(now)
            .load::<DeviceRecordRow>(conn)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

                Ok(rows
                    .into_iter()
                    .map(|row| DeviceRecord {
                        device_id: row.device_id,
                        symmetric_key: row.symmetric_key,
                        device_info: row.device_info,
                        user_id: row.user_id,
                        created_at: row.created_at,
                        expires_at: row.expires_at,
                    })
                    .collect())
            },
        )
        .await
    }

    async fn update_device_user_id(&self, device_id: i64, user_id: i64) -> ProtocolResult<bool> {
        self.run_blocking(
            "protocol_storage.postgres.update_device_user_id",
            move |conn| {
                let affected = diesel::sql_query(
                "UPDATE device_records SET user_id = $2 WHERE device_id = $1 AND expires_at > $3",
            )
            .bind::<diesel::sql_types::BigInt, _>(device_id)
            .bind::<diesel::sql_types::BigInt, _>(user_id)
            .bind::<diesel::sql_types::BigInt, _>(Self::now_ts())
            .execute(conn)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
                Ok(affected > 0)
            },
        )
        .await
    }

    async fn store_random(&self, random_key: &str, record: RandomRecord) -> ProtocolResult<()> {
        let key = random_key.to_string();
        self.run_blocking("protocol_storage.postgres.store_random", move |conn| {
            diesel::sql_query(
                "INSERT INTO randoms (random_key, random_value, device_id, created_at, expires_at) \
                 VALUES ($1, $2, $3, $4, $5) \
                 ON CONFLICT (random_key) DO UPDATE \
                 SET random_value = EXCLUDED.random_value, \
                     device_id = EXCLUDED.device_id, \
                     created_at = EXCLUDED.created_at, \
                     expires_at = EXCLUDED.expires_at",
            )
            .bind::<diesel::sql_types::Text, _>(key)
            .bind::<diesel::sql_types::Binary, _>(record.value)
            .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(record.device_id)
            .bind::<diesel::sql_types::BigInt, _>(record.created_at)
            .bind::<diesel::sql_types::BigInt, _>(record.expires_at)
            .execute(conn)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
            Ok(())
        })
        .await
    }

    async fn get_random(&self, random_key: &str) -> ProtocolResult<Option<RandomRecord>> {
        #[derive(QueryableByName)]
        struct RandomRow {
            #[diesel(sql_type = diesel::sql_types::Binary)]
            random_value: Vec<u8>,
            #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
            device_id: Option<i64>,
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            created_at: i64,
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            expires_at: i64,
        }

        let key = random_key.to_string();
        let now = Self::now_ts();
        self.run_blocking("protocol_storage.postgres.get_random", move |conn| {
            let result = diesel::sql_query(
                "SELECT random_value, device_id, created_at, expires_at \
                 FROM randoms WHERE random_key = $1 AND expires_at > $2",
            )
            .bind::<diesel::sql_types::Text, _>(key)
            .bind::<diesel::sql_types::BigInt, _>(now)
            .get_result::<RandomRow>(conn);

            match result {
                Ok(row) => Ok(Some(RandomRecord {
                    value: row.random_value,
                    device_id: row.device_id,
                    created_at: row.created_at,
                    expires_at: row.expires_at,
                })),
                Err(diesel::result::Error::NotFound) => Ok(None),
                Err(e) => Err(ProtocolError::InternalError(e.to_string())),
            }
        })
        .await
    }

    async fn delete_random(&self, random_key: &str) -> ProtocolResult<()> {
        let key = random_key.to_string();
        self.run_blocking("protocol_storage.postgres.delete_random", move |conn| {
            diesel::sql_query("DELETE FROM randoms WHERE random_key = $1")
                .bind::<diesel::sql_types::Text, _>(key)
                .execute(conn)
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
            Ok(())
        })
        .await
    }

    async fn cleanup_expired(&self) -> ProtocolResult<usize> {
        let now = Self::now_ts();
        self.run_blocking("protocol_storage.postgres.cleanup_expired", move |conn| {
            let deleted_records =
                diesel::sql_query("DELETE FROM device_records WHERE expires_at <= $1")
                    .bind::<diesel::sql_types::BigInt, _>(now)
                    .execute(conn)
                    .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

            let deleted_randoms = diesel::sql_query("DELETE FROM randoms WHERE expires_at <= $1")
                .bind::<diesel::sql_types::BigInt, _>(now)
                .execute(conn)
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

            Ok((deleted_records + deleted_randoms) as usize)
        })
        .await
    }

    async fn clear_all(&self) -> ProtocolResult<()> {
        self.run_blocking("protocol_storage.postgres.clear_all", move |conn| {
            diesel::sql_query("TRUNCATE TABLE randoms, device_records, device_ids")
                .execute(conn)
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
            Ok(())
        })
        .await
    }

    async fn get_stats(&self) -> ProtocolResult<StorageStats> {
        #[derive(QueryableByName)]
        struct CountRow {
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            count: i64,
        }

        let now = Self::now_ts();
        self.run_blocking("protocol_storage.postgres.get_stats", move |conn| {
            let device_count = diesel::sql_query(
                "SELECT COUNT(*)::BIGINT AS count FROM device_records WHERE expires_at > $1",
            )
            .bind::<diesel::sql_types::BigInt, _>(now)
            .get_result::<CountRow>(conn)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?
            .count as usize;

            let random_count = diesel::sql_query(
                "SELECT COUNT(*)::BIGINT AS count FROM randoms WHERE expires_at > $1",
            )
            .bind::<diesel::sql_types::BigInt, _>(now)
            .get_result::<CountRow>(conn)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?
            .count as usize;

            Ok(StorageStats {
                device_count,
                random_count,
            })
        })
        .await
    }
}
