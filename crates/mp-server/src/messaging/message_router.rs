//! Adapts the platform's connections, permissions and Wire2 server to the shared IM router.

use std::{ops::Deref, sync::Arc};

use async_trait::async_trait;
use im_protocol::ProtocolResult;
use mp_im::routing::{
    router::{MessageRouter as SharedMessageRouter, MessageRouterHost},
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

    async fn broadcast_to_user(&self, user_id: i64, content: &str) -> ProtocolResult<usize> {
        self.protocol_server
            .broadcast_message(&[user_id], content)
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
    use im_protocol::server::InMemoryServerStorage;
    use uuid::Uuid;

    use crate::messaging::{
        models::Message, protocol_server::ProtocolServerConfig,
        protocol_storage::SharedServerStorage,
    };

    /// The host resolves subscriptions and mapped recipient permissions before ordering.
    #[tokio::test]
    async fn should_route_role_notifications_through_the_platform_host() {
        let storage = Arc::new(SharedServerStorage::new(Arc::new(
            InMemoryServerStorage::new(),
        )));
        let mut protocol =
            ProtocolServer::new_with_storage(ProtocolServerConfig::default(), storage)
                .await
                .unwrap();
        protocol.initialize().await.unwrap();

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
            MessageRouterConfig::default(),
            Arc::new(protocol),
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
        assert!(router.route_message(denied).await.is_err());
        let message_id = message.id;
        assert_eq!(router.route_message(message).await.unwrap(), 0);
        assert_eq!(router.get_pending_ordering_count(102).await, 1);
        assert_eq!(router.get_pending_ordering_count(103).await, 0);
        let pending = router.flush_pending_ordered_messages(102).await;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, message_id);
        assert_eq!(router.get_stats().await.permission_denials, 1);
    }
}
