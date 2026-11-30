//! Platform compatibility entry for the shared external push retry worker.

pub use mp_im::push::retry::{ExternalPushRetryMetricsSink, ExternalPushRetryWorkerReport};
pub use mp_im::push::retry_config::{
    ExternalPushRetryRuntimeConfig, ExternalPushRetryWorkerConfig,
};

/// Supplies the platform's native address resolver to the shared retry worker.
pub type ExternalPushRetryWorker =
    mp_im::push::retry::ExternalPushRetryWorker<dyn super::ExternalPushTokenResolver>;

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::*;
    use crate::repository::{DevicePushProvider, DevicePushTokenScope, RepositoryError};
    use crate::updates::push::external_push_failure_store::{
        ExternalPushFailureRecord, ExternalPushFailureStatus, ExternalPushFailureStore,
        InMemoryExternalPushFailureStore,
    };
    use crate::updates::push::external_push_token_resolver::test_endpoint_with_identity;
    use crate::updates::push::provider::{ExternalPushProvider, PushPayload, PushResult};
    use crate::updates::push::ResolvedDeviceTokenEndpoint;
    use crate::updates::push::{
        test_resolved_device_push_token, ExternalPushTokenResolver,
        InMemoryExternalPushTokenResolver,
    };
    use crate::updates::traits::push_delivery::PushDeliveryBridge;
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
        let mut muted = test_endpoint_with_identity(
            crate::repository::DevicePushProvider::Fcm,
            "muted-token",
            "muted-hash",
            1,
        );
        muted.no_muted = true;
        let visible = test_endpoint_with_identity(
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
        let apns = test_endpoint_with_identity(
            crate::repository::DevicePushProvider::Apns,
            "apns-token",
            "apns-hash",
            1,
        );
        let fcm = test_endpoint_with_identity(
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
        let replacement = test_endpoint_with_identity(
            crate::repository::DevicePushProvider::Fcm,
            "replacement-token",
            "replacement-hash",
            4,
        );
        let recorded = test_endpoint_with_identity(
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

    /// A matching endpoint version cannot authorize delivery to a different device.
    #[tokio::test]
    async fn retry_worker_rejects_a_matching_endpoint_owned_by_another_device() {
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        let endpoint = test_endpoint_with_identity(
            DevicePushProvider::Fcm,
            "device-seven-token",
            "device-seven-hash",
            3,
        );
        assert_eq!(endpoint.owner.device_id, 7);
        let mut record = pending_record(0, 100);
        record.device_id = Some(8);
        record.device_ids = vec![8];
        record.endpoint_identity = Some(crate::updates::push::ExternalPushEndpointIdentity::new(
            endpoint.key.clone(),
            endpoint.version,
        ));
        store.save_failure(record).unwrap();
        let provider = Arc::new(StaticProvider {
            name: "fcm",
            result: PushResult::Sent,
            calls: AtomicUsize::new(0),
            expected_token: Some("device-seven-token"),
        });
        let worker = ExternalPushRetryWorker::new(
            store.clone(),
            Arc::new(EndpointRetryResolver {
                endpoints: vec![endpoint],
            }),
            vec![provider.clone()],
            ExternalPushRetryWorkerConfig::default(),
        );

        let report = worker.run_once(100).await.unwrap();

        assert_eq!(provider.calls.load(Ordering::Relaxed), 0);
        assert_eq!((report.succeeded, report.missing_token), (0, 1));
        assert_eq!(
            store.list_failures(1).unwrap()[0].next_retry_at_or_status,
            "terminal:missing_device_token"
        );
    }

    #[tokio::test]
    async fn retry_worker_marks_stale_endpoint_identity_when_provider_endpoint_is_replaced() {
        let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        let replacement = test_endpoint_with_identity(
            crate::repository::DevicePushProvider::Fcm,
            "replacement-token",
            "replacement-hash",
            4,
        );
        let recorded = test_endpoint_with_identity(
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
