//! Fenced PostgreSQL outbox delivery to the configured analytics backend.

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use diesel::pg::PgConnection;
use tokio::runtime::Handle;

use super::{AnalyticsRuntime, AnalyticsWriter, NormalizedAnalyticsEvent};
use crate::config::AnalyticsOutboxConfig;
use crate::outbox::relay::{OutboxSource, PostgresOutboxSource};
use crate::repository::RepositoryError;
use crate::worker::{Worker, WorkerCtx, WorkerError};

mod postgres;

const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

type Clock = dyn Fn() -> DateTime<Utc> + Send + Sync;

/// Flushes one bounded analytics outbox batch under the global lease.
pub struct AnalyticsFlusher {
    writer: Option<Arc<dyn AnalyticsWriter>>,
    metric_backend: Option<&'static str>,
    clock: Arc<Clock>,
    policy: AnalyticsOutboxConfig,
    #[cfg(feature = "analytics-duckdb")]
    runtime: Option<Arc<AnalyticsRuntime>>,
}

impl AnalyticsFlusher {
    /// Applies the validated process-wide delivery and outbox retention policy.
    pub fn with_outbox_policy(mut self, policy: AnalyticsOutboxConfig) -> Self {
        self.policy = policy;
        self
    }

    /// Uses the configured sink, or acknowledges directly when analytics is disabled.
    pub fn new(writer: Option<Arc<dyn AnalyticsWriter>>) -> Self {
        Self {
            writer,
            metric_backend: None,
            clock: Arc::new(Utc::now),
            policy: AnalyticsOutboxConfig::default(),
            #[cfg(feature = "analytics-duckdb")]
            runtime: None,
        }
    }

    /// Uses the process backend and schedules the file store's retention maintenance.
    pub fn configured(runtime: Arc<AnalyticsRuntime>) -> Self {
        Self {
            writer: runtime
                .enabled()
                .then(|| runtime.clone() as Arc<dyn AnalyticsWriter>),
            metric_backend: runtime.flush_metric_backend(),
            clock: Arc::new(Utc::now),
            policy: AnalyticsOutboxConfig::default(),
            #[cfg(feature = "analytics-duckdb")]
            runtime: Some(runtime),
        }
    }

    /// Supplies the clock used for durable retries and retention.
    pub fn with_clock(mut self, clock: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) -> Self {
        self.clock = Arc::new(clock);
        self
    }

    /// Runs due DuckDB maintenance under the lease, independently of flushed PostgreSQL rows.
    #[cfg(feature = "analytics-duckdb")]
    async fn maintain_runtime(&self, ctx: &WorkerCtx) -> Result<(), WorkerError> {
        let now = (self.clock)();
        let Some(runtime) = self
            .runtime
            .as_ref()
            .filter(|runtime| runtime.duckdb_maintenance_due(now))
            .cloned()
        else {
            return Ok(());
        };
        let handle = Handle::current();
        let result = ctx
            .tx_blocking(move |conn| {
                let mut plans = postgres::load_plans(conn, None)?;
                let system_tenant = uuid::Uuid::nil();
                if !plans.contains_key(&system_tenant) {
                    plans.extend(postgres::load_plans(conn, Some(&[system_tenant]))?);
                }
                handle.block_on(async {
                    let maintenance =
                        tokio::time::timeout(WRITE_TIMEOUT, runtime.maintain_duckdb(now, plans));
                    if matches!(maintenance.await, Ok(Ok(()))) {
                        Ok(())
                    } else {
                        Err(RepositoryError::Connection(
                            "DuckDB analytics maintenance unavailable".into(),
                        ))
                    }
                })
            })
            .await;
        match result {
            Ok(()) => Ok(()),
            Err(WorkerError::LeaseLost) => Err(WorkerError::LeaseLost),
            Err(_) => {
                tracing::warn!("DuckDB analytics maintenance will be retried");
                Ok(())
            }
        }
    }
}

#[async_trait]
impl Worker for AnalyticsFlusher {
    /// Global lease shared by all analytics flusher instances.
    fn name(&self) -> &'static str {
        crate::worker::metrics::ANALYTICS_FLUSHER_LEASE_NAME
    }

    /// Worker role for the analytics outbox and checkpoint.
    fn domain(&self) -> &'static str {
        "analytics"
    }

    /// Polls each second when no full batch remains.
    fn interval(&self) -> Duration {
        Duration::from_secs(1)
    }

    /// Caps each select at the supported analytics batch size.
    fn batch_limit(&self) -> usize {
        self.policy.flush_batch()
    }

    /// Flushes one bounded batch and records the disposition of each row.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let writer = self.writer.clone();
        let clock = self.clock.clone();
        let runtime = Handle::current();
        let policy = self.policy;
        let outcome = ctx
            .tx_blocking(move |conn| {
                flush(conn, writer.as_deref(), clock.as_ref(), &runtime, policy)
            })
            .await?;
        crate::worker::metrics::record_outbox_backlog("analytics", outcome.pending, outcome.lag);
        if let Some(backend) = self.metric_backend {
            crate::worker::metrics::record_analytics_flush_lag(backend, outcome.lag);
        }
        if outcome.retried > 0 {
            tracing::warn!(
                retried = outcome.retried,
                "analytics backend write failed; durable retries scheduled"
            );
        }
        tracing::debug!(
            selected = outcome.selected,
            poisoned = outcome.poisoned,
            pending = outcome.pending,
            expired = outcome.expired,
            orphan_keys = outcome.orphan_keys,
            "analytics outbox batch committed"
        );
        #[cfg(feature = "analytics-duckdb")]
        self.maintain_runtime(ctx).await?;
        Ok(outcome.selected)
    }
}

/// Records committed dispositions for metrics and worker scheduling.
#[derive(Default)]
struct FlushOutcome {
    selected: usize,
    poisoned: usize,
    retried: usize,
    expired: usize,
    orphan_keys: usize,
    pending: i64,
    lag: i64,
}

/// Keeps selected records locked and the lease fenced while writing to the sink.
fn flush(
    conn: &mut PgConnection,
    writer: Option<&dyn AnalyticsWriter>,
    clock: &Clock,
    runtime: &Handle,
    policy: AnalyticsOutboxConfig,
) -> Result<FlushOutcome, RepositoryError> {
    let rows = postgres::select_due(conn, clock(), policy.flush_batch())?;
    let mut outcome = FlushOutcome {
        selected: rows.len(),
        ..FlushOutcome::default()
    };
    let mut ready = postgres::BatchKeys::default();
    let mut poison = postgres::BatchKeys::default();
    let mut events = Vec::new();

    if writer.is_some() && !rows.is_empty() {
        let tenant_ids: Vec<_> = rows
            .iter()
            .map(|row| row.tenant_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let plans = postgres::load_plans(conn, Some(&tenant_ids))?;
        for row in rows {
            let plan = plans.get(&row.tenant_id).copied().ok_or_else(|| {
                RepositoryError::Configuration(
                    "analytics retention plan query missed a tenant".into(),
                )
            })?;
            match NormalizedAnalyticsEvent::from_outbox_payload(
                row.id,
                row.tenant_id,
                row.ts,
                plan,
                &row.event,
                row.payload,
            ) {
                Ok(event) => {
                    ready.push(row.id, row.created_at);
                    events.push(event);
                }
                Err(_) => poison.push(row.id, row.created_at),
            }
        }
    } else {
        for row in rows {
            ready.push(row.id, row.created_at);
        }
    }

    // Bounded backend calls leave time for the lease heartbeat and worker drain.
    let delivered = match writer {
        Some(writer) if !events.is_empty() => runtime.block_on(async {
            matches!(
                tokio::time::timeout(WRITE_TIMEOUT, writer.write_batch_idempotent(&events)).await,
                Ok(Ok(()))
            )
        }),
        _ => true,
    };
    let completed_at = clock();
    if let Some(last_id) = ready.last_id() {
        if delivered {
            postgres::acknowledge(conn, &ready, completed_at)?;
            postgres::advance_watermark(conn, last_id)?;
        } else {
            outcome.retried = postgres::retry(conn, &ready, completed_at)?;
        }
    }
    if poison.last_id().is_some() {
        outcome.poisoned = postgres::acknowledge(conn, &poison, completed_at)?;
        postgres::count_poison(conn, outcome.poisoned as i64)?;
    }
    if outcome.selected < policy.flush_batch() {
        let cutoff = completed_at - TimeDelta::days(i64::from(policy.retention_days()));
        (outcome.expired, outcome.orphan_keys) = postgres::cleanup(conn, cutoff)?;
    }
    let backlog = PostgresOutboxSource::analytics().backlog(conn)?;
    outcome.pending = backlog.pending;
    outcome.lag = backlog
        .oldest
        .map_or(0, |oldest| (completed_at - oldest).num_seconds().max(0));
    Ok(outcome)
}
