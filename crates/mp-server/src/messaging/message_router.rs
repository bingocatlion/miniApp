//! Adapts the platform's connections, permissions and Wire2 server to the shared IM router.

use std::{ops::Deref, sync::Arc};

use async_trait::async_trait;
use im_protocol::ProtocolResult;
use mp_im::routing::{
    router::{MessageRouter as SharedMessageRouter, MessageRouterHost, PreparedUserDelivery},
    topic::ChannelTopic,
};

use crate::messaging::{
    connection_manager::ConnectionManager,
    models::{MessageTarget, MessageType},
    protocol_server::ProtocolServer,
};
use crate::services::message_auth::MessageAuthService;

pub use mp_im::routing::router::{DeliveryStats, MessageRouterConfig, QueuedMessage};

/// Compatibility entry point for the shared router and its platform adapters.
pub struct MessageRouter(SharedMessageRouter);

impl MessageRouter {
    /// Builds the router used by the current integrated gateway.
    pub async fn new(
        config: MessageRouterConfig,
        protocol_server: Arc<ProtocolServer>,
        connection_manager: Arc<ConnectionManager>,
        message_auth_service: Arc<MessageAuthService>,
    ) -> ProtocolResult<Self> {
        let host = Arc::new(PlatformRouterHost {
            protocol_server,
            connection_manager,
            message_auth_service,
        });
        SharedMessageRouter::new(config, host).await.map(Self)
    }
}

impl Deref for MessageRouter {
    type Target = SharedMessageRouter;

    /// Exposes shared routing and queue operations through the compatibility entry point.
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Platform-owned services that implement the reusable router's runtime contract.
struct PlatformRouterHost {
    protocol_server: Arc<ProtocolServer>,
    connection_manager: Arc<ConnectionManager>,
    message_auth_service: Arc<MessageAuthService>,
}

#[async_trait]
impl MessageRouterHost for PlatformRouterHost {
    fn protocol_user_id(&self, user_id: i64) -> Option<i64> {
        self.connection_manager.get_protocol_user_id(&user_id)
    }

    fn topic_subscribers(&self, topic: &str) -> Vec<i64> {
        self.connection_manager.get_topic_subscribers(topic)
    }

    fn connected_user_ids(&self) -> Vec<i64> {
        self.connection_manager.get_connected_user_ids()
    }

    async fn can_send_to_target(
        &self,
        sender_id: i64,
        target: &MessageTarget,
        app_id: Option<i64>,
    ) -> bool {
        match app_id {
            Some(app_id) => {
                self.message_auth_service
                    .can_send_to_target_for_app(sender_id, app_id, target)
                    .await
            }
            None => {
                self.message_auth_service
                    .can_send_to_target(sender_id, target)
                    .await
            }
        }
    }

    async fn can_receive_message_type(&self, user_id: i64, message_type: &MessageType) -> bool {
        self.message_auth_service
            .can_receive_message_type(user_id, message_type)
            .await
    }

    async fn prepare_user_delivery(
        &self,
        protocol_user_id: i64,
        message: &mp_im::routing::models::Message,
    ) -> ProtocolResult<PreparedUserDelivery> {
        self.protocol_server
            .prepare_routed_user_delivery(protocol_user_id, &message.content)
    }

    async fn user_delivery_is_ready(&self, protocol_user_id: i64, app_id: Option<i64>) -> bool {
        let app_id = app_id.unwrap_or_else(|| self.protocol_server.resolved_local_app_id());
        let server = self.protocol_server.message_server().read().await;
        !server
            .online_registry()
            .normal_connections_for_user_for_app(protocol_user_id, app_id)
            .is_empty()
    }

    async fn send_user_delivery(&self, delivery: &PreparedUserDelivery) -> ProtocolResult<usize> {
        self.protocol_server
            .message_server()
            .read()
            .await
            .broadcast_update_to_user_for_app(
                delivery.protocol_user_id,
                delivery.app_id,
                delivery.updates.clone(),
            )
            .await
    }

    async fn broadcast_to_channel(
        &self,
        channel: ChannelTopic,
        protocol_user_ids: &[i64],
        content: &str,
    ) -> ProtocolResult<usize> {
        self.protocol_server
            .broadcast_channel_message_for_app(
                channel.app_id,
                channel.channel_id,
                protocol_user_ids,
                content,
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use casbin::{CoreApi, MgmtApi};
    use im_protocol::{
        error::ProtocolError,
        protocol::{uk_update, uk_updates},
        server::{ConnectionRole, InMemoryServerStorage},
        transport::Connection,
        wire2::{channel::SecureSink, control::MESSAGE_ENVELOPE_V2, resume::ResumeGate, uk},
    };
    use std::time::Duration;
    use tokio::sync::mpsc;
    use uuid::Uuid;

    use crate::messaging::{
        models::Message, protocol_server::ProtocolServerConfig,
        protocol_storage::SharedServerStorage,
    };

    struct PushCapture {
        id: String,
        frames: mpsc::UnboundedSender<Vec<u8>>,
        envelope_v2: bool,
    }

    #[async_trait]
    impl Connection for PushCapture {
        async fn send(&mut self, data: &[u8]) -> ProtocolResult<()> {
            self.frames
                .send(data.to_vec())
                .map_err(|_| ProtocolError::InternalError("capture receiver closed".into()))
        }

        async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
            Err(ProtocolError::InternalError("capture has no input".into()))
        }

        async fn close(&mut self) -> ProtocolResult<()> {
            Ok(())
        }

        fn is_connected(&self) -> bool {
            !self.frames.is_closed()
        }

        fn connection_id(&self) -> String {
            self.id.clone()
        }

        fn remote_addr(&self) -> Option<String> {
            None
        }
    }

    impl SecureSink for PushCapture {
        fn has_capability(&self, name: &str) -> bool {
            self.envelope_v2 && name == MESSAGE_ENVELOPE_V2
        }
    }

    /// Binds a real Wire2 registry entry to a capture transport for the given app and account.
    async fn capture_connection(
        protocol: &ProtocolServer,
        id: &str,
        app_id: i64,
        envelope_v2: bool,
    ) -> mpsc::UnboundedReceiver<Vec<u8>> {
        let (frames, receiver) = mpsc::unbounded_channel();
        let server = protocol.message_server().read().await;
        server
            .register_device_connection(
                800,
                PushCapture {
                    id: id.into(),
                    frames,
                    envelope_v2,
                },
            )
            .await
            .unwrap();
        server
            .bind_authenticated_connection(
                id,
                800,
                1,
                502,
                app_id,
                "fixture-auth".into(),
                "fixture-tenant".into(),
            )
            .unwrap();
        if !envelope_v2 {
            server
                .online_registry()
                .mark_connection_role(id, ConnectionRole::Normal)
                .unwrap();
        }
        receiver
    }

    /// The compatibility broadcast entry uses one app for PTS, difference and online delivery.
    #[tokio::test]
    async fn should_keep_account_broadcast_in_the_hosts_application() {
        let storage = Arc::new(SharedServerStorage::new(Arc::new(
            InMemoryServerStorage::new(),
        )));
        let protocol = ProtocolServer::new_with_storage(ProtocolServerConfig::default(), storage)
            .await
            .unwrap();
        let app_id = protocol.resolved_local_app_id();
        let other_app = if app_id == 1 { 2 } else { 1 };
        let mut selected = capture_connection(&protocol, "broadcast-same-app", app_id, false).await;
        let mut unrelated =
            capture_connection(&protocol, "broadcast-other-app", other_app, false).await;
        let updates = protocol.updates_manager();
        let before = updates.compute_get_state(app_id, 502, 800);
        let other_before = updates.compute_get_state(other_app, 502, 800);

        assert_eq!(
            protocol
                .broadcast_message(&[502], "app notice")
                .await
                .unwrap(),
            1
        );
        let packet =
            uk::decode_push(&uk::decode_serialized_push(&selected.try_recv().unwrap()).unwrap())
                .unwrap();
        let Some(uk_updates::Kind::Updates(batch)) = packet.kind else {
            panic!("expected a compatibility update batch");
        };
        let Some(uk_update::Kind::UpdateNewMessage(update)) = &batch.updates[0].kind else {
            panic!("expected an account notice");
        };
        let current = updates.compute_get_state(app_id, 502, 800);
        let other_current = updates.compute_get_state(other_app, 502, 800);
        assert_eq!((current.pts, current.seq), (before.pts + 1, before.seq + 1));
        assert_eq!(i64::from(update.pts), current.pts);
        assert_eq!(
            (other_current.pts, other_current.seq),
            (other_before.pts, other_before.seq)
        );
        assert!(selected.try_recv().is_err());
        assert!(unrelated.try_recv().is_err());
    }

    /// Role aliases and authorization produce one recorded update, reused after reconnect.
    #[tokio::test(start_paused = true)]
    async fn should_route_role_notifications_through_the_platform_host() {
        let storage = Arc::new(SharedServerStorage::new(Arc::new(
            InMemoryServerStorage::new(),
        )));
        let mut protocol =
            ProtocolServer::new_with_storage(ProtocolServerConfig::default(), storage)
                .await
                .unwrap();
        protocol.initialize().await.unwrap();
        let protocol = Arc::new(protocol);

        let connections = Arc::new(ConnectionManager::new());
        connections.set_protocol_user_id(102_i64, 502);
        connections.set_protocol_user_id(103_i64, 503);
        connections.subscribe_user_to_topic(102_i64, "support");
        connections.subscribe_user_to_topic(102_i64, "role:support");
        connections.subscribe_user_to_topic(103_i64, "role:support");

        let model = casbin::DefaultModel::from_str(
            "[request_definition]\n             r = sub, permission\n             [policy_definition]\n             p = sub, permission\n             [policy_effect]\n             e = some(where (p.eft == allow))\n             [matchers]\n             m = r.sub == p.sub && r.permission == p.permission",
        )
        .await
        .unwrap();
        let mut enforcer = casbin::Enforcer::new(model, casbin::MemoryAdapter::default())
            .await
            .unwrap();
        for (account, permission) in [
            ("101", "message:send:role"),
            ("502", "message:receive:notification"),
        ] {
            assert!(enforcer
                .add_policy(vec![account.into(), permission.into()])
                .await
                .unwrap());
        }

        let router = MessageRouter::new(
            MessageRouterConfig {
                retry_delay: Duration::ZERO,
                ..MessageRouterConfig::default()
            },
            protocol.clone(),
            connections,
            Arc::new(MessageAuthService::new(Arc::new(enforcer))),
        )
        .await
        .unwrap();
        let message = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: Some(101),
            target: MessageTarget::Role("support".into()),
            content: "role notice".into(),
            timestamp: chrono::Utc::now(),
            required_permissions: vec![],
        };

        let mut denied = message.clone();
        denied.sender = Some(201);
        let app_id = crate::config::get_default_app_id();
        let other_app = if app_id == 1 { 2 } else { 1 };
        let mut other =
            capture_connection(&protocol, "notification-other-app", other_app, false).await;
        let updates = protocol.updates_manager();
        let before = updates.compute_get_state(app_id, 502, 800);

        assert!(router.route_message(denied).await.is_err());
        assert_eq!(router.route_message(message.clone()).await.unwrap(), 0);
        assert_eq!(router.get_pending_ordering_count(102).await, 0);
        assert_eq!(router.get_pending_ordering_count(103).await, 0);
        assert_eq!(router.get_queue_size(102).await, 1);
        assert_eq!(router.get_queue_size(103).await, 0);
        assert_eq!(router.get_stats().await.permission_denials, 1);

        let recorded = updates.compute_get_state(app_id, 502, 800);
        assert_eq!(recorded.pts, before.pts + 1);
        assert_eq!(router.process_queued_messages(102).await.unwrap(), 0);
        assert_eq!(router.get_queue_size(102).await, 1);

        let mut same = capture_connection(&protocol, "notification-same-app", app_id, false).await;
        assert_eq!(router.process_queued_messages(102).await.unwrap(), 1);
        assert_eq!(router.get_queue_size(102).await, 0);
        let after = updates.compute_get_state(app_id, 502, 800);
        assert_eq!((after.pts, after.seq), (recorded.pts, recorded.seq));

        let frame = same
            .try_recv()
            .expect("one role notice reaches the authorized app");
        assert!(same.try_recv().is_err());
        assert!(other.try_recv().is_err());
        let packet = uk::decode_push(&uk::decode_serialized_push(&frame).unwrap()).unwrap();
        let Some(uk_updates::Kind::Updates(batch)) = packet.kind else {
            panic!("expected a compatibility update batch")
        };
        assert_eq!(batch.updates.len(), 1);
        let Some(uk_update::Kind::UpdateNewMessage(update)) = &batch.updates[0].kind else {
            panic!("expected a notification update")
        };
        assert_eq!(i64::from(update.pts), recorded.pts);

        protocol
            .message_server()
            .read()
            .await
            .online_registry()
            .unregister_connection("notification-same-app");
        let automatic = Message {
            id: Uuid::new_v4(),
            content: "notice across resume".into(),
            ..message
        };
        assert_eq!(router.route_message(automatic).await.unwrap(), 0);
        let queued = updates.compute_get_state(app_id, 502, 800);
        assert_eq!(queued.pts, recorded.pts + 1);

        let id = "notification-v2-resume";
        let mut resumed = capture_connection(&protocol, id, app_id, true).await;
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(resumed.try_recv().is_err());
        assert_eq!(router.get_queue_size(102).await, 1);
        assert!(protocol
            .message_server()
            .read()
            .await
            .online_registry()
            .restore_resume_gate(id, ResumeGate::Synchronized));

        tokio::time::sleep(Duration::from_secs(2)).await;
        let frame = resumed
            .try_recv()
            .expect("push-ready connection received the queued retry");
        assert_eq!(router.get_queue_size(102).await, 0);
        assert!(resumed.try_recv().is_err());
        assert!(other.try_recv().is_err());
        let packet = uk::decode_push(&uk::decode_serialized_push(&frame).unwrap()).unwrap();
        let Some(uk_updates::Kind::Updates(batch)) = packet.kind else {
            panic!("expected a compatibility update batch after resume");
        };
        assert_eq!(batch.updates.len(), 1);
        let Some(uk_update::Kind::UpdateNewMessage(update)) = &batch.updates[0].kind else {
            panic!("expected a replayed notification update");
        };
        assert_eq!(i64::from(update.pts), queued.pts);
        let after_resume = updates.compute_get_state(app_id, 502, 800);
        assert_eq!(
            (after_resume.pts, after_resume.seq),
            (queued.pts, queued.seq)
        );
    }
}
