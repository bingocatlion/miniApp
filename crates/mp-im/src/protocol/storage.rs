//! Shared memory and PostgreSQL storage for protocol device records and handshake state.

use std::sync::Arc;
#[cfg(any(feature = "postgres", test))]
use std::time::Duration;

use async_trait::async_trait;
use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::server::{
    DeviceRecord, InMemoryServerStorage, RandomRecord, ServerStorage, StorageStats,
};

#[cfg(feature = "postgres")]
mod postgres;
#[cfg(feature = "postgres")]
pub use postgres::im_schema_installed;
#[cfg(feature = "postgres")]
use postgres::PostgresServerStorageAdapter;

#[cfg(any(feature = "postgres", test))]
const DEFAULT_PROTOCOL_STORAGE_SLOW_QUERY_MS: u64 = 100;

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

/// Selects a storage backend and its connection URL when PostgreSQL is enabled.
#[derive(Debug, Clone)]
pub struct ProtocolStorageConfig {
    pub backend: ProtocolStorageBackend,
    pub postgres_url: Option<String>,
}

impl ProtocolStorageConfig {
    /// Reads the existing protocol-storage settings from the environment.
    pub fn from_env() -> Self {
        Self {
            backend: ProtocolStorageBackend::from_env(),
            postgres_url: std::env::var("PROTOCOL_STORAGE_POSTGRES_URL")
                .ok()
                .or_else(|| std::env::var("DATABASE_URL").ok()),
        }
    }
}

#[cfg(feature = "postgres")]
fn protocol_storage_slow_query_threshold() -> Option<Duration> {
    protocol_storage_slow_query_threshold_from_env_value(
        std::env::var("PROTOCOL_STORAGE_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

#[cfg(any(feature = "postgres", test))]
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

#[cfg(any(feature = "postgres", test))]
fn protocol_storage_operation_is_slow(elapsed: Duration, threshold: Option<Duration>) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

#[cfg(any(feature = "postgres", test))]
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

/// Lets a protocol host inject any implementation of `ServerStorage`.
#[derive(Clone)]
pub struct SharedServerStorage {
    inner: Arc<dyn ServerStorage>,
}

impl SharedServerStorage {
    /// Wraps a storage implementation for the generic protocol server.
    pub fn new(inner: Arc<dyn ServerStorage>) -> Self {
        Self { inner }
    }

    /// Returns another reference to the injected backend.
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

/// Opens the configured backend, retaining storage compatibility for existing hosts.
pub fn build_protocol_storage(
    config: &ProtocolStorageConfig,
) -> ProtocolResult<SharedServerStorage> {
    match config.backend {
        ProtocolStorageBackend::Memory => Ok(SharedServerStorage::new(Arc::new(
            InMemoryServerStorage::new(),
        ))),
        #[cfg(not(feature = "postgres"))]
        ProtocolStorageBackend::Postgres => Err(ProtocolError::InternalError(
            "postgres protocol storage requires the `postgres` feature".to_string(),
        )),
        #[cfg(feature = "postgres")]
        ProtocolStorageBackend::Postgres => {
            let database_url = config.postgres_url.as_deref().ok_or_else(|| {
                ProtocolError::InternalError(
                    "postgres backend requires PROTOCOL_STORAGE_POSTGRES_URL or DATABASE_URL"
                        .to_string(),
                )
            })?;
            let storage = PostgresServerStorageAdapter::new(database_url)?;
            Ok(SharedServerStorage::new(Arc::new(storage)))
        }
    }
}

/// Opens the migrated IM protocol tables on a dedicated pool without running DDL.
///
/// Runtime checkouts use the IM schema regardless of the caller's default PostgreSQL search path.
#[cfg(feature = "postgres")]
pub fn open_migrated_postgres(database_url: &str) -> ProtocolResult<Arc<dyn ServerStorage>> {
    Ok(Arc::new(PostgresServerStorageAdapter::open_migrated(
        database_url,
    )?))
}

#[cfg(test)]
mod tests;
