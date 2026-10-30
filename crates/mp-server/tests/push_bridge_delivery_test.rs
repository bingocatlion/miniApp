use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use im_protocol::protocol::{
    message_media, peer, uk_update, MessageMedia, MessageMediaEmptyCtor, Peer, PeerUserCtor,
    UkUpdate, UpdateBotCommandsCtor, UpdateServiceNotificationCtor, UpdateUserTypingCtor,
};
use im_protocol::server::{
    ConnectionRole, DeviceContext, DeviceRecord, InMemoryServerStorage, MessageServer,
    ServerConfig, ServerStorage,
};
use im_protocol::transport::Connection;
use mp_server::messaging::protocol_storage::SharedServerStorage;
use mp_server::messaging::push_bridge::ConnectionManagerPushBridge;
use mp_server::updates::traits::push_delivery::PushDeliveryBridge;
use mp_server::updates::types::{PushNotification, PushType, UpdateMessage};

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

    let context = DeviceContext::new(device_id, RecordingConnection::new(device_id, sent_count));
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
                        app_id: Some(9),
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
        app_id: 9,
        user_id,
        device_ids,
        push_type,
        update_message: Some(UpdateMessage {
            app_id: 9,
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
