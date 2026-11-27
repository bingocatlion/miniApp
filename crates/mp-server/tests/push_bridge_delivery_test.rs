use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use im_protocol::protocol::{
    message_media, peer, uk_message, uk_update, MessageMedia, MessageMediaEmptyCtor,
    MessageZymixCtor, Peer, PeerUserCtor, UkMessage, UkUpdate, UpdateBotCommandsCtor,
    UpdateNewMessageCtor, UpdateServiceNotificationCtor, UpdateUserTypingCtor,
};
use im_protocol::server::{
    ConnectionRole, DeviceContext, DeviceRecord, InMemoryServerStorage, MessageServer,
    ServerConfig, ServerStorage,
};
use im_protocol::transport::Connection;
use mp_server::messaging::protocol_storage::SharedServerStorage;
use mp_server::messaging::push_bridge::ConnectionManagerPushBridge;
use mp_server::messaging::update_state::UpdateStateManager;
use mp_server::repository::DevicePushProvider;
use mp_server::updates::backends::memory::{MemoryCleanupTaskStore, MemoryQtsCounter};
use mp_server::updates::config::UpdatesConfig;
use mp_server::updates::event_bus::{consumer::WriteEventConsumer, InMemoryBasuEventBus};
use mp_server::updates::manager::UpdatesManager;
use mp_server::updates::push::{
    test_resolved_device_push_token, ExternalPushProvider, InMemoryExternalPushTokenResolver,
    PushPayload, PushResult,
};
use mp_server::updates::traits::event_bus::UpdatesEventProducer;
use mp_server::updates::traits::push_delivery::PushDeliveryBridge;
use mp_server::updates::types::{PushNotification, PushType, UpdateMessage, UpdatesEvent};

const APP_ID: i64 = 9;

#[derive(Debug)]
struct RecordedExternalPush(tokio::sync::mpsc::UnboundedSender<String>, PushResult);

#[async_trait]
impl ExternalPushProvider for RecordedExternalPush {
    /// Uses the name associated with the fixture's registered tokens.
    fn name(&self) -> &str {
        "fcm"
    }

    /// Captures the selected endpoint without making a supplier request.
    async fn send(&self, device_token: &str, _payload: &PushPayload) -> PushResult {
        self.0.send(device_token.to_owned()).unwrap();
        self.1.clone()
    }

    /// The local fixture is ready as soon as it has a recorder.
    fn is_available(&self) -> bool {
        true
    }
}

/// Checks offline alerts with mixed device presence and an incomplete cluster view.
#[rstest::rstest]
#[case::targeted(vec![1001, 1002], 1, Some("fixture-offline"))]
#[case::broadcast(vec![], 1, Some("fixture-offline"))]
#[case::incomplete_cluster_view(vec![1001, 1002], 2, None)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_dispatch_external_push_only_to_the_offline_device(
    #[case] device_ids: Vec<i64>,
    #[case] cluster_total_shards: usize,
    #[case] expected: Option<&str>,
) {
    let (server, storage) = test_message_server();
    let websocket = Arc::new(AtomicUsize::new(0));
    register_online_device(&server, &storage, 42, 1001, websocket.clone()).await;
    let binding = Arc::new(InMemoryExternalPushTokenResolver::new());
    for (device_id, token) in [(1001, "fixture-online"), (1002, "fixture-offline")] {
        binding.insert(test_resolved_device_push_token(
            APP_ID,
            42,
            device_id,
            DevicePushProvider::Fcm,
            token,
        ));
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let bus = Arc::new(InMemoryBasuEventBus::new());
    let state = Arc::new(UpdateStateManager::new());
    let manager = Arc::new(UpdatesManager::with_config(
        state.clone(),
        UpdatesConfig {
            cluster_total_shards,
            ..Default::default()
        },
    ));
    let consumer = WriteEventConsumer::new(
        bus.clone(),
        state,
        Arc::new(MemoryQtsCounter::default()),
        Arc::new(MemoryCleanupTaskStore::default()),
    )
    .with_push_delivery(Arc::new(
        ConnectionManagerPushBridge::new_with_updates_manager(server, manager),
    ))
    .with_external_push(
        vec![Arc::new(RecordedExternalPush(tx, PushResult::Sent))],
        binding,
    );
    let visible = notification_with_update(
        42,
        device_ids,
        PushType::PtsUpdate,
        21,
        0,
        0,
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                message: Some(UkMessage {
                    kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
                        id: 77,
                        from_id: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 41,
                                app_id: Some(APP_ID),
                            })),
                        }),
                        peer_id: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 42,
                                app_id: Some(APP_ID),
                            })),
                        }),
                        date: 1,
                        payload: "fixture message".into(),
                    })),
                }),
                pts: 21,
                pts_count: 1,
            })),
        },
    );

    bus.publish(UpdatesEvent::PushNotification(visible))
        .unwrap();
    assert_eq!(consumer.consume_once_async(10).await, 1);
    assert_eq!(websocket.load(Ordering::Relaxed), 1);
    drop(consumer);
    if let Some(expected) = expected {
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
                .await
                .unwrap()
                .as_deref(),
            Some(expected)
        );
    }
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .unwrap(),
        None
    );
}

#[derive(Clone)]
struct RecordingConnection {
    connection_id: String,
    sent_count: Arc<AtomicUsize>,
}

impl RecordingConnection {
    fn new(device_id: i64, sent_count: Arc<AtomicUsize>) -> Self {
        Self {
            connection_id: format!("integration-push-device-{device_id}"),
            sent_count,
        }
    }
}

/// Test capture sink: records serialized wire2 messages.
impl im_protocol::server::SecureSink for RecordingConnection {}

#[async_trait]
impl Connection for RecordingConnection {
    async fn send(&mut self, _data: &[u8]) -> im_protocol::ProtocolResult<()> {
        self.sent_count.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    async fn receive(&mut self) -> im_protocol::ProtocolResult<Vec<u8>> {
        Ok(Vec::new())
    }

    async fn close(&mut self) -> im_protocol::ProtocolResult<()> {
        Ok(())
    }

    fn is_connected(&self) -> bool {
        true
    }

    fn connection_id(&self) -> String {
        self.connection_id.clone()
    }

    fn remote_addr(&self) -> Option<String> {
        Some("127.0.0.1:19090".to_string())
    }
}

fn test_message_server() -> (
    Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>>,
    Arc<SharedServerStorage>,
) {
    let storage = Arc::new(SharedServerStorage::new(Arc::new(
        InMemoryServerStorage::new(),
    )));
    let server = MessageServer::new(Arc::clone(&storage), ServerConfig::default());
    (Arc::new(tokio::sync::RwLock::new(server)), storage)
}

async fn register_online_device(
    server: &Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>>,
    storage: &Arc<SharedServerStorage>,
    user_id: i64,
    device_id: i64,
    sent_count: Arc<AtomicUsize>,
) {
    register_online_device_with_role(
        server,
        storage,
        user_id,
        device_id,
        sent_count,
        ConnectionRole::Normal,
    )
    .await;
}

async fn register_online_device_with_role(
    server: &Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>>,
    storage: &Arc<SharedServerStorage>,
    user_id: i64,
    device_id: i64,
    sent_count: Arc<AtomicUsize>,
    role: ConnectionRole,
) {
    storage
        .store_device_record(DeviceRecord {
            device_id,
            symmetric_key: vec![7u8; 32],
            device_info: Some(format!("integration-device-{device_id}")),
            user_id: Some(user_id),
            created_at: 0,
            expires_at: i64::MAX,
        })
        .await
        .expect("store device record");

    let mut context =
        DeviceContext::new(device_id, RecordingConnection::new(device_id, sent_count));
    context.app_id = Some(APP_ID);
    let connection_id = context.connection_id.clone();
    let guard = server.read().await;
    guard.online_registry().register_device(context);
    guard
        .online_registry()
        .update_user_id(device_id, user_id)
        .expect("associate device with user");
    guard
        .online_registry()
        .mark_connection_role(&connection_id, role)
        .expect("mark test connection role");
}

fn notification(user_id: i64, device_ids: Vec<i64>) -> PushNotification {
    notification_with_update(
        user_id,
        device_ids,
        PushType::Realtime,
        21,
        0,
        22,
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                user_id,
                top_msg_id: None,
                action: None,
            })),
        },
    )
}

fn service_notification(user_id: i64, device_ids: Vec<i64>) -> PushNotification {
    notification_with_update(
        user_id,
        device_ids,
        PushType::QtsUpdate,
        0,
        1,
        0,
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateServiceNotification(
                UpdateServiceNotificationCtor {
                    popup: Some(false),
                    invert_media: None,
                    inbox_date: Some(123),
                    r#type: "e2ee.opk_low".to_string(),
                    message: "{\"event\":\"updateOPKLow\"}".to_string(),
                    media: Some(MessageMedia {
                        kind: Some(message_media::Kind::MessageMediaEmpty(
                            MessageMediaEmptyCtor {},
                        )),
                    }),
                    entities: Vec::new(),
                },
            )),
        },
    )
}

fn bot_update_notification(user_id: i64, device_ids: Vec<i64>) -> PushNotification {
    notification_with_update(
        user_id,
        device_ids,
        PushType::PtsUpdate,
        23,
        0,
        24,
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateBotCommands(UpdateBotCommandsCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id,
                        app_id: Some(APP_ID),
                    })),
                }),
                bot_id: 777000,
                commands: Vec::new(),
            })),
        },
    )
}

fn notification_with_update(
    user_id: i64,
    device_ids: Vec<i64>,
    push_type: PushType,
    pts: i64,
    qts: i64,
    seq: i64,
    update: UkUpdate,
) -> PushNotification {
    PushNotification {
        app_id: APP_ID,
        user_id,
        device_ids,
        push_type,
        update_message: Some(UpdateMessage {
            app_id: APP_ID,
            channel_id: None,
            user_id,
            device_id: 0,
            pts,
            qts,
            seq,
            event_id: None,
            update,

            pts_count: 0,
            qts_count: 0,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
        }),
        seq: Some(seq),
    }
}

/// Sends the normal PTS event on one server and observes socket delivery on its Redis peer.
#[cfg(feature = "redis-cache")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires an isolated MP_TEST_REDIS_URL"]
async fn should_route_message_when_recipient_on_other_node() {
    use im_protocol::protocol::{uk_message, MessageCtor, UkMessage, UpdateNewMessageCtor};
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_infra::redis_state::RedisStateClient;
    use mp_server::cluster::RedisClusterRegistry;
    use mp_server::messaging::protocol_server::{ProtocolServer, ProtocolServerConfig};
    use std::time::Duration;

    let url = std::env::var("MP_TEST_REDIS_URL").expect("start the isolated Redis fixture");
    let prefix = format!("mp-test-{}:", uuid::Uuid::now_v7());
    let keys = CacheKeyspace::new("test", Some(&prefix)).unwrap();
    let channel = keys.key("mp:im:cluster:push").unwrap();
    let cache = CacheClient::open(&url, keys).unwrap();
    let new_store = || {
        Arc::new(SharedServerStorage::new(Arc::new(
            InMemoryServerStorage::new(),
        )))
    };
    let source_store = new_store();
    let source =
        ProtocolServer::new_with_storage(ProtocolServerConfig::default(), source_store.clone())
            .await
            .unwrap();
    let receiver_store = new_store();
    let receiver =
        ProtocolServer::new_with_storage(ProtocolServerConfig::default(), receiver_store.clone())
            .await
            .unwrap();
    let delivered = Arc::new(AtomicUsize::new(0));
    let unrelated = Arc::new(AtomicUsize::new(0));
    register_online_device(
        receiver.message_server(),
        &receiver_store,
        42,
        1001,
        delivered.clone(),
    )
    .await;
    register_online_device(
        receiver.message_server(),
        &receiver_store,
        43,
        1002,
        unrelated.clone(),
    )
    .await;
    let registry_key = format!("{prefix}mp:im:cluster");
    let source_registry =
        RedisClusterRegistry::new(&url, &registry_key, 10, "source".into(), 2).unwrap();
    let receiver_registry =
        RedisClusterRegistry::new(&url, &registry_key, 11, "receiver".into(), 2).unwrap();
    source.set_redis_cluster_push(10, cache.clone(), Arc::new(source_registry));
    receiver.set_redis_cluster_push(11, cache, Arc::new(receiver_registry));
    source.start_shared().await.unwrap();
    receiver.start_shared().await.unwrap();

    let mut redis = RedisStateClient::open(&url).unwrap().connect().unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if redis.publish(channel.as_str(), b"").unwrap() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("both protocol nodes must subscribe to the deployment push channel");

    let notification = notification_with_update(
        42,
        Vec::new(),
        PushType::PtsUpdate,
        21,
        0,
        0,
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                message: Some(UkMessage {
                    kind: Some(uk_message::Kind::Message(MessageCtor {
                        id: 15,
                        message: "cross-node message".into(),
                        ..Default::default()
                    })),
                }),
                pts: 21,
                pts_count: 1,
            })),
        },
    );
    source
        .updates_manager()
        .publish_pts_push(notification.update_message.as_ref().unwrap())
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while delivered.load(Ordering::Acquire) == 0 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the remote recipient must receive the PTS push");
    assert_eq!(delivered.load(Ordering::Acquire), 1);

    let local = Arc::new(AtomicUsize::new(0));
    register_online_device(
        source.message_server(),
        &source_store,
        42,
        1003,
        local.clone(),
    )
    .await;
    let mut next = notification.update_message.unwrap();
    next.pts += 1;
    if let Some(uk_update::Kind::UpdateNewMessage(update)) = next.update.kind.as_mut() {
        update.pts += 1;
    }
    source.updates_manager().publish_pts_push(&next).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while delivered.load(Ordering::Acquire) < 2 || local.load(Ordering::Acquire) == 0 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the second push must reach both nodes");

    source.request_shutdown().await.unwrap();
    receiver.request_shutdown().await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while redis.publish(channel.as_str(), b"").unwrap() != 0 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("shutdown must detach both Redis subscribers");
    assert_eq!(delivered.load(Ordering::Acquire), 2);
    assert_eq!(
        local.load(Ordering::Acquire),
        1,
        "do not replay this node's own Redis push"
    );
    assert_eq!(unrelated.load(Ordering::Acquire), 0);
}

#[cfg(all(feature = "redis-cache", feature = "diesel-backend"))]
use mp_server::updates::push::provider::{
    CredentialSource, CredentialSourceError, HostPushCredentialScope, HostPushProvider,
};

#[cfg(all(feature = "redis-cache", feature = "diesel-backend"))]
struct FixtureCredential(Arc<RecordedExternalPush>);

#[cfg(all(feature = "redis-cache", feature = "diesel-backend"))]
#[async_trait]
impl CredentialSource for FixtureCredential {
    /// Supplies a local recorder through the normal host-scoped provider.
    async fn resolve(
        &self,
        tenant_id: uuid::Uuid,
        app_id: i64,
        provider: DevicePushProvider,
    ) -> Result<HostPushProvider, CredentialSourceError> {
        Ok(HostPushProvider::Configured {
            provider: self.0.clone(),
            credential: HostPushCredentialScope {
                tenant_id,
                app_id,
                host_app_id: uuid::Uuid::nil(),
                provider,
                revision: 1,
            },
        })
    }
}

/// Verifies the production Redis bridge checks the remote device before selecting a push token.
#[cfg(all(feature = "redis-cache", feature = "diesel-backend"))]
#[rstest::rstest]
#[case::both_nodes_respond(false, false)]
#[case::missing_member_response(true, false)]
#[case::reconnected_before_retry(false, true)]
#[tokio::test]
#[ignore = "requires an isolated MP_TEST_REDIS_URL"]
async fn should_push_only_to_confirmed_offline_devices(
    #[case] unresponsive_member: bool,
    #[case] reconnect_before_retry: bool,
) {
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_infra::redis_state::RedisStateClient;
    use mp_server::cluster::{ClusterNodeInfo, ClusterRegistry, RedisClusterRegistry};
    use mp_server::messaging::protocol_server::{ProtocolServer, ProtocolServerConfig};
    use mp_server::updates::push::{
        ExternalPushFailureStatus, ExternalPushFailureStore, InMemoryExternalPushFailureStore,
    };
    use std::time::Duration;

    // given
    let url = std::env::var("MP_TEST_REDIS_URL").expect("start the isolated Redis fixture");
    let prefix = format!("mp-test-{}:", uuid::Uuid::now_v7());
    let keys = CacheKeyspace::new("test", Some(&prefix)).unwrap();
    let channel = keys.key("mp:im:cluster:push").unwrap();
    let cache = CacheClient::open(&url, keys).unwrap();
    let (_, source_store) = test_message_server();
    let mut source =
        ProtocolServer::new_with_storage(ProtocolServerConfig::default(), source_store)
            .await
            .unwrap();
    let (_, receiver_store) = test_message_server();
    let receiver =
        ProtocolServer::new_with_storage(ProtocolServerConfig::default(), receiver_store.clone())
            .await
            .unwrap();
    let delivered = Arc::new(AtomicUsize::new(0));
    register_online_device(
        receiver.message_server(),
        &receiver_store,
        42,
        1001,
        delivered.clone(),
    )
    .await;

    let binding = Arc::new(InMemoryExternalPushTokenResolver::new());
    for (device_id, token) in [(1001, "fixture-online"), (1002, "fixture-offline")] {
        binding.insert(test_resolved_device_push_token(
            APP_ID,
            42,
            device_id,
            DevicePushProvider::Fcm,
            token,
        ));
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    source.set_external_push_token_resolver(binding);
    let result = if reconnect_before_retry {
        PushResult::Transient("HTTP 503".into())
    } else {
        PushResult::Sent
    };
    source.set_host_push_credentials(Arc::new(FixtureCredential(Arc::new(RecordedExternalPush(
        tx, result,
    )))));
    let failures = Arc::new(InMemoryExternalPushFailureStore::new(10));
    source
        .updates_manager()
        .set_external_push_failure_store(failures.clone());
    let registry_key = format!("{prefix}mp:im:cluster");
    let source_registry =
        RedisClusterRegistry::new(&url, &registry_key, 10, "source".into(), 2).unwrap();
    let receiver_registry =
        RedisClusterRegistry::new(&url, &registry_key, 11, "receiver".into(), 2).unwrap();
    if unresponsive_member {
        source_registry.register_node(ClusterNodeInfo::new(12, "missing-reply".into()));
    }
    source.set_redis_cluster_push(10, cache.clone(), Arc::new(source_registry));
    receiver.set_redis_cluster_push(11, cache, Arc::new(receiver_registry));
    source.start_shared().await.unwrap();
    receiver.start_shared().await.unwrap();
    let mut redis = RedisStateClient::open(&url).unwrap().connect().unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while redis.publish(channel.as_str(), b"").unwrap() != 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("both nodes must listen");

    // when
    let visible = cluster_visible_message();
    source
        .updates_manager()
        .publish_pts_push(visible.update_message.as_ref().unwrap())
        .unwrap();

    // then
    if unresponsive_member {
        assert!(
            tokio::time::timeout(Duration::from_millis(1_250), rx.recv())
                .await
                .is_err(),
            "incomplete membership cannot confirm any device is offline"
        );
    } else {
        let first = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("offline notification sent")
            .expect("captured push target");
        let mut tokens = vec![first];
        if let Ok(Some(extra)) = tokio::time::timeout(Duration::from_millis(250), rx.recv()).await {
            tokens.push(extra);
        }
        assert_eq!(
            tokens,
            ["fixture-offline"],
            "an online device on the other node must not receive a vendor push"
        );
    }
    tokio::time::timeout(Duration::from_secs(3), async {
        while delivered.load(Ordering::Acquire) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("online device must receive WebSocket update");
    if reconnect_before_retry {
        let pending = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(record) = failures.list_due(i64::MAX, 1).unwrap().pop() {
                    break record;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the first supplier failure must queue a retry");
        assert_eq!(pending.device_id, Some(1002));
        register_online_device(
            receiver.message_server(),
            &receiver_store,
            42,
            1002,
            Arc::default(),
        )
        .await;
        failures
            .reschedule_pending(&pending.failure_key(), 0, 0, "HTTP 503")
            .unwrap();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(31)).await;
        tokio::time::resume();
        let processed = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let record = failures.list_failures(1).unwrap().pop().unwrap();
                if record.attempt_count > 0 && record.status != ExternalPushFailureStatus::Retrying
                {
                    break record;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the started retry worker must process the due job");
        assert_eq!(
            processed.next_retry_at_or_status, "terminal:device_online",
            "the already reconnected device must not reach the supplier again"
        );
        assert!(rx.try_recv().is_err());
    }
    source.request_shutdown().await.unwrap();
    receiver.request_shutdown().await.unwrap();
    assert_eq!(delivered.load(Ordering::Acquire), 1);
}

#[test]
fn connection_manager_push_bridge_returns_offline_error_when_user_has_no_devices() {
    let (server, _storage) = test_message_server();
    let bridge = ConnectionManagerPushBridge::new(server);

    let result = bridge.deliver_push(&notification(42, Vec::new()));

    assert!(result.is_err());
    assert!(result
        .unwrap_err()
        .contains("USER_NOT_CONNECTED: target_offline"));
}

#[tokio::test(flavor = "current_thread")]
async fn connection_manager_push_bridge_delivers_to_target_device_only() {
    let (server, storage) = test_message_server();
    let target_sent = Arc::new(AtomicUsize::new(0));
    let other_sent = Arc::new(AtomicUsize::new(0));
    register_online_device(&server, &storage, 42, 1001, Arc::clone(&target_sent)).await;
    register_online_device(&server, &storage, 42, 1002, Arc::clone(&other_sent)).await;
    let bridge = ConnectionManagerPushBridge::new(server);

    bridge
        .deliver_push(&notification(42, vec![1001]))
        .expect("targeted delivery should reach online device");

    assert_eq!(target_sent.load(Ordering::Relaxed), 1);
    assert_eq!(other_sent.load(Ordering::Relaxed), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn connection_manager_push_bridge_broadcasts_when_device_ids_empty_or_zero() {
    let (server, storage) = test_message_server();
    let first_sent = Arc::new(AtomicUsize::new(0));
    let second_sent = Arc::new(AtomicUsize::new(0));
    register_online_device(&server, &storage, 42, 1001, Arc::clone(&first_sent)).await;
    register_online_device(&server, &storage, 42, 1002, Arc::clone(&second_sent)).await;
    let bridge = ConnectionManagerPushBridge::new(server);

    bridge
        .deliver_push(&notification(42, vec![0]))
        .expect("broadcast delivery should reach all online devices");

    assert_eq!(first_sent.load(Ordering::Relaxed), 1);
    assert_eq!(second_sent.load(Ordering::Relaxed), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn connection_manager_push_bridge_delivers_service_notification_to_online_device() {
    let (server, storage) = test_message_server();
    let sent = Arc::new(AtomicUsize::new(0));
    register_online_device(&server, &storage, 42, 1001, Arc::clone(&sent)).await;
    let bridge = ConnectionManagerPushBridge::new(server);

    bridge
        .deliver_push(&service_notification(42, vec![1001]))
        .expect("service notification should reach online device");

    assert_eq!(sent.load(Ordering::Relaxed), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn connection_manager_push_bridge_delivers_bot_update_to_online_device() {
    let (server, storage) = test_message_server();
    let sent = Arc::new(AtomicUsize::new(0));
    register_online_device(&server, &storage, 42, 1001, Arc::clone(&sent)).await;
    let bridge = ConnectionManagerPushBridge::new(server);

    bridge
        .deliver_push(&bot_update_notification(42, vec![1001]))
        .expect("bot update should reach online device");

    assert_eq!(sent.load(Ordering::Relaxed), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn connection_manager_push_bridge_skips_file_and_pending_connections() {
    let (server, storage) = test_message_server();
    let normal_sent = Arc::new(AtomicUsize::new(0));
    let file_sent = Arc::new(AtomicUsize::new(0));
    let pending_sent = Arc::new(AtomicUsize::new(0));
    register_online_device(&server, &storage, 42, 1001, Arc::clone(&normal_sent)).await;
    register_online_device_with_role(
        &server,
        &storage,
        42,
        1002,
        Arc::clone(&file_sent),
        ConnectionRole::FileTransferOnly,
    )
    .await;
    register_online_device_with_role(
        &server,
        &storage,
        42,
        1003,
        Arc::clone(&pending_sent),
        ConnectionRole::Pending,
    )
    .await;
    let bridge = ConnectionManagerPushBridge::new(server);

    bridge
        .deliver_push(&notification(42, Vec::new()))
        .expect("broadcast delivery should reach normal connection");

    assert_eq!(normal_sent.load(Ordering::Relaxed), 1);
    assert_eq!(file_sent.load(Ordering::Relaxed), 0);
    assert_eq!(pending_sent.load(Ordering::Relaxed), 0);
}

/// Provides a message eligible for device-level push in both cluster transports.
#[cfg(all(feature = "redis-cache", feature = "diesel-backend"))]
fn cluster_visible_message() -> PushNotification {
    notification_with_update(
        42,
        Vec::new(),
        PushType::PtsUpdate,
        21,
        0,
        0,
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                message: Some(UkMessage {
                    kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
                        id: 77,
                        peer_id: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 42,
                                app_id: Some(APP_ID),
                            })),
                        }),
                        payload: "fixture message".into(),
                        ..Default::default()
                    })),
                }),
                pts: 21,
                pts_count: 1,
            })),
        },
    )
}

/// Runs the NATS runtime with process-local configuration independent of the Redis tests.
#[cfg(all(
    feature = "mq-nats",
    feature = "redis-cache",
    feature = "diesel-backend"
))]
#[tokio::test]
#[ignore = "requires isolated MP_TEST_NATS_URL and MP_TEST_REDIS_URL"]
async fn should_deliver_nats_push_once_per_device() {
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_infra::redis_state::RedisStateClient;
    use mp_server::cluster::RedisClusterRegistry;
    use mp_server::messaging::protocol_server::{ProtocolServer, ProtocolServerConfig};
    use mp_server::updates::backends::UpdatesEventBusRuntime;
    use mp_server::updates::push::InMemoryExternalPushFailureStore;
    use std::time::Duration;

    let nats_url = std::env::var("MP_TEST_NATS_URL").expect("start the isolated NATS fixture");
    let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("start the isolated Redis fixture");
    let Ok(mode) = std::env::var("MP_TEST_NATS_PUSH_CHILD") else {
        for mode in ["broadcast", "shared", "independent", "missing-presence"] {
            let use_jetstream = mode != "broadcast";
            let configured_backend = if mode == "independent" {
                "kafka"
            } else {
                "nats"
            };
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "should_deliver_nats_push_once_per_device",
                ])
                .env("MP_TEST_NATS_PUSH_CHILD", mode)
                .env("UPDATES_EVENT_BUS_BACKEND", configured_backend)
                .env("EVENT_BUS_MQ_BACKEND", "nats")
                .env("UPDATES_ASYNC_WRITE_ENABLED", "true")
                .env("UPDATES_STORAGE_BACKEND", "memory")
                .env("UPDATES_CLUSTER_TOTAL_SHARDS", "2")
                .env("UPDATES_CONSUMER_POLL_INTERVAL_MS", "10")
                .env("EVENT_BUS_NATS_URL", &nats_url)
                .env("EVENT_BUS_NATS_JETSTREAM", use_jetstream.to_string())
                .env(
                    "EVENT_BUS_NATS_SUBJECT_PREFIX",
                    format!("mp.im.test.{}", uuid::Uuid::now_v7().simple()),
                )
                .env_remove("EVENT_BUS_NODE_CONSUMER_GROUP")
                .env_remove("EVENT_BUS_KAFKA_NODE_CONSUMER_GROUP")
                .status()
                .expect("run isolated protocol server fixture");
            assert!(status.success(), "NATS delivery failed in {mode} mode");
        }
        return;
    };
    let configure_presence = mode != "missing-presence";

    let prefix = format!("mp-test-{}:", uuid::Uuid::now_v7());
    let keys = CacheKeyspace::new("test", Some(&prefix)).unwrap();
    let channel = keys.key("mp:im:cluster:push").unwrap();
    let cache = CacheClient::open(&redis_url, keys).unwrap();
    let registry_key = format!("{prefix}mp:im:cluster");
    let binding = Arc::new(InMemoryExternalPushTokenResolver::new());
    for (device_id, token) in [
        (1001, "fixture-online-a"),
        (1002, "fixture-online-b"),
        (1003, "fixture-offline"),
    ] {
        binding.insert(test_resolved_device_push_token(
            APP_ID,
            42,
            device_id,
            DevicePushProvider::Fcm,
            token,
        ));
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let credential = Arc::new(FixtureCredential(Arc::new(RecordedExternalPush(
        tx,
        PushResult::Sent,
    ))));
    let mut nodes = Vec::new();
    for (node_id, device_id) in [(10, 1001), (11, 1002)] {
        // Only this test runs inside the child process; runtime construction reads the group.
        match mode.as_str() {
            "shared" => std::env::set_var(
                "EVENT_BUS_NODE_CONSUMER_GROUP",
                if node_id == 10 {
                    "shared.group"
                } else {
                    "shared/group"
                },
            ),
            "independent" => {
                std::env::set_var("EVENT_BUS_NODE_CONSUMER_GROUP", format!("node-{node_id}"));
            }
            _ => {}
        }
        let (_, store) = test_message_server();
        let mut node =
            ProtocolServer::new_with_storage(ProtocolServerConfig::default(), store.clone())
                .await
                .unwrap();
        assert_eq!(
            node.updates_manager().backend_selection().event_bus,
            if mode == "independent" {
                UpdatesEventBusRuntime::Kafka
            } else {
                UpdatesEventBusRuntime::Nats
            }
        );
        assert!(node.updates_manager().basu_event_bus().is_none());
        let socket = Arc::new(AtomicUsize::new(0));
        register_online_device(node.message_server(), &store, 42, device_id, socket.clone()).await;
        node.set_external_push_token_resolver(binding.clone());
        node.set_host_push_credentials(credential.clone());
        node.updates_manager()
            .set_external_push_failure_store(Arc::new(InMemoryExternalPushFailureStore::new(10)));
        if configure_presence {
            let registry =
                RedisClusterRegistry::new(&redis_url, &registry_key, node_id, "test".into(), 2)
                    .unwrap();
            node.set_redis_cluster_push(node_id, cache.clone(), Arc::new(registry));
        }
        node.start_shared().await.unwrap();
        nodes.push((node, socket));
    }

    if configure_presence {
        let mut redis = RedisStateClient::open(&redis_url)
            .unwrap()
            .connect()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while redis.publish(channel.as_str(), b"").unwrap() != 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("both nodes must be ready for presence queries");
    }

    let update = cluster_visible_message().update_message.unwrap();
    nodes[0]
        .0
        .updates_manager()
        .publish_pts_push(&update)
        .unwrap();
    if configure_presence {
        let endpoint = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("the offline endpoint should receive a push")
            .unwrap();
        assert_eq!(endpoint, "fixture-offline");
    }
    tokio::time::timeout(Duration::from_secs(3), async {
        while nodes
            .iter()
            .any(|(_, socket)| socket.load(Ordering::Acquire) == 0)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("both devices must receive the broker event");
    let extra = tokio::time::timeout(Duration::from_millis(1250), rx.recv()).await;
    assert!(
        extra.is_err(),
        "unexpected vendor push {extra:?} in {mode} mode"
    );
    for (_, socket) in &nodes {
        assert_eq!(
            socket.load(Ordering::Acquire),
            1,
            "duplicate WebSocket delivery in {mode} mode"
        );
    }
    if configure_presence {
        // A redelivery still belongs to the same offline event and endpoint.
        nodes[0]
            .0
            .updates_manager()
            .publish_pts_push(&update)
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while nodes
                .iter()
                .any(|(_, socket)| socket.load(Ordering::Acquire) < 2)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("both devices must see the replayed broker event");
        assert!(
            tokio::time::timeout(Duration::from_millis(1250), rx.recv())
                .await
                .is_err(),
            "broker redelivery cannot contact the same endpoint again"
        );
    }
    for (node, _) in &nodes {
        node.request_shutdown().await.unwrap();
    }
}
