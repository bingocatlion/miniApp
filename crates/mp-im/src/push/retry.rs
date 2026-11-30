//! Compatibility worker for persisted vendor push retries.

use std::{sync::Arc, time::Duration};

use mp_kernel::im_push::DevicePushProvider;
use tokio::{sync::watch, time::MissedTickBehavior};
use uuid::Uuid;

use super::dispatch::{matches_scope, DispatchTarget, DispatchTargets};
use super::external_push_failure_store::{
    ExternalPushFailureRecord, ExternalPushFailureStore, ExternalPushRetryOutcome,
};
use super::provider::{ExternalPushProvider, PushPayload, PushResult};
use super::retry_config::{
    claim_due_retry, next_retry_at, ExternalPushRetryRuntimeConfig, ExternalPushRetryWorkerConfig,
};
use crate::runtime::stop_requested;
use crate::updates::event_bus::dead_letter_store::now_unix_ts;
use crate::updates::traits::push_delivery::PushDeliveryBridge;
use crate::updates::types::UpdatesStorageError;
use crate::PeriodicTask;

/// 单轮重试执行结果。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExternalPushRetryWorkerReport {
    pub due: usize,
    pub retrying: usize,
    pub succeeded: usize,
    pub rescheduled: usize,
    pub terminal: usize,
    pub missing_token: usize,
    pub missing_provider: usize,
}

/// 外部 push retry worker 指标写入接口。
///
/// worker 发布重试结果，不依赖具体监控实现；调用方可接入
/// `SystemMetrics` 或测试用 sink。
pub trait ExternalPushRetryMetricsSink: Send + Sync {
    /// Records the outcome counts from one scan.
    fn record_external_push_retry_report(&self, report: ExternalPushRetryWorkerReport);

    /// Records a terminal credentials rejection observed during a retry.
    fn record_push_credential_invalid(&self, _provider: DevicePushProvider) {}
}

/// 外部 push 失败重试 worker。
pub struct ExternalPushRetryWorker<R: ?Sized> {
    store: Arc<dyn ExternalPushFailureStore>,
    token_resolver: Arc<R>,
    providers: Vec<Arc<dyn ExternalPushProvider>>,
    config: ExternalPushRetryWorkerConfig,
    metrics: Option<Arc<dyn ExternalPushRetryMetricsSink>>,
    push_delivery: Option<Arc<dyn PushDeliveryBridge>>,
    #[cfg(feature = "postgres")]
    plain_dm_push_pool: Option<crate::envelope::rpc::PgPool>,
}

impl<R: ?Sized> std::fmt::Debug for ExternalPushRetryWorker<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalPushRetryWorker")
            .field("config", &self.config)
            .field("provider_count", &self.providers.len())
            .finish_non_exhaustive()
    }
}

impl<R> ExternalPushRetryWorker<R>
where
    R: DispatchTargets + ?Sized + 'static,
    R::Target: 'static,
{
    /// Creates a retry worker with the selected target adapter and vendors.
    pub fn new(
        store: Arc<dyn ExternalPushFailureStore>,
        token_resolver: Arc<R>,
        providers: Vec<Arc<dyn ExternalPushProvider>>,
        config: ExternalPushRetryWorkerConfig,
    ) -> Self {
        Self::new_with_metrics(store, token_resolver, providers, config, None)
    }

    /// Creates a retry worker with an optional metrics sink.
    pub fn new_with_metrics(
        store: Arc<dyn ExternalPushFailureStore>,
        token_resolver: Arc<R>,
        providers: Vec<Arc<dyn ExternalPushProvider>>,
        config: ExternalPushRetryWorkerConfig,
        metrics: Option<Arc<dyn ExternalPushRetryMetricsSink>>,
    ) -> Self {
        Self {
            store,
            token_resolver,
            providers,
            config,
            metrics,
            push_delivery: None,
            #[cfg(feature = "postgres")]
            plain_dm_push_pool: None,
        }
    }

    /// Shares the live delivery bridge used by first-attempt device selection.
    pub fn with_push_delivery(mut self, bridge: Arc<dyn PushDeliveryBridge>) -> Self {
        self.push_delivery = Some(bridge);
        self
    }

    /// Resolves v2 jobs from canonical account PTS and current dialog state.
    #[cfg(feature = "postgres")]
    pub fn with_plain_dm_push_pool(mut self, pool: crate::envelope::rpc::PgPool) -> Self {
        self.plain_dm_push_pool = Some(pool);
        self
    }

    /// Starts the configured polling loop and returns its stop signal.
    pub fn spawn(
        self: Arc<Self>,
        runtime_config: ExternalPushRetryRuntimeConfig,
    ) -> watch::Sender<()> {
        if !runtime_config.enabled {
            return watch::channel(()).0;
        }
        self.spawn_managed(runtime_config.interval).stop_signal()
    }

    /// Starts polling after one interval and owns the worker through its final settlement.
    pub fn spawn_managed(self: Arc<Self>, interval: Duration) -> PeriodicTask {
        PeriodicTask::spawn_with_stop(
            "external-push-retry",
            interval,
            interval,
            MissedTickBehavior::Burst,
            move |stop| {
                let worker = Arc::clone(&self);
                async move {
                    match worker.run_batch(now_unix_ts(), Some(&stop)).await {
                        Ok(report) => {
                            if let Some(metrics) = &worker.metrics {
                                metrics.record_external_push_retry_report(report);
                            }
                        }
                        Err(error) => {
                            log::warn!("external push retry worker tick failed: {error}");
                        }
                    }
                }
            },
        )
    }

    /// Claims and executes the due batch for the supplied time.
    pub async fn run_once(
        &self,
        now_unix_seconds: i64,
    ) -> Result<ExternalPushRetryWorkerReport, UpdatesStorageError> {
        self.run_batch(now_unix_seconds, None).await
    }

    /// Finishes each claimed attempt before checking whether the next may begin.
    async fn run_batch(
        &self,
        now_unix_seconds: i64,
        stop: Option<&watch::Receiver<()>>,
    ) -> Result<ExternalPushRetryWorkerReport, UpdatesStorageError> {
        let due_records = self
            .store
            .list_due(now_unix_seconds, self.config.batch_size)?;
        let mut report = ExternalPushRetryWorkerReport {
            due: due_records.len(),
            ..ExternalPushRetryWorkerReport::default()
        };

        for record in due_records {
            if stop_requested(stop) {
                break;
            }
            self.retry_record(record, now_unix_seconds, &mut report)
                .await?;
        }

        Ok(report)
    }

    /// Validates and settles a single durable attempt under its lease.
    async fn retry_record(
        &self,
        record: ExternalPushFailureRecord,
        now_unix_seconds: i64,
        report: &mut ExternalPushRetryWorkerReport,
    ) -> Result<(), UpdatesStorageError> {
        let failure_key = record.failure_key();
        let lease_until = next_retry_at(
            now_unix_seconds,
            self.config.base_backoff_seconds,
            record.attempt_count.saturating_add(1),
        );

        let Some(attempt) =
            claim_due_retry(self.store.as_ref(), &record, now_unix_seconds, lease_until)?
        else {
            return Ok(());
        };
        report.retrying += 1;

        if attempt > self.config.max_attempts {
            self.settle_terminal(&failure_key, attempt, "retry_attempts_exhausted", report)?;
            return Ok(());
        }

        let Some(device_id) = record.device_id.filter(|id| *id > 0) else {
            self.settle_terminal(&failure_key, attempt, "missing_device_id", report)?;
            return Ok(());
        };

        let Some((payload, tenant)) = self.retry_payload(&record).await? else {
            self.settle_terminal(&failure_key, attempt, "no_unread_im_message", report)?;
            return Ok(());
        };
        let resolved = self
            .token_resolver
            .resolve(tenant, record.app_id, record.user_id, &[device_id])
            .await
            .map_err(UpdatesStorageError::Unavailable)?;
        let identity = record.endpoint_identity.as_ref();
        let tenant = tenant.or_else(|| identity.map(|endpoint| endpoint.key.tenant_id));
        let mut candidates = resolved
            .into_iter()
            .filter(|target| {
                target.provider().as_str() == record.provider
                    && matches_scope(
                        &target.scope(),
                        tenant,
                        record.app_id,
                        record.user_id,
                        &[device_id],
                    )
            })
            .peekable();
        let has_matching_provider = candidates.peek().is_some();
        let Some(target) = candidates.find(|target| {
            identity.is_none_or(|expected| target.endpoint_identity().as_ref() == Some(expected))
        }) else {
            if has_matching_provider && identity.is_some() {
                self.settle_terminal(&failure_key, attempt, "stale_endpoint_identity", report)?;
            } else if self.settle_terminal(&failure_key, attempt, "missing_device_token", report)? {
                report.missing_token += 1;
            }
            return Ok(());
        };

        let Some(provider) = self
            .providers
            .iter()
            .find(|provider| provider.name() == record.provider && provider.is_available())
        else {
            if self.settle_terminal(&failure_key, attempt, "missing_available_provider", report)? {
                report.missing_provider += 1;
            }
            return Ok(());
        };

        if let Some(bridge) = &self.push_delivery {
            match bridge
                .online_update_devices(record.app_id, record.user_id)
                .await
            {
                Ok(Some(online)) if online.contains(&device_id) => {
                    self.settle_terminal(&failure_key, attempt, "device_online", report)?;
                    tracing::debug!(
                        app_id = record.app_id,
                        "skipped IM push retry for an online device"
                    );
                    return Ok(());
                }
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => {
                    self.retry_transient(
                        &failure_key,
                        attempt,
                        now_unix_seconds,
                        "device_presence_unavailable",
                        report,
                    )?;
                    return Ok(());
                }
            }
        }

        match target.send(provider.as_ref(), &payload).await {
            PushResult::Sent => {
                if self.store.settle_attempt(
                    &failure_key,
                    attempt,
                    ExternalPushRetryOutcome::Succeeded,
                )? {
                    report.succeeded += 1;
                }
            }
            PushResult::InvalidToken => {
                self.token_resolver
                    .remove_invalid(&target)
                    .await
                    .map_err(UpdatesStorageError::Unavailable)?;
                self.settle_terminal(&failure_key, attempt, "invalid_device_token", report)?;
            }
            PushResult::CredentialRejected => {
                if self.settle_terminal(&failure_key, attempt, "credential_rejected", report)? {
                    if let Some(metrics) = &self.metrics {
                        metrics.record_push_credential_invalid(target.provider());
                    }
                }
            }
            PushResult::Transient(error) => {
                self.retry_transient(&failure_key, attempt, now_unix_seconds, &error, report)?;
            }
            PushResult::Unavailable(_) => {
                self.settle_terminal(&failure_key, attempt, "provider_unavailable", report)?;
            }
        }

        Ok(())
    }

    /// Counts only terminal outcomes recorded by the current lease owner.
    fn settle_terminal(
        &self,
        failure_key: &str,
        attempt: u32,
        reason: &str,
        report: &mut ExternalPushRetryWorkerReport,
    ) -> Result<bool, UpdatesStorageError> {
        let settled = self.store.settle_attempt(
            failure_key,
            attempt,
            ExternalPushRetryOutcome::Terminal(reason),
        )?;
        report.terminal += usize::from(settled);
        Ok(settled)
    }

    /// Applies the same bounded backoff to a supplier failure or an inconclusive presence check.
    fn retry_transient(
        &self,
        failure_key: &str,
        attempt: u32,
        now_unix_seconds: i64,
        error: &str,
        report: &mut ExternalPushRetryWorkerReport,
    ) -> Result<(), UpdatesStorageError> {
        if attempt >= self.config.max_attempts {
            self.settle_terminal(failure_key, attempt, "retry_attempts_exhausted", report)?;
        } else {
            let due = next_retry_at(
                now_unix_seconds,
                self.config.base_backoff_seconds,
                attempt.saturating_add(1),
            );
            let settled = self.store.settle_attempt(
                failure_key,
                attempt,
                ExternalPushRetryOutcome::Pending { due, error },
            )?;
            report.rescheduled += usize::from(settled);
        }
        Ok(())
    }

    /// Recomputes v2 routing from persisted state while old queued jobs keep their format.
    async fn retry_payload(
        &self,
        record: &ExternalPushFailureRecord,
    ) -> Result<Option<(PushPayload, Option<Uuid>)>, UpdatesStorageError> {
        if let Some(pts) = record
            .event_id_or_msg_id
            .as_deref()
            .and_then(super::plain_dm::retry_position)
        {
            #[cfg(feature = "postgres")]
            {
                let Some(pts) = pts else {
                    return Ok(None);
                };
                let pool = self.plain_dm_push_pool.clone().ok_or_else(|| {
                    UpdatesStorageError::Unavailable("IM push route pool unavailable".into())
                })?;
                return super::plain_dm::read_route(pool, record.app_id, record.user_id, pts)
                    .await
                    .map(|route| route.map(|route| (route.payload, Some(route.tenant_id))))
                    .map_err(|_| {
                        UpdatesStorageError::Unavailable("IM push route unavailable".into())
                    });
            }
            #[cfg(not(feature = "postgres"))]
            {
                let _ = pts;
                return Err(UpdatesStorageError::Unavailable(
                    "IM push route pool unavailable".into(),
                ));
            }
        }
        Ok(Some((
            PushPayload {
                title: None,
                body: Some("New message".into()),
                data: retry_payload_data(record),
                badge: Some(1),
                sound: Some("default".into()),
            },
            None,
        )))
    }
}

/// Rebuilds legacy retry payload metadata without exposing the endpoint fence.
fn retry_payload_data(
    record: &ExternalPushFailureRecord,
) -> std::collections::HashMap<String, String> {
    let mut data = std::collections::HashMap::new();
    data.insert("app_id".to_string(), record.app_id.to_string());
    data.insert("user_id".to_string(), record.user_id.to_string());
    data.insert("push_type".to_string(), format!("{:?}", record.push_type));
    data.insert("push_retry".to_string(), "true".to_string());
    if let Some(event_id_or_msg_id) = record
        .event_id_or_msg_id
        .as_ref()
        .filter(|_| record.endpoint_identity.is_none())
    {
        data.insert("event_id_or_msg_id".to_string(), event_id_or_msg_id.clone());
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::push::external_push_failure_store::{
        ExternalPushEndpointIdentity, ExternalPushFailureStatus, InMemoryExternalPushFailureStore,
    };
    use crate::updates::types::PushType;
    use async_trait::async_trait;
    use mp_kernel::im_push::DevicePushTokenScope;

    enum NoTarget {}

    #[async_trait]
    impl DispatchTarget for NoTarget {
        fn scope(&self) -> DevicePushTokenScope {
            match *self {}
        }

        fn provider(&self) -> DevicePushProvider {
            match *self {}
        }

        fn endpoint_identity(&self) -> Option<ExternalPushEndpointIdentity> {
            match *self {}
        }

        async fn send(&self, _: &dyn ExternalPushProvider, _: &PushPayload) -> PushResult {
            match *self {}
        }
    }

    struct NoResolution;

    #[async_trait]
    impl DispatchTargets for NoResolution {
        type Target = NoTarget;

        async fn resolve(
            &self,
            _: Option<Uuid>,
            _: i64,
            _: i64,
            _: &[i64],
        ) -> Result<Vec<NoTarget>, String> {
            panic!("a stale claim must stop before resolving any device")
        }

        async fn remove_invalid(&self, target: &NoTarget) -> Result<bool, String> {
            match *target {}
        }
    }

    /// A stale due snapshot must leave the winning worker's claim untouched.
    #[tokio::test]
    async fn retry_worker_skips_stale_due_snapshot_after_claim() {
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        let stale = ExternalPushFailureRecord::terminal(
            9,
            42,
            vec![7],
            Some(7),
            PushType::DeviceSeqUpdate,
            "fcm",
            "FCM_DOWN",
            0,
            "provider_unavailable",
        )
        .schedule_retry("event-7".into(), 100);
        let failure_key = stale.failure_key();
        store.save_failure(stale.clone()).unwrap();
        assert!(store.claim_retrying(&failure_key, 0, 1, 160).unwrap());
        let worker = ExternalPushRetryWorker::new(
            store.clone(),
            Arc::new(NoResolution),
            Vec::new(),
            ExternalPushRetryWorkerConfig::default(),
        );
        let mut report = ExternalPushRetryWorkerReport {
            due: 1,
            ..ExternalPushRetryWorkerReport::default()
        };

        worker.retry_record(stale, 100, &mut report).await.unwrap();

        assert_eq!(report.retrying, 0);
        assert_eq!(report.succeeded, 0);
        let records = store.list_failures(10).unwrap();
        assert_eq!(records[0].status, ExternalPushFailureStatus::Retrying);
    }
}
