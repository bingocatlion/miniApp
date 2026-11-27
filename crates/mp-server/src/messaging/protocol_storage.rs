#![allow(dead_code)]

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
#[cfg(feature = "protocol-storage-postgres")]
use diesel::pg::PgConnection;
#[cfg(feature = "protocol-storage-postgres")]
use diesel::prelude::*;
#[cfg(feature = "protocol-storage-postgres")]
use diesel::r2d2::{ConnectionManager, CustomizeConnection, Pool};
#[cfg(feature = "protocol-storage-postgres")]
use diesel::QueryableByName;
use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::server::{
    DeviceRecord, InMemoryServerStorage, RandomRecord, ServerStorage, StorageStats,
};

const DEFAULT_PROTOCOL_STORAGE_SLOW_QUERY_MS: u64 = 100;

/// Reserves the protocol ID using the verified device's tenant key, preserving prior bindings.
#[cfg(all(feature = "protocol-storage-postgres", feature = "diesel-backend"))]
pub fn register_platform_device_id(
    conn: &mut PgConnection,
    device_key_id: uuid::Uuid,
    tenant_key: &[u8; 32],
) -> Result<i64, crate::repository::RepositoryError> {
    use crate::repository::RepositoryError;
    use diesel::sql_types::{BigInt, Uuid as SqlUuid};

    #[derive(QueryableByName)]
    struct ReservedDeviceId {
        #[diesel(sql_type = BigInt)]
        device_id: i64,
    }

    let device_id = derive_platform_device_id(device_key_id, tenant_key)?;
    tracing::debug!(device_id, "reserving platform IM device ID");

    let now = PostgresServerStorageAdapter::now_ts();
    let reserved = diesel::sql_query(
        "INSERT INTO ab_im.device_ids (device_id, created_at, updated_at, device_key_id)
         SELECT $1, $2, $2, $3
         WHERE NOT EXISTS (SELECT 1 FROM ab_im.device_ids WHERE device_key_id = $3)
         ON CONFLICT DO NOTHING
         RETURNING device_id",
    )
    .bind::<BigInt, _>(device_id)
    .bind::<BigInt, _>(now)
    .bind::<SqlUuid, _>(device_key_id)
    .get_result::<ReservedDeviceId>(conn)
    .optional()?;
    let reserved = match reserved {
        Some(reserved) => Some(reserved),
        // A new statement can also see the binding won by a concurrent insert.
        None => diesel::sql_query(
            "UPDATE ab_im.device_ids SET updated_at = greatest(updated_at, $2)
             WHERE device_key_id = $1 RETURNING device_id",
        )
        .bind::<SqlUuid, _>(device_key_id)
        .bind::<BigInt, _>(now)
        .get_result::<ReservedDeviceId>(conn)
        .optional()?,
    };
    if let Some(reserved) = reserved {
        tracing::debug!(
            device_id = reserved.device_id,
            "reserved platform IM device ID"
        );
        Ok(reserved.device_id)
    } else {
        tracing::warn!(device_id, "platform IM device ID collision");
        Err(RepositoryError::AlreadyExists(
            "IM device ID is already reserved".into(),
        ))
    }
}

/// Derives the ADR-0001 candidate, leaving collision and legacy binding handling to the database.
#[cfg(feature = "diesel-backend")]
pub(crate) fn derive_platform_device_id(
    device_key_id: uuid::Uuid,
    tenant_key: &[u8; 32],
) -> Result<i64, crate::repository::RepositoryError> {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    if device_key_id.is_nil() {
        return Err(crate::repository::RepositoryError::Validation(
            "invalid platform device key".into(),
        ));
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(tenant_key).expect("HMAC accepts a 32-byte key");
    mac.update(b"imdev\0");
    mac.update(device_key_id.as_bytes());
    let mut prefix = [0_u8; 8];
    prefix.copy_from_slice(&mac.finalize().into_bytes()[..8]);
    Ok((i64::from_be_bytes(prefix) & i64::MAX).max(1))
}

/// Protocol (device/handshake) storage backend.
///
/// Migration S2 (Q8): the embedded redb server storage was removed; PostgreSQL is the only
/// durable backend and the default. `Memory` remains for tests and single-process tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolStorageBackend {
    Memory,
    Postgres,
}

impl ProtocolStorageBackend {
    /// Resolve the backend from `PROTOCOL_STORAGE_BACKEND` (unset/unknown/legacy `redb` -> Postgres).
    pub fn from_env() -> Self {
        let backend = std::env::var("PROTOCOL_STORAGE_BACKEND")
            .unwrap_or_else(|_| "postgres".to_string())
            .to_lowercase();
        let resolved = match backend.as_str() {
            "memory" | "inmemory" => Self::Memory,
            "postgres" | "postgresql" => Self::Postgres,
            other => {
                tracing::warn!(
                    "Unsupported PROTOCOL_STORAGE_BACKEND={} (redb was removed), using postgres",
                    other
                );
                Self::Postgres
            }
        };
        tracing::debug!(requested = %backend, ?resolved, "protocol storage backend resolved");
        resolved
    }
}

#[derive(Debug, Clone)]
pub struct ProtocolStorageConfig {
    pub backend: ProtocolStorageBackend,
    pub postgres_url: Option<String>,
}

impl ProtocolStorageConfig {
    pub fn from_env() -> Self {
        Self {
            backend: ProtocolStorageBackend::from_env(),
            postgres_url: std::env::var("PROTOCOL_STORAGE_POSTGRES_URL")
                .ok()
                .or_else(|| std::env::var("DATABASE_URL").ok()),
        }
    }
}

fn protocol_storage_slow_query_threshold() -> Option<Duration> {
    protocol_storage_slow_query_threshold_from_env_value(
        std::env::var("PROTOCOL_STORAGE_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

fn protocol_storage_slow_query_threshold_from_env_value(value: Option<&str>) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_PROTOCOL_STORAGE_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

fn protocol_storage_operation_is_slow(elapsed: Duration, threshold: Option<Duration>) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

fn log_protocol_storage_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !protocol_storage_operation_is_slow(elapsed, threshold) {
        return;
    }

    let elapsed_ms = elapsed.as_millis() as u64;
    let threshold_ms = threshold.unwrap_or_default().as_millis() as u64;
    let repository = "protocol_storage";
    tracing::warn!(
        target: "repository_slow_query",
        backend,
        repository,
        op_name,
        elapsed_ms,
        threshold_ms,
        "protocol storage slow query"
    );
}

#[derive(Clone)]
pub struct SharedServerStorage {
    inner: Arc<dyn ServerStorage>,
}

impl SharedServerStorage {
    pub fn new(inner: Arc<dyn ServerStorage>) -> Self {
        Self { inner }
    }

    pub fn inner(&self) -> Arc<dyn ServerStorage> {
        Arc::clone(&self.inner)
    }
}

#[async_trait]
impl ServerStorage for SharedServerStorage {
    async fn device_id_exists(&self, device_id: i64) -> ProtocolResult<bool> {
        self.inner.device_id_exists(device_id).await
    }

    async fn store_device_id(&self, device_id: i64) -> ProtocolResult<()> {
        self.inner.store_device_id(device_id).await
    }

    async fn get_all_device_ids(&self) -> ProtocolResult<Vec<i64>> {
        self.inner.get_all_device_ids().await
    }

    async fn store_device_record(&self, record: DeviceRecord) -> ProtocolResult<()> {
        self.inner.store_device_record(record).await
    }

    async fn get_device_record(&self, device_id: i64) -> ProtocolResult<Option<DeviceRecord>> {
        self.inner.get_device_record(device_id).await
    }

    async fn delete_device_record(&self, device_id: i64) -> ProtocolResult<()> {
        self.inner.delete_device_record(device_id).await
    }

    async fn get_all_device_records(&self) -> ProtocolResult<Vec<DeviceRecord>> {
        self.inner.get_all_device_records().await
    }

    async fn update_device_user_id(&self, device_id: i64, user_id: i64) -> ProtocolResult<bool> {
        self.inner.update_device_user_id(device_id, user_id).await
    }

    async fn store_random(&self, random_key: &str, record: RandomRecord) -> ProtocolResult<()> {
        self.inner.store_random(random_key, record).await
    }

    async fn get_random(&self, random_key: &str) -> ProtocolResult<Option<RandomRecord>> {
        self.inner.get_random(random_key).await
    }

    async fn delete_random(&self, random_key: &str) -> ProtocolResult<()> {
        self.inner.delete_random(random_key).await
    }

    async fn cleanup_expired(&self) -> ProtocolResult<usize> {
        self.inner.cleanup_expired().await
    }

    async fn clear_all(&self) -> ProtocolResult<()> {
        self.inner.clear_all().await
    }

    async fn get_stats(&self) -> ProtocolResult<StorageStats> {
        self.inner.get_stats().await
    }
}

#[cfg(feature = "protocol-storage-postgres")]
#[derive(Clone)]
struct PostgresServerStorageAdapter {
    pool: Arc<Pool<ConnectionManager<PgConnection>>>,
}

/// Pins all checkouts of the dedicated protocol pool to the migrated relations.
#[cfg(feature = "protocol-storage-postgres")]
#[derive(Debug)]
struct ImProtocolSearchPath;

#[cfg(feature = "protocol-storage-postgres")]
impl CustomizeConnection<PgConnection, diesel::r2d2::Error> for ImProtocolSearchPath {
    fn on_acquire(&self, conn: &mut PgConnection) -> Result<(), diesel::r2d2::Error> {
        use diesel::connection::SimpleConnection;

        conn.batch_execute("SET search_path = pg_catalog, ab_im")
            .map_err(diesel::r2d2::Error::QueryError)
    }
}

#[cfg(feature = "protocol-storage-postgres")]
impl PostgresServerStorageAdapter {
    /// Opens PostgreSQL protocol storage and initializes legacy standalone databases only.
    fn new(database_url: &str) -> ProtocolResult<Self> {
        #[cfg(feature = "diesel-backend")]
        let migrated = {
            let mut probe = PgConnection::establish(database_url)
                .map_err(|error| ProtocolError::InternalError(error.to_string()))?;
            crate::db::im_schema_installed(&mut probe)
                .map_err(|error| ProtocolError::InternalError(error.to_string()))?
        };
        #[cfg(not(feature = "diesel-backend"))]
        let migrated = false;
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

#[cfg(feature = "protocol-storage-postgres")]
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

pub fn build_protocol_storage(
    config: &ProtocolStorageConfig,
) -> ProtocolResult<SharedServerStorage> {
    match config.backend {
        ProtocolStorageBackend::Memory => Ok(SharedServerStorage::new(Arc::new(
            InMemoryServerStorage::new(),
        ))),
        #[cfg(not(feature = "protocol-storage-postgres"))]
        ProtocolStorageBackend::Postgres => Err(ProtocolError::InternalError(
            "postgres protocol storage requires the `protocol-storage-postgres` feature"
                .to_string(),
        )),
        #[cfg(feature = "protocol-storage-postgres")]
        ProtocolStorageBackend::Postgres => {
            let database_url = config.postgres_url.clone().ok_or_else(|| {
                ProtocolError::InternalError(
                    "postgres backend requires PROTOCOL_STORAGE_POSTGRES_URL or DATABASE_URL"
                        .to_string(),
                )
            })?;
            let storage = PostgresServerStorageAdapter::new(&database_url)?;
            Ok(SharedServerStorage::new(Arc::new(storage)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Write};
    use std::sync::{Mutex, OnceLock};

    use tracing_subscriber::fmt::MakeWriter;

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    #[derive(Clone, Default)]
    struct CapturedLogs {
        bytes: Arc<Mutex<Vec<u8>>>,
    }

    impl CapturedLogs {
        fn text(&self) -> String {
            let bytes = self.bytes.lock().expect("captured logs mutex poisoned");
            String::from_utf8(bytes.clone()).expect("captured logs should be utf-8")
        }
    }

    struct CapturedLogWriter {
        bytes: Arc<Mutex<Vec<u8>>>,
    }

    impl Write for CapturedLogWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.bytes
                .lock()
                .expect("captured logs mutex poisoned")
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for CapturedLogs {
        type Writer = CapturedLogWriter;

        fn make_writer(&'a self) -> Self::Writer {
            CapturedLogWriter {
                bytes: Arc::clone(&self.bytes),
            }
        }
    }

    struct EnvVarGuard {
        key: &'static str,
        original: Option<String>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, value: Option<&str>) -> Self {
            let original = std::env::var(key).ok();
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
            Self { key, original }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            if let Some(value) = &self.original {
                std::env::set_var(self.key, value);
            } else {
                std::env::remove_var(self.key);
            }
        }
    }

    fn build_memory_storage_for_test() -> SharedServerStorage {
        build_protocol_storage(&ProtocolStorageConfig {
            backend: ProtocolStorageBackend::Memory,
            postgres_url: None,
        })
        .expect("build memory storage")
    }

    fn build_unique_suffix() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .try_into()
            .unwrap_or(i64::MAX)
    }

    async fn assert_device_and_random_roundtrip_for_storage(
        storage: &(dyn ServerStorage + Send + Sync),
        backend_label: &str,
    ) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let suffix = build_unique_suffix().abs();
        let base_device_id = now
            .saturating_mul(10_000)
            .saturating_add((suffix % 9_000) + 1000);
        let device_record = DeviceRecord {
            device_id: base_device_id,
            symmetric_key: vec![1, 2, 3, 4],
            device_info: Some(format!("{}-test-device", backend_label)),
            user_id: Some(42),
            created_at: now,
            expires_at: now + 3600,
        };
        let random_key = format!("protocol-{}-test-random-{}", backend_label, base_device_id);
        let random_record = RandomRecord {
            value: vec![7, 8, 9],
            device_id: Some(base_device_id),
            created_at: now,
            expires_at: now + 3600,
        };

        storage
            .store_device_id(base_device_id)
            .await
            .expect("store id");
        assert!(storage
            .device_id_exists(base_device_id)
            .await
            .expect("device exists"));

        storage
            .store_device_record(device_record.clone())
            .await
            .expect("store device record");
        let loaded = storage
            .get_device_record(base_device_id)
            .await
            .expect("load device record")
            .expect("device record should exist");
        assert_eq!(loaded.device_id, device_record.device_id);
        assert_eq!(loaded.symmetric_key, device_record.symmetric_key);
        assert_eq!(loaded.device_info, device_record.device_info);
        assert_eq!(loaded.user_id, device_record.user_id);

        assert!(storage
            .update_device_user_id(base_device_id, 99)
            .await
            .expect("update user id"));
        let updated = storage
            .get_device_record(base_device_id)
            .await
            .expect("load updated device")
            .expect("updated device should exist");
        assert_eq!(updated.user_id, Some(99));

        storage
            .store_random(&random_key, random_record.clone())
            .await
            .expect("store random");
        let loaded_random = storage
            .get_random(&random_key)
            .await
            .expect("load random")
            .expect("random should exist");
        assert_eq!(loaded_random.value, random_record.value);
        assert_eq!(loaded_random.device_id, random_record.device_id);

        let stats = storage.get_stats().await.expect("stats");
        assert!(stats.device_count >= 1);
        assert!(stats.random_count >= 1);

        storage
            .delete_random(&random_key)
            .await
            .expect("delete random");
        storage
            .delete_device_record(base_device_id)
            .await
            .expect("delete device record");
    }

    async fn assert_cleanup_expired_for_storage(
        storage: &(dyn ServerStorage + Send + Sync),
        backend_label: &str,
    ) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let suffix = build_unique_suffix().abs();
        let expired_device_id = now
            .saturating_mul(10_000)
            .saturating_add((suffix % 9_000) + 2000);
        let expired_key = format!(
            "protocol-{}-expired-random-{}",
            backend_label, expired_device_id
        );

        storage
            .store_device_record(DeviceRecord {
                device_id: expired_device_id,
                symmetric_key: vec![3, 1, 4],
                device_info: Some(format!("{}-expired-device", backend_label)),
                user_id: Some(1),
                created_at: now - 3600,
                expires_at: now - 1,
            })
            .await
            .expect("store expired device");

        storage
            .store_random(
                &expired_key,
                RandomRecord {
                    value: vec![5, 6, 7],
                    device_id: Some(expired_device_id),
                    created_at: now - 3600,
                    expires_at: now - 1,
                },
            )
            .await
            .expect("store expired random");

        let _ = storage.cleanup_expired().await.expect("cleanup expired");

        let device = storage
            .get_device_record(expired_device_id)
            .await
            .expect("load device after cleanup");
        let random = storage
            .get_random(&expired_key)
            .await
            .expect("load random after cleanup");
        assert!(device.is_none());
        assert!(random.is_none());

        storage
            .delete_random(&expired_key)
            .await
            .expect("cleanup leftover random");
        storage
            .delete_device_record(expired_device_id)
            .await
            .expect("cleanup leftover device");
    }

    #[test]
    fn protocol_storage_backend_unknown_falls_back_to_postgres() {
        let _lock = env_lock().lock().expect("env lock poisoned");
        let _guard = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("unknown-backend"));
        assert_eq!(
            ProtocolStorageBackend::from_env(),
            ProtocolStorageBackend::Postgres
        );
    }

    #[test]
    fn protocol_storage_backend_defaults_to_postgres_when_unset() {
        let _lock = env_lock().lock().expect("env lock poisoned");
        let _guard = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", None);
        assert_eq!(
            ProtocolStorageBackend::from_env(),
            ProtocolStorageBackend::Postgres
        );
    }

    #[test]
    fn protocol_storage_backend_redb_is_no_longer_supported() {
        // Migration S2 (Q8): embedded redb server storage removed; PostgreSQL is authoritative.
        let _lock = env_lock().lock().expect("env lock poisoned");
        let _guard = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("redb"));
        assert_eq!(
            ProtocolStorageBackend::from_env(),
            ProtocolStorageBackend::Postgres
        );
    }

    #[test]
    fn protocol_storage_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            protocol_storage_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_PROTOCOL_STORAGE_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            protocol_storage_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            protocol_storage_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            protocol_storage_slow_query_threshold_from_env_value(Some("not-a-number")),
            Some(Duration::from_millis(
                DEFAULT_PROTOCOL_STORAGE_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn protocol_storage_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!protocol_storage_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(protocol_storage_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!protocol_storage_operation_is_slow(
            Duration::from_millis(10_000),
            None
        ));
    }

    #[test]
    fn protocol_storage_slow_query_log_is_filterable_and_sanitized_json() {
        let captured = CapturedLogs::default();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .with_writer(captured.clone())
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            log_protocol_storage_slow_operation(
                "postgres",
                "protocol_storage.postgres.get_device_record",
                Duration::from_millis(5),
                Some(Duration::from_millis(1)),
            );
        });

        let output = captured.text();
        assert!(
            output.contains("\"target\":\"repository_slow_query\""),
            "protocol storage slow-query logs must use the shared route target: {output}"
        );
        assert!(output.contains("\"message\":\"protocol storage slow query\""));
        assert!(output.contains("\"backend\":\"postgres\""));
        assert!(output.contains("\"repository\":\"protocol_storage\""));
        assert!(output.contains("\"op_name\":\"protocol_storage.postgres.get_device_record\""));
        assert!(output.contains("\"elapsed_ms\":5"));
        assert!(output.contains("\"threshold_ms\":1"));
        assert!(
            !output.contains("select ")
                && !output.contains("insert ")
                && !output.contains("update ")
                && !output.contains("delete ")
                && !output.contains("symmetric_key")
                && !output.contains("random_value"),
            "protocol storage slow-query logs must not include raw SQL or protocol payloads: {output}"
        );
    }

    #[test]
    fn protocol_storage_slow_query_logs_disable_when_threshold_is_zero() {
        let captured = CapturedLogs::default();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .with_writer(captured.clone())
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            log_protocol_storage_slow_operation(
                "postgres",
                "protocol_storage.postgres.get_device_record",
                Duration::from_millis(100),
                None,
            );
        });

        assert!(
            captured.text().trim().is_empty(),
            "disabled protocol storage slow-query thresholds must not emit logs"
        );
    }

    #[tokio::test]
    async fn memory_backend_device_and_random_roundtrip() {
        let storage = build_memory_storage_for_test();
        assert_device_and_random_roundtrip_for_storage(storage.inner().as_ref(), "memory").await;
    }

    #[tokio::test]
    async fn memory_backend_cleanup_expired_records() {
        let storage = build_memory_storage_for_test();
        assert_cleanup_expired_for_storage(storage.inner().as_ref(), "memory").await;
    }

    #[cfg(feature = "protocol-storage-postgres")]
    #[test]
    fn protocol_storage_backend_postgres_enabled() {
        let _lock = env_lock().lock().expect("env lock poisoned");
        let _guard = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("postgres"));
        assert_eq!(
            ProtocolStorageBackend::from_env(),
            ProtocolStorageBackend::Postgres
        );
    }

    #[cfg(feature = "protocol-storage-postgres")]
    #[test]
    fn postgres_backend_requires_url() {
        let _lock = env_lock().lock().expect("env lock poisoned");
        let _guard_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("postgres"));
        let _guard_url = EnvVarGuard::set("PROTOCOL_STORAGE_POSTGRES_URL", None);
        let _guard_db_url = EnvVarGuard::set("DATABASE_URL", None);

        let result = build_protocol_storage(&ProtocolStorageConfig::from_env());
        assert!(result.is_err());
    }

    #[cfg(feature = "protocol-storage-postgres")]
    fn try_postgres_storage_for_test() -> Option<PostgresServerStorageAdapter> {
        let _lock = env_lock().lock().ok()?;
        let database_url = std::env::var("PROTOCOL_STORAGE_POSTGRES_URL")
            .ok()
            .or_else(|| std::env::var("DATABASE_URL").ok());

        let Some(database_url) = database_url else {
            println!(
                "⚠️ Skipping protocol postgres storage tests: PROTOCOL_STORAGE_POSTGRES_URL/DATABASE_URL not set"
            );
            return None;
        };

        match PostgresServerStorageAdapter::new(&database_url) {
            Ok(storage) => Some(storage),
            Err(error) => {
                println!(
                    "⚠️ Skipping protocol postgres storage tests: initialization failed: {}",
                    error
                );
                None
            }
        }
    }

    #[cfg(feature = "protocol-storage-postgres")]
    #[tokio::test]
    async fn postgres_backend_device_and_random_roundtrip() {
        let Some(storage) = try_postgres_storage_for_test() else {
            return;
        };
        assert_device_and_random_roundtrip_for_storage(&storage, "postgres").await;
    }

    #[cfg(feature = "protocol-storage-postgres")]
    #[tokio::test]
    async fn postgres_backend_cleanup_expired_records() {
        let Some(storage) = try_postgres_storage_for_test() else {
            return;
        };
        assert_cleanup_expired_for_storage(&storage, "postgres").await;
    }
}
