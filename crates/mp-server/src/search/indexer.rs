//! Projects the durable PostgreSQL search outbox into the selected engine.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::Utc;
use mp_infra::cache::CacheClient;
use tokio::runtime::Handle;

use super::{
    client::SearchClient,
    delivery, plan,
    queue::{self, BatchDisposition, MAX_SEARCH_BATCH, SEARCH_MAX_ATTEMPTS},
};
use crate::config::SearchSelectConfig;
use crate::worker::{Worker, WorkerCtx, WorkerError};

const DELIVERY_TIMEOUT: Duration = Duration::from_secs(18);

/// Holds the engine and settings of a leased search worker.
#[derive(Clone)]
pub struct SearchIndexer {
    engine: Arc<SearchClient>,
    redis: CacheClient,
    prefix: String,
    locales: Vec<String>,
    batch_limit: usize,
    max_attempts: i32,
}

impl SearchIndexer {
    /// Configures a search worker for a tenant index namespace.
    pub fn new(
        engine: Arc<SearchClient>,
        redis: CacheClient,
        prefix: String,
        locales: Vec<String>,
    ) -> Self {
        Self {
            engine,
            redis,
            prefix,
            locales,
            batch_limit: MAX_SEARCH_BATCH,
            max_attempts: SEARCH_MAX_ATTEMPTS,
        }
    }

    /// Applies the validated projection worker limits from process configuration.
    pub fn with_config(mut self, config: &SearchSelectConfig) -> Self {
        self.batch_limit = config.indexer_batch();
        self.max_attempts = config.indexer_max_attempts();
        self
    }
}

#[async_trait]
impl Worker for SearchIndexer {
    /// Selects the shared search worker lease.
    fn name(&self) -> &'static str {
        "search_indexer"
    }

    /// Uses the search worker database role.
    fn domain(&self) -> &'static str {
        "search"
    }

    /// Polls the durable backlog once per second.
    fn interval(&self) -> Duration {
        Duration::from_secs(1)
    }

    /// Uses the same upper bound as the fenced SQL read.
    fn batch_limit(&self) -> usize {
        self.batch_limit
    }

    /// Delivers a batch while holding the lease.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let indexer = self.clone();
        let runtime = Handle::current();
        let report = queue::process_due_with_limits(
            ctx,
            Utc::now,
            self.batch_limit,
            self.max_attempts,
            move |conn, rows| {
                let plan = plan::build(conn, rows, &indexer.locales)?;
                for &(kind, tenant) in plan.groups.keys() {
                    if !queue::try_delivery_scope(conn, tenant, kind)? {
                        return Ok(BatchDisposition::Unavailable);
                    }
                }
                let result = runtime.block_on(async {
                    tokio::time::timeout(
                        DELIVERY_TIMEOUT,
                        delivery::deliver(
                            &indexer.engine,
                            &indexer.redis,
                            &indexer.prefix,
                            &indexer.locales,
                            plan,
                        ),
                    )
                    .await
                });
                match result {
                    Ok(Ok(disposition)) => Ok(disposition),
                    _ => Ok(BatchDisposition::Unavailable),
                }
            },
        )
        .await?;
        if report.dead_lettered > 0 {
            crate::worker::metrics::record_search_dead_letters(report.dead_lettered);
            tracing::warn!(
                count = report.dead_lettered,
                "search projections dead-lettered"
            );
        }
        if report.deferred > 0 {
            tracing::warn!(
                count = report.deferred,
                "search projection dependencies unavailable; batch deferred"
            );
        }
        Ok(report.selected)
    }
}
