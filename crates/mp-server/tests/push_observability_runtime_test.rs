use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use actix_web::{test, web, App};
use async_trait::async_trait;
use im_protocol::protocol::{
    peer, uk_message, uk_update, MessageZymixCtor, Peer, PeerUserCtor, UkMessage, UkUpdate,
    UpdateNewMessageCtor,
};
use mp_server::messaging::update_state::UpdateStateManager;
use mp_server::monitoring::SystemMetrics;
use mp_server::repository::DevicePushProvider;
use mp_server::updates::backends::memory::{MemoryCleanupTaskStore, MemoryQtsCounter};
use mp_server::updates::event_bus::consumer::WriteEventConsumer;
use mp_server::updates::event_bus::InMemoryBasuEventBus;
use mp_server::updates::push::external_push_failure_store::{
    ExternalPushFailureRecord, ExternalPushFailureStore, InMemoryExternalPushFailureStore,
};
use mp_server::updates::push::external_push_retry_worker::ExternalPushRetryWorkerConfig;
use mp_server::updates::push::external_push_runtime::{
    ExternalPushRuntimeHandle, ExternalPushRuntimeParts, ExternalPushRuntimeStartResult,
};
use mp_server::updates::push::provider::{ExternalPushProvider, PushPayload, PushResult};
use mp_server::updates::push::{
    test_resolved_device_push_token, ExternalPushTokenResolver, InMemoryExternalPushTokenResolver,
};
use mp_server::updates::traits::cleanup::CleanupTaskStore;
use mp_server::updates::traits::counters::QtsCounter;
use mp_server::updates::traits::event_bus::UpdatesEventProducer;
use mp_server::updates::traits::push_delivery::PushDeliveryBridge;
use mp_server::updates::types::{PushNotification, PushType, UpdateMessage, UpdatesEvent};

async fn metrics_text(metrics: Arc<SystemMetrics>) -> String {
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(metrics))
            .configure(mp_server::monitoring::configure),
    )
    .await;
    let request = test::TestRequest::get().uri("/metrics").to_request();
    let response = test::call_service(&app, request).await;
    assert!(response.status().is_success());

    let body = test::read_body(response).await;
    String::from_utf8(body.to_vec()).expect("metrics endpoint should emit utf8")
}

fn push_notification(user_id: i64, device_id: i64, push_type: PushType) -> PushNotification {
    PushNotification {
        app_id: 9,
        user_id,
        device_ids: vec![device_id],
        push_type,
        update_message: Some(UpdateMessage {
            app_id: 9,
            channel_id: None,
            user_id,
            device_id,
            pts: 11,
            qts: 0,
            seq: 12,
            event_id: Some("event-push-observability".to_string()),
            update: UkUpdate { kind: None },
            pts_count: 0,
            qts_count: 0,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
        }),
        seq: Some(12),
    }
}

fn visible_message_notification(user_id: i64, device_id: i64) -> PushNotification {
    let mut notification = push_notification(user_id, device_id, PushType::PtsUpdate);
    notification
        .update_message
        .as_mut()
        .expect("test notification must contain an update message")
        .update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
            message: Some(UkMessage {
                kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
                    id: 77,
                    from_id: None,
                    peer_id: Some(Peer {
                        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                            user_id,
                            app_id: Some(9),
                        })),
                    }),
                    date: 1,
                    payload: "message-sli".to_string(),
                })),
            }),
            pts: 11,
            pts_count: 1,
        })),
    };
    notification
}

/// Only incoming, non-silent plain v2 messages enter the account push path.
#[rstest::rstest]
#[case::incoming(false, false, false, true)]
#[case::outgoing(true, false, false, false)]
#[case::silent(false, true, false, false)]
#[case::sealed(false, false, true, false)]
#[actix_web::test]
async fn should_filter_canonical_message_before_external_push(
    #[case] out: bool,
    #[case] silent: bool,
    #[case] sealed: bool,
    #[case] eligible: bool,
) {
    use im_protocol::protocol::{
        message_content, message_envelope, ConversationKind, ConversationRef, MessageContent,
        MessageEnvelope, MessageKey, SealedPayload, SendOptions, StoredMessage, TextContent,
        UpdateMessageCtor,
    };
    use mp_server::updates::push::external_push_policy::{
        evaluate_external_push, ExternalPushDecision,
    };

    let mut notification = push_notification(42, 7, PushType::PtsUpdate);
    let message = notification.update_message.as_mut().unwrap();
    let payload = if sealed {
        message_envelope::Payload::Sealed(SealedPayload::default())
    } else {
        message_envelope::Payload::Plain(MessageContent {
            kind: Some(message_content::Kind::Text(TextContent {
                text: "fixture-only message".into(),
                ..Default::default()
            })),
            ..Default::default()
        })
    };
    message.update.kind = Some(uk_update::Kind::UpdateMessage(UpdateMessageCtor {
        pts: message.pts,
        pts_count: 1,
        message: Some(StoredMessage {
            out,
            key: Some(MessageKey {
                conv_seq: 12,
                author_user_id: 41,
                random_id: 25,
            }),
            envelope: Some(MessageEnvelope {
                version: 1,
                conversation: Some(ConversationRef {
                    kind: ConversationKind::Dm as i32,
                    user_lo: 41,
                    user_hi: 42,
                    ..Default::default()
                }),
                random_id: 25,
                sender_user_id: 41,
                options: Some(SendOptions { silent }),
                payload: Some(payload),
                ..Default::default()
            }),
            ..Default::default()
        }),
    }));
    assert_eq!(
        matches!(
            evaluate_external_push(&notification),
            ExternalPushDecision::AllowPlainDm(11)
        ),
        eligible
    );
}

fn retry_failure_record(
    attempt_count: u32,
    next_retry_at: i64,
    device_id: i64,
) -> ExternalPushFailureRecord {
    let mut record = ExternalPushFailureRecord::terminal(
        9,
        42,
        vec![device_id],
        Some(device_id),
        PushType::DeviceSeqUpdate,
        "fcm",
        "FCM_DOWN",
        1_700_000_000,
        "provider_unavailable",
    );
    record.event_id_or_msg_id = Some("event-push-observability".to_string());
    record.status =
        mp_server::updates::push::external_push_failure_store::ExternalPushFailureStatus::Pending;
    record.attempt_count = attempt_count;
    record.next_retry_at = Some(next_retry_at);
    record.next_retry_at_or_status = format!("pending:{next_retry_at}");
    record
}

fn consumer_with_bridge(
    metrics: Arc<SystemMetrics>,
    bridge: Arc<dyn PushDeliveryBridge>,
) -> (
    Arc<InMemoryBasuEventBus>,
    WriteEventConsumer<Arc<InMemoryBasuEventBus>>,
) {
    let bus = Arc::new(InMemoryBasuEventBus::new());
    let consumer = WriteEventConsumer::new(
        Arc::clone(&bus),
        Arc::new(UpdateStateManager::new()),
        Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
    )
    .with_push_delivery(bridge)
    .with_metrics(metrics);
    (bus, consumer)
}

#[derive(Debug)]
struct StaticPushBridge {
    result: Result<(), String>,
    calls: Arc<AtomicUsize>,
}

impl PushDeliveryBridge for StaticPushBridge {
    fn deliver_push(&self, _notification: &PushNotification) -> Result<(), String> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.result.clone()
    }
}

#[derive(Debug)]
struct StaticProvider {
    result: PushResult,
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl ExternalPushProvider for StaticProvider {
    fn name(&self) -> &str {
        "fcm"
    }

    async fn send(&self, _device_token: &str, _payload: &PushPayload) -> PushResult {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.result.clone()
    }

    fn is_available(&self) -> bool {
        true
    }
}

fn start_retry_worker(
    metrics: Arc<SystemMetrics>,
    failure_store: Arc<dyn ExternalPushFailureStore>,
    token_resolver: Arc<dyn ExternalPushTokenResolver>,
    providers: Vec<Arc<dyn ExternalPushProvider>>,
) -> ExternalPushRuntimeHandle {
    let metrics_sink: Arc<dyn mp_server::updates::push::ExternalPushRetryMetricsSink> =
        metrics.clone();
    match ExternalPushRuntimeParts::new(providers, token_resolver, failure_store)
        .worker_parts()
        .start_retry_worker_with_metrics(
            mp_server::updates::push::ExternalPushRetryRuntimeConfig {
                enabled: true,
                interval: Duration::from_millis(10),
            },
            ExternalPushRetryWorkerConfig {
                batch_size: 10,
                max_attempts: 3,
                base_backoff_seconds: 1,
            },
            Some(metrics_sink),
        ) {
        ExternalPushRuntimeStartResult::Started(handle) => handle,
        ExternalPushRuntimeStartResult::Skipped(reason) => {
            panic!("push retry worker should start in test runtime: {reason:?}")
        }
    }
}

fn token_resolver(with_token: bool) -> Arc<dyn ExternalPushTokenResolver> {
    let resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
    if with_token {
        resolver.insert(test_resolved_device_push_token(
            9,
            42,
            7,
            DevicePushProvider::Fcm,
            "token-7",
        ));
    }
    resolver
}

async fn wait_for_worker_tick() {
    tokio::time::sleep(Duration::from_millis(40)).await;
}

async fn wait_for_metric(metrics: Arc<SystemMetrics>, expected: &str) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let latest = metrics_text(Arc::clone(&metrics)).await;
        if latest.contains(expected) {
            return latest;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!(
                "metric {expected:?} was not exported before timeout. latest metrics:\n{latest}"
            );
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[actix_web::test]
async fn push_delivered_increments_public_metrics() {
    let metrics = Arc::new(SystemMetrics::default());
    let (bus, consumer) = consumer_with_bridge(
        Arc::clone(&metrics),
        Arc::new(StaticPushBridge {
            result: Ok(()),
            calls: Arc::new(AtomicUsize::new(0)),
        }),
    );
    bus.publish(UpdatesEvent::PushNotification(push_notification(
        42,
        7,
        PushType::Realtime,
    )))
    .expect("publish push notification");

    assert_eq!(consumer.consume_once(10), 1);

    let text = metrics_text(metrics).await;
    assert!(text.contains("backend_updates_push_delivered_total 1"));
    assert!(text.contains("backend_updates_push_failed_total 0"));
    assert!(!text.contains("backend_im_messages_delivered_total{delivery_stage=\"websocket\"}"));
}

#[actix_web::test]
async fn visible_message_websocket_delivery_increments_message_sli() {
    let metrics = Arc::new(SystemMetrics::default());
    let (bus, consumer) = consumer_with_bridge(
        Arc::clone(&metrics),
        Arc::new(StaticPushBridge {
            result: Ok(()),
            calls: Arc::new(AtomicUsize::new(0)),
        }),
    );
    bus.publish(UpdatesEvent::PushNotification(
        visible_message_notification(42, 7),
    ))
    .expect("publish visible message notification");

    assert_eq!(consumer.consume_once(10), 1);

    let text = metrics_text(metrics).await;
    assert!(text.contains("backend_im_messages_delivered_total{delivery_stage=\"websocket\"} 1"));
    assert!(!text.contains("backend_im_messages_failed_total{"));
}

#[actix_web::test]
async fn visible_message_websocket_transport_failure_increments_message_sli() {
    let metrics = Arc::new(SystemMetrics::default());
    let (bus, consumer) = consumer_with_bridge(
        Arc::clone(&metrics),
        Arc::new(StaticPushBridge {
            result: Err("WEBSOCKET_SEND_FAILED".to_string()),
            calls: Arc::new(AtomicUsize::new(0)),
        }),
    );
    bus.publish(UpdatesEvent::PushNotification(
        visible_message_notification(42, 7),
    ))
    .expect("publish visible message notification");

    assert_eq!(consumer.consume_once(10), 1);

    let text = metrics_text(metrics).await;
    assert!(text.contains(
        "backend_im_messages_failed_total{error_class=\"delivery_error\",delivery_stage=\"websocket\"} 1"
    ));
    assert!(!text.contains("backend_im_messages_delivered_total{"));
}

#[actix_web::test]
async fn visible_message_offline_user_is_excluded_from_message_failure_sli() {
    let metrics = Arc::new(SystemMetrics::default());
    let (bus, consumer) = consumer_with_bridge(
        Arc::clone(&metrics),
        Arc::new(StaticPushBridge {
            result: Err("USER_NOT_CONNECTED: protocol_user_id=42".to_string()),
            calls: Arc::new(AtomicUsize::new(0)),
        }),
    );
    bus.publish(UpdatesEvent::PushNotification(
        visible_message_notification(42, 7),
    ))
    .expect("publish visible message notification");

    assert_eq!(consumer.consume_once(10), 1);

    let text = metrics_text(metrics).await;
    assert!(!text.contains("backend_im_messages_delivered_total{"));
    assert!(!text.contains("backend_im_messages_failed_total{"));
}

#[actix_web::test]
async fn push_failed_increments_public_metrics() {
    let metrics = Arc::new(SystemMetrics::default());
    let (bus, consumer) = consumer_with_bridge(
        Arc::clone(&metrics),
        Arc::new(StaticPushBridge {
            result: Err("BROADCAST_FAILED: offline".to_string()),
            calls: Arc::new(AtomicUsize::new(0)),
        }),
    );
    bus.publish(UpdatesEvent::PushNotification(push_notification(
        42,
        7,
        PushType::Realtime,
    )))
    .expect("publish push notification");

    assert_eq!(consumer.consume_once(10), 1);

    let text = metrics_text(metrics).await;
    assert!(text.contains("backend_updates_push_delivered_total 0"));
    assert!(text.contains("backend_updates_push_failed_total 1"));
}

#[actix_web::test]
async fn external_push_retry_worker_exports_succeeded_metrics() {
    let metrics = Arc::new(SystemMetrics::default());
    let failure_store = Arc::new(InMemoryExternalPushFailureStore::new(10));
    failure_store
        .save_failure(retry_failure_record(0, 0, 7))
        .expect("save pending failure");
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(StaticProvider {
        result: PushResult::Sent,
        calls: Arc::clone(&provider_calls),
    });
    let handle = start_retry_worker(
        Arc::clone(&metrics),
        failure_store,
        token_resolver(true),
        vec![provider],
    );

    let text = wait_for_metric(
        Arc::clone(&metrics),
        "backend_updates_external_push_retry_total{result=\"succeeded\"} 1",
    )
    .await;
    handle.shutdown();
    wait_for_worker_tick().await;

    assert!(text.contains("backend_updates_external_push_retry_total{result=\"due\"} 1"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"claimed\"} 1"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"succeeded\"} 1"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"rescheduled\"} 0"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"terminal\"} 0"));
    assert_eq!(provider_calls.load(Ordering::Relaxed), 1);
}

#[actix_web::test]
async fn external_push_retry_worker_exports_rescheduled_metrics() {
    let metrics = Arc::new(SystemMetrics::default());
    let failure_store = Arc::new(InMemoryExternalPushFailureStore::new(10));
    failure_store
        .save_failure(retry_failure_record(0, 0, 7))
        .expect("save pending failure");
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(StaticProvider {
        result: PushResult::Transient("FCM_BUSY".to_string()),
        calls: Arc::clone(&provider_calls),
    });
    let handle = start_retry_worker(
        Arc::clone(&metrics),
        failure_store,
        token_resolver(true),
        vec![provider],
    );

    let text = wait_for_metric(
        Arc::clone(&metrics),
        "backend_updates_external_push_retry_total{result=\"rescheduled\"} 1",
    )
    .await;
    handle.shutdown();
    wait_for_worker_tick().await;

    assert!(text.contains("backend_updates_external_push_retry_total{result=\"due\"} 1"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"claimed\"} 1"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"succeeded\"} 0"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"rescheduled\"} 1"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"terminal\"} 0"));
    assert_eq!(provider_calls.load(Ordering::Relaxed), 1);
}

/// Both initial delivery and retry record provider rejection without invalidating the endpoint.
#[rstest::rstest]
#[case::initial_delivery(false)]
#[case::retry(true)]
#[actix_web::test]
async fn should_record_terminal_credential_rejection(#[case] retry: bool) {
    let metrics = Arc::new(SystemMetrics::default());
    let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
    let resolver = token_resolver(true);
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(StaticProvider {
        result: PushResult::CredentialRejected,
        calls: calls.clone(),
    });
    if retry {
        store.save_failure(retry_failure_record(0, 0, 7)).unwrap();
        let worker = mp_server::updates::push::ExternalPushRetryWorker::new_with_metrics(
            store.clone(),
            resolver.clone(),
            vec![provider],
            ExternalPushRetryWorkerConfig::default(),
            Some(metrics.clone()),
        );
        let report = worker.run_once(0).await.unwrap();
        assert_eq!(report.terminal, 1);
        assert_eq!(report.rescheduled, 0);
    } else {
        let (bus, consumer) = consumer_with_bridge(
            metrics.clone(),
            Arc::new(StaticPushBridge {
                result: Err("USER_NOT_CONNECTED: target_offline".into()),
                calls: Arc::default(),
            }),
        );
        let consumer = consumer
            .with_external_push(vec![provider], resolver.clone())
            .with_external_push_failure_store(store.clone());
        bus.publish(UpdatesEvent::PushNotification(
            visible_message_notification(42, 7),
        ))
        .unwrap();
        assert_eq!(consumer.consume_once(10), 1);
    }
    wait_for_metric(
        metrics,
        "mp_im_push_credential_invalid_total{provider=\"fcm\"} 1",
    )
    .await;
    let records = store.list_failures(10).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].next_retry_at_or_status,
        "terminal:credential_rejected"
    );
    assert!(store.list_due(i64::MAX, 1).unwrap().is_empty());
    assert_eq!(
        resolver
            .list_for_notification(9, 42, &[7])
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

/// A supplier's unregistered response removes the target from future deliveries.
#[rstest::rstest]
#[case::initial_delivery(false)]
#[case::retry(true)]
#[actix_web::test]
async fn should_remove_unregistered_token_without_retrying(#[case] retry: bool) {
    // given
    let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
    let resolver = token_resolver(true);
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(StaticProvider {
        result: PushResult::InvalidToken,
        calls: calls.clone(),
    });

    // when
    if retry {
        store.save_failure(retry_failure_record(0, 0, 7)).unwrap();
        let worker = mp_server::updates::push::ExternalPushRetryWorker::new(
            store.clone(),
            resolver.clone(),
            vec![provider],
            ExternalPushRetryWorkerConfig::default(),
        );
        assert_eq!(worker.run_once(0).await.unwrap().terminal, 1);
    } else {
        let (bus, consumer) = consumer_with_bridge(
            Arc::new(SystemMetrics::default()),
            Arc::new(StaticPushBridge {
                result: Err("USER_NOT_CONNECTED: target_offline".into()),
                calls: Arc::default(),
            }),
        );
        let consumer = consumer
            .with_external_push(vec![provider], resolver.clone())
            .with_external_push_failure_store(store.clone());
        bus.publish(UpdatesEvent::PushNotification(
            visible_message_notification(42, 7),
        ))
        .unwrap();
        assert_eq!(consumer.consume_once(10), 1);
    }

    // then
    tokio::time::timeout(Duration::from_secs(2), async {
        while !resolver
            .list_for_notification(9, 42, &[7])
            .await
            .unwrap()
            .is_empty()
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("invalid endpoint should disappear from the next resolution");
    assert!(store.list_due(i64::MAX, 1).unwrap().is_empty());
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[actix_web::test]
async fn external_push_retry_worker_exports_missing_token_metrics() {
    let metrics = Arc::new(SystemMetrics::default());
    let failure_store = Arc::new(InMemoryExternalPushFailureStore::new(10));
    failure_store
        .save_failure(retry_failure_record(0, 0, 7))
        .expect("save pending failure");
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(StaticProvider {
        result: PushResult::Sent,
        calls: Arc::clone(&provider_calls),
    });
    let handle = start_retry_worker(
        Arc::clone(&metrics),
        failure_store,
        token_resolver(false),
        vec![provider],
    );

    let text = wait_for_metric(
        Arc::clone(&metrics),
        "backend_updates_external_push_retry_total{result=\"terminal\"} 1",
    )
    .await;
    handle.shutdown();
    wait_for_worker_tick().await;

    assert!(text.contains("backend_updates_external_push_retry_total{result=\"due\"} 1"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"claimed\"} 1"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"terminal\"} 1"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"succeeded\"} 0"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"rescheduled\"} 0"));
    assert_eq!(provider_calls.load(Ordering::Relaxed), 0);
}

#[actix_web::test]
async fn external_push_retry_worker_exports_terminal_metrics() {
    let metrics = Arc::new(SystemMetrics::default());
    let failure_store = Arc::new(InMemoryExternalPushFailureStore::new(10));
    failure_store
        .save_failure(retry_failure_record(3, 0, 7))
        .expect("save exhausted failure");
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(StaticProvider {
        result: PushResult::Sent,
        calls: Arc::clone(&provider_calls),
    });
    let handle = start_retry_worker(
        Arc::clone(&metrics),
        failure_store,
        token_resolver(true),
        vec![provider],
    );

    let text = wait_for_metric(
        Arc::clone(&metrics),
        "backend_updates_external_push_retry_total{result=\"terminal\"} 1",
    )
    .await;
    handle.shutdown();
    wait_for_worker_tick().await;

    assert!(text.contains("backend_updates_external_push_retry_total{result=\"due\"} 1"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"claimed\"} 1"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"terminal\"} 1"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"succeeded\"} 0"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"rescheduled\"} 0"));
    assert_eq!(provider_calls.load(Ordering::Relaxed), 0);
}
