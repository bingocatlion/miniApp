//! Platform adapters for the shared protocol push bridge.

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use im_protocol::server::MessageServer;
use mp_im::push::delivery_bridge::{ProtocolPushBridge, PushPresenceCoverage};
#[cfg(feature = "redis-cache")]
use mp_im::push::device_presence::LocalDevicePresence;
use tokio::sync::RwLock;

use crate::messaging::protocol_storage::SharedServerStorage;
use crate::updates::manager::{normalize_app_id, UpdatesManager};
use crate::updates::traits::push_delivery::PushDeliveryBridge;
use crate::updates::types::PushNotification;

/// Applies platform receipt storage and presence configuration to the shared bridge.
pub struct ConnectionManagerPushBridge(ProtocolPushBridge<SharedServerStorage>);

impl ConnectionManagerPushBridge {
    /// Constructs a bridge for a single protocol server.
    pub fn new(message_server: Arc<RwLock<MessageServer<SharedServerStorage>>>) -> Self {
        Self(ProtocolPushBridge::new(
            message_server,
            normalize_app_id,
            PushPresenceCoverage::Local,
            None,
        ))
    }

    /// Adds durable SEQ receipts and honors the configured event-bus presence scope.
    pub fn new_with_updates_manager(
        message_server: Arc<RwLock<MessageServer<SharedServerStorage>>>,
        updates_manager: Arc<UpdatesManager>,
    ) -> Self {
        let presence = if updates_manager.config().cluster_total_shards == 1
            && updates_manager.basu_event_bus().is_some()
        {
            PushPresenceCoverage::Local
        } else if updates_manager.uses_nats_event_bus() {
            PushPresenceCoverage::ClusterRequired
        } else {
            PushPresenceCoverage::Partial
        };
        let receipt_store = Arc::clone(&updates_manager);
        let register = move |app_id, user_id, device_id, msg_id, range| {
            receipt_store
                .register_delivery_range_msg_id(app_id, user_id, device_id, msg_id, range)
                .map(|_| ())
        };
        Self(
            ProtocolPushBridge::new(message_server, normalize_app_id, presence, None)
                .with_delivery_range_registrar(Arc::new(register))
                .with_delivery_batch_loader(Arc::new(move |key, first, last| {
                    updates_manager.pending_device_delivery_batch(key, first, last)
                })),
        )
    }
}

#[cfg(feature = "redis-cache")]
#[async_trait]
impl LocalDevicePresence for ConnectionManagerPushBridge {
    /// Reads only this platform node when the cluster relay requests a presence reply.
    async fn devices(&self, app_id: i64, user_id: i64) -> Result<HashSet<i64>, &'static str> {
        self.0.devices(app_id, user_id).await
    }
}

#[async_trait]
impl PushDeliveryBridge for ConnectionManagerPushBridge {
    /// Resolves presence only when the selected runtime covers the delivery scope.
    async fn online_update_devices(
        &self,
        app_id: i64,
        user_id: i64,
    ) -> Result<Option<HashSet<i64>>, &'static str> {
        self.0.online_update_devices(app_id, user_id).await
    }

    /// Sends the notification using the shared application and device routing policy.
    fn deliver_push(&self, notification: &PushNotification) -> Result<(), String> {
        self.0.deliver_push(notification)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messaging::messages_received_queue_handler::MessagesMsgsAckHandler;
    use crate::messaging::update_state::UpdateStateManager;
    use crate::observability::tracing::WEBSOCKET_DELIVER_SPAN;
    use crate::updates::manager::UpdatesManager;
    use crate::updates::types::PushType;
    use crate::updates::types::UpdateMessage;
    use async_trait::async_trait;
    use im_protocol::protocol::{
        message, uk_update, ApiMethodId, MessagesMsgsAckRequest, MessagesMsgsAckResponse,
        UpdateUserTypingCtor,
    };
    use im_protocol::protocol::{uk_updates, UkUpdate};
    use im_protocol::rpc_context::RpcContext;
    use im_protocol::server::{
        rpc::RpcHandler, DeviceContext, DeviceRecord, InMemoryServerStorage, MessageServer,
        ServerConfig, ServerStorage,
    };
    /// Test view of the serialized wire2 PUSH a registry sink receives (decoded into the container shape the
    /// assertions below were written against: message_id = L1 msg_id, payload = UkUpdates).
    struct WireProtocol;
    impl WireProtocol {
        fn decode(
            bytes: &[u8],
        ) -> im_protocol::ProtocolResult<im_protocol::protocol::MessageContainer> {
            im_protocol::wire2::uk::push_container_view(bytes).map_err(Into::into)
        }
    }
    use im_protocol::transport::Connection;
    use prost::Message;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    use tracing::span::{Attributes, Id};
    use tracing::Subscriber;
    use tracing_subscriber::layer::{Context as LayerContext, SubscriberExt};
    use tracing_subscriber::Layer;

    #[derive(Clone, Default)]
    struct CaptureLayer {
        spans: Arc<Mutex<Vec<String>>>,
    }

    impl<S> Layer<S> for CaptureLayer
    where
        S: Subscriber,
    {
        fn on_new_span(&self, attrs: &Attributes<'_>, _id: &Id, _ctx: LayerContext<'_, S>) {
            self.spans
                .lock()
                .unwrap()
                .push(attrs.metadata().name().to_string());
        }
    }

    type SendObserver = dyn Fn(&[u8]) + Send + Sync;

    #[derive(Clone)]
    struct RecordingConnection {
        connection_id: String,
        sent_count: Arc<AtomicUsize>,
        sent_frames: Arc<Mutex<Vec<Vec<u8>>>>,
        on_send: Option<Arc<SendObserver>>,
    }

    impl RecordingConnection {
        fn new(device_id: i64, sent_count: Arc<AtomicUsize>) -> Self {
            Self::new_with_id(format!("test-push-device-{device_id}"), sent_count)
        }

        fn new_with_id(connection_id: impl Into<String>, sent_count: Arc<AtomicUsize>) -> Self {
            Self {
                connection_id: connection_id.into(),
                sent_count,
                sent_frames: Arc::new(Mutex::new(Vec::new())),
                on_send: None,
            }
        }

        fn sent_frames(&self) -> Arc<Mutex<Vec<Vec<u8>>>> {
            Arc::clone(&self.sent_frames)
        }
    }

    /// Test capture sink: records the serialized wire2 messages the registry hands to the connection.
    impl im_protocol::server::SecureSink for RecordingConnection {}

    #[async_trait]
    impl Connection for RecordingConnection {
        async fn send(&mut self, data: &[u8]) -> im_protocol::ProtocolResult<()> {
            self.sent_count.fetch_add(1, Ordering::Relaxed);
            self.sent_frames.lock().unwrap().push(data.to_vec());
            if let Some(on_send) = &self.on_send {
                on_send(data);
            }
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
            Some("127.0.0.1:18080".to_string())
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

    fn block_on_test<F, T>(future: F) -> T
    where
        F: std::future::Future<Output = T>,
    {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build test runtime")
            .block_on(future)
    }

    async fn register_online_device(
        server: &Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>>,
        storage: &Arc<SharedServerStorage>,
        user_id: i64,
        device_id: i64,
        sent_count: Arc<AtomicUsize>,
    ) -> Arc<Mutex<Vec<Vec<u8>>>> {
        let connection = RecordingConnection::new(device_id, sent_count);
        let sent_frames = connection.sent_frames();
        install_online_device(server, storage, user_id, device_id, connection).await;
        sent_frames
    }

    /// Registers a test socket with the same app and device scope as the push bridge.
    async fn install_online_device(
        server: &Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>>,
        storage: &Arc<SharedServerStorage>,
        user_id: i64,
        device_id: i64,
        connection: RecordingConnection,
    ) {
        storage
            .store_device_record(DeviceRecord {
                device_id,
                symmetric_key: vec![7u8; 32],
                device_info: Some(format!("test-device-{device_id}")),
                user_id: Some(user_id),
                created_at: 0,
                expires_at: i64::MAX,
            })
            .await
            .expect("store device record");

        let connection_id = connection.connection_id();
        let context = DeviceContext::new(device_id, connection);
        let guard = server.read().await;
        guard.online_registry().register_device(context);
        guard
            .online_registry()
            .bind_authenticated_connection(
                &connection_id,
                device_id,
                1,
                user_id,
                9,
                format!("{connection_id}-authorization"),
                "test-tenant".to_string(),
            )
            .expect("bind test device to the notification app");
        guard
            .online_registry()
            .mark_connection_role(&connection_id, im_protocol::server::ConnectionRole::Normal)
            .expect("mark test device connection as normal");
    }

    async fn register_online_connection(
        server: &Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>>,
        storage: &Arc<SharedServerStorage>,
        user_id: i64,
        device_id: i64,
        connection_id: &str,
        role: im_protocol::server::ConnectionRole,
        sent_count: Arc<AtomicUsize>,
    ) {
        storage
            .store_device_record(DeviceRecord {
                device_id,
                symmetric_key: vec![7u8; 32],
                device_info: Some(format!("test-device-{device_id}")),
                user_id: Some(user_id),
                created_at: 0,
                expires_at: i64::MAX,
            })
            .await
            .expect("store device record");

        let device_context = DeviceContext::new(
            device_id,
            RecordingConnection::new_with_id(connection_id, sent_count),
        );
        let guard = server.read().await;
        guard.online_registry().register_connection_context(
            im_protocol::server::ConnectionContext::from_device_context(
                connection_id.to_string(),
                1,
                role,
                &device_context,
            ),
        );
        guard
            .online_registry()
            .bind_authenticated_connection(
                connection_id,
                device_id,
                1,
                user_id,
                9,
                format!("{connection_id}-authorization"),
                "test-tenant".to_string(),
            )
            .expect("bind test connection to the notification app");
    }

    fn notification(user_id: i64, device_ids: Vec<i64>) -> PushNotification {
        PushNotification {
            app_id: 9,
            user_id,
            device_ids,
            push_type: PushType::Realtime,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: None,
                user_id,
                device_id: 0,
                pts: 21,
                qts: 0,
                seq: 22,
                event_id: None,
                update: UkUpdate {
                    kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                        user_id,
                        top_msg_id: None,
                        action: None,
                    })),
                },

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: Some(22),
        }
    }

    fn msgs_ack_context_for_user_app_device(
        user_id: i64,
        app_id: i64,
        device_id: i64,
    ) -> RpcContext {
        RpcContext::builder()
            .connection_id("push-bridge-msgs-ack-test".to_string())
            .session_id(1)
            .device_id(device_id)
            .user_id(Some(user_id))
            .app_id(Some(app_id))
            .request_id(1)
            .method_id(ApiMethodId::ApiMessagesMsgsack as i32)
            .build()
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

    #[test]
    fn connection_manager_push_bridge_creates_websocket_deliver_span() {
        let (server, _storage) = test_message_server();
        let bridge = ConnectionManagerPushBridge::new(server);
        let capture = CaptureLayer::default();
        let subscriber = tracing_subscriber::registry().with(capture.clone());

        let result = tracing::subscriber::with_default(subscriber, || {
            bridge.deliver_push(&notification(42, Vec::new()))
        });

        assert!(result.is_err());
        let spans = capture.spans.lock().unwrap();
        assert!(
            spans.iter().any(|name| name == WEBSOCKET_DELIVER_SPAN),
            "push bridge should create websocket.deliver span"
        );
    }

    #[test]
    fn connection_manager_push_bridge_delivers_to_target_device_only() {
        let (server, storage) = test_message_server();
        let target_sent = Arc::new(AtomicUsize::new(0));
        let other_sent = Arc::new(AtomicUsize::new(0));
        block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1001,
            Arc::clone(&target_sent),
        ));
        block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1002,
            Arc::clone(&other_sent),
        ));
        let bridge = ConnectionManagerPushBridge::new(server);

        bridge
            .deliver_push(&notification(42, vec![1001]))
            .expect("targeted delivery should reach online device");

        assert_eq!(target_sent.load(Ordering::Relaxed), 1);
        assert_eq!(other_sent.load(Ordering::Relaxed), 0);
    }

    /// An invalid queued device delivery never reaches any online socket.
    #[test]
    fn device_seq_push_rejects_broadcast_and_conflicting_devices() {
        let (server, storage) = test_message_server();
        let target_sent = Arc::new(AtomicUsize::new(0));
        let other_sent = Arc::new(AtomicUsize::new(0));
        block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1001,
            Arc::clone(&target_sent),
        ));
        block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1002,
            Arc::clone(&other_sent),
        ));
        let bridge = ConnectionManagerPushBridge::new(server);
        let mut update = notification(42, vec![0]);
        update.push_type = PushType::DeviceSeqUpdate;
        update.update_message.as_mut().unwrap().target_device_id = Some(1001);

        assert_eq!(
            bridge.deliver_push(&update).unwrap_err(),
            "DEVICE_SEQ_TARGET_REQUIRED"
        );
        update.device_ids = vec![1001, 1002];
        assert_eq!(
            bridge.deliver_push(&update).unwrap_err(),
            "DEVICE_SEQ_TARGET_MISMATCH"
        );
        assert_eq!(target_sent.load(Ordering::Relaxed), 0);
        assert_eq!(other_sent.load(Ordering::Relaxed), 0);

        update.device_ids = vec![1001];
        bridge.deliver_push(&update).unwrap();
        assert_eq!(target_sent.load(Ordering::Relaxed), 1);
        assert_eq!(other_sent.load(Ordering::Relaxed), 0);
    }

    /// Delivers both account and device updates only within their bound application.
    #[test]
    fn should_deliver_only_to_the_notification_app_when_an_account_and_device_are_shared() {
        use im_protocol::wire2::{
            self, control::MESSAGE_ENVELOPE_V2, ClientEndpoint, ClientHandshakeConfig,
            DefaultAcceptPolicy, SealingConnection, TransportKind,
        };

        // given
        let (server, _storage) = test_message_server();
        let home_app = normalize_app_id(0);
        let foreign_app = if home_app < i64::MAX { home_app + 1 } else { 1 };
        let [home, foreign, another_device] = block_on_test(async {
            let server = server.read().await;
            let keys = server.key_manager();
            let capability = MESSAGE_ENVELOPE_V2.to_owned();
            keys.set_accept_policy(Arc::new(DefaultAcceptPolicy {
                capabilities: vec![capability.clone()],
                ..Default::default()
            }));
            let mut clients = Vec::new();
            for (name, private_key, app, tenant) in [
                ("home", [0x31; 32], home_app, "home-tenant"),
                ("foreign", [0x31; 32], foreign_app, "foreign-tenant"),
                ("home-other-device", [0x41; 32], home_app, "home-tenant"),
            ] {
                let device =
                    wire2::device_id_for_static_key(&wire2::keys::x25519_public(&private_key));
                let (mut client, init) = ClientEndpoint::connect(
                    ClientHandshakeConfig {
                        server_key: keys.pinned_key().unwrap(),
                        app_ref: format!("app_{app}"),
                        client_build: "push-scope-test".into(),
                        transport: TransportKind::Wss,
                        client_static_private: private_key,
                        offer: wire2::control::ClientOffer {
                            capabilities: vec![capability.clone()],
                            ..Default::default()
                        },
                        rekey: Default::default(),
                    },
                    wire2::control::ClientAuth::default(),
                )
                .unwrap();
                let mut endpoint = keys.endpoint(TransportKind::Wss);
                let now = wire2::channel::now_us();
                let (_, reply) = endpoint.on_frame(&init, now).unwrap();
                let (_, finish) = client.on_frame(&reply[0]).unwrap();
                endpoint.on_frame(&finish[0], now).unwrap();
                let session = endpoint.session().unwrap();
                session.set_authenticated(true);
                let client_session = client.session().unwrap();
                client_session.set_authenticated(true);
                let connection =
                    RecordingConnection::new_with_id(name, Arc::new(AtomicUsize::new(0)));
                let frames = connection.sent_frames();
                server
                    .register_device_connection(device, SealingConnection::new(connection, session))
                    .await
                    .unwrap();
                server
                    .bind_authenticated_connection(
                        name,
                        device,
                        1,
                        42,
                        app,
                        format!("{name}-authorization"),
                        tenant.to_owned(),
                    )
                    .unwrap();
                assert!(server
                    .online_registry()
                    .restore_resume_gate(name, wire2::resume::ResumeGate::Synchronized));
                clients.push((device, client_session, frames));
            }
            clients.try_into().ok().expect("three Noise connections")
        });
        let bridge = ConnectionManagerPushBridge::new(server);

        // when
        let mut broadcast = notification(42, Vec::new());
        broadcast.app_id = home_app;
        broadcast.update_message.as_mut().unwrap().app_id = home_app;
        broadcast.push_type = PushType::PtsUpdate;
        bridge.deliver_push(&broadcast).unwrap();
        let mut targeted = broadcast.clone();
        targeted.device_ids = vec![home.0];
        targeted.push_type = PushType::DeviceSeqUpdate;
        bridge.deliver_push(&targeted).unwrap();
        let mut legacy = broadcast.clone();
        legacy.app_id = 0;
        legacy.update_message.as_mut().unwrap().app_id = 0;
        bridge.deliver_push(&legacy).unwrap();

        // then
        assert_eq!(home.0, foreign.0);
        assert!(
            foreign.2.lock().unwrap().is_empty(),
            "other app received a push"
        );
        let expected_update = &broadcast.update_message.as_ref().unwrap().update;
        for (client, expected) in [(home, 3), (another_device, 2)] {
            let frames = client.2.lock().unwrap();
            assert_eq!(frames.len(), expected);
            for frame in frames.iter() {
                let opened = client.1.open(frame).unwrap();
                assert_eq!(opened.messages.len(), 1);
                let push = &opened.messages[0];
                assert!(wire2::uk::push_msg_id(push).is_some());
                let Some(uk_updates::Kind::Updates(packet)) =
                    wire2::uk::decode_push(push).unwrap().kind
                else {
                    panic!("expected update packet")
                };
                assert_eq!(packet.updates, std::slice::from_ref(expected_update));
            }
        }
    }

    #[test]
    fn connection_manager_push_bridge_device_seq_update_targets_only_one_device() {
        let (server, storage) = test_message_server();
        let target_sent = Arc::new(AtomicUsize::new(0));
        let other_sent = Arc::new(AtomicUsize::new(0));
        block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1001,
            Arc::clone(&target_sent),
        ));
        block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1002,
            Arc::clone(&other_sent),
        ));
        let updates_manager = Arc::new(UpdatesManager::with_new_backend_forced(Arc::new(
            UpdateStateManager::new(),
        )));
        updates_manager
            .write_device_seq_update(9, 42, 1001, 100, vec![UkUpdate { kind: None }])
            .expect("device seq write should enqueue L1 update");
        let bridge = ConnectionManagerPushBridge::new_with_updates_manager(
            server,
            Arc::clone(&updates_manager),
        );
        let mut l1_notification = notification(42, vec![1001]);
        l1_notification.push_type = PushType::DeviceSeqUpdate;
        l1_notification.seq = Some(1);

        bridge
            .deliver_push(&l1_notification)
            .expect("L1 targeted delivery should reach only target device");

        assert_eq!(target_sent.load(Ordering::Relaxed), 1);
        assert_eq!(
            other_sent.load(Ordering::Relaxed),
            0,
            "L1 DeviceSeqUpdate must not broadcast to other online devices"
        );
    }

    #[test]
    fn connection_manager_push_bridge_registers_l1_delivery_msg_id_mapping() {
        let (server, storage) = test_message_server();
        let sent_count = Arc::new(AtomicUsize::new(0));
        let sent_frames = block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1001,
            Arc::clone(&sent_count),
        ));
        let updates_manager = Arc::new(UpdatesManager::with_new_backend_forced(Arc::new(
            UpdateStateManager::new(),
        )));
        updates_manager
            .write_device_seq_update(9, 42, 1001, 100, vec![UkUpdate { kind: None }])
            .expect("device seq write should enqueue L1 update");
        let bridge = ConnectionManagerPushBridge::new_with_updates_manager(
            server,
            Arc::clone(&updates_manager),
        );
        let mut l1_notification = notification(42, vec![1001]);
        l1_notification.push_type = PushType::DeviceSeqUpdate;
        l1_notification.seq = Some(1);

        bridge
            .deliver_push(&l1_notification)
            .expect("L1 targeted delivery should register transport msg id");

        assert_eq!(sent_count.load(Ordering::Relaxed), 1);
        let frames = sent_frames.lock().unwrap();
        assert_eq!(frames.len(), 1);
        let container = WireProtocol::decode(&frames[0]).expect("push frame should decode");
        assert_eq!(container.message_count, 1);
        let msg_id = container.messages[0].message_id;
        assert_eq!(msg_id & 3, 0);
        assert!(matches!(
            container.messages[0].payload.as_ref(),
            Some(message::Payload::UkUpdates(_))
        ));

        let result = updates_manager
            .confirm_delivery_msg_id(9, 42, 1001, msg_id)
            .expect("registered transport msg id should confirm L1 delivery");
        assert_eq!(result.acked_seq, 1);
        assert_eq!(result.last_pushed_seq, 1);
        assert_eq!(result.deleted_count, 1);
    }

    #[test]
    fn connection_manager_push_bridge_socket_write_without_ack_does_not_advance_l1_cursor() {
        let (server, storage) = test_message_server();
        let sent_count = Arc::new(AtomicUsize::new(0));
        let sent_frames = block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1001,
            Arc::clone(&sent_count),
        ));
        let updates_manager = Arc::new(UpdatesManager::with_new_backend_forced(Arc::new(
            UpdateStateManager::new(),
        )));
        updates_manager
            .write_device_seq_update(9, 42, 1001, 100, vec![UkUpdate { kind: None }])
            .expect("device seq write should enqueue L1 update");
        let bridge = ConnectionManagerPushBridge::new_with_updates_manager(
            server,
            Arc::clone(&updates_manager),
        );
        let mut l1_notification = notification(42, vec![1001]);
        l1_notification.push_type = PushType::DeviceSeqUpdate;
        l1_notification.seq = Some(1);

        bridge
            .deliver_push(&l1_notification)
            .expect("L1 targeted delivery should write socket and register mapping");

        assert_eq!(sent_count.load(Ordering::Relaxed), 1);
        let msg_id = {
            let frames = sent_frames.lock().unwrap();
            assert_eq!(frames.len(), 1);
            let container = WireProtocol::decode(&frames[0]).expect("push frame should decode");
            assert_eq!(container.message_count, 1);
            container.messages[0].message_id
        };
        let stale_ack = updates_manager
            .confirm_delivery(9, 42, 1001, 0)
            .expect("stale ack should read current cursor");
        assert_eq!(
            stale_ack.last_pushed_seq, 0,
            "socket write must not advance L1 cursor before client ACK"
        );
        assert_eq!(stale_ack.deleted_count, 0);

        let result = updates_manager
            .confirm_delivery_msg_id(9, 42, 1001, msg_id)
            .expect("registered transport msg id should confirm only after ACK");
        assert_eq!(result.acked_seq, 1);
        assert_eq!(result.last_pushed_seq, 1);
        assert_eq!(result.deleted_count, 1);
    }

    #[test]
    fn connection_manager_push_bridge_l1_delivery_is_acknowledged_by_msgs_ack_msg_id() {
        let (server, storage) = test_message_server();
        let target_sent = Arc::new(AtomicUsize::new(0));
        let other_sent = Arc::new(AtomicUsize::new(0));
        let target_frames = block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1001,
            Arc::clone(&target_sent),
        ));
        let other_frames = block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1002,
            Arc::clone(&other_sent),
        ));
        let updates_manager = Arc::new(UpdatesManager::with_new_backend_forced(Arc::new(
            UpdateStateManager::new(),
        )));
        let written = updates_manager
            .write_device_seq_update(9, 42, 1001, 100, vec![UkUpdate { kind: None }])
            .expect("device seq write should enqueue L1 update");
        let bridge = ConnectionManagerPushBridge::new_with_updates_manager(
            server,
            Arc::clone(&updates_manager),
        );
        let mut l1_notification = notification(42, vec![1001]);
        l1_notification.push_type = PushType::DeviceSeqUpdate;
        l1_notification.seq = Some(written.seq);

        bridge
            .deliver_push(&l1_notification)
            .expect("L1 targeted delivery should write socket and register mapping");

        assert_eq!(target_sent.load(Ordering::Relaxed), 1);
        assert_eq!(other_sent.load(Ordering::Relaxed), 0);
        assert!(
            other_frames.lock().unwrap().is_empty(),
            "non-target device must not receive L1 DeviceSeqUpdate frame"
        );
        let msg_id = {
            let frames = target_frames.lock().unwrap();
            assert_eq!(frames.len(), 1);
            let container = WireProtocol::decode(&frames[0]).expect("push frame should decode");
            assert_eq!(container.message_count, 1);
            let msg_id = container.messages[0].message_id;
            assert!(msg_id > 0);
            assert!(matches!(
                container.messages[0].payload.as_ref(),
                Some(message::Payload::UkUpdates(_))
            ));
            msg_id
        };
        let stale_ack = updates_manager
            .confirm_delivery(9, 42, 1001, 0)
            .expect("stale ack should read current cursor");
        assert_eq!(
            stale_ack.last_pushed_seq, 0,
            "socket write must not advance L1 cursor before messages.msgsAck"
        );
        assert_eq!(stale_ack.deleted_count, 0);

        let handler = MessagesMsgsAckHandler::new(Arc::clone(&updates_manager));
        let request = MessagesMsgsAckRequest {
            msg_ids: vec![msg_id],
        };
        let context = msgs_ack_context_for_user_app_device(42, 9, 1001);
        let response = handler
            .handle(&context, &request.encode_to_vec())
            .expect("messages.msgsAck should confirm registered transport msg_id");
        let decoded =
            MessagesMsgsAckResponse::decode(response.as_slice()).expect("response should decode");
        assert_eq!(decoded.acked_msg_ids, vec![msg_id]);

        let repeat_ack = updates_manager
            .confirm_delivery(9, 42, 1001, written.seq)
            .expect("repeat ack should be idempotent after messages.msgsAck");
        assert_eq!(repeat_ack.last_pushed_seq, written.seq);
        assert_eq!(
            repeat_ack.deleted_count, 0,
            "messages.msgsAck should already delete acknowledged L1 queue item"
        );
    }

    #[test]
    fn l1_batch_push_carries_every_update_confirmed_by_its_transport_ack() {
        use crate::updates::traits::event_bus::UpdatesEventConsumer;
        use crate::updates::types::UpdatesEvent;

        let (server, storage) = test_message_server();
        let frames = block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1001,
            Arc::new(AtomicUsize::new(0)),
        ));
        let manager = Arc::new(UpdatesManager::with_new_backend_forced(Arc::new(
            UpdateStateManager::new(),
        )));
        let updates: Vec<_> = [88, 89]
            .into_iter()
            .map(|top_msg_id| UkUpdate {
                kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                    user_id: 42,
                    top_msg_id: Some(top_msg_id),
                    action: None,
                })),
            })
            .collect();
        let written = manager
            .write_device_seq_update(9, 42, 1001, 100, updates.clone())
            .unwrap();
        let notification = manager.basu_event_bus().unwrap().poll_batch(10).unwrap();
        let [UpdatesEvent::PushNotification(notification)] = notification.as_slice() else {
            panic!("expected one device delivery notification");
        };
        let bridge =
            ConnectionManagerPushBridge::new_with_updates_manager(server, Arc::clone(&manager));

        bridge.deliver_push(notification).unwrap();
        let msg_id = {
            let frames = frames.lock().unwrap();
            assert_eq!(frames.len(), 1);
            let container = WireProtocol::decode(&frames[0]).unwrap();
            let [message] = container.messages.as_slice() else {
                panic!("expected one transport receipt for the batch");
            };
            let Some(message::Payload::UkUpdates(packet)) = &message.payload else {
                panic!("expected a Wire2 updates payload");
            };
            let delivered_updates = match packet.kind.as_ref() {
                Some(uk_updates::Kind::Updates(inner)) => {
                    assert_eq!(inner.seq, 0);
                    &inner.updates
                }
                Some(uk_updates::Kind::UpdatesCombined(inner)) => {
                    assert_eq!((inner.seq_start, inner.seq), (0, 0));
                    &inner.updates
                }
                _ => panic!("expected the device updates batch"),
            };
            assert_eq!(
                delivered_updates, &updates,
                "the ACK covers both queued rows"
            );
            message.message_id
        };
        assert_eq!(
            manager
                .replay_device_seq_updates(9, 42, 1001, 0)
                .unwrap()
                .len(),
            2
        );
        let handler = MessagesMsgsAckHandler::new(Arc::clone(&manager));
        let context = msgs_ack_context_for_user_app_device(42, 9, 1001);
        let response = handler
            .handle(
                &context,
                &MessagesMsgsAckRequest {
                    msg_ids: vec![msg_id],
                }
                .encode_to_vec(),
            )
            .unwrap();
        assert_eq!(
            MessagesMsgsAckResponse::decode(response.as_slice())
                .unwrap()
                .acked_msg_ids,
            vec![msg_id]
        );
        assert_eq!(
            manager
                .confirm_delivery(9, 42, 1001, 0)
                .unwrap()
                .last_pushed_seq,
            written.seq
        );
        assert!(manager
            .replay_device_seq_updates(9, 42, 1001, 0)
            .unwrap()
            .is_empty());
        bridge.deliver_push(notification).unwrap();
        assert_eq!(
            frames.lock().unwrap().len(),
            1,
            "already acknowledged batch"
        );
    }

    #[test]
    fn l1_ack_of_a_later_batch_preserves_the_undelivered_batch_for_replay() {
        use crate::updates::traits::event_bus::UpdatesEventConsumer;
        use crate::updates::types::UpdatesEvent;

        let (server, storage) = test_message_server();
        let frames = block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1001,
            Arc::new(AtomicUsize::new(0)),
        ));
        let manager = Arc::new(UpdatesManager::with_new_backend_forced(Arc::new(
            UpdateStateManager::new(),
        )));
        let bridge =
            ConnectionManagerPushBridge::new_with_updates_manager(server, Arc::clone(&manager));
        let mut batches = Vec::new();
        for markers in [[88, 89], [90, 91]] {
            let updates = markers
                .into_iter()
                .map(|top_msg_id| UkUpdate {
                    kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                        user_id: 42,
                        top_msg_id: Some(top_msg_id),
                        action: None,
                    })),
                })
                .collect();
            batches.push(
                manager
                    .write_device_seq_update(9, 42, 1001, 100, updates)
                    .unwrap(),
            );
        }
        let events = manager.basu_event_bus().unwrap().poll_batch(10).unwrap();
        let [UpdatesEvent::PushNotification(older), UpdatesEvent::PushNotification(newer)] =
            events.as_slice()
        else {
            panic!("expected a push event for each batch");
        };
        let handler = MessagesMsgsAckHandler::new(Arc::clone(&manager));
        let context = msgs_ack_context_for_user_app_device(42, 9, 1001);
        let acknowledge = |frame_index: usize| {
            let msg_id = {
                let frames = frames.lock().unwrap();
                WireProtocol::decode(frames[frame_index].as_slice())
                    .unwrap()
                    .messages[0]
                    .message_id
            };
            let request = MessagesMsgsAckRequest {
                msg_ids: vec![msg_id],
            };
            let response = handler.handle(&context, &request.encode_to_vec()).unwrap();
            assert_eq!(
                MessagesMsgsAckResponse::decode(response.as_slice())
                    .unwrap()
                    .acked_msg_ids,
                vec![msg_id]
            );
        };

        bridge.deliver_push(newer).unwrap();
        acknowledge(0_usize);
        let replay = manager.replay_device_seq_updates(9, 42, 1001, 0).unwrap();
        assert_eq!(
            replay
                .iter()
                .map(|row| row.delivery_seq.unwrap())
                .collect::<Vec<_>>(),
            (batches[0].seq_start..=batches[0].seq).collect::<Vec<_>>(),
            "a receipt for the later frame cannot delete the unsent earlier batch"
        );
        assert_eq!(
            manager
                .confirm_delivery(9, 42, 1001, 0)
                .unwrap()
                .last_pushed_seq,
            0
        );

        bridge.deliver_push(older).unwrap();
        acknowledge(1_usize);
        acknowledge(0_usize);
        assert_eq!(
            manager
                .confirm_delivery(9, 42, 1001, 0)
                .unwrap()
                .last_pushed_seq,
            batches[1].seq
        );
        assert!(manager
            .replay_device_seq_updates(9, 42, 1001, 0)
            .unwrap()
            .is_empty());
    }

    /// A receipt must already be visible when the first socket write wakes an ACK reader.
    #[test]
    fn l1_batch_ack_succeeds_inside_the_first_socket_send() {
        use crate::updates::traits::event_bus::UpdatesEventConsumer;
        use crate::updates::types::UpdatesEvent;

        let (server, storage) = test_message_server();
        let manager = Arc::new(UpdatesManager::with_new_backend_forced(Arc::new(
            UpdateStateManager::new(),
        )));
        let handler = MessagesMsgsAckHandler::new(Arc::clone(&manager));
        let ack_result = Arc::new(Mutex::new(None));
        let mut connection = RecordingConnection::new(1001, Arc::new(AtomicUsize::new(0)));
        let observed = Arc::clone(&ack_result);
        connection.on_send = Some(Arc::new(move |bytes| {
            let packet = WireProtocol::decode(bytes).unwrap();
            let msg_id = packet.messages[0].message_id;
            let request = MessagesMsgsAckRequest {
                msg_ids: vec![msg_id],
            };
            let context = msgs_ack_context_for_user_app_device(42, 9, 1001);
            let response = handler
                .handle(&context, &request.encode_to_vec())
                .map(|bytes| {
                    MessagesMsgsAckResponse::decode(bytes.as_slice())
                        .unwrap()
                        .acked_msg_ids
                });
            *observed.lock().unwrap() = Some((msg_id, response));
        }));
        block_on_test(install_online_device(
            &server, &storage, 42, 1001, connection,
        ));
        let bridge =
            ConnectionManagerPushBridge::new_with_updates_manager(server, Arc::clone(&manager));
        let update = notification(42, vec![1001]).update_message.unwrap().update;
        let written = manager
            .write_device_seq_update(9, 42, 1001, 100, vec![update.clone(), update])
            .unwrap();
        let events = manager.basu_event_bus().unwrap().poll_batch(10).unwrap();
        let [UpdatesEvent::PushNotification(push)] = events.as_slice() else {
            panic!("expected the enqueued device batch");
        };

        bridge.deliver_push(push).unwrap();

        let (msg_id, response) = ack_result.lock().unwrap().take().expect("socket was sent");
        assert_eq!(
            response.expect("an immediate ACK must find the receipt"),
            vec![msg_id]
        );
        assert_eq!(
            manager
                .confirm_delivery(9, 42, 1001, 0)
                .unwrap()
                .last_pushed_seq,
            written.seq
        );
        assert!(manager
            .replay_device_seq_updates(9, 42, 1001, 0)
            .unwrap()
            .is_empty());
    }

    /// Registration failure keeps the frame off the socket and its update available for replay.
    #[test]
    fn l1_receipt_storage_failure_prevents_socket_write() {
        let (server, storage) = test_message_server();
        let sent_count = Arc::new(AtomicUsize::new(0));
        block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1001,
            Arc::clone(&sent_count),
        ));
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));
        let mut push = notification(42, vec![1001]);
        let update = push.update_message.take().unwrap().update;
        let written = manager
            .write_device_seq_update(9, 42, 1001, 100, vec![update])
            .unwrap();
        push.push_type = PushType::DeviceSeqUpdate;
        push.seq = Some(written.seq);
        push.update_message = written.enqueued_messages.into_iter().next();
        let bridge =
            ProtocolPushBridge::new(server, normalize_app_id, PushPresenceCoverage::Local, None)
                .with_delivery_range_registrar(Arc::new(|_, _, _, _, _| {
                    Err(crate::updates::types::UpdatesStorageError::Unavailable(
                        "injected receipt store failure".into(),
                    ))
                }));

        let error = bridge.deliver_push(&push).unwrap_err();

        assert!(error.starts_with("DELIVERY_MSG_ID_REGISTER_FAILED:"));
        assert_eq!(sent_count.load(Ordering::Relaxed), 0);
        assert_eq!(
            manager
                .replay_device_seq_updates(9, 42, 1001, 0)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn l1_sync_delivery_pushes_real_payload_not_empty_update_short() {
        let (server, storage) = test_message_server();
        let target_sent = Arc::new(AtomicUsize::new(0));
        let other_sent = Arc::new(AtomicUsize::new(0));
        let target_frames = block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1001,
            Arc::clone(&target_sent),
        ));
        let other_frames = block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1002,
            Arc::clone(&other_sent),
        ));
        let updates_manager = Arc::new(UpdatesManager::with_new_backend_forced(Arc::new(
            UpdateStateManager::new(),
        )));
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                user_id: 42,
                top_msg_id: Some(88),
                action: None,
            })),
        };
        let written = updates_manager
            .write_device_seq_update(9, 42, 1001, 100, vec![update.clone()])
            .expect("device seq write should enqueue L1 update");
        let bridge = ConnectionManagerPushBridge::new_with_updates_manager(
            server,
            Arc::clone(&updates_manager),
        );
        let l1_notification = PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![1001],
            push_type: PushType::DeviceSeqUpdate,
            update_message: Some(written.enqueued_messages[0].clone()),
            seq: Some(written.seq),
        };

        bridge
            .deliver_push(&l1_notification)
            .expect("L1 targeted delivery should push real payload");

        assert_eq!(target_sent.load(Ordering::Relaxed), 1);
        assert_eq!(other_sent.load(Ordering::Relaxed), 0);
        assert!(
            other_frames.lock().unwrap().is_empty(),
            "non-target device must not receive L1 DeviceSeqUpdate frame"
        );
        let frames = target_frames.lock().unwrap();
        assert_eq!(frames.len(), 1);
        let container = WireProtocol::decode(&frames[0]).expect("push frame should decode");
        assert_eq!(container.message_count, 1);
        match container.messages[0].payload.as_ref() {
            Some(message::Payload::UkUpdates(updates)) => match updates.kind.as_ref() {
                Some(uk_updates::Kind::Updates(inner)) => {
                    assert_eq!(inner.seq, 0);
                    assert_eq!(inner.updates.len(), 1);
                    assert_eq!(inner.updates[0].kind, update.kind);
                }
                other => panic!("unexpected L1 updates kind: {:?}", other),
            },
            other => panic!("unexpected L1 frame payload: {:?}", other),
        }
    }

    #[test]
    fn connection_manager_push_bridge_broadcasts_when_device_ids_empty_or_zero() {
        let (server, storage) = test_message_server();
        let first_sent = Arc::new(AtomicUsize::new(0));
        let second_sent = Arc::new(AtomicUsize::new(0));
        block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1001,
            Arc::clone(&first_sent),
        ));
        block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1002,
            Arc::clone(&second_sent),
        ));
        let bridge = ConnectionManagerPushBridge::new(server);

        bridge
            .deliver_push(&notification(42, vec![0]))
            .expect("broadcast delivery should reach all online devices");

        assert_eq!(first_sent.load(Ordering::Relaxed), 1);
        assert_eq!(second_sent.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn connection_manager_push_bridge_broadcast_skips_file_and_pending_connections() {
        let (server, storage) = test_message_server();
        let normal_sent = Arc::new(AtomicUsize::new(0));
        let file_sent = Arc::new(AtomicUsize::new(0));
        let pending_sent = Arc::new(AtomicUsize::new(0));

        block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1001,
            Arc::clone(&normal_sent),
        ));
        block_on_test(register_online_connection(
            &server,
            &storage,
            42,
            1001,
            "test-push-device-1001-file",
            im_protocol::server::ConnectionRole::FileTransferOnly,
            Arc::clone(&file_sent),
        ));
        block_on_test(register_online_connection(
            &server,
            &storage,
            42,
            1001,
            "test-push-device-1001-pending",
            im_protocol::server::ConnectionRole::Pending,
            Arc::clone(&pending_sent),
        ));
        let bridge = ConnectionManagerPushBridge::new(server);

        bridge
            .deliver_push(&notification(42, vec![0]))
            .expect("broadcast delivery should reach the normal connection");

        assert_eq!(normal_sent.load(Ordering::Relaxed), 1);
        assert_eq!(file_sent.load(Ordering::Relaxed), 0);
        assert_eq!(pending_sent.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn connection_manager_push_bridge_target_device_skips_file_connections() {
        let (server, storage) = test_message_server();
        let normal_sent = Arc::new(AtomicUsize::new(0));
        let file_sent = Arc::new(AtomicUsize::new(0));

        block_on_test(register_online_device(
            &server,
            &storage,
            42,
            1001,
            Arc::clone(&normal_sent),
        ));
        block_on_test(register_online_connection(
            &server,
            &storage,
            42,
            1001,
            "test-push-device-1001-file",
            im_protocol::server::ConnectionRole::FileTransferOnly,
            Arc::clone(&file_sent),
        ));
        let bridge = ConnectionManagerPushBridge::new(server);

        bridge
            .deliver_push(&notification(42, vec![1001]))
            .expect("targeted delivery should reach the normal connection");

        assert_eq!(normal_sent.load(Ordering::Relaxed), 1);
        assert_eq!(file_sent.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn updates_four_layer_delivery_l1_transport_msg_ack_smoke() {
        connection_manager_push_bridge_device_seq_update_targets_only_one_device();
        connection_manager_push_bridge_socket_write_without_ack_does_not_advance_l1_cursor();
        connection_manager_push_bridge_l1_delivery_is_acknowledged_by_msgs_ack_msg_id();
    }
}
