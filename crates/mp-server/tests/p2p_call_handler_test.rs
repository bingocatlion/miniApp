use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use im_protocol::protocol::{
    ApiMethodId, P2pCallAcceptRequest, P2pCallAcceptResponse, P2pCallDeviceTarget,
    P2pCallGetIceServersRequest, P2pCallGetIceServersResponse, P2pCallGetStateRequest,
    P2pCallGetStateResponse, P2pCallHangupRequest, P2pCallHangupResponse, P2pCallRejectRequest,
    P2pCallRequestRequest, P2pCallRequestResponse, P2pCallSendSignalRequest,
    P2pCallSendSignalResponse, P2pCallSignal, P2pCallSignalTypeValue, P2pDevicePeer,
    P2pEndpointInfo, P2pPayloadTypeValue, P2pRouteValue, UpdateP2pCallStateCtor,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::{wire2::control::error_code, ProtocolError};
use mp_server::messaging::gateway::audit::GatewayAuditLogger;
use mp_server::messaging::gateway::method_registry::MethodRegistry;
use mp_server::messaging::gateway::rate_limiter::{RateLimitConfig, RateLimiter};
use mp_server::messaging::p2p_call_handlers::register_p2p_call_handlers;
use mp_server::monitoring::SystemMetrics;
use mp_server::p2p::call::{
    MemoryP2pCallStateStore, P2pCallCleanupService, P2pCallCleanupWorker,
    P2pCallCleanupWorkerConfig, P2pCallError, P2pCallIceServerConfig, P2pCallService,
    P2pCallStateRecord, P2pCallStateStore,
};
use mp_server::p2p::mailbox::{
    MemoryP2pMailboxStore, P2pMailboxItem, P2pMailboxPullQuery, P2pMailboxService, P2pMailboxState,
    P2pMailboxStore,
};
use prost::Message;
use tokio::sync::broadcast;

struct EnvVarGuard {
    key: String,
    old: Option<String>,
}

impl EnvVarGuard {
    fn set(key: &str, value: Option<&str>) -> Self {
        let old = std::env::var(key).ok();
        match value {
            Some(v) => {
                std::env::set_var(key, v);
            }
            None => {
                std::env::remove_var(key);
            }
        }
        Self {
            key: key.to_string(),
            old,
        }
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        if let Some(old_value) = self.old.as_deref() {
            std::env::set_var(self.key.as_str(), old_value);
        } else {
            std::env::remove_var(self.key.as_str());
        }
    }
}

fn context(account_id: i64, device_id: i64, method_id: i32) -> RpcContext {
    RpcContext::builder()
        .connection_id("test-conn".to_string())
        .session_id(1)
        .device_id(device_id)
        .user_id(Some(account_id))
        .app_id(Some(600))
        .request_id(1)
        .method_id(method_id)
        .build()
}

fn registry(
    mailbox_store: MemoryP2pMailboxStore,
    ice_config: P2pCallIceServerConfig,
) -> MethodRegistry {
    let mailbox_service = Arc::new(P2pMailboxService::new(mailbox_store));
    let mut registry = MethodRegistry::new(
        Arc::new(RateLimiter::new(RateLimitConfig::default())),
        Arc::new(GatewayAuditLogger::new()),
    );
    register_p2p_call_handlers(
        &mut registry,
        Arc::new(P2pCallService::new(mailbox_service, ice_config)),
    );
    registry
}

fn ice_config() -> P2pCallIceServerConfig {
    P2pCallIceServerConfig {
        stun_urls: vec!["stun:stun.example.com:3478".to_string()],
        turn_urls: vec!["turn:turn.example.com:3478?transport=udp".to_string()],
        turn_username: "turn-user".to_string(),
        turn_credential: "turn-secret".to_string(),
        ttl_seconds: 60,
    }
}

fn target(account_id: i64, device_id: i64) -> P2pCallDeviceTarget {
    target_for_app(600, account_id, device_id)
}

fn target_for_app(app_id: i64, account_id: i64, device_id: i64) -> P2pCallDeviceTarget {
    P2pCallDeviceTarget {
        call_id: "call-lifecycle-1".to_string(),
        peer: Some(P2pDevicePeer {
            app_id,
            account_id,
            device_id,
            endpoint: Some(P2pEndpointInfo {
                endpoint_id: format!("endpoint-{device_id}"),
                endpoint_ticket: format!("ticket-{device_id}"),
                relay_url: "https://relay.example".to_string(),
                direct_addrs: vec!["127.0.0.1:12345".to_string()],
                updated_at: 10_000,
                web_relay_only: false,
            }),
            device_name: format!("device-{device_id}"),
            platform: "ios".to_string(),
            same_user: false,
        }),
        route: P2pRouteValue::P2pRouteMailbox as i32,
    }
}

#[derive(Clone)]
struct RejectDuringPutMailboxStore {
    inner: MemoryP2pMailboxStore,
    call_store: MemoryP2pCallStateStore,
}

#[derive(Clone)]
struct FailFirstCleanupCallStateStore {
    inner: MemoryP2pCallStateStore,
    failures_remaining: Arc<AtomicU64>,
}

#[async_trait]
impl P2pCallStateStore for FailFirstCleanupCallStateStore {
    async fn upsert_call_state(
        &self,
        record: P2pCallStateRecord,
    ) -> mp_server::p2p::call::P2pCallResult<()> {
        self.inner.upsert_call_state(record).await
    }

    async fn get_call_state(
        &self,
        app_id: i64,
        call_id: &str,
    ) -> mp_server::p2p::call::P2pCallResult<Option<P2pCallStateRecord>> {
        self.inner.get_call_state(app_id, call_id).await
    }

    async fn transition_call_state(
        &self,
        app_id: i64,
        call_id: &str,
        expected_state: &str,
        next_state: &str,
        now_ms: i64,
    ) -> mp_server::p2p::call::P2pCallResult<P2pCallStateRecord> {
        self.inner
            .transition_call_state(app_id, call_id, expected_state, next_state, now_ms)
            .await
    }

    /// Delegates terminal commits while retaining the cleanup-only failure fixture.
    async fn commit_terminal<M: P2pMailboxStore>(
        &self,
        expected: P2pCallStateRecord,
        next: P2pCallStateRecord,
        mailbox: &P2pMailboxService<M>,
        items: Vec<P2pMailboxItem>,
    ) -> mp_server::p2p::call::P2pCallResult<()> {
        self.inner
            .commit_terminal(expected, next, mailbox, items)
            .await
    }

    async fn clear_expired_call_states(
        &self,
        app_id: i64,
        updated_before_ms: i64,
    ) -> mp_server::p2p::call::P2pCallResult<usize> {
        loop {
            let failures_remaining = self.failures_remaining.load(Ordering::SeqCst);
            if failures_remaining == 0 {
                break;
            }
            if self
                .failures_remaining
                .compare_exchange(
                    failures_remaining,
                    failures_remaining - 1,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok()
            {
                return Err(P2pCallError::Storage(
                    "transient cleanup failure".to_string(),
                ));
            }
        }
        self.inner
            .clear_expired_call_states(app_id, updated_before_ms)
            .await
    }
}

#[async_trait]
impl P2pMailboxStore for RejectDuringPutMailboxStore {
    async fn put_batch(
        &self,
        items: Vec<P2pMailboxItem>,
    ) -> mp_server::p2p::mailbox::traits::P2pMailboxResult<()> {
        self.call_store
            .upsert_call_state(P2pCallStateRecord {
                call_id: "answer-race-call".to_string(),
                app_id: 600,
                caller_account_id: 20,
                caller_device_id: 2001,
                targets: vec![P2pCallDeviceTarget {
                    call_id: "answer-race-call".to_string(),
                    ..target(30, 3001)
                }],
                state: "rejected".to_string(),
                updated_at: 1_500,
            })
            .await
            .expect("inject concurrent rejected state");
        self.inner.put_batch(items).await
    }

    async fn get_state(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
    ) -> mp_server::p2p::mailbox::traits::P2pMailboxResult<P2pMailboxState> {
        self.inner
            .get_state(app_id, target_account_id, target_device_id)
            .await
    }

    async fn pull(
        &self,
        query: P2pMailboxPullQuery,
    ) -> mp_server::p2p::mailbox::traits::P2pMailboxResult<Vec<P2pMailboxItem>> {
        self.inner.pull(query).await
    }

    async fn ack_delete_items(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
        item_ids: Vec<String>,
    ) -> mp_server::p2p::mailbox::traits::P2pMailboxResult<Vec<String>> {
        self.inner
            .ack_delete_items(app_id, target_account_id, target_device_id, item_ids)
            .await
    }

    async fn clear_expired(
        &self,
        now_ms: i64,
    ) -> mp_server::p2p::mailbox::traits::P2pMailboxResult<usize> {
        self.inner.clear_expired(now_ms).await
    }

    async fn clear_expired_for_app(
        &self,
        app_id: i64,
        now_ms: i64,
    ) -> mp_server::p2p::mailbox::traits::P2pMailboxResult<usize> {
        self.inner.clear_expired_for_app(app_id, now_ms).await
    }

    async fn count_size(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: Option<i64>,
    ) -> mp_server::p2p::mailbox::traits::P2pMailboxResult<(usize, u64)> {
        self.inner
            .count_size(app_id, target_account_id, target_device_id)
            .await
    }

    async fn existing_item_ids(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
        item_ids: Vec<String>,
    ) -> mp_server::p2p::mailbox::traits::P2pMailboxResult<Vec<String>> {
        self.inner
            .existing_item_ids(app_id, target_account_id, target_device_id, item_ids)
            .await
    }
}

#[tokio::test]
async fn p2p_call_memory_state_store_clears_only_expired_app_scope() {
    let store = MemoryP2pCallStateStore::default();
    store
        .upsert_call_state(P2pCallStateRecord {
            call_id: "old-call".to_string(),
            app_id: 600,
            caller_account_id: 20,
            caller_device_id: 2001,
            targets: vec![target(30, 3001)],
            state: "ended".to_string(),
            updated_at: 1_000,
        })
        .await
        .expect("insert old call");
    store
        .upsert_call_state(P2pCallStateRecord {
            call_id: "young-call".to_string(),
            app_id: 600,
            caller_account_id: 20,
            caller_device_id: 2001,
            targets: vec![target(30, 3001)],
            state: "ringing".to_string(),
            updated_at: 5_000,
        })
        .await
        .expect("insert young call");
    store
        .upsert_call_state(P2pCallStateRecord {
            call_id: "other-app-old-call".to_string(),
            app_id: 601,
            caller_account_id: 20,
            caller_device_id: 2001,
            targets: vec![target(30, 3001)],
            state: "ended".to_string(),
            updated_at: 1_000,
        })
        .await
        .expect("insert other app call");

    let service = P2pCallService::with_state_store(
        Arc::new(P2pMailboxService::new(MemoryP2pMailboxStore::default())),
        P2pCallIceServerConfig::default(),
        store.clone(),
    );
    let removed = service
        .clear_expired_call_states(600, 2_000)
        .await
        .expect("clear expired calls");

    assert_eq!(removed, 1);
    assert!(store
        .get_call_state(600, "old-call")
        .await
        .unwrap()
        .is_none());
    assert!(store
        .get_call_state(600, "young-call")
        .await
        .unwrap()
        .is_some());
    assert!(store
        .get_call_state(601, "other-app-old-call")
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn p2p_call_memory_state_store_clears_negative_tenant_app_scope() {
    let store = MemoryP2pCallStateStore::default();
    for (app_id, call_id) in [
        (-10, "tenant-old-call"),
        (-11, "other-tenant-old-call"),
        (600, "positive-app-old-call"),
    ] {
        store
            .upsert_call_state(P2pCallStateRecord {
                call_id: call_id.to_string(),
                app_id,
                caller_account_id: 20,
                caller_device_id: 2001,
                targets: vec![P2pCallDeviceTarget {
                    call_id: call_id.to_string(),
                    ..target_for_app(app_id, 30, 3001)
                }],
                state: "ended".to_string(),
                updated_at: 1_000,
            })
            .await
            .expect("insert call");
    }

    let removed = store
        .clear_expired_call_states(-10, 2_000)
        .await
        .expect("clear negative tenant app scope");

    assert_eq!(removed, 1);
    assert!(store
        .get_call_state(-10, "tenant-old-call")
        .await
        .unwrap()
        .is_none());
    assert!(store
        .get_call_state(-11, "other-tenant-old-call")
        .await
        .unwrap()
        .is_some());
    assert!(store
        .get_call_state(600, "positive-app-old-call")
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn p2p_call_cleanup_service_clears_expired_app_scope() {
    let store = MemoryP2pCallStateStore::default();
    store
        .upsert_call_state(P2pCallStateRecord {
            call_id: "cleanup-old-call".to_string(),
            app_id: 600,
            caller_account_id: 20,
            caller_device_id: 2001,
            targets: vec![target(30, 3001)],
            state: "ended".to_string(),
            updated_at: 1_000,
        })
        .await
        .expect("insert old call");
    store
        .upsert_call_state(P2pCallStateRecord {
            call_id: "cleanup-young-call".to_string(),
            app_id: 600,
            caller_account_id: 20,
            caller_device_id: 2001,
            targets: vec![target(30, 3001)],
            state: "ringing".to_string(),
            updated_at: 5_000,
        })
        .await
        .expect("insert young call");
    store
        .upsert_call_state(P2pCallStateRecord {
            call_id: "cleanup-other-app-old-call".to_string(),
            app_id: 601,
            caller_account_id: 20,
            caller_device_id: 2001,
            targets: vec![target(30, 3001)],
            state: "ended".to_string(),
            updated_at: 1_000,
        })
        .await
        .expect("insert other app call");

    let cleanup = P2pCallCleanupService::new(store.clone());
    let removed = cleanup
        .clear_expired_for_app(600, 2_000)
        .await
        .expect("clear expired calls");

    assert_eq!(removed, 1);
    assert!(store
        .get_call_state(600, "cleanup-old-call")
        .await
        .unwrap()
        .is_none());
    assert!(store
        .get_call_state(600, "cleanup-young-call")
        .await
        .unwrap()
        .is_some());
    assert!(store
        .get_call_state(601, "cleanup-other-app-old-call")
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn p2p_call_cleanup_service_records_one_run_summary() {
    let store = MemoryP2pCallStateStore::default();
    store
        .upsert_call_state(P2pCallStateRecord {
            call_id: "summary-old-call".to_string(),
            app_id: 600,
            caller_account_id: 20,
            caller_device_id: 2001,
            targets: vec![target(30, 3001)],
            state: "ended".to_string(),
            updated_at: 1_000,
        })
        .await
        .expect("insert old call");
    store
        .upsert_call_state(P2pCallStateRecord {
            call_id: "summary-young-call".to_string(),
            app_id: 600,
            caller_account_id: 20,
            caller_device_id: 2001,
            targets: vec![target(30, 3001)],
            state: "ringing".to_string(),
            updated_at: 5_000,
        })
        .await
        .expect("insert young call");

    let cleanup = P2pCallCleanupService::new(store.clone());
    let summary = cleanup
        .run_once_for_app(600, 2_000, 10_000)
        .await
        .expect("run cleanup");

    assert_eq!(summary.app_id, 600);
    assert_eq!(summary.updated_before_ms, 2_000);
    assert_eq!(summary.started_at_ms, 10_000);
    assert_eq!(summary.removed_count, 1);
    assert_eq!(cleanup.stats().run_count, 1);
    assert_eq!(cleanup.stats().last_removed_count, 1);
    assert_eq!(cleanup.stats().last_run_at_ms, Some(10_000));
    assert_eq!(cleanup.stats().last_error, None);
}

#[tokio::test]
async fn p2p_call_cleanup_worker_runs_app_scoped_tick() {
    let store = MemoryP2pCallStateStore::default();
    for (app_id, call_id, updated_at) in [
        (600, "worker-old-a", 1_000),
        (601, "worker-old-b", 1_500),
        (600, "worker-young-a", 9_500),
    ] {
        store
            .upsert_call_state(P2pCallStateRecord {
                call_id: call_id.to_string(),
                app_id,
                caller_account_id: 20,
                caller_device_id: 2001,
                targets: vec![P2pCallDeviceTarget {
                    call_id: call_id.to_string(),
                    ..target(30, 3001)
                }],
                state: "ended".to_string(),
                updated_at,
            })
            .await
            .expect("insert call state");
    }

    let cleanup = P2pCallCleanupService::new(store.clone());
    let worker = P2pCallCleanupWorker::new(
        cleanup,
        P2pCallCleanupWorkerConfig {
            app_ids: vec![600, 601],
            retention_ms: 5_000,
        },
    );
    let report = worker.run_once(10_000).await.expect("run worker tick");

    assert_eq!(report.started_at_ms, 10_000);
    assert_eq!(report.updated_before_ms, 5_000);
    assert_eq!(report.app_count, 2);
    assert_eq!(report.removed_count, 2);
    assert!(store
        .get_call_state(600, "worker-old-a")
        .await
        .unwrap()
        .is_none());
    assert!(store
        .get_call_state(601, "worker-old-b")
        .await
        .unwrap()
        .is_none());
    assert!(store
        .get_call_state(600, "worker-young-a")
        .await
        .unwrap()
        .is_some());
}

#[test]
fn p2p_call_cleanup_worker_config_reads_app_ids_and_retention_from_env() {
    let _app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_APP_IDS", Some("600, 601, bad, 602"));
    let _retention = EnvVarGuard::set("P2P_CALL_CLEANUP_RETENTION_MS", Some("90000"));

    let config = P2pCallCleanupWorkerConfig::from_env_with_default_app_id(700);

    assert_eq!(config.app_ids, vec![600, 601, 602]);
    assert_eq!(config.retention_ms, 90_000);

    drop(_app_ids);
    drop(_retention);

    let fallback = P2pCallCleanupWorkerConfig::from_env_with_default_app_id(700);
    assert_eq!(fallback.app_ids, vec![700]);
    assert!(fallback.retention_ms > 0);

    let multi_default =
        P2pCallCleanupWorkerConfig::from_env_with_default_app_ids(vec![700, 701, 700, -1]);
    assert_eq!(multi_default.app_ids, vec![700, 701, -1]);

    let invalid_app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_APP_IDS", Some("bad, 0"));
    assert!(!P2pCallCleanupWorkerConfig::has_explicit_app_ids_env());
    drop(invalid_app_ids);

    let _valid_app_ids = EnvVarGuard::set("P2P_CALL_CLEANUP_APP_IDS", Some("bad, -10, 603"));
    assert!(P2pCallCleanupWorkerConfig::has_explicit_app_ids_env());
    assert_eq!(
        P2pCallCleanupWorkerConfig::explicit_app_ids_from_env(),
        vec![-10, 603]
    );

    #[cfg(feature = "diesel-backend")]
    {
        use mp_server::p2p::call_cleanup::P2pCallStateCleaner;
        use mp_server::worker::{SystemClock, Worker};

        let _enabled = EnvVarGuard::set("P2P_CALL_CLEANUP_ENABLED", Some("true"));
        let _require = EnvVarGuard::set("P2P_CALL_CLEANUP_REQUIRE_EXPLICIT_APP_IDS", Some("false"));
        let _interval = EnvVarGuard::set("P2P_CALL_CLEANUP_INTERVAL_MS", Some("100"));
        let configure = || P2pCallStateCleaner::from_env(Arc::new(SystemClock));

        assert!(configure().is_none(), "explicit scope stays app-scoped");
        let _all = EnvVarGuard::set("P2P_CALL_CLEANUP_APP_IDS", None);
        assert_eq!(configure().unwrap().interval(), Duration::from_millis(100));
        {
            let _require =
                EnvVarGuard::set("P2P_CALL_CLEANUP_REQUIRE_EXPLICIT_APP_IDS", Some("true"));
            assert!(
                configure().is_none(),
                "missing required scope blocks fleet cleanup"
            );
        }
        let _disabled = EnvVarGuard::set("P2P_CALL_CLEANUP_ENABLED", Some("false"));
        assert!(
            configure().is_none(),
            "disabled cleanup also stops fleet cleanup"
        );
    }
}

#[tokio::test]
async fn p2p_call_cleanup_worker_runs_scheduled_loop_and_exports_stats() {
    let store = MemoryP2pCallStateStore::default();
    store
        .upsert_call_state(P2pCallStateRecord {
            call_id: "scheduled-old-call".to_string(),
            app_id: 600,
            caller_account_id: 20,
            caller_device_id: 2001,
            targets: vec![target(30, 3001)],
            state: "ended".to_string(),
            updated_at: 1,
        })
        .await
        .expect("insert old call");

    let cleanup = P2pCallCleanupService::new(store.clone());
    let worker = P2pCallCleanupWorker::new(
        cleanup,
        P2pCallCleanupWorkerConfig {
            app_ids: vec![600],
            retention_ms: 1,
        },
    );
    let metrics = Arc::new(SystemMetrics::default());
    let observed_runs = Arc::new(AtomicU64::new(0));
    let (shutdown_tx, shutdown_rx) = broadcast::channel(1);

    let task_metrics = Arc::clone(&metrics);
    let task_observed_runs = Arc::clone(&observed_runs);
    let worker_task = tokio::spawn(async move {
        worker
            .run_until_shutdown(Duration::from_millis(5), shutdown_rx, move |stats| {
                task_observed_runs.store(stats.run_count, Ordering::Relaxed);
                task_metrics.set_p2p_call_cleanup_stats(&stats);
            })
            .await
    });

    tokio::time::timeout(Duration::from_millis(200), async {
        while observed_runs.load(Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("scheduled cleanup should run");
    let _ = shutdown_tx.send(());
    worker_task
        .await
        .expect("cleanup worker task should join")
        .expect("cleanup worker loop should stop cleanly");

    assert!(store
        .get_call_state(600, "scheduled-old-call")
        .await
        .unwrap()
        .is_none());
    let response = metrics.metrics_endpoint().await;
    let body = actix_web::body::to_bytes(response.into_body())
        .await
        .expect("read metrics body");
    let text = std::str::from_utf8(&body).expect("utf8");
    assert!(text.contains("p2p_call_cleanup_runs_total 1"));
    assert!(text.contains("p2p_call_cleanup_last_removed_count 1"));
}

#[tokio::test]
async fn p2p_call_cleanup_worker_continues_after_transient_store_error() {
    let inner = MemoryP2pCallStateStore::default();
    inner
        .upsert_call_state(P2pCallStateRecord {
            call_id: "retry-old-call".to_string(),
            app_id: 600,
            caller_account_id: 20,
            caller_device_id: 2001,
            targets: vec![target(30, 3001)],
            state: "ended".to_string(),
            updated_at: 1,
        })
        .await
        .expect("insert old call");
    let store = FailFirstCleanupCallStateStore {
        inner: inner.clone(),
        failures_remaining: Arc::new(AtomicU64::new(1)),
    };
    let worker = P2pCallCleanupWorker::new(
        P2pCallCleanupService::new(store),
        P2pCallCleanupWorkerConfig {
            app_ids: vec![600],
            retention_ms: 1,
        },
    );
    let metrics = Arc::new(SystemMetrics::default());
    let observed_errors = Arc::new(AtomicU64::new(0));
    let observed_runs = Arc::new(AtomicU64::new(0));
    let (shutdown_tx, shutdown_rx) = broadcast::channel(1);

    let task_metrics = Arc::clone(&metrics);
    let task_observed_errors = Arc::clone(&observed_errors);
    let task_observed_runs = Arc::clone(&observed_runs);
    let worker_task = tokio::spawn(async move {
        worker
            .run_until_shutdown(Duration::from_millis(5), shutdown_rx, move |stats| {
                task_observed_errors.store(stats.error_count, Ordering::Relaxed);
                task_observed_runs.store(stats.run_count, Ordering::Relaxed);
                task_metrics.set_p2p_call_cleanup_stats(&stats);
            })
            .await
    });

    tokio::time::timeout(Duration::from_millis(300), async {
        while observed_errors.load(Ordering::Relaxed) == 0
            || observed_runs.load(Ordering::Relaxed) == 0
        {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("cleanup worker should continue after one transient error");
    let _ = shutdown_tx.send(());
    worker_task
        .await
        .expect("cleanup worker task should join")
        .expect("cleanup worker loop should stop cleanly");

    assert!(inner
        .get_call_state(600, "retry-old-call")
        .await
        .unwrap()
        .is_none());
    let response = metrics.metrics_endpoint().await;
    let body = actix_web::body::to_bytes(response.into_body())
        .await
        .expect("read metrics body");
    let text = std::str::from_utf8(&body).expect("utf8");
    assert!(text.contains("p2p_call_cleanup_errors_total 1"));
    assert!(text.contains("p2p_call_cleanup_runs_total 1"));
    assert!(text.contains("p2p_call_cleanup_last_removed_count 1"));
}

#[tokio::test]
async fn p2p_call_cleanup_worker_uses_dynamic_app_scope_each_tick() {
    let store = MemoryP2pCallStateStore::default();
    for (app_id, call_id) in [(600, "dynamic-local-call"), (601, "dynamic-remote-call")] {
        store
            .upsert_call_state(P2pCallStateRecord {
                call_id: call_id.to_string(),
                app_id,
                caller_account_id: 20,
                caller_device_id: 2001,
                targets: vec![target(30, 3001)],
                state: "ended".to_string(),
                updated_at: 1,
            })
            .await
            .expect("insert old call");
    }

    let worker = P2pCallCleanupWorker::new(
        P2pCallCleanupService::new(store.clone()),
        P2pCallCleanupWorkerConfig {
            app_ids: vec![600],
            retention_ms: 1,
        },
    );
    let current_scope = Arc::new(std::sync::Mutex::new(vec![600]));
    let observed_runs = Arc::new(AtomicU64::new(0));
    let (shutdown_tx, shutdown_rx) = broadcast::channel(1);

    let task_scope = Arc::clone(&current_scope);
    let task_observed_runs = Arc::clone(&observed_runs);
    let worker_task = tokio::spawn(async move {
        worker
            .run_until_shutdown_with_app_ids(
                Duration::from_millis(5),
                shutdown_rx,
                move || task_scope.lock().unwrap().clone(),
                move |stats| {
                    task_observed_runs.store(stats.run_count, Ordering::Relaxed);
                },
            )
            .await
    });

    tokio::time::timeout(Duration::from_millis(200), async {
        while observed_runs.load(Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("first dynamic cleanup tick should run");
    assert!(store
        .get_call_state(600, "dynamic-local-call")
        .await
        .unwrap()
        .is_none());
    assert!(store
        .get_call_state(601, "dynamic-remote-call")
        .await
        .unwrap()
        .is_some());

    *current_scope.lock().unwrap() = vec![600, 601];
    tokio::time::timeout(Duration::from_millis(200), async {
        while observed_runs.load(Ordering::Relaxed) < 2 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("second dynamic cleanup tick should pick up new app scope");
    let _ = shutdown_tx.send(());
    worker_task
        .await
        .expect("cleanup worker task should join")
        .expect("cleanup worker loop should stop cleanly");

    assert!(store
        .get_call_state(601, "dynamic-remote-call")
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn p2p_call_cleanup_worker_handles_dynamic_scope_after_transient_error() {
    let inner = MemoryP2pCallStateStore::default();
    for (app_id, call_id) in [
        (600, "dynamic-retry-local-call"),
        (601, "dynamic-retry-remote-call"),
    ] {
        inner
            .upsert_call_state(P2pCallStateRecord {
                call_id: call_id.to_string(),
                app_id,
                caller_account_id: 20,
                caller_device_id: 2001,
                targets: vec![target(30, 3001)],
                state: "ended".to_string(),
                updated_at: 1,
            })
            .await
            .expect("insert old call");
    }
    let store = FailFirstCleanupCallStateStore {
        inner: inner.clone(),
        failures_remaining: Arc::new(AtomicU64::new(1)),
    };
    let worker = P2pCallCleanupWorker::new(
        P2pCallCleanupService::new(store),
        P2pCallCleanupWorkerConfig {
            app_ids: vec![600],
            retention_ms: 1,
        },
    );
    let current_scope = Arc::new(std::sync::Mutex::new(vec![600]));
    let observed_errors = Arc::new(AtomicU64::new(0));
    let observed_runs = Arc::new(AtomicU64::new(0));
    let (shutdown_tx, shutdown_rx) = broadcast::channel(1);

    let task_scope = Arc::clone(&current_scope);
    let task_observed_errors = Arc::clone(&observed_errors);
    let task_observed_runs = Arc::clone(&observed_runs);
    let worker_task = tokio::spawn(async move {
        worker
            .run_until_shutdown_with_app_ids(
                Duration::from_millis(5),
                shutdown_rx,
                move || task_scope.lock().unwrap().clone(),
                move |stats| {
                    task_observed_errors.store(stats.error_count, Ordering::Relaxed);
                    task_observed_runs.store(stats.run_count, Ordering::Relaxed);
                },
            )
            .await
    });

    tokio::time::timeout(Duration::from_millis(300), async {
        while observed_errors.load(Ordering::Relaxed) == 0
            || observed_runs.load(Ordering::Relaxed) == 0
        {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("cleanup worker should recover after transient error");
    assert!(inner
        .get_call_state(600, "dynamic-retry-local-call")
        .await
        .unwrap()
        .is_none());
    assert!(inner
        .get_call_state(601, "dynamic-retry-remote-call")
        .await
        .unwrap()
        .is_some());

    *current_scope.lock().unwrap() = vec![600, 601];
    tokio::time::timeout(Duration::from_millis(300), async {
        loop {
            let remote_removed = inner
                .get_call_state(601, "dynamic-retry-remote-call")
                .await
                .unwrap()
                .is_none();
            if remote_removed && observed_errors.load(Ordering::Relaxed) == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("dynamic scope should still advance after transient error");
    let _ = shutdown_tx.send(());
    worker_task
        .await
        .expect("cleanup worker task should join")
        .expect("cleanup worker loop should stop cleanly");

    assert!(observed_runs.load(Ordering::Relaxed) >= 2);
    assert_eq!(observed_errors.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn p2p_call_terminal_events_reach_the_offline_counterpart_until_60_seconds() {
    for (call_id, reject, expected, ringing_at, expected_event_at) in [
        ("offline-rejection", true, "rejected", 1_000, 2_000),
        ("offline-hangup", false, "ended", 3_000, 3_000),
    ] {
        let mailbox = MemoryP2pMailboxStore::default();
        let service = P2pCallService::new(
            Arc::new(P2pMailboxService::new(mailbox.clone())),
            P2pCallIceServerConfig::default(),
        );
        service
            .request_call(
                call_id.into(),
                600,
                20,
                2001,
                vec![P2pCallDeviceTarget {
                    call_id: call_id.into(),
                    ..target(30, 3001)
                }],
                b"encrypted-offer".to_vec(),
                ringing_at,
            )
            .await
            .unwrap();
        if reject {
            service
                .reject_call(call_id, 600, 30, 3001, 2_000)
                .await
                .unwrap();
        } else {
            service
                .hangup_call(call_id, 600, 30, 3001, 2_000)
                .await
                .unwrap();
        }
        let query = P2pMailboxPullQuery {
            app_id: 600,
            target_account_id: 20,
            target_device_id: 2001,
            limit: 10,
            include_call_state: true,
            now_ms: 61_999,
        };
        let items = mailbox.pull(query).await.unwrap();
        let [item] = items.as_slice() else {
            panic!(
                "offline caller must receive one terminal event, found {}",
                items.len()
            );
        };
        assert_eq!(
            item.payload_type,
            P2pPayloadTypeValue::P2pPayloadCallState as i32
        );
        assert_eq!((item.sender_account_id, item.sender_device_id), (30, 3001));
        let state = UpdateP2pCallStateCtor::decode(item.encrypted_payload.as_slice()).unwrap();
        assert_eq!(
            (state.call_id.as_str(), state.state.as_str(), state.date),
            (call_id, expected, expected_event_at)
        );
        assert!(mailbox
            .pull(P2pMailboxPullQuery {
                now_ms: 62_000,
                ..query
            })
            .await
            .unwrap()
            .is_empty());
    }
}

#[tokio::test]
async fn p2p_call_hangup_does_not_rewrite_rejected_terminal_state() {
    let store = MemoryP2pCallStateStore::default();
    let service = P2pCallService::with_state_store(
        Arc::new(P2pMailboxService::new(MemoryP2pMailboxStore::default())),
        P2pCallIceServerConfig::default(),
        store.clone(),
    );
    service
        .request_call(
            "terminal-call".to_string(),
            600,
            20,
            2001,
            vec![P2pCallDeviceTarget {
                call_id: "terminal-call".to_string(),
                ..target(30, 3001)
            }],
            b"encrypted-offer".to_vec(),
            1_000,
        )
        .await
        .expect("request call");
    service
        .reject_call("terminal-call", 600, 30, 3001, 2_000)
        .await
        .expect("reject call");

    let hangup = service
        .hangup_call("terminal-call", 600, 20, 2001, 3_000)
        .await;

    assert!(hangup.is_err());
    let record = store
        .get_call_state(600, "terminal-call")
        .await
        .expect("load call")
        .expect("call should remain stored");
    assert_eq!(record.state, "rejected");
    assert_eq!(record.updated_at, 2_000);
}

#[tokio::test]
async fn p2p_call_accept_does_not_rewrite_concurrent_rejected_terminal_state() {
    let call_store = MemoryP2pCallStateStore::default();
    let mailbox_store = RejectDuringPutMailboxStore {
        inner: MemoryP2pMailboxStore::default(),
        call_store: call_store.clone(),
    };
    let service = P2pCallService::with_state_store(
        Arc::new(P2pMailboxService::new(mailbox_store)),
        P2pCallIceServerConfig::default(),
        call_store.clone(),
    );

    service
        .request_call(
            "answer-race-call".to_string(),
            600,
            20,
            2001,
            vec![P2pCallDeviceTarget {
                call_id: "answer-race-call".to_string(),
                ..target(30, 3001)
            }],
            b"encrypted-offer".to_vec(),
            1_000,
        )
        .await
        .expect("request call");

    let accept = service
        .accept_call(
            "answer-race-call",
            P2pCallSignal {
                call_id: "answer-race-call".to_string(),
                app_id: 600,
                sender_account_id: 30,
                sender_device_id: 3001,
                target_account_id: 20,
                target_device_id: 2001,
                signal_type: P2pCallSignalTypeValue::P2pCallSignalAnswer as i32,
                encrypted_signal: b"encrypted-answer".to_vec(),
                created_at: 2_000,
            },
            600,
            2_000,
        )
        .await;

    assert!(accept.is_err());
    let record = call_store
        .get_call_state(600, "answer-race-call")
        .await
        .expect("load call")
        .expect("call should remain stored");
    assert_eq!(record.state, "rejected");
    assert_eq!(record.updated_at, 1_500);
}

#[tokio::test]
async fn p2p_call_service_allows_negative_tenant_app_lifecycle() {
    let store = MemoryP2pCallStateStore::default();
    let service = P2pCallService::with_state_store(
        Arc::new(P2pMailboxService::new(MemoryP2pMailboxStore::default())),
        P2pCallIceServerConfig::default(),
        store.clone(),
    );

    let (record, delivery_acks) = service
        .request_call(
            "tenant-local-call".to_string(),
            -10,
            20,
            2001,
            vec![P2pCallDeviceTarget {
                call_id: "tenant-local-call".to_string(),
                ..target_for_app(-10, 30, 3001)
            }],
            b"encrypted-offer".to_vec(),
            1_000,
        )
        .await
        .expect("negative tenant app call request should be accepted");

    assert_eq!(record.app_id, -10);
    assert_eq!(delivery_acks.len(), 1);
    assert_eq!(delivery_acks[0].app_id, -10);

    let state = service
        .get_state("tenant-local-call", -10, 30)
        .await
        .expect("target should read tenant-local call state");
    assert_eq!(state.state, "ringing");

    let cross_app = service
        .request_call(
            "tenant-cross-app-call".to_string(),
            -10,
            20,
            2001,
            vec![P2pCallDeviceTarget {
                call_id: "tenant-cross-app-call".to_string(),
                ..target_for_app(600, 30, 3001)
            }],
            b"encrypted-offer".to_vec(),
            2_000,
        )
        .await;
    assert!(cross_app.is_err());
}

#[test]
fn p2p_call_rpc_returns_ice_servers_for_authenticated_account() {
    let method = ApiMethodId::ApiP2pCallgeticeservers as i32;
    let registry = registry(MemoryP2pMailboxStore::default(), ice_config());

    let raw = registry
        .handle_request(
            &context(20, 2001, method),
            method,
            &P2pCallGetIceServersRequest {
                app_id: 600,
                account_id: 20,
            }
            .encode_to_vec(),
        )
        .expect("ice config should be returned");
    let response = P2pCallGetIceServersResponse::decode(raw.as_slice()).unwrap();
    assert_eq!(response.stun_urls, vec!["stun:stun.example.com:3478"]);
    assert_eq!(
        response.turn_urls,
        vec!["turn:turn.example.com:3478?transport=udp"]
    );
    assert_eq!(response.turn_username, "turn-user");
    assert_eq!(response.turn_credential, "turn-secret");
    assert!(response.expires_at > chrono::Utc::now().timestamp_millis());

    let unauthorized = registry.handle_request(
        &context(21, 2001, method),
        method,
        &P2pCallGetIceServersRequest {
            app_id: 600,
            account_id: 20,
        }
        .encode_to_vec(),
    );
    assert!(unauthorized.is_err());
}

#[test]
fn p2p_call_rpc_suppresses_turn_credentials_and_falls_back_on_expiry_overflow() {
    let _stun = EnvVarGuard::set("P2P_CALL_STUN_URLS", Some("stun:stun.example.com:3478"));
    let _turn = EnvVarGuard::set("P2P_CALL_TURN_URLS", Some(" , "));
    let _username = EnvVarGuard::set("P2P_CALL_TURN_USERNAME", Some("unused-user"));
    let _credential = EnvVarGuard::set("P2P_CALL_TURN_CREDENTIAL", Some("unused-secret"));
    let _ttl = EnvVarGuard::set("P2P_CALL_ICE_TTL_SECONDS", Some(&i64::MAX.to_string()));
    let method = ApiMethodId::ApiP2pCallgeticeservers as i32;
    let registry = registry(
        MemoryP2pMailboxStore::default(),
        P2pCallIceServerConfig::from_env(),
    );
    let request = P2pCallGetIceServersRequest {
        app_id: 600,
        account_id: 20,
    };

    let before = chrono::Utc::now().timestamp_millis();
    let raw = registry
        .handle_request(&context(20, 2001, method), method, &request.encode_to_vec())
        .expect("ICE config with an unrepresentable TTL should use the default");
    let after = chrono::Utc::now().timestamp_millis();
    let response = P2pCallGetIceServersResponse::decode(raw.as_slice()).unwrap();

    assert_eq!(response.stun_urls, vec!["stun:stun.example.com:3478"]);
    assert!(response.turn_urls.is_empty());
    assert!(response.turn_username.is_empty());
    assert!(response.turn_credential.is_empty());
    assert!((before + 600_000..=after + 600_000).contains(&response.expires_at));
}

#[test]
fn p2p_call_rpc_allows_negative_tenant_app_request() {
    let method = ApiMethodId::ApiP2pCallrequest as i32;
    let registry = registry(MemoryP2pMailboxStore::default(), ice_config());

    let raw = registry
        .handle_request(
            &context(20, 2001, method),
            method,
            &P2pCallRequestRequest {
                call_id: "tenant-rpc-call".to_string(),
                app_id: -10,
                caller_account_id: 20,
                caller_device_id: 2001,
                targets: vec![P2pCallDeviceTarget {
                    call_id: "tenant-rpc-call".to_string(),
                    ..target_for_app(-10, 30, 3001)
                }],
                encrypted_offer: b"encrypted-offer".to_vec(),
            }
            .encode_to_vec(),
        )
        .expect("tenant-local negative app call request should be accepted");
    let response = P2pCallRequestResponse::decode(raw.as_slice()).unwrap();

    assert!(response.success);
    assert_eq!(response.call_id, "tenant-rpc-call");
    assert_eq!(response.delivery_acks.len(), 1);
    assert_eq!(response.delivery_acks[0].app_id, -10);
}

#[tokio::test]
async fn p2p_call_rpc_sends_encrypted_signal_to_target_mailbox() {
    let method = ApiMethodId::ApiP2pCallsendsignal as i32;
    let mailbox_store = MemoryP2pMailboxStore::default();
    let registry = registry(mailbox_store.clone(), ice_config());
    let created_at = 1;

    let raw = registry
        .handle_request(
            &context(20, 2001, method),
            method,
            &P2pCallSendSignalRequest {
                signal: Some(P2pCallSignal {
                    call_id: "call-handler-1".to_string(),
                    app_id: 600,
                    sender_account_id: 20,
                    sender_device_id: 2001,
                    target_account_id: 30,
                    target_device_id: 3001,
                    signal_type: P2pCallSignalTypeValue::P2pCallSignalOffer as i32,
                    encrypted_signal: b"encrypted-offer".to_vec(),
                    created_at,
                }),
            }
            .encode_to_vec(),
        )
        .expect("call signal should be accepted");
    let response = P2pCallSendSignalResponse::decode(raw.as_slice()).unwrap();
    assert!(response.success);
    let ack = response.ack.expect("delivery ack should be returned");
    assert!(ack.success);
    assert_eq!(ack.app_id, 600);
    assert_eq!(ack.sender_account_id, 20);
    assert_eq!(ack.target_account_id, 30);
    assert_eq!(ack.route, P2pRouteValue::P2pRouteMailbox as i32);

    let query = P2pMailboxPullQuery {
        app_id: 600,
        target_account_id: 30,
        target_device_id: 3001,
        limit: 10,
        include_call_state: true,
        now_ms: ack.acked_at + 59_999,
    };
    let items = mailbox_store
        .pull(query)
        .await
        .expect("mailbox pull should succeed");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].item_id, "call:call-handler-1:20:2001:30:3001:1");
    assert_eq!(
        items[0].payload_type,
        P2pPayloadTypeValue::P2pPayloadCallSignal as i32
    );
    assert_eq!(items[0].route, P2pRouteValue::P2pRouteMailbox as i32);
    let signal = P2pCallSignal::decode(items[0].encrypted_payload.as_slice())
        .expect("the SDK expects a typed signal envelope in the mailbox");
    assert_eq!(signal.encrypted_signal, b"encrypted-offer");
    assert_eq!((signal.app_id, signal.target_device_id), (600, 3001));
    assert_eq!(signal.created_at, ack.acked_at);
    assert_eq!(items[0].created_at, ack.acked_at);
    assert_eq!(items[0].expires_at, ack.acked_at + 60_000);
    assert!(mailbox_store
        .pull(P2pMailboxPullQuery {
            now_ms: ack.acked_at + 60_000,
            ..query
        })
        .await
        .unwrap()
        .is_empty());

    let unauthorized = registry.handle_request(
        &context(20, 2002, method),
        method,
        &P2pCallSendSignalRequest {
            signal: Some(P2pCallSignal {
                call_id: "call-handler-2".to_string(),
                app_id: 600,
                sender_account_id: 20,
                sender_device_id: 2001,
                target_account_id: 30,
                target_device_id: 3001,
                signal_type: P2pCallSignalTypeValue::P2pCallSignalOffer as i32,
                encrypted_signal: b"encrypted-offer".to_vec(),
                created_at,
            }),
        }
        .encode_to_vec(),
    );
    assert!(unauthorized.is_err());
}

/// Rejects an unrepresentable signal expiration before writing to the mailbox.
#[tokio::test]
async fn p2p_call_signal_rejects_expiration_overflow() {
    let mailbox = MemoryP2pMailboxStore::default();
    let service = P2pCallService::new(
        Arc::new(P2pMailboxService::new(mailbox.clone())),
        ice_config(),
    );
    let outcome = service
        .send_signal(
            P2pCallSignal {
                call_id: "signal-time-boundary".into(),
                app_id: 600,
                sender_account_id: 20,
                sender_device_id: 2001,
                target_account_id: 30,
                target_device_id: 3001,
                signal_type: P2pCallSignalTypeValue::P2pCallSignalOffer as i32,
                encrypted_signal: b"encrypted-offer".to_vec(),
                created_at: 1,
            },
            600,
            i64::MAX,
        )
        .await;
    assert!(matches!(outcome, Err(P2pCallError::InvalidRequest(_))));
    let items = mailbox
        .pull(P2pMailboxPullQuery {
            app_id: 600,
            target_account_id: 30,
            target_device_id: 3001,
            limit: 10,
            include_call_state: true,
            now_ms: 1,
        })
        .await
        .unwrap();
    assert!(items.is_empty());
}

/// An offline offer fan-out should leave every mailbox untouched when one destination is full.
#[tokio::test]
async fn p2p_call_request_rolls_back_all_offers_when_one_target_is_over_quota() {
    let mailbox = MemoryP2pMailboxStore::default();
    let calls = MemoryP2pCallStateStore::default();
    mailbox
        .put_batch(vec![P2pMailboxItem {
            app_id: 600,
            item_id: "full-mailbox".into(),
            sender_account_id: 20,
            sender_device_id: 2001,
            target_account_id: 40,
            target_device_id: 4001,
            payload_type: 1,
            encrypted_payload: vec![1],
            encrypted_file_refs: Vec::new(),
            size_bytes: 100 * 1024 * 1024,
            route: P2pRouteValue::P2pRouteMailbox as i32,
            delivery_state: 1,
            trace_id: "quota-fixture".into(),
            created_at: 1,
            expires_at: 120_000,
        }])
        .await
        .unwrap();
    let service = P2pCallService::with_state_store(
        Arc::new(P2pMailboxService::new(mailbox.clone())),
        ice_config(),
        calls.clone(),
    );
    let result = service
        .request_call(
            "call-lifecycle-1".into(),
            600,
            20,
            2001,
            vec![target(30, 3001), target(40, 4002)],
            b"ciphertext".to_vec(),
            100,
        )
        .await;
    assert!(matches!(result, Err(P2pCallError::InvalidRequest(_))));
    assert_eq!(
        mailbox.get_state(600, 30, 3001).await.unwrap().item_count,
        0
    );
    assert_eq!(
        mailbox.get_state(600, 40, 4001).await.unwrap().item_count,
        1
    );
    assert_eq!(
        mailbox.get_state(600, 40, 4002).await.unwrap().item_count,
        0
    );
    assert!(calls
        .get_call_state(600, "call-lifecycle-1")
        .await
        .unwrap()
        .is_none());

    let (call, receipts) = service
        .request_call(
            "call-lifecycle-1".into(),
            600,
            20,
            2001,
            vec![target(30, 3001), target(50, 5001)],
            b"ciphertext".to_vec(),
            200,
        )
        .await
        .unwrap();
    assert_eq!(call.state, "ringing");
    assert_eq!(
        receipts
            .iter()
            .map(|receipt| receipt.target_device_id)
            .collect::<Vec<_>>(),
        vec![3001, 5001]
    );
    assert_eq!(
        mailbox.get_state(600, 30, 3001).await.unwrap().item_count,
        1
    );
    assert_eq!(
        mailbox.get_state(600, 50, 5001).await.unwrap().item_count,
        1
    );
}

/// Refuses a platform-authenticated caller that places a signal in another app.
#[tokio::test]
async fn p2p_platform_call_declines_a_foreign_app_before_delivery() {
    let mailbox = MemoryP2pMailboxStore::default();
    let registry = registry(mailbox.clone(), ice_config());
    let method = ApiMethodId::ApiP2pCallsendsignal as i32;
    let context = RpcContext::builder()
        .connection_id("platform-signaling-fixture".into())
        .session_id(1)
        .request_id(1)
        .tenant_id(Some("00000000-0000-4000-8000-000000000001".into()))
        .app_id(Some(600))
        .user_id(Some(20))
        .device_id(2001)
        .method_id(method)
        .build();
    let payload = |app_id| {
        P2pCallSendSignalRequest {
            signal: Some(P2pCallSignal {
                call_id: "platform-call".into(),
                app_id,
                sender_account_id: 20,
                sender_device_id: 2001,
                target_account_id: 30,
                target_device_id: 3001,
                signal_type: P2pCallSignalTypeValue::P2pCallSignalOffer as i32,
                encrypted_signal: b"encrypted-offer".to_vec(),
                created_at: 0,
            }),
        }
        .encode_to_vec()
    };
    let declined = registry.handle_request(&context, method, &payload(601));
    assert!(
        matches!(
            declined,
            Err(ProtocolError::RpcError {
                code: error_code::PERMISSION_DENIED,
                ..
            })
        ),
        "{declined:?}"
    );
    let query = P2pMailboxPullQuery {
        app_id: 601,
        target_account_id: 30,
        target_device_id: 3001,
        limit: 10,
        include_call_state: true,
        now_ms: chrono::Utc::now().timestamp_millis(),
    };
    assert!(mailbox.pull(query).await.unwrap().is_empty());
    let declined = registry.handle_request(&context, method, &payload(0));
    assert!(
        matches!(
            declined,
            Err(ProtocolError::RpcError {
                code: error_code::UNAVAILABLE,
                ..
            })
        ),
        "{declined:?}"
    );
    assert!(mailbox
        .pull(P2pMailboxPullQuery {
            app_id: 600,
            ..query
        })
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn p2p_call_lifecycle_rpc_tracks_state_and_participant_auth() {
    let mailbox_store = MemoryP2pMailboxStore::default();
    let registry = registry(mailbox_store.clone(), ice_config());
    let request_method = ApiMethodId::ApiP2pCallrequest as i32;
    let get_state_method = ApiMethodId::ApiP2pCallgetstate as i32;
    let accept_method = ApiMethodId::ApiP2pCallaccept as i32;
    let reject_method = ApiMethodId::ApiP2pCallreject as i32;
    let hangup_method = ApiMethodId::ApiP2pCallhangup as i32;

    let request_raw = registry
        .handle_request(
            &context(20, 2001, request_method),
            request_method,
            &P2pCallRequestRequest {
                call_id: "call-lifecycle-1".to_string(),
                app_id: 600,
                caller_account_id: 20,
                caller_device_id: 2001,
                targets: vec![target(30, 3001)],
                encrypted_offer: b"encrypted-offer".to_vec(),
            }
            .encode_to_vec(),
        )
        .expect("call request should be accepted");
    let request_response = P2pCallRequestResponse::decode(request_raw.as_slice()).unwrap();
    assert!(request_response.success);
    assert_eq!(request_response.call_id, "call-lifecycle-1");
    assert_eq!(request_response.delivery_acks.len(), 1);

    let state_raw = registry
        .handle_request(
            &context(30, 3001, get_state_method),
            get_state_method,
            &P2pCallGetStateRequest {
                call_id: "call-lifecycle-1".to_string(),
                app_id: 600,
                account_id: 30,
            }
            .encode_to_vec(),
        )
        .expect("target participant should read call state");
    let state = P2pCallGetStateResponse::decode(state_raw.as_slice()).unwrap();
    assert_eq!(state.call_id, "call-lifecycle-1");
    assert_eq!(state.state, "ringing");
    assert_eq!(state.targets.len(), 1);

    let unauthorized_state = registry.handle_request(
        &context(40, 4001, get_state_method),
        get_state_method,
        &P2pCallGetStateRequest {
            call_id: "call-lifecycle-1".to_string(),
            app_id: 600,
            account_id: 40,
        }
        .encode_to_vec(),
    );
    assert!(unauthorized_state.is_err());

    let accept_raw = registry
        .handle_request(
            &context(30, 3001, accept_method),
            accept_method,
            &P2pCallAcceptRequest {
                call_id: "call-lifecycle-1".to_string(),
                answer_signal: Some(P2pCallSignal {
                    call_id: "call-lifecycle-1".to_string(),
                    app_id: 600,
                    sender_account_id: 30,
                    sender_device_id: 3001,
                    target_account_id: 20,
                    target_device_id: 2001,
                    signal_type: P2pCallSignalTypeValue::P2pCallSignalAnswer as i32,
                    encrypted_signal: b"encrypted-answer".to_vec(),
                    created_at: chrono::Utc::now().timestamp_millis(),
                }),
            }
            .encode_to_vec(),
        )
        .expect("target participant should accept call");
    let accept_response = P2pCallAcceptResponse::decode(accept_raw.as_slice()).unwrap();
    assert!(accept_response.success);

    let accepted_state_raw = registry
        .handle_request(
            &context(20, 2001, get_state_method),
            get_state_method,
            &P2pCallGetStateRequest {
                call_id: "call-lifecycle-1".to_string(),
                app_id: 600,
                account_id: 20,
            }
            .encode_to_vec(),
        )
        .expect("caller participant should read accepted call state");
    let accepted_state = P2pCallGetStateResponse::decode(accepted_state_raw.as_slice()).unwrap();
    assert_eq!(accepted_state.state, "connecting");

    let unauthorized_reject = registry.handle_request(
        &context(40, 4001, reject_method),
        reject_method,
        &P2pCallRejectRequest {
            call_id: "call-lifecycle-1".to_string(),
            app_id: 600,
            account_id: 40,
            device_id: 4001,
            reason: "not-participant".to_string(),
        }
        .encode_to_vec(),
    );
    assert!(unauthorized_reject.is_err());

    let hangup_raw = registry
        .handle_request(
            &context(20, 2001, hangup_method),
            hangup_method,
            &P2pCallHangupRequest {
                call_id: "call-lifecycle-1".to_string(),
                app_id: 600,
                account_id: 20,
                device_id: 2001,
                reason: "done".to_string(),
            }
            .encode_to_vec(),
        )
        .expect("caller participant should hang up call");
    let hangup_response = P2pCallHangupResponse::decode(hangup_raw.as_slice()).unwrap();
    assert!(hangup_response.success);

    let ended_state_raw = registry
        .handle_request(
            &context(30, 3001, get_state_method),
            get_state_method,
            &P2pCallGetStateRequest {
                call_id: "call-lifecycle-1".to_string(),
                app_id: 600,
                account_id: 30,
            }
            .encode_to_vec(),
        )
        .expect("target participant should read ended call state");
    let ended_state = P2pCallGetStateResponse::decode(ended_state_raw.as_slice()).unwrap();
    assert_eq!(ended_state.state, "ended");
}
