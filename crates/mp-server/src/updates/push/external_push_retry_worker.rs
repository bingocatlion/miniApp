//! 外部 push 失败重试 worker。

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use uuid::Uuid;

use crate::repository::DevicePushProvider;
use crate::updates::push::external_push_failure_store::{
    ExternalPushFailureRecord, ExternalPushFailureStore,
};
use crate::updates::push::external_push_token_resolver::visible_endpoints;
use crate::updates::push::provider::{ExternalPushProvider, PushPayload, PushResult};
use crate::updates::push::{ExternalPushTokenResolver, ResolvedExternalPushTarget};
use crate::updates::traits::push_delivery::PushDeliveryBridge;
use crate::updates::types::UpdatesStorageError;

/// 外部 push 重试 worker 配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalPushRetryWorkerConfig {
    pub batch_size: usize,
    pub max_attempts: u32,
    pub base_backoff_seconds: i64,
}

impl Default for ExternalPushRetryWorkerConfig {
    fn default() -> Self {
        Self {
            batch_size: 100,
            max_attempts: 3,
            base_backoff_seconds: 60,
        }
    }
}

/// 外部 push retry worker 后台循环配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalPushRetryRuntimeConfig {
    pub enabled: bool,
    pub interval: Duration,
}

impl Default for ExternalPushRetryRuntimeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: Duration::from_secs(30),
        }
    }
}

impl ExternalPushRetryRuntimeConfig {
    pub fn from_env() -> Self {
        let default = Self::default();
        Self {
            enabled: env_bool("EXTERNAL_PUSH_RETRY_WORKER_ENABLED", default.enabled),
            interval: Duration::from_secs(env_u64(
                "EXTERNAL_PUSH_RETRY_WORKER_INTERVAL_SECONDS",
                default.interval.as_secs(),
            )),
        }
    }
}

impl ExternalPushRetryWorkerConfig {
    pub fn from_env() -> Self {
        let default = Self::default();
        Self {
            batch_size: env_usize("EXTERNAL_PUSH_RETRY_WORKER_BATCH_SIZE", default.batch_size),
            max_attempts: env_u32(
                "EXTERNAL_PUSH_RETRY_WORKER_MAX_ATTEMPTS",
                default.max_attempts,
            ),
            base_backoff_seconds: env_i64(
                "EXTERNAL_PUSH_RETRY_WORKER_BASE_BACKOFF_SECONDS",
                default.base_backoff_seconds,
            ),
        }
    }
}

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
    fn record_external_push_retry_report(&self, report: ExternalPushRetryWorkerReport);

    /// Records a terminal credentials rejection observed during a retry.
    fn record_push_credential_invalid(&self, _provider: DevicePushProvider) {}
}

/// 外部 push 失败重试 worker。
pub struct ExternalPushRetryWorker {
    store: Arc<dyn ExternalPushFailureStore>,
    token_resolver: Arc<dyn ExternalPushTokenResolver>,
    providers: Vec<Arc<dyn ExternalPushProvider>>,
    config: ExternalPushRetryWorkerConfig,
    metrics: Option<Arc<dyn ExternalPushRetryMetricsSink>>,
    push_delivery: Option<Arc<dyn PushDeliveryBridge>>,
    #[cfg(feature = "diesel-backend")]
    plain_dm_push_pool: Option<crate::db::DbPool>,
}

impl std::fmt::Debug for ExternalPushRetryWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalPushRetryWorker")
            .field("config", &self.config)
            .field("provider_count", &self.providers.len())
            .finish_non_exhaustive()
    }
}

impl ExternalPushRetryWorker {
    pub fn new(
        store: Arc<dyn ExternalPushFailureStore>,
        token_resolver: Arc<dyn ExternalPushTokenResolver>,
        providers: Vec<Arc<dyn ExternalPushProvider>>,
        config: ExternalPushRetryWorkerConfig,
    ) -> Self {
        Self::new_with_metrics(store, token_resolver, providers, config, None)
    }

    pub fn new_with_metrics(
        store: Arc<dyn ExternalPushFailureStore>,
        token_resolver: Arc<dyn ExternalPushTokenResolver>,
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
            #[cfg(feature = "diesel-backend")]
            plain_dm_push_pool: None,
        }
    }

    /// Shares the live delivery bridge used by first-attempt device selection.
    pub(crate) fn with_push_delivery(mut self, bridge: Arc<dyn PushDeliveryBridge>) -> Self {
        self.push_delivery = Some(bridge);
        self
    }

    /// Resolves v2 jobs from canonical account PTS and current dialog state.
    #[cfg(feature = "diesel-backend")]
    pub fn with_plain_dm_push_pool(mut self, pool: crate::db::DbPool) -> Self {
        self.plain_dm_push_pool = Some(pool);
        self
    }

    pub fn spawn(
        self: Arc<Self>,
        runtime_config: ExternalPushRetryRuntimeConfig,
    ) -> watch::Sender<()> {
        let (shutdown_tx, shutdown_rx) = watch::channel(());
        if !runtime_config.enabled {
            return shutdown_tx;
        }

        tokio::spawn(async move {
            self.run_loop(runtime_config, shutdown_rx).await;
        });

        shutdown_tx
    }

    async fn run_loop(
        self: Arc<Self>,
        runtime_config: ExternalPushRetryRuntimeConfig,
        mut shutdown_rx: watch::Receiver<()>,
    ) {
        let mut interval = tokio::time::interval(runtime_config.interval);
        interval.tick().await;
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    let now = current_unix_seconds();
                    match self.run_once(now).await {
                        Ok(report) => {
                            if let Some(metrics) = &self.metrics {
                                metrics.record_external_push_retry_report(report);
                            }
                        }
                        Err(error) => {
                            log::warn!("external push retry worker tick failed: {error}");
                        }
                    }
                }
                _ = shutdown_rx.changed() => {
                    break;
                }
            }
        }
    }

    pub async fn run_once(
        &self,
        now_unix_seconds: i64,
    ) -> Result<ExternalPushRetryWorkerReport, UpdatesStorageError> {
        let due_records = self
            .store
            .list_due(now_unix_seconds, self.config.batch_size)?;
        let mut report = ExternalPushRetryWorkerReport {
            due: due_records.len(),
            ..ExternalPushRetryWorkerReport::default()
        };

        for record in due_records {
            self.retry_record(record, now_unix_seconds, &mut report)
                .await?;
        }

        Ok(report)
    }

    async fn retry_record(
        &self,
        record: ExternalPushFailureRecord,
        now_unix_seconds: i64,
        report: &mut ExternalPushRetryWorkerReport,
    ) -> Result<(), UpdatesStorageError> {
        let failure_key = record.failure_key();
        if record.status == crate::updates::push::ExternalPushFailureStatus::Retrying
            && !self.store.recover_expired_retrying(
                &failure_key,
                record.attempt_count,
                now_unix_seconds,
            )?
        {
            return Ok(());
        }
        let attempt = record.attempt_count.saturating_add(1);
        let lease_until =
            next_retry_at(now_unix_seconds, self.config.base_backoff_seconds, attempt);

        if !self
            .store
            .claim_retrying(&failure_key, record.attempt_count, attempt, lease_until)?
        {
            return Ok(());
        }
        report.retrying += 1;

        if attempt > self.config.max_attempts {
            self.store
                .mark_terminal(&failure_key, "retry_attempts_exhausted")?;
            report.terminal += 1;
            return Ok(());
        }

        let Some(device_id) = record.device_id else {
            self.store
                .mark_terminal(&failure_key, "missing_device_id")?;
            report.terminal += 1;
            return Ok(());
        };

        let Some((payload, tenant)) = self.retry_payload(&record).await? else {
            self.store
                .mark_terminal(&failure_key, "no_unread_im_message")?;
            report.terminal += 1;
            return Ok(());
        };
        let endpoint_candidates = visible_endpoints(
            self.token_resolver.as_ref(),
            tenant,
            record.app_id,
            record.user_id,
            &[device_id],
        )
        .await
        .map_err(|error| UpdatesStorageError::Unavailable(error.to_string()))?;
        let target = match endpoint_candidates {
            Some(endpoints) => {
                let provider_endpoint_exists = endpoints
                    .iter()
                    .any(|endpoint| endpoint.provider.as_str() == record.provider);
                let target = endpoints
                    .into_iter()
                    .find(|endpoint| {
                        endpoint.provider.as_str() == record.provider
                            && record.endpoint_identity.as_ref().is_none_or(|identity| {
                                identity.matches(&endpoint.key, endpoint.version)
                            })
                    })
                    .map(ResolvedExternalPushTarget::Endpoint);
                if target.is_none()
                    && record.endpoint_identity.is_some()
                    && provider_endpoint_exists
                {
                    self.store
                        .mark_terminal(&failure_key, "stale_endpoint_identity")?;
                    report.terminal += 1;
                    return Ok(());
                }
                target
            }
            None => self
                .token_resolver
                .list_for_notification(record.app_id, record.user_id, &[device_id])
                .await
                .map_err(|error| UpdatesStorageError::Unavailable(error.to_string()))?
                .into_iter()
                .next()
                .map(ResolvedExternalPushTarget::Legacy),
        };
        let Some(target) =
            target.filter(|target| tenant.is_none_or(|tenant| target.tenant_id() == tenant))
        else {
            self.store
                .mark_terminal(&failure_key, "missing_device_token")?;
            report.terminal += 1;
            report.missing_token += 1;
            return Ok(());
        };

        let Some(provider) =
            select_provider(&self.providers, record.provider.as_str(), target.provider())
        else {
            self.store
                .mark_terminal(&failure_key, "missing_available_provider")?;
            report.terminal += 1;
            report.missing_provider += 1;
            return Ok(());
        };

        if let Some(bridge) = &self.push_delivery {
            match bridge
                .online_update_devices(record.app_id, record.user_id)
                .await
            {
                Ok(Some(online)) if online.contains(&device_id) => {
                    self.store.mark_terminal(&failure_key, "device_online")?;
                    report.terminal += 1;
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
                self.store.mark_succeeded(&failure_key)?;
                report.succeeded += 1;
            }
            PushResult::InvalidToken => {
                target
                    .remove_invalid(self.token_resolver.as_ref())
                    .await
                    .map_err(|error| UpdatesStorageError::Unavailable(error.to_string()))?;
                self.store
                    .mark_terminal(&failure_key, "invalid_device_token")?;
                report.terminal += 1;
            }
            PushResult::CredentialRejected => {
                self.store
                    .mark_terminal(&failure_key, "credential_rejected")?;
                if let Some(metrics) = &self.metrics {
                    metrics.record_push_credential_invalid(target.provider());
                }
                report.terminal += 1;
            }
            PushResult::Transient(error) => {
                self.retry_transient(&failure_key, attempt, now_unix_seconds, &error, report)?;
            }
            PushResult::Unavailable(_) => {
                self.store
                    .mark_terminal(&failure_key, "provider_unavailable")?;
                report.terminal += 1;
            }
        }

        Ok(())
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
            self.store
                .mark_terminal(failure_key, "retry_attempts_exhausted")?;
            report.terminal += 1;
        } else {
            let due = next_retry_at(
                now_unix_seconds,
                self.config.base_backoff_seconds,
                attempt.saturating_add(1),
            );
            self.store
                .reschedule_pending(failure_key, attempt, due, error)?;
            report.rescheduled += 1;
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
            #[cfg(feature = "diesel-backend")]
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
            #[cfg(not(feature = "diesel-backend"))]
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

fn select_provider(
    providers: &[Arc<dyn ExternalPushProvider>],
    stored_provider: &str,
    token_provider: crate::repository::DevicePushProvider,
) -> Option<Arc<dyn ExternalPushProvider>> {
    let platform_name = token_provider.as_str();
    providers
        .iter()
        .find(|provider| {
            provider.is_available()
                && (provider.name() == stored_provider || provider.name() == platform_name)
        })
        .cloned()
}

fn next_retry_at(now_unix_seconds: i64, base_backoff_seconds: i64, attempt: u32) -> i64 {
    let exponent = attempt.saturating_sub(1).min(10);
    let multiplier = 2_i64.saturating_pow(exponent);
    now_unix_seconds.saturating_add(base_backoff_seconds.max(1).saturating_mul(multiplier))
}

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

fn current_unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn env_bool(key: &str, default: bool) -> bool {
    std::env::var(key)
        .ok()
        .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "on"))
        .unwrap_or(default)
}

fn env_u64(key: &str, default: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn env_usize(key: &str, default: usize) -> usize {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn env_u32(key: &str, default: u32) -> u32 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn env_i64(key: &str, default: i64) -> i64 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use super::*;
    use crate::repository::{DevicePushTokenScope, RepositoryError};
    use crate::updates::push::external_push_failure_store::{
        ExternalPushFailureStatus, InMemoryExternalPushFailureStore,
    };
    use crate::updates::push::ResolvedDeviceTokenEndpoint;
    use crate::updates::push::{
        test_resolved_device_push_token, ExternalPushTokenResolver,
        InMemoryExternalPushTokenResolver,
    };
    use crate::updates::types::PushType;

    #[derive(Debug)]
    struct StaticProvider {
        name: &'static str,
        result: PushResult,
        calls: AtomicUsize,
        expected_token: Option<&'static str>,
    }

    #[derive(Debug, Default)]
    struct RecordingMetricsSink {
        reports: Mutex<Vec<ExternalPushRetryWorkerReport>>,
    }

    impl ExternalPushRetryMetricsSink for RecordingMetricsSink {
        fn record_external_push_retry_report(&self, report: ExternalPushRetryWorkerReport) {
            self.reports.lock().unwrap().push(report);
        }
    }

    #[async_trait::async_trait]
    impl ExternalPushProvider for StaticProvider {
        fn name(&self) -> &str {
            self.name
        }

        async fn send(&self, device_token: &str, _payload: &PushPayload) -> PushResult {
            self.calls.fetch_add(1, Ordering::Relaxed);
            if self
                .expected_token
                .is_some_and(|expected| expected != device_token)
            {
                return PushResult::Unavailable("unexpected endpoint selected".to_string());
            }
            self.result.clone()
        }

        fn is_available(&self) -> bool {
            true
        }
    }

    fn pending_record(attempt_count: u32, next_retry_at: i64) -> ExternalPushFailureRecord {
        let mut record = ExternalPushFailureRecord::terminal(
            9,
            42,
            vec![7],
            Some(7),
            PushType::DeviceSeqUpdate,
            "fcm",
            "FCM_DOWN",
            1_700_000_000,
            "provider_unavailable",
        );
        record.event_id_or_msg_id = Some("event-7".to_string());
        record.status = ExternalPushFailureStatus::Pending;
        record.attempt_count = attempt_count;
        record.next_retry_at = Some(next_retry_at);
        record.next_retry_at_or_status = format!("pending:{next_retry_at}");
        record
    }

    fn token_resolver() -> Arc<dyn ExternalPushTokenResolver> {
        let resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
        resolver.insert(test_resolved_device_push_token(
            9,
            42,
            7,
            crate::repository::DevicePushProvider::Fcm,
            "token-7",
        ));
        resolver
    }

    struct UnconfirmedPresence;

    #[async_trait::async_trait]
    impl PushDeliveryBridge for UnconfirmedPresence {
        /// Simulates a registered peer that cannot confirm its online devices.
        async fn online_update_devices(
            &self,
            _app_id: i64,
            _user_id: i64,
        ) -> Result<Option<std::collections::HashSet<i64>>, &'static str> {
            Err("peer presence timeout")
        }
    }

    /// An unavailable membership view cannot send a retry or leave a permanently due job.
    #[tokio::test]
    async fn should_back_off_when_device_presence_cannot_be_confirmed() {
        // given
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        store.save_failure(pending_record(0, 100)).unwrap();
        let provider = Arc::new(StaticProvider {
            name: "fcm",
            result: PushResult::Sent,
            calls: AtomicUsize::new(0),
            expected_token: Some("token-7"),
        });
        let worker = ExternalPushRetryWorker::new(
            store.clone(),
            token_resolver(),
            vec![provider.clone()],
            ExternalPushRetryWorkerConfig::default(),
        )
        .with_push_delivery(Arc::new(UnconfirmedPresence));

        // when / then
        for (attempt, now, next_due) in [(1, 100, 220), (2, 220, 460)] {
            assert_eq!(worker.run_once(now).await.unwrap().rescheduled, 1);
            let record = store.list_failures(1).unwrap().pop().unwrap();
            assert_eq!(record.attempt_count, attempt);
            assert_eq!(record.next_retry_at, Some(next_due));
            assert_eq!(
                record.last_error.as_deref(),
                Some("device_presence_unavailable")
            );
            assert_eq!(worker.run_once(next_due - 1).await.unwrap().due, 0);
        }
        assert_eq!(worker.run_once(460).await.unwrap().terminal, 1);
        assert_eq!(worker.run_once(i64::MAX).await.unwrap().due, 0);
        assert_eq!(provider.calls.load(Ordering::Acquire), 0);
    }

    #[derive(Debug)]
    struct EndpointRetryResolver {
        endpoints: Vec<ResolvedDeviceTokenEndpoint>,
    }

    #[async_trait::async_trait]
    impl ExternalPushTokenResolver for EndpointRetryResolver {
        async fn list_for_notification(
            &self,
            _app_id: i64,
            _user_id: i64,
            _device_ids: &[i64],
        ) -> Result<Vec<crate::updates::push::ResolvedDevicePushToken>, RepositoryError> {
            Ok(Vec::new())
        }

        async fn list_endpoints_for_notification(
            &self,
            _app_id: i64,
            _user_id: i64,
            _device_ids: &[i64],
        ) -> Result<Option<Vec<ResolvedDeviceTokenEndpoint>>, RepositoryError> {
            Ok(Some(self.endpoints.clone()))
        }

        async fn remove_invalid(
            &self,
            _scope: &DevicePushTokenScope,
            _expected_token_hash: &str,
        ) -> Result<bool, RepositoryError> {
            Ok(false)
        }
    }

    #[tokio::test]
    async fn endpoint_resolution_applies_muted_delivery_class_filter() {
        let mut muted = ResolvedDeviceTokenEndpoint::test_endpoint_with_identity(
            crate::repository::DevicePushProvider::Fcm,
            "muted-token",
            "muted-hash",
            1,
        );
        muted.no_muted = true;
        let visible = ResolvedDeviceTokenEndpoint::test_endpoint_with_identity(
            crate::repository::DevicePushProvider::Fcm,
            "visible-token",
            "visible-hash",
            1,
        );
        let resolver = EndpointRetryResolver {
            endpoints: vec![muted, visible],
        };

        let endpoints = resolver
            .list_endpoints_for_notification_with_class(
                9,
                42,
                &[7],
                crate::updates::push::PushDeliveryClass::Muted,
            )
            .await
            .expect("endpoint resolution")
            .expect("endpoint resolver result");

        assert_eq!(endpoints.len(), 1);
        assert!(!endpoints[0].no_muted);
    }

    fn worker(
        store: Arc<dyn ExternalPushFailureStore>,
        result: PushResult,
    ) -> (ExternalPushRetryWorker, Arc<StaticProvider>) {
        let provider = Arc::new(StaticProvider {
            name: "fcm",
            result,
            calls: AtomicUsize::new(0),
            expected_token: None,
        });
        let worker = ExternalPushRetryWorker::new(
            store,
            token_resolver(),
            vec![provider.clone() as Arc<dyn ExternalPushProvider>],
            ExternalPushRetryWorkerConfig {
                batch_size: 10,
                max_attempts: 3,
                base_backoff_seconds: 60,
            },
        );
        (worker, provider)
    }

    #[tokio::test]
    async fn retry_worker_marks_succeeded_without_mutating_four_layer_state() {
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        store.save_failure(pending_record(0, 100)).unwrap();
        let (worker, provider) = worker(store.clone(), PushResult::Sent);

        let report = worker.run_once(100).await.unwrap();

        assert_eq!(report.due, 1);
        assert_eq!(report.retrying, 1);
        assert_eq!(report.succeeded, 1);
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
        let records = store.list_failures(10).unwrap();
        assert_eq!(records[0].status, ExternalPushFailureStatus::Succeeded);
        assert!(store.list_due(10_000, 10).unwrap().is_empty());
    }

    #[tokio::test]
    async fn retry_worker_recovers_an_expired_retrying_lease_after_restart() {
        // given
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        let record = pending_record(0, 100);
        let failure_key = record.failure_key();
        store.save_failure(record).unwrap();
        assert!(store
            .claim_retrying(&failure_key, 0, 1, 160)
            .expect("first worker claims the pending failure"));
        let (worker, provider) = worker(store.clone(), PushResult::Sent);

        // when: the first worker has exited after its durable claim.
        let report = worker.run_once(160).await.unwrap();

        // then
        assert_eq!(report.due, 1);
        assert_eq!(report.retrying, 1);
        assert_eq!(report.succeeded, 1);
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
        let records = store.list_failures(10).unwrap();
        assert_eq!(records[0].status, ExternalPushFailureStatus::Succeeded);
        assert_eq!(records[0].attempt_count, 2);
    }

    #[tokio::test]
    async fn retry_worker_selects_recorded_provider_when_endpoints_have_multiple_modes() {
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        let apns = ResolvedDeviceTokenEndpoint::test_endpoint_with_identity(
            crate::repository::DevicePushProvider::Apns,
            "apns-token",
            "apns-hash",
            1,
        );
        let fcm = ResolvedDeviceTokenEndpoint::test_endpoint_with_identity(
            crate::repository::DevicePushProvider::Fcm,
            "fcm-token",
            "fcm-hash",
            1,
        );
        store.save_failure(pending_record(0, 100)).unwrap();
        let resolver = Arc::new(EndpointRetryResolver {
            endpoints: vec![apns, fcm],
        });
        let provider = Arc::new(StaticProvider {
            name: "fcm",
            result: PushResult::Sent,
            calls: AtomicUsize::new(0),
            expected_token: Some("fcm-token"),
        });
        let worker = ExternalPushRetryWorker::new(
            store.clone(),
            resolver,
            vec![provider.clone() as Arc<dyn ExternalPushProvider>],
            ExternalPushRetryWorkerConfig {
                batch_size: 10,
                max_attempts: 3,
                base_backoff_seconds: 60,
            },
        );

        let report = worker.run_once(100).await.unwrap();

        assert_eq!(report.succeeded, 1);
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
        assert_eq!(
            store.list_failures(10).unwrap()[0].status,
            ExternalPushFailureStatus::Succeeded
        );
    }

    #[tokio::test]
    async fn retry_worker_fences_same_provider_endpoint_replacement() {
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        let replacement = ResolvedDeviceTokenEndpoint::test_endpoint_with_identity(
            crate::repository::DevicePushProvider::Fcm,
            "replacement-token",
            "replacement-hash",
            4,
        );
        let recorded = ResolvedDeviceTokenEndpoint::test_endpoint_with_identity(
            crate::repository::DevicePushProvider::Fcm,
            "old-token",
            "old-hash",
            3,
        );
        let mut record = pending_record(0, 100);
        record.endpoint_identity = Some(
            crate::updates::push::external_push_failure_store::ExternalPushEndpointIdentity::new(
                recorded.key.clone(),
                recorded.version,
            ),
        );
        store.save_failure(record).unwrap();
        let resolver = Arc::new(EndpointRetryResolver {
            endpoints: vec![replacement, recorded],
        });
        let provider = Arc::new(StaticProvider {
            name: "fcm",
            result: PushResult::Sent,
            calls: AtomicUsize::new(0),
            expected_token: Some("old-token"),
        });
        let worker = ExternalPushRetryWorker::new(
            store.clone(),
            resolver,
            vec![provider.clone() as Arc<dyn ExternalPushProvider>],
            ExternalPushRetryWorkerConfig {
                batch_size: 10,
                max_attempts: 3,
                base_backoff_seconds: 60,
            },
        );

        let report = worker.run_once(100).await.unwrap();

        assert_eq!(report.succeeded, 1);
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
        assert_eq!(
            store.list_failures(10).unwrap()[0].status,
            ExternalPushFailureStatus::Succeeded
        );
    }

    #[tokio::test]
    async fn retry_worker_marks_stale_endpoint_identity_when_provider_endpoint_is_replaced() {
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        let replacement = ResolvedDeviceTokenEndpoint::test_endpoint_with_identity(
            crate::repository::DevicePushProvider::Fcm,
            "replacement-token",
            "replacement-hash",
            4,
        );
        let recorded = ResolvedDeviceTokenEndpoint::test_endpoint_with_identity(
            crate::repository::DevicePushProvider::Fcm,
            "old-token",
            "old-hash",
            3,
        );
        let mut record = pending_record(0, 100);
        record.endpoint_identity = Some(
            crate::updates::push::external_push_failure_store::ExternalPushEndpointIdentity::new(
                recorded.key,
                recorded.version,
            ),
        );
        store.save_failure(record).unwrap();
        let resolver = Arc::new(EndpointRetryResolver {
            endpoints: vec![replacement],
        });
        let provider = Arc::new(StaticProvider {
            name: "fcm",
            result: PushResult::Sent,
            calls: AtomicUsize::new(0),
            expected_token: None,
        });
        let worker = ExternalPushRetryWorker::new(
            store.clone(),
            resolver,
            vec![provider.clone() as Arc<dyn ExternalPushProvider>],
            ExternalPushRetryWorkerConfig {
                batch_size: 10,
                max_attempts: 3,
                base_backoff_seconds: 60,
            },
        );

        let report = worker.run_once(100).await.unwrap();

        assert_eq!(report.terminal, 1);
        assert_eq!(provider.calls.load(Ordering::Relaxed), 0);
        assert_eq!(
            store.list_failures(10).unwrap()[0].next_retry_at_or_status,
            "terminal:stale_endpoint_identity"
        );
    }

    #[tokio::test]
    async fn retry_worker_backs_off_after_provider_error() {
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        store.save_failure(pending_record(0, 100)).unwrap();
        let (worker, provider) =
            worker(store.clone(), PushResult::Transient("FCM_BUSY".to_string()));

        let report = worker.run_once(100).await.unwrap();

        assert_eq!(report.due, 1);
        assert_eq!(report.rescheduled, 1);
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
        assert!(store.list_due(219, 10).unwrap().is_empty());
        let due = store.list_due(220, 10).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].status, ExternalPushFailureStatus::Pending);
        assert_eq!(due[0].attempt_count, 1);
        assert_eq!(due[0].last_error.as_deref(), Some("FCM_BUSY"));
    }

    #[tokio::test]
    async fn retry_worker_marks_terminal_after_max_attempts() {
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        store.save_failure(pending_record(3, 100)).unwrap();
        let (worker, provider) =
            worker(store.clone(), PushResult::Transient("FCM_BUSY".to_string()));

        let report = worker.run_once(100).await.unwrap();

        assert_eq!(report.due, 1);
        assert_eq!(report.terminal, 1);
        assert_eq!(provider.calls.load(Ordering::Relaxed), 0);
        let records = store.list_failures(10).unwrap();
        assert_eq!(records[0].status, ExternalPushFailureStatus::Terminal);
        assert_eq!(
            records[0].next_retry_at_or_status,
            "terminal:retry_attempts_exhausted"
        );
    }

    #[tokio::test]
    async fn retry_worker_skips_stale_due_snapshot_after_claim() {
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        let stale = pending_record(0, 100);
        let failure_key = stale.failure_key();
        store.save_failure(stale.clone()).unwrap();
        assert!(store.claim_retrying(&failure_key, 0, 1, 160).unwrap());
        let (worker, provider) = worker(store.clone(), PushResult::Sent);
        let mut report = ExternalPushRetryWorkerReport {
            due: 1,
            ..ExternalPushRetryWorkerReport::default()
        };

        worker.retry_record(stale, 100, &mut report).await.unwrap();

        assert_eq!(report.retrying, 0);
        assert_eq!(report.succeeded, 0);
        assert_eq!(provider.calls.load(Ordering::Relaxed), 0);
        let records = store.list_failures(10).unwrap();
        assert_eq!(records[0].status, ExternalPushFailureStatus::Retrying);
    }

    #[tokio::test]
    async fn retry_worker_spawn_loop_processes_due_and_shutdowns() {
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        store.save_failure(pending_record(0, 0)).unwrap();
        let (worker, provider) = worker(store.clone(), PushResult::Sent);
        let shutdown = Arc::new(worker).spawn(ExternalPushRetryRuntimeConfig {
            enabled: true,
            interval: Duration::from_millis(10),
        });

        tokio::time::sleep(Duration::from_millis(40)).await;
        let _ = shutdown.send(());

        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
        let records = store.list_failures(10).unwrap();
        assert_eq!(records[0].status, ExternalPushFailureStatus::Succeeded);
    }

    #[tokio::test]
    async fn retry_worker_spawn_loop_records_metrics_report() {
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        store.save_failure(pending_record(0, 0)).unwrap();
        let provider = Arc::new(StaticProvider {
            name: "fcm",
            result: PushResult::Sent,
            calls: AtomicUsize::new(0),
            expected_token: None,
        });
        let metrics = Arc::new(RecordingMetricsSink::default());
        let worker = ExternalPushRetryWorker::new_with_metrics(
            store.clone(),
            token_resolver(),
            vec![provider as Arc<dyn ExternalPushProvider>],
            ExternalPushRetryWorkerConfig {
                batch_size: 10,
                max_attempts: 3,
                base_backoff_seconds: 60,
            },
            Some(metrics.clone()),
        );
        let shutdown = Arc::new(worker).spawn(ExternalPushRetryRuntimeConfig {
            enabled: true,
            interval: Duration::from_millis(10),
        });

        tokio::time::sleep(Duration::from_millis(40)).await;
        let _ = shutdown.send(());

        let reports = metrics.reports.lock().unwrap();
        assert!(reports
            .iter()
            .any(|report| { report.due == 1 && report.retrying == 1 && report.succeeded == 1 }));
    }

    #[test]
    fn retry_worker_config_loads_from_env() {
        std::env::set_var("EXTERNAL_PUSH_RETRY_WORKER_ENABLED", "true");
        std::env::set_var("EXTERNAL_PUSH_RETRY_WORKER_INTERVAL_SECONDS", "7");
        std::env::set_var("EXTERNAL_PUSH_RETRY_WORKER_BATCH_SIZE", "13");
        std::env::set_var("EXTERNAL_PUSH_RETRY_WORKER_MAX_ATTEMPTS", "5");
        std::env::set_var("EXTERNAL_PUSH_RETRY_WORKER_BASE_BACKOFF_SECONDS", "11");

        let runtime = ExternalPushRetryRuntimeConfig::from_env();
        let worker = ExternalPushRetryWorkerConfig::from_env();

        assert!(runtime.enabled);
        assert_eq!(runtime.interval, Duration::from_secs(7));
        assert_eq!(worker.batch_size, 13);
        assert_eq!(worker.max_attempts, 5);
        assert_eq!(worker.base_backoff_seconds, 11);

        std::env::remove_var("EXTERNAL_PUSH_RETRY_WORKER_ENABLED");
        std::env::remove_var("EXTERNAL_PUSH_RETRY_WORKER_INTERVAL_SECONDS");
        std::env::remove_var("EXTERNAL_PUSH_RETRY_WORKER_BATCH_SIZE");
        std::env::remove_var("EXTERNAL_PUSH_RETRY_WORKER_MAX_ATTEMPTS");
        std::env::remove_var("EXTERNAL_PUSH_RETRY_WORKER_BASE_BACKOFF_SECONDS");
    }
}
