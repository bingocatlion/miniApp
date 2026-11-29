//! im-protocol MessageServer 推送投递桥接实现。
//!
//! 将 updates 模块的 `PushNotification` 事件转换为标准 `UkUpdates`，
//! 通过 im-protocol MessageServer 直接投递到目标用户在线设备。

use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;

use async_trait::async_trait;
use im_protocol::protocol::{uk_updates, UkUpdate, UkUpdates, UpdateShortCtor, UpdatesCtor};
use mp_im::push::device_presence::local_online_update_devices;
#[cfg(feature = "redis-cache")]
use mp_im::push::device_presence::LocalDevicePresence;

use crate::messaging::protocol_storage::SharedServerStorage;
use crate::observability::tracing::{
    normalize_im_status, normalize_push_type, WEBSOCKET_DELIVER_SPAN,
};
use crate::updates::manager::{normalize_app_id, UpdatesManager};
use crate::updates::traits::push_delivery::PushDeliveryBridge;
use crate::updates::types::{PushNotification, PushType, UpdateMessage};

#[cfg(feature = "redis-cache")]
pub(super) mod redis_cluster;

/// 基于 MessageServer 的推送投递实现。
///
/// 语义：
/// - `device_ids` 为空/包含 `0`：广播到目标用户在该应用的全部在线设备。
/// - `device_ids` 非空且不含 `0`：仅投递到在该应用绑定的指定在线设备。
pub struct ConnectionManagerPushBridge {
    message_server:
        Arc<tokio::sync::RwLock<im_protocol::server::MessageServer<SharedServerStorage>>>,
    updates_manager: Option<Arc<UpdatesManager>>,
    local_presence_complete: bool,
    nats_presence_required: bool,
}

impl ConnectionManagerPushBridge {
    /// Constructs a standalone delivery bridge for a single protocol server.
    pub fn new(
        message_server: Arc<
            tokio::sync::RwLock<im_protocol::server::MessageServer<SharedServerStorage>>,
        >,
    ) -> Self {
        Self {
            message_server,
            updates_manager: None,
            local_presence_complete: true,
            nats_presence_required: false,
        }
    }

    /// Adds durable SEQ receipts and honors the configured event-bus delivery scope.
    pub fn new_with_updates_manager(
        message_server: Arc<
            tokio::sync::RwLock<im_protocol::server::MessageServer<SharedServerStorage>>,
        >,
        updates_manager: Arc<UpdatesManager>,
    ) -> Self {
        let config = updates_manager.config();
        let local_presence_complete =
            config.cluster_total_shards == 1 && updates_manager.basu_event_bus().is_some();
        let nats_presence_required = updates_manager.uses_nats_event_bus();
        Self {
            message_server,
            updates_manager: Some(updates_manager),
            local_presence_complete,
            nats_presence_required,
        }
    }

    /// Returns the devices accepting updates on this node for one application and account.
    async fn local_online_update_devices(&self, app_id: i64, user_id: i64) -> HashSet<i64> {
        let devices =
            local_online_update_devices(&self.message_server, normalize_app_id(app_id), user_id)
                .await;
        tracing::debug!(
            app_id,
            online_devices = devices.len(),
            "checked IM device presence"
        );
        devices
    }
}

#[cfg(feature = "redis-cache")]
#[async_trait]
impl LocalDevicePresence for ConnectionManagerPushBridge {
    /// Preserves the host's normal connection and legacy app normalization rules.
    async fn devices(&self, app_id: i64, user_id: i64) -> Result<HashSet<i64>, &'static str> {
        Ok(self.local_online_update_devices(app_id, user_id).await)
    }
}

#[async_trait]
impl PushDeliveryBridge for ConnectionManagerPushBridge {
    /// Uses local presence for single-node delivery.
    async fn online_update_devices(
        &self,
        app_id: i64,
        user_id: i64,
    ) -> Result<Option<HashSet<i64>>, &'static str> {
        if self.local_presence_complete {
            Ok(Some(
                self.local_online_update_devices(app_id, user_id).await,
            ))
        } else if self.nats_presence_required {
            Err("NATS push requires shared device presence")
        } else {
            Ok(None)
        }
    }

    /// Delivers updates to the connections matching the requested app, user and devices.
    fn deliver_push(&self, notification: &PushNotification) -> Result<(), String> {
        let deliver_span = tracing::info_span!(
            WEBSOCKET_DELIVER_SPAN,
            delivery.stage = "websocket",
            push.type = %normalize_push_type(notification.push_type),
            delivery.target = if notification.device_ids.is_empty()
                || notification.device_ids.iter().any(|device_id| *device_id <= 0)
            {
                "all_devices"
            } else {
                "target_devices"
            },
            status = tracing::field::Empty,
            error.type = tracing::field::Empty
        );
        let _deliver_guard = deliver_span.enter();
        let updates = build_push_updates(notification);
        let message_server = Arc::clone(&self.message_server);
        let updates_manager = self.updates_manager.clone();
        let notification = notification.clone();
        let update_kind = notification
            .update_message
            .as_ref()
            .map(UpdateMessage::kind_for_delivery_log)
            .unwrap_or_else(|| "None".to_string());

        let result = run_async_bridge(move || async move {
            let server = message_server.read().await;
            let app_id = normalize_app_id(notification.app_id);
            let target_all_devices = notification.device_ids.is_empty()
                || notification
                    .device_ids
                    .iter()
                    .any(|device_id| *device_id <= 0);
            let device_target = if target_all_devices {
                "all_devices"
            } else {
                "target_devices"
            };
            let requested_devices = notification
                .device_ids
                .iter()
                .copied()
                .filter(|device_id| *device_id > 0)
                .count();
            log::info!(
                "push_bridge deliver_push start: app_scope={}, device_target={}, requested_devices={}, push_type={:?}, update_kind={}",
                if notification.app_id > 0 { "tenant" } else { "default" },
                device_target,
                requested_devices,
                notification.push_type,
                update_kind,
            );

            if target_all_devices {
                let delivered = server
                    .broadcast_update_to_user_for_app_with_msg_ids(
                        notification.user_id,
                        app_id,
                        updates,
                    )
                    .await
                    .map_err(|error| format!("BROADCAST_FAILED: {error}"))?;
                log::info!(
                    "push_bridge broadcast_update_to_user result: app_scope={}, device_target=all_devices, delivered={}, push_type={:?}",
                    if notification.app_id > 0 { "tenant" } else { "default" },
                    delivered,
                    notification.push_type,
                );
                if delivered == 0 {
                    return Err("USER_NOT_CONNECTED: target_offline".to_string());
                }
                return Ok(());
            }

            let mut delivered = 0usize;
            for device_id in notification.device_ids.iter().copied().filter(|id| *id > 0) {
                if let Ok(msg_id) = server
                    .send_update_to_device_for_app_with_msg_id(
                        notification.user_id,
                        app_id,
                        device_id,
                        updates.clone(),
                    )
                    .await
                {
                    if notification.push_type == PushType::DeviceSeqUpdate {
                        if let (Some(updates_manager), Some(delivery_seq)) =
                            (updates_manager.as_ref(), notification.seq)
                        {
                            updates_manager
                                .register_delivery_msg_id(
                                    app_id,
                                    notification.user_id,
                                    device_id,
                                    msg_id,
                                    delivery_seq,
                                )
                                .map_err(|_error| {
                                    format!(
                                        "DELIVERY_MSG_ID_REGISTER_FAILED: app_scope={} error_type=storage_error",
                                        if notification.app_id > 0 { "tenant" } else { "default" }
                                    )
                                })?;
                        }
                    }
                    delivered += 1;
                }
            }
            log::info!(
                "push_bridge send_update_to_device result: app_scope={}, device_target=target_devices, requested_devices={}, delivered={}, push_type={:?}",
                if notification.app_id > 0 { "tenant" } else { "default" },
                requested_devices,
                delivered,
                notification.push_type,
            );

            if delivered == 0 {
                Err("DEVICE_NOT_CONNECTED: target_offline".to_string())
            } else {
                Ok(())
            }
        });
        match &result {
            Ok(_) => {
                deliver_span.record(
                    "status",
                    tracing::field::display(normalize_im_status("delivered")),
                );
                deliver_span.record("error.type", tracing::field::display("none"));
            }
            Err(reason) => {
                deliver_span.record(
                    "status",
                    tracing::field::display(normalize_im_status("offline")),
                );
                let error_type = if reason.starts_with("USER_NOT_CONNECTED:") {
                    "user_not_connected"
                } else if reason.starts_with("DEVICE_NOT_CONNECTED:") {
                    "device_not_connected"
                } else {
                    "delivery_error"
                };
                deliver_span.record("error.type", tracing::field::display(error_type));
            }
        }
        result
    }
}

fn build_push_updates(notification: &PushNotification) -> UkUpdates {
    if let Some(update_message) = notification.update_message.as_ref() {
        return update_message_to_uk_updates(update_message);
    }

    let update = UkUpdate { kind: None };
    let now = chrono::Utc::now().timestamp() as i32;
    UkUpdates {
        kind: Some(uk_updates::Kind::UpdateShort(UpdateShortCtor {
            update: Some(update),
            date: now,
        })),
    }
}

fn update_message_to_uk_updates(message: &UpdateMessage) -> UkUpdates {
    if message.update.kind.is_some() {
        let seq = if message.delivery_seq.is_some() {
            0
        } else {
            notification_seq_or_zero(message.seq)
        };
        let now = chrono::Utc::now().timestamp() as i32;
        return UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![message.update.clone()],
                users: Vec::new(),
                chats: Vec::new(),
                date: now,
                seq,
            })),
        };
    }

    let seq = if message.delivery_seq.is_some() {
        0
    } else {
        notification_seq_or_zero(message.seq)
    };
    UkUpdates {
        kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
            updates: Vec::new(),
            users: Vec::new(),
            chats: Vec::new(),
            date: chrono::Utc::now().timestamp() as i32,
            seq,
        })),
    }
}

fn notification_seq_or_zero(seq: i64) -> i32 {
    if seq <= 0 {
        0
    } else if seq > i32::MAX as i64 {
        i32::MAX
    } else {
        seq as i32
    }
}

/// Creates the delivery future on the thread that polls it, keeping the handoff small.
fn run_async_bridge<MakeFuture, F, T>(make_future: MakeFuture) -> Result<T, String>
where
    MakeFuture: FnOnce() -> F + Send,
    F: Future<Output = Result<T, String>>,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("DELIVERY_RUNTIME_UNAVAILABLE: {error}"))?;
        runtime.block_on(make_future())
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err("DELIVERY_RUNTIME_PANIC: bridge thread panicked".to_string()),
        }
    } else {
        run()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messaging::messages_received_queue_handler::MessagesMsgsAckHandler;
    use crate::messaging::update_state::UpdateStateManager;
    use crate::updates::manager::UpdatesManager;
    use crate::updates::types::PushType;
    use async_trait::async_trait;
    use im_protocol::protocol::{
        message, uk_update, ApiMethodId, MessagesMsgsAckRequest, MessagesMsgsAckResponse,
        UpdateUserTypingCtor,
    };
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

    #[test]
    fn update_message_to_uk_updates_wraps_updates() {
        let message = UpdateMessage {
            app_id: 1,
            channel_id: None,
            user_id: 42,
            device_id: 0,
            pts: 10,
            qts: 0,
            seq: 11,
            event_id: None,
            update: UkUpdate {
                kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                    user_id: 7,
                    top_msg_id: Some(88),
                    action: None,
                })),
            },

            pts_count: 1,
            qts_count: 1,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
        };
        let updates = update_message_to_uk_updates(&message);
        match updates.kind {
            Some(uk_updates::Kind::Updates(inner)) => {
                assert_eq!(inner.updates.len(), 1);
                assert_eq!(inner.seq, 11);
                assert!(inner.date > 0);
            }
            other => panic!("unexpected updates kind: {:?}", other),
        }
    }

    #[test]
    fn update_message_to_uk_updates_does_not_expose_l1_delivery_seq() {
        let message = UpdateMessage {
            app_id: 1,
            channel_id: None,
            user_id: 42,
            device_id: 1001,
            pts: 0,
            qts: 0,
            seq: 77,
            event_id: None,
            update: UkUpdate {
                kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                    user_id: 42,
                    top_msg_id: Some(88),
                    action: None,
                })),
            },
            pts_count: 0,
            qts_count: 0,
            target_device_id: Some(1001),
            account_seq: None,
            delivery_seq: Some(77),
        };

        let updates = update_message_to_uk_updates(&message);
        match updates.kind {
            Some(uk_updates::Kind::Updates(inner)) => {
                assert_eq!(inner.updates.len(), 1);
                assert_eq!(
                    inner.seq, 0,
                    "L1 delivery_seq must not be exposed as protocol Updates.seq"
                );
            }
            other => panic!("unexpected updates kind: {:?}", other),
        }
    }

    #[test]
    fn build_push_updates_falls_back_to_update_short_none() {
        let notification = PushNotification {
            app_id: 1,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::Realtime,
            update_message: None,
            seq: None,
        };
        let updates = build_push_updates(&notification);
        match updates.kind {
            Some(uk_updates::Kind::UpdateShort(inner)) => {
                assert!(inner.date > 0);
                assert!(inner.update.is_some());
            }
            other => panic!("unexpected updates kind: {:?}", other),
        }
    }

    #[derive(Clone)]
    struct RecordingConnection {
        connection_id: String,
        sent_count: Arc<AtomicUsize>,
        sent_frames: Arc<Mutex<Vec<Vec<u8>>>>,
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

        let connection = RecordingConnection::new(device_id, sent_count);
        let sent_frames = connection.sent_frames();
        let context = DeviceContext::new(device_id, connection);
        let connection_id = format!("test-push-device-{device_id}");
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
        sent_frames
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
