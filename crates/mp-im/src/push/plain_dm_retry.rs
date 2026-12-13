//! Standalone consumer for persisted private-message push retries.

use super::external_push_failure_store::{
    ExternalPushFailureRecord, ExternalPushFailureStore, ExternalPushRetryOutcome,
};
use super::retry_config::{claim_due_retry, next_retry_at, ExternalPushRetryWorkerConfig};
use super::{plain_dm::PlainDmPushResult, plain_dm_dispatch::PlainDmPushDispatcher};
use crate::updates::backends::diesel_unified_backend::DieselUpdatesBackend;
use crate::updates::types::UpdatesStorageError;
use futures_util::{stream, StreamExt};
use std::{sync::Arc, time::Duration};
use tokio::{sync::broadcast, task::JoinError, time::MissedTickBehavior};
use uuid::Uuid;

const RETRY_CONCURRENCY: usize = 8;
const RETRY_LEASE_SECONDS: i64 = 60;
const RETRY_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(45);

/// Claims only the canonical jobs assigned to the hosts served by this gateway.
pub struct PlainDmRetryWorker {
    store: Arc<DieselUpdatesBackend>,
    dispatcher: Arc<PlainDmPushDispatcher>,
    hosts: Arc<Vec<(Uuid, i64)>>,
    config: ExternalPushRetryWorkerConfig,
}

impl PlainDmRetryWorker {
    /// Uses the same routing, providers and protected endpoints as the initial delivery path.
    pub fn new(
        store: Arc<DieselUpdatesBackend>,
        dispatcher: Arc<PlainDmPushDispatcher>,
        hosts: Vec<(Uuid, i64)>,
        config: ExternalPushRetryWorkerConfig,
    ) -> Self {
        Self {
            store,
            dispatcher,
            hosts: Arc::new(hosts),
            config,
        }
    }

    /// Polls immediately and then at the configured interval until the gateway shuts down.
    pub async fn run_until_shutdown(
        &self,
        mut shutdown: broadcast::Receiver<()>,
        interval: Duration,
    ) {
        let mut tick = tokio::time::interval(interval);
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = shutdown.recv() => break,
                _ = tick.tick() => {
                    if let Err(error) = self.run_batch().await {
                        tracing::warn!(%error, "IM offline push retry scan failed");
                    }
                }
            }
        }
    }

    /// Keeps synchronous PostgreSQL calls off the network runtime and isolates failures per job.
    async fn run_batch(&self) -> Result<(), UpdatesStorageError> {
        let store = Arc::clone(&self.store);
        let hosts = Arc::clone(&self.hosts);
        let limit = self.config.batch_size;
        let allow_browser = self.dispatcher.browser_push_configured();
        let due = tokio::task::spawn_blocking(move || {
            store.list_due_plain_dm_retries(
                chrono::Utc::now().timestamp(),
                limit,
                &hosts,
                allow_browser,
            )
        })
        .await
        .map_err(storage_task_failed)??;

        stream::iter(due)
            .for_each_concurrent(RETRY_CONCURRENCY, |record| async move {
                let app_id = record.app_id;
                if let Err(error) = self.run_record(record).await {
                    tracing::warn!(app_id, %error, "IM offline push retry state unavailable");
                }
            })
            .await;
        Ok(())
    }

    /// Claims a fresh lease before I/O and records the outcome only against that attempt.
    async fn run_record(
        &self,
        record: ExternalPushFailureRecord,
    ) -> Result<(), UpdatesStorageError> {
        let store = Arc::clone(&self.store);
        let (record, attempt) = tokio::task::spawn_blocking(move || {
            let now = chrono::Utc::now().timestamp();
            let lease_until = now.saturating_add(RETRY_LEASE_SECONDS);
            let attempt = claim_due_retry(store.as_ref(), &record, now, lease_until)?;
            Ok::<_, UpdatesStorageError>((record, attempt))
        })
        .await
        .map_err(storage_task_failed)??;
        let Some(attempt) = attempt else {
            return Ok(());
        };
        let max_attempts = self.config.max_attempts;
        let result = if attempt > max_attempts {
            PlainDmPushResult::Terminal("retry_attempts_exhausted")
        } else {
            tokio::time::timeout(RETRY_ATTEMPT_TIMEOUT, self.dispatcher.retry(&record))
                .await
                .unwrap_or_else(|_| {
                    PlainDmPushResult::Transient("im_retry_deadline_elapsed".into())
                })
        };

        let key = record.failure_key();
        let base_delay = self.config.base_backoff_seconds;
        let store = Arc::clone(&self.store);
        let settled = tokio::task::spawn_blocking(move || {
            let outcome = match &result {
                PlainDmPushResult::Sent => ExternalPushRetryOutcome::Succeeded,
                PlainDmPushResult::Terminal(reason) => ExternalPushRetryOutcome::Terminal(reason),
                PlainDmPushResult::Transient(_) if attempt >= max_attempts => {
                    ExternalPushRetryOutcome::Terminal("retry_attempts_exhausted")
                }
                PlainDmPushResult::Transient(error) => ExternalPushRetryOutcome::Pending {
                    due: next_retry_at(chrono::Utc::now().timestamp(), base_delay, attempt + 1),
                    error,
                },
            };
            store.settle_attempt(&key, attempt, outcome)
        })
        .await
        .map_err(storage_task_failed)??;
        tracing::debug!(
            app_id = record.app_id,
            attempt,
            settled,
            "IM offline push retry completed"
        );
        Ok(())
    }
}

/// Reports a failed blocking task with the same category as storage unavailability.
fn storage_task_failed(error: JoinError) -> UpdatesStorageError {
    UpdatesStorageError::Unavailable(format!("IM push retry storage task failed: {error}"))
}
