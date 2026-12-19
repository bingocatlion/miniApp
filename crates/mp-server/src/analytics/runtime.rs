use std::sync::Arc;

use async_trait::async_trait;
#[cfg(any(feature = "analytics-clickhouse", feature = "analytics-duckdb"))]
use tokio::sync::OnceCell;

use super::{
    AnalyticsBackend, AnalyticsError, AnalyticsWriter, NoopAnalytics, NormalizedAnalyticsEvent,
};
use crate::config::AnalyticsConfig;
use crate::health::{self, FnProbe, ProbeState, ReadinessProbe};

/// Holds the configured analytics backend for both the worker and readiness probes.
pub struct AnalyticsRuntime {
    storage: AnalyticsStorage,
}

/// Backend configuration and its lazily initialized connection.
enum AnalyticsStorage {
    Disabled,
    #[cfg(feature = "analytics-duckdb")]
    DuckDb {
        directory: std::path::PathBuf,
        store: OnceCell<super::DuckDbAnalyticsStore>,
        last_maintenance: std::sync::atomic::AtomicI32,
    },
    #[cfg(feature = "analytics-clickhouse")]
    ClickHouse(Box<ClickHouseStorage>),
}

/// Client settings and the ClickHouse store initialized on first use.
#[cfg(feature = "analytics-clickhouse")]
struct ClickHouseStorage {
    client: clickhouse::Client,
    cluster: Option<String>,
    store: OnceCell<super::ClickHouseAnalyticsStore>,
}

impl AnalyticsRuntime {
    /// Configures a lazy backend without connecting at process startup.
    pub fn new(
        backend: AnalyticsBackend,
        _config: &AnalyticsConfig,
    ) -> Result<Self, AnalyticsError> {
        let storage = match backend {
            AnalyticsBackend::None => AnalyticsStorage::Disabled,
            #[cfg(feature = "analytics-duckdb")]
            AnalyticsBackend::DuckDB => AnalyticsStorage::DuckDb {
                directory: std::path::PathBuf::from(&_config.duckdb.directory),
                store: OnceCell::new(),
                last_maintenance: std::sync::atomic::AtomicI32::new(i32::MIN),
            },
            #[cfg(feature = "analytics-clickhouse")]
            AnalyticsBackend::ClickHouse => {
                let options = &_config.clickhouse;
                let client = clickhouse::Client::default()
                    .with_url(&options.url)
                    .with_database(&options.database)
                    .with_user(&options.user)
                    .with_password(options.password.expose());
                AnalyticsStorage::ClickHouse(Box::new(ClickHouseStorage {
                    client,
                    cluster: options.cluster.clone().filter(|name| !name.is_empty()),
                    store: OnceCell::new(),
                }))
            }
            #[allow(unreachable_patterns)]
            _ => {
                return Err(AnalyticsError::Configuration(
                    "configured analytics backend requires a Cargo feature".into(),
                ))
            }
        };
        Ok(Self { storage })
    }

    /// Indicates whether outbox events should reach a backend.
    pub fn enabled(&self) -> bool {
        !matches!(self.storage, AnalyticsStorage::Disabled)
    }

    /// Provides a bounded telemetry label for the configured delivery backend.
    #[cfg(feature = "diesel-backend")]
    pub(super) fn flush_metric_backend(&self) -> Option<&'static str> {
        match self.storage {
            AnalyticsStorage::Disabled => None,
            #[cfg(feature = "analytics-duckdb")]
            AnalyticsStorage::DuckDb { .. } => Some("duckdb"),
            #[cfg(feature = "analytics-clickhouse")]
            AnalyticsStorage::ClickHouse(_) => Some("clickhouse"),
        }
    }

    /// Reports disabled, ready, or degraded for the selected analytics backend.
    pub fn readiness_probe(self: &Arc<Self>) -> Arc<dyn ReadinessProbe> {
        if !self.enabled() {
            return health::disabled_probe("analytics");
        }
        let runtime = self.clone();
        Arc::new(FnProbe::new("analytics", move || {
            let runtime = runtime.clone();
            Box::pin(async move {
                if runtime.health().await.is_ok() {
                    ProbeState::Ok
                } else {
                    ProbeState::Down("analytics backend unavailable".into())
                }
            })
        }))
    }

    /// Opens the backend on demand. Failed initialization remains retryable.
    async fn sink(&self) -> Result<&dyn AnalyticsWriter, AnalyticsError> {
        match &self.storage {
            AnalyticsStorage::Disabled => Ok(&NoopAnalytics),
            #[cfg(feature = "analytics-duckdb")]
            AnalyticsStorage::DuckDb {
                directory, store, ..
            } => Ok(open_duckdb(directory, store).await?),
            #[cfg(feature = "analytics-clickhouse")]
            AnalyticsStorage::ClickHouse(storage) => Ok(storage
                .store
                .get_or_try_init(|| async {
                    super::ClickHouseAnalyticsStore::open(
                        storage.client.clone(),
                        storage.cluster.as_deref(),
                    )
                    .await
                    .map_err(|_| {
                        AnalyticsError::Connection(
                            "ClickHouse analytics initialization failed".into(),
                        )
                    })
                })
                .await?),
        }
    }

    /// Avoids loading the complete set of plans after maintenance succeeded for the UTC day.
    #[cfg(all(feature = "diesel-backend", feature = "analytics-duckdb"))]
    pub(super) fn duckdb_maintenance_due(&self, now: chrono::DateTime<chrono::Utc>) -> bool {
        use chrono::Datelike;
        use std::sync::atomic::Ordering;
        match &self.storage {
            AnalyticsStorage::DuckDb {
                last_maintenance, ..
            } => last_maintenance.load(Ordering::Relaxed) < now.num_days_from_ce(),
            _ => false,
        }
    }

    /// Applies daily retention and weekly checkpoints off the async executor threads.
    #[cfg(all(feature = "diesel-backend", feature = "analytics-duckdb"))]
    pub(super) async fn maintain_duckdb(
        &self,
        now: chrono::DateTime<chrono::Utc>,
        plans: std::collections::BTreeMap<uuid::Uuid, std::num::NonZeroU16>,
    ) -> Result<(), AnalyticsError> {
        use chrono::Datelike;
        use std::sync::atomic::Ordering;
        if let AnalyticsStorage::DuckDb {
            directory,
            store,
            last_maintenance,
        } = &self.storage
        {
            let store = open_duckdb(directory, store).await?.clone();
            tokio::task::spawn_blocking(move || store.maintain_retention(now, &plans))
                .await
                .map_err(|_| {
                    AnalyticsError::Connection("DuckDB maintenance task failed".into())
                })??;
            last_maintenance.fetch_max(now.num_days_from_ce(), Ordering::Relaxed);
        }
        Ok(())
    }
}

/// Initializes or shares the file-backed store off the async executor threads.
#[cfg(feature = "analytics-duckdb")]
async fn open_duckdb<'a>(
    directory: &std::path::Path,
    store: &'a OnceCell<super::DuckDbAnalyticsStore>,
) -> Result<&'a super::DuckDbAnalyticsStore, AnalyticsError> {
    store
        .get_or_try_init(|| async {
            let directory = directory.to_path_buf();
            tokio::task::spawn_blocking(move || super::DuckDbAnalyticsStore::open(&directory))
                .await
                .map_err(|_| {
                    AnalyticsError::Connection("DuckDB initialization task failed".into())
                })?
        })
        .await
}

#[async_trait]
impl AnalyticsWriter for AnalyticsRuntime {
    /// Flushes the normalized batch into the configured backend.
    async fn write_batch_idempotent(
        &self,
        events: &[NormalizedAnalyticsEvent],
    ) -> Result<(), AnalyticsError> {
        self.sink().await?.write_batch_idempotent(events).await
    }

    /// Checks the same selected sink used by the flusher.
    async fn health(&self) -> Result<(), AnalyticsError> {
        self.sink().await?.health().await
    }
}
