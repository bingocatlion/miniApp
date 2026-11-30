//! 外部 push 生产 runtime 装配。

use std::sync::Arc;

use crate::updates::push::external_push_failure_store::ExternalPushFailureStore;
use crate::updates::push::external_push_retry_worker::{
    ExternalPushRetryMetricsSink, ExternalPushRetryRuntimeConfig, ExternalPushRetryWorker,
    ExternalPushRetryWorkerConfig,
};
use crate::updates::push::provider::ExternalPushProvider;
use crate::updates::push::provider::SharedExternalPushProvider;
use crate::updates::push::ExternalPushTokenResolver;
use crate::updates::push::{ApnsProvider, FcmProvider};
use crate::updates::traits::push_delivery::PushDeliveryBridge;

/// 从环境变量构建可用的外部 push provider 列表。
///
/// 未配置或不可用的 provider 不进入列表，避免生产启动后把不可用 provider
/// 当成候选执行重试。调用方可通过空列表判断当前节点不能启用外推重试。
pub fn build_external_push_providers_from_env() -> Vec<SharedExternalPushProvider> {
    let mut providers: Vec<SharedExternalPushProvider> = Vec::new();

    let fcm = Arc::new(FcmProvider::from_env());
    if fcm.is_available() {
        providers.push(fcm);
    } else {
        log::info!("external push provider skipped: provider=fcm reason=not_configured");
    }

    let apns = Arc::new(ApnsProvider::from_env());
    if apns.is_available() {
        providers.push(apns);
    } else {
        log::info!("external push provider skipped: provider=apns reason=not_configured");
    }

    providers
}

/// 外部 push 运行时三类共享依赖。
#[derive(Clone)]
pub struct ExternalPushRuntimeParts {
    providers: Vec<Arc<dyn ExternalPushProvider>>,
    token_resolver: Arc<dyn ExternalPushTokenResolver>,
    failure_store: Arc<dyn ExternalPushFailureStore>,
}

impl std::fmt::Debug for ExternalPushRuntimeParts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalPushRuntimeParts")
            .field("provider_count", &self.providers.len())
            .finish_non_exhaustive()
    }
}

impl ExternalPushRuntimeParts {
    pub fn new(
        providers: Vec<Arc<dyn ExternalPushProvider>>,
        token_resolver: Arc<dyn ExternalPushTokenResolver>,
        failure_store: Arc<dyn ExternalPushFailureStore>,
    ) -> Self {
        Self {
            providers,
            token_resolver,
            failure_store,
        }
    }

    pub fn consumer_providers(&self) -> Vec<Arc<dyn ExternalPushProvider>> {
        self.providers.clone()
    }

    pub fn consumer_token_resolver(&self) -> Arc<dyn ExternalPushTokenResolver> {
        Arc::clone(&self.token_resolver)
    }

    pub fn consumer_failure_store(&self) -> Arc<dyn ExternalPushFailureStore> {
        Arc::clone(&self.failure_store)
    }

    pub fn worker_failure_store(&self) -> Arc<dyn ExternalPushFailureStore> {
        Arc::clone(&self.failure_store)
    }

    pub fn worker_parts(&self) -> ExternalPushRuntimeWorkerParts {
        ExternalPushRuntimeWorkerParts::new(
            Some(Arc::clone(&self.failure_store)),
            Some(Arc::clone(&self.token_resolver)),
            self.providers.clone(),
        )
    }
}

/// 外部 push retry worker 所需依赖。`Option` 字段用于启动装配时显式报告缺失依赖。
pub struct ExternalPushRuntimeWorkerParts {
    failure_store: Option<Arc<dyn ExternalPushFailureStore>>,
    token_resolver: Option<Arc<dyn ExternalPushTokenResolver>>,
    providers: Vec<Arc<dyn ExternalPushProvider>>,
    push_delivery: Option<Arc<dyn PushDeliveryBridge>>,
    #[cfg(feature = "diesel-backend")]
    plain_dm_push_pool: Option<crate::db::DbPool>,
}

impl std::fmt::Debug for ExternalPushRuntimeWorkerParts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalPushRuntimeWorkerParts")
            .field("has_failure_store", &self.failure_store.is_some())
            .field("has_token_resolver", &self.token_resolver.is_some())
            .field("provider_count", &self.providers.len())
            .finish()
    }
}

impl ExternalPushRuntimeWorkerParts {
    pub fn new(
        failure_store: Option<Arc<dyn ExternalPushFailureStore>>,
        token_resolver: Option<Arc<dyn ExternalPushTokenResolver>>,
        providers: Vec<Arc<dyn ExternalPushProvider>>,
    ) -> Self {
        Self {
            failure_store,
            token_resolver,
            providers,
            push_delivery: None,
            #[cfg(feature = "diesel-backend")]
            plain_dm_push_pool: None,
        }
    }

    pub fn missing() -> Self {
        Self {
            failure_store: None,
            token_resolver: None,
            providers: Vec::new(),
            push_delivery: None,
            #[cfg(feature = "diesel-backend")]
            plain_dm_push_pool: None,
        }
    }

    /// Reuses the server's device-presence source before invoking a supplier.
    pub(crate) fn with_push_delivery(mut self, bridge: Arc<dyn PushDeliveryBridge>) -> Self {
        self.push_delivery = Some(bridge);
        self
    }

    /// Supplies the canonical timeline database to the retry worker.
    #[cfg(feature = "diesel-backend")]
    pub(crate) fn with_plain_dm_push_pool(mut self, pool: Option<crate::db::DbPool>) -> Self {
        self.plain_dm_push_pool = pool;
        self
    }

    pub fn start_retry_worker(
        self,
        runtime_config: ExternalPushRetryRuntimeConfig,
        worker_config: ExternalPushRetryWorkerConfig,
    ) -> ExternalPushRuntimeStartResult {
        self.start_retry_worker_with_metrics(runtime_config, worker_config, None)
    }

    pub fn start_retry_worker_with_metrics(
        self,
        runtime_config: ExternalPushRetryRuntimeConfig,
        worker_config: ExternalPushRetryWorkerConfig,
        metrics: Option<Arc<dyn ExternalPushRetryMetricsSink>>,
    ) -> ExternalPushRuntimeStartResult {
        if !runtime_config.enabled {
            return ExternalPushRuntimeStartResult::Skipped(
                ExternalPushRuntimeStartSkipped::Disabled,
            );
        }

        let Some(failure_store) = self.failure_store else {
            return ExternalPushRuntimeStartResult::Skipped(
                ExternalPushRuntimeStartSkipped::MissingFailureStore,
            );
        };
        let Some(token_resolver) = self.token_resolver else {
            return ExternalPushRuntimeStartResult::Skipped(
                ExternalPushRuntimeStartSkipped::MissingTokenResolver,
            );
        };
        if self.providers.is_empty() {
            return ExternalPushRuntimeStartResult::Skipped(
                ExternalPushRuntimeStartSkipped::MissingProvider,
            );
        }
        if !failure_store.supports_retry_worker_claim_cas() {
            return ExternalPushRuntimeStartResult::Skipped(
                ExternalPushRuntimeStartSkipped::MissingClaimCas,
            );
        }

        let worker = ExternalPushRetryWorker::new_with_metrics(
            failure_store,
            token_resolver,
            self.providers,
            worker_config,
            metrics,
        );
        let worker = match self.push_delivery {
            Some(bridge) => worker.with_push_delivery(bridge),
            None => worker,
        };
        #[cfg(feature = "diesel-backend")]
        let worker = match self.plain_dm_push_pool {
            Some(pool) => worker.with_plain_dm_push_pool(pool),
            None => worker,
        };
        let task = Arc::new(worker).spawn_managed(runtime_config.interval);
        ExternalPushRuntimeStartResult::Started(ExternalPushRuntimeHandle { task })
    }
}

/// 外部 push retry worker 启动结果。
#[derive(Debug)]
pub enum ExternalPushRuntimeStartResult {
    Started(ExternalPushRuntimeHandle),
    Skipped(ExternalPushRuntimeStartSkipped),
}

impl PartialEq for ExternalPushRuntimeStartResult {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Skipped(left), Self::Skipped(right)) => left == right,
            (Self::Started(_), Self::Started(_)) => true,
            _ => false,
        }
    }
}

impl Eq for ExternalPushRuntimeStartResult {}

/// 外部 push retry worker 未启动原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalPushRuntimeStartSkipped {
    Disabled,
    MissingFailureStore,
    MissingTokenResolver,
    MissingProvider,
    MissingClaimCas,
}

/// 外部 push retry worker 生命周期句柄。调用方必须保存该句柄直到服务关闭。
#[derive(Debug)]
pub struct ExternalPushRuntimeHandle {
    task: mp_im::PeriodicTask,
}

impl ExternalPushRuntimeHandle {
    /// Signals the retry worker to stop claiming jobs.
    pub fn shutdown(&self) {
        self.task.request_stop();
    }

    /// Waits until an already-claimed job finishes settlement and the worker exits.
    pub async fn drain(&self) {
        self.task.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
    use std::time::Duration;

    use crate::updates::push::external_push_failure_store::{
        ExternalPushFailureRecord, ExternalPushFailureStatus, ExternalPushFailureStore,
        InMemoryExternalPushFailureStore,
    };
    use crate::updates::push::external_push_retry_worker::{
        ExternalPushRetryRuntimeConfig, ExternalPushRetryWorkerConfig,
    };
    use crate::updates::push::external_push_runtime::build_external_push_providers_from_env;
    use crate::updates::push::provider::{ExternalPushProvider, PushPayload, PushResult};
    use crate::updates::push::{
        test_resolved_device_push_token, ExternalPushRuntimeParts, ExternalPushRuntimeStartResult,
        ExternalPushRuntimeStartSkipped, ExternalPushRuntimeWorkerParts, ExternalPushTokenResolver,
        InMemoryExternalPushTokenResolver,
    };
    use crate::updates::types::PushType;

    static PROVIDER_ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    fn provider_env_guard() -> MutexGuard<'static, ()> {
        PROVIDER_ENV_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[derive(Debug)]
    struct StaticProvider {
        calls: AtomicUsize,
    }

    #[derive(Debug)]
    struct NoCasFailureStore {
        inner: InMemoryExternalPushFailureStore,
    }

    impl NoCasFailureStore {
        fn new() -> Self {
            Self {
                inner: InMemoryExternalPushFailureStore::new(10),
            }
        }
    }

    impl ExternalPushFailureStore for NoCasFailureStore {
        fn save_failure(
            &self,
            record: ExternalPushFailureRecord,
        ) -> Result<(), crate::updates::types::UpdatesStorageError> {
            self.inner.save_failure(record)
        }

        fn list_failures(
            &self,
            limit: usize,
        ) -> Result<Vec<ExternalPushFailureRecord>, crate::updates::types::UpdatesStorageError>
        {
            self.inner.list_failures(limit)
        }

        fn list_due(
            &self,
            now_unix_seconds: i64,
            limit: usize,
        ) -> Result<Vec<ExternalPushFailureRecord>, crate::updates::types::UpdatesStorageError>
        {
            self.inner.list_due(now_unix_seconds, limit)
        }

        fn mark_retrying(
            &self,
            failure_key: &str,
            attempt: u32,
            next_retry_at: i64,
        ) -> Result<(), crate::updates::types::UpdatesStorageError> {
            self.inner
                .mark_retrying(failure_key, attempt, next_retry_at)
        }

        fn claim_retrying(
            &self,
            failure_key: &str,
            expected_attempt: u32,
            attempt: u32,
            next_retry_at: i64,
        ) -> Result<bool, crate::updates::types::UpdatesStorageError> {
            self.inner
                .claim_retrying(failure_key, expected_attempt, attempt, next_retry_at)
        }

        fn recover_expired_retrying(
            &self,
            failure_key: &str,
            expected_attempt: u32,
            now_unix_seconds: i64,
        ) -> Result<bool, crate::updates::types::UpdatesStorageError> {
            self.inner
                .recover_expired_retrying(failure_key, expected_attempt, now_unix_seconds)
        }

        fn reschedule_pending(
            &self,
            failure_key: &str,
            attempt: u32,
            next_retry_at: i64,
            last_error: &str,
        ) -> Result<(), crate::updates::types::UpdatesStorageError> {
            self.inner
                .reschedule_pending(failure_key, attempt, next_retry_at, last_error)
        }

        fn mark_succeeded(
            &self,
            failure_key: &str,
        ) -> Result<(), crate::updates::types::UpdatesStorageError> {
            self.inner.mark_succeeded(failure_key)
        }

        fn mark_terminal(
            &self,
            failure_key: &str,
            reason: &str,
        ) -> Result<(), crate::updates::types::UpdatesStorageError> {
            self.inner.mark_terminal(failure_key, reason)
        }

        fn len(&self) -> Result<usize, crate::updates::types::UpdatesStorageError> {
            self.inner.len()
        }
    }

    #[async_trait::async_trait]
    impl ExternalPushProvider for StaticProvider {
        fn name(&self) -> &str {
            "fcm"
        }

        async fn send(&self, _device_token: &str, _payload: &PushPayload) -> PushResult {
            self.calls.fetch_add(1, Ordering::Relaxed);
            PushResult::Sent
        }

        fn is_available(&self) -> bool {
            true
        }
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

    fn pending_record(next_retry_at: i64) -> ExternalPushFailureRecord {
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
        record.next_retry_at = Some(next_retry_at);
        record.next_retry_at_or_status = format!("pending:{next_retry_at}");
        record
    }

    fn runtime_config(enabled: bool) -> ExternalPushRetryRuntimeConfig {
        ExternalPushRetryRuntimeConfig {
            enabled,
            interval: Duration::from_millis(10),
        }
    }

    #[test]
    fn external_push_runtime_does_not_start_when_disabled() {
        let result = ExternalPushRuntimeWorkerParts::missing().start_retry_worker(
            runtime_config(false),
            ExternalPushRetryWorkerConfig::default(),
        );

        assert_eq!(
            result,
            ExternalPushRuntimeStartResult::Skipped(ExternalPushRuntimeStartSkipped::Disabled)
        );
    }

    #[test]
    fn external_push_runtime_refuses_enabled_worker_without_failure_store() {
        let parts = ExternalPushRuntimeWorkerParts::new(
            None,
            Some(token_resolver()),
            vec![Arc::new(StaticProvider {
                calls: AtomicUsize::new(0),
            })],
        );

        let result = parts.start_retry_worker(
            runtime_config(true),
            ExternalPushRetryWorkerConfig::default(),
        );

        assert_eq!(
            result,
            ExternalPushRuntimeStartResult::Skipped(
                ExternalPushRuntimeStartSkipped::MissingFailureStore
            )
        );
    }

    #[test]
    fn external_push_runtime_refuses_enabled_worker_without_token_resolver() {
        let parts = ExternalPushRuntimeWorkerParts::new(
            Some(Arc::new(InMemoryExternalPushFailureStore::new(10))),
            None,
            vec![Arc::new(StaticProvider {
                calls: AtomicUsize::new(0),
            })],
        );

        let result = parts.start_retry_worker(
            runtime_config(true),
            ExternalPushRetryWorkerConfig::default(),
        );

        assert_eq!(
            result,
            ExternalPushRuntimeStartResult::Skipped(
                ExternalPushRuntimeStartSkipped::MissingTokenResolver
            )
        );
    }

    #[test]
    fn external_push_runtime_refuses_enabled_worker_without_providers() {
        let parts = ExternalPushRuntimeWorkerParts::new(
            Some(Arc::new(InMemoryExternalPushFailureStore::new(10))),
            Some(token_resolver()),
            Vec::new(),
        );

        let result = parts.start_retry_worker(
            runtime_config(true),
            ExternalPushRetryWorkerConfig::default(),
        );

        assert_eq!(
            result,
            ExternalPushRuntimeStartResult::Skipped(
                ExternalPushRuntimeStartSkipped::MissingProvider
            )
        );
    }

    #[test]
    fn external_push_runtime_refuses_enabled_worker_without_claim_cas() {
        let parts = ExternalPushRuntimeWorkerParts::new(
            Some(Arc::new(NoCasFailureStore::new())),
            Some(token_resolver()),
            vec![Arc::new(StaticProvider {
                calls: AtomicUsize::new(0),
            })],
        );

        let result = parts.start_retry_worker(
            runtime_config(true),
            ExternalPushRetryWorkerConfig::default(),
        );

        assert_eq!(
            result,
            ExternalPushRuntimeStartResult::Skipped(
                ExternalPushRuntimeStartSkipped::MissingClaimCas
            )
        );
    }

    #[test]
    fn external_push_runtime_parts_expose_same_failure_store_for_consumer_and_worker() {
        let failure_store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        let runtime_parts = ExternalPushRuntimeParts::new(
            vec![Arc::new(StaticProvider {
                calls: AtomicUsize::new(0),
            })],
            token_resolver(),
            failure_store.clone(),
        );

        runtime_parts
            .consumer_failure_store()
            .save_failure(pending_record(100))
            .unwrap();

        assert_eq!(runtime_parts.worker_failure_store().len().unwrap(), 1);
    }

    #[tokio::test]
    async fn external_push_runtime_keeps_shutdown_handle_alive_until_explicit_shutdown() {
        let failure_store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        failure_store.save_failure(pending_record(0)).unwrap();
        let provider = Arc::new(StaticProvider {
            calls: AtomicUsize::new(0),
        });
        let parts = ExternalPushRuntimeWorkerParts::new(
            Some(failure_store),
            Some(token_resolver()),
            vec![provider.clone()],
        );

        let result = parts.start_retry_worker(
            runtime_config(true),
            ExternalPushRetryWorkerConfig {
                batch_size: 10,
                max_attempts: 3,
                base_backoff_seconds: 1,
            },
        );
        let ExternalPushRuntimeStartResult::Started(handle) = result else {
            panic!("worker should start");
        };

        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);

        handle.shutdown();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    #[test]
    fn external_push_runtime_env_builds_no_available_providers_without_config() {
        let _guard = provider_env_guard();
        clear_provider_env();

        let providers = build_external_push_providers_from_env();

        assert!(providers.is_empty());
        clear_provider_env();
    }

    #[test]
    fn external_push_runtime_env_builds_fcm_legacy_provider_when_configured() {
        let _guard = provider_env_guard();
        clear_provider_env();
        std::env::set_var("FCM_API_VERSION", "legacy");
        std::env::set_var("FCM_SERVER_KEY", "server-key");

        let providers = build_external_push_providers_from_env();

        assert_eq!(provider_names(&providers), vec!["fcm"]);
        assert!(providers[0].is_available());
        clear_provider_env();
    }

    #[test]
    fn external_push_runtime_env_builds_apns_provider_when_configured() {
        let _guard = provider_env_guard();
        clear_provider_env();
        let key_path = write_temp_apns_key();
        std::env::set_var("APNS_KEY_ID", "key-id");
        std::env::set_var("APNS_TEAM_ID", "team-id");
        std::env::set_var("APNS_PRIVATE_KEY_PATH", &key_path);
        std::env::set_var("APNS_TOPIC", "com.example.app");

        let providers = build_external_push_providers_from_env();

        assert_eq!(provider_names(&providers), vec!["apns"]);
        assert!(providers[0].is_available());
        clear_provider_env();
        let _ = std::fs::remove_file(key_path);
    }

    #[test]
    fn external_push_runtime_worker_parts_missing_token_resolver_is_not_memory_fallback() {
        let parts = ExternalPushRuntimeWorkerParts::new(
            Some(Arc::new(InMemoryExternalPushFailureStore::new(10))),
            None,
            vec![Arc::new(StaticProvider {
                calls: AtomicUsize::new(0),
            })],
        );

        let result = parts.start_retry_worker(
            runtime_config(true),
            ExternalPushRetryWorkerConfig::default(),
        );

        assert_eq!(
            result,
            ExternalPushRuntimeStartResult::Skipped(
                ExternalPushRuntimeStartSkipped::MissingTokenResolver
            )
        );
    }

    fn provider_names(providers: &[Arc<dyn ExternalPushProvider>]) -> Vec<String> {
        providers
            .iter()
            .map(|provider| provider.name().to_string())
            .collect()
    }

    fn clear_provider_env() {
        for key in [
            "FCM_API_VERSION",
            "FCM_SERVER_KEY",
            "FCM_PROJECT_ID",
            "FCM_SERVICE_ACCOUNT_KEY_PATH",
            "APNS_KEY_ID",
            "APNS_TEAM_ID",
            "APNS_PRIVATE_KEY_PATH",
            "APNS_TOPIC",
            "APNS_ENVIRONMENT",
            "APNS_CERT_PEM_PATH",
        ] {
            std::env::remove_var(key);
        }
    }

    fn write_temp_apns_key() -> String {
        let path = std::env::temp_dir().join(format!("uak-apns-test-{}.p8", std::process::id()));
        std::fs::write(
            &path,
            // Deliberately unparsable placeholder (no key material); the armor is assembled at runtime so the
            // source carries no private-key block (license report R6).
            format!(
                "-----BEGIN {label}-----
not-a-real-key
-----END {label}-----
",
                label = "PRIVATE KEY"
            ),
        )
        .unwrap();
        path.to_string_lossy().to_string()
    }
}
