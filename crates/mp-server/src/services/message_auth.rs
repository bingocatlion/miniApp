#![allow(dead_code)]

use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::models::{MessageTarget, MessageType};
use crate::repository::chat_channel_traits::{
    ChannelParticipantRepository, ChatParticipantRepository,
};
use crate::repository::traits::UserRepository;
use async_trait::async_trait;
use casbin::CoreApi;
use mp_im::routing::{
    authorization::{self, MessageAuthorizationHost},
    topic::ChannelTopic,
};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone)]
pub struct MessageAuthService {
    backend: MessageAuthBackend,
}

#[derive(Clone)]
enum MessageAuthBackend {
    Casbin(Arc<casbin::Enforcer>),
    Domain(DomainAuthContext),
}

#[derive(Clone)]
struct DomainAuthContext {
    user_repository: Arc<dyn UserRepository>,
    chat_participant_repository: Arc<dyn ChatParticipantRepository>,
    channel_participant_repository: Arc<dyn ChannelParticipantRepository>,
    connection_manager: Arc<ConnectionManager>,
}

impl MessageAuthService {
    pub fn new(enforcer: Arc<casbin::Enforcer>) -> Self {
        Self {
            backend: MessageAuthBackend::Casbin(enforcer),
        }
    }

    pub fn from_domain_context(
        user_repository: Arc<dyn UserRepository>,
        chat_participant_repository: Arc<dyn ChatParticipantRepository>,
        channel_participant_repository: Arc<dyn ChannelParticipantRepository>,
        connection_manager: Arc<ConnectionManager>,
    ) -> Self {
        Self {
            backend: MessageAuthBackend::Domain(DomainAuthContext {
                user_repository,
                chat_participant_repository,
                channel_participant_repository,
                connection_manager,
            }),
        }
    }

    /// Authorizes the compatibility target without an explicit application.
    pub async fn can_send_to_target(&self, sender_id: i64, target: &MessageTarget) -> bool {
        self.can_send(sender_id, target, None).await
    }

    /// Authorizes a target in an explicit application scope.
    pub async fn can_send_to_target_for_app(
        &self,
        sender_id: i64,
        app_id: i64,
        target: &MessageTarget,
    ) -> bool {
        self.can_send(sender_id, target, Some(app_id)).await
    }

    /// Selects the policy backend for the supplied scope.
    async fn can_send(&self, sender_id: i64, target: &MessageTarget, app_id: Option<i64>) -> bool {
        match &self.backend {
            MessageAuthBackend::Casbin(enforcer) => {
                if app_id.is_some_and(|app_id| {
                    authorization::scoped_channel_target(app_id, target).is_err()
                }) {
                    return false;
                }
                enforcer
                    .enforce((
                        sender_id.to_string(),
                        authorization::send_permission(target),
                    ))
                    .unwrap_or(false)
            }
            MessageAuthBackend::Domain(ctx) => {
                authorization::can_send_in_domain(ctx, sender_id, target, app_id).await
            }
        }
    }

    /// Authorizes the recipient for the given compatibility message type.
    pub async fn can_receive_message_type(&self, user_id: i64, message_type: &MessageType) -> bool {
        match &self.backend {
            MessageAuthBackend::Casbin(enforcer) => enforcer
                .enforce((
                    user_id.to_string(),
                    authorization::receive_permission(message_type),
                ))
                .unwrap_or(false),
            MessageAuthBackend::Domain(ctx) => {
                authorization::can_receive_in_domain(ctx, user_id, message_type).await
            }
        }
    }
}

#[async_trait]
impl MessageAuthorizationHost for DomainAuthContext {
    /// Maps the protocol account through the platform directory and checks its lifecycle state.
    async fn active_account_tenant(&self, user_id: i64) -> Option<Uuid> {
        let platform_id = self
            .connection_manager
            .get_user_id_by_protocol_id(user_id)?;
        let Ok(Some(user)) = self.user_repository.find_by_id(platform_id).await else {
            return None;
        };
        (user.is_active && user.deleted_at.is_none()).then_some(user.tenant_id)
    }

    /// Reads membership with the same app and channel selected by the shared rules.
    async fn is_channel_member(&self, channel: ChannelTopic, user_id: i64) -> bool {
        self.channel_participant_repository
            .is_member_for_app(channel.app_id, channel.channel_id, user_id)
            .await
            .unwrap_or(false)
    }

    /// Reads historical channel membership using the compatibility repository method.
    async fn is_legacy_channel_member(&self, channel_id: i64, user_id: i64) -> bool {
        self.channel_participant_repository
            .is_member(channel_id, user_id)
            .await
            .unwrap_or(false)
    }

    /// Reads compatibility chat membership from the active platform backend.
    async fn is_chat_member(&self, chat_id: i64, user_id: i64) -> bool {
        self.chat_participant_repository
            .is_member(chat_id, user_id)
            .await
            .unwrap_or(false)
    }

    /// Preserves platform account identity when consulting the topic subscription directory.
    fn is_subscribed_to_topic(&self, user_id: i64, topic: &str) -> bool {
        self.connection_manager
            .get_user_id_by_protocol_id(user_id)
            .is_some_and(|platform_id| {
                self.connection_manager
                    .get_topic_subscribers(topic)
                    .contains(&platform_id)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use casbin::MgmtApi;

    /// Creates a local policy that grants the fixture account permission to send to groups.
    async fn group_sender() -> MessageAuthService {
        let model = casbin::DefaultModel::from_str(
            "[request_definition]\nr = sub, obj\n[policy_definition]\np = sub, obj\n\
             [policy_effect]\ne = some(where (p.eft == allow))\n[matchers]\nm = r.sub == p.sub && r.obj == p.obj",
        )
        .await
        .unwrap();
        let mut enforcer = casbin::Enforcer::new(model, casbin::MemoryAdapter::default())
            .await
            .unwrap();
        enforcer
            .add_policy(vec!["42".into(), "message:send:group".into()])
            .await
            .unwrap();
        MessageAuthService::new(Arc::new(enforcer))
    }

    /// Requires a canonical channel address even when the policy permits group sends.
    #[tokio::test]
    async fn should_require_application_scope_on_channel_targets() {
        let service = group_sender().await;
        let canonical = MessageTarget::Group("channel:7:12".into());
        let legacy = MessageTarget::Group("channel/12".into());
        assert!(service.can_send_to_target_for_app(42, 7, &canonical).await);
        assert!(!service.can_send_to_target_for_app(42, 8, &canonical).await);
        assert!(service.can_send_to_target(42, &legacy).await);
        assert!(
            !service.can_send_to_target_for_app(42, 7, &legacy).await,
            "an explicitly scoped send requires both app and channel IDs"
        );
    }

    /// Checks the registered HTTP handler's channel response codes with a verified session.
    #[actix_web::test]
    async fn should_validate_channel_scope_at_the_http_entry_point() {
        use crate::middleware::auth::AuthenticatedSession;
        use actix_web::{http::StatusCode, test, web, App, HttpMessage};

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(Arc::new(ConnectionManager::new())))
                .app_data(web::Data::new(Arc::new(group_sender().await)))
                .service(crate::api::messages::send_message),
        )
        .await;
        let session = AuthenticatedSession {
            user_id: 42,
            tenant_id: Uuid::from_u128(1),
            app_id: 7,
            device_id: 3,
            protocol_session_id: 4,
            auth_session_id: Uuid::from_u128(2),
        };
        for (topic, expected) in [
            (" channel/12", StatusCode::BAD_REQUEST),
            ("channel:12", StatusCode::BAD_REQUEST),
            ("channel:8:12", StatusCode::FORBIDDEN),
            ("channel:7:12", StatusCode::OK),
            ("team-notices", StatusCode::OK),
        ] {
            let request = test::TestRequest::post()
                .uri("/messages/send")
                .set_json(serde_json::json!({
                    "message_type": MessageType::Notification,
                    "target": MessageTarget::Group(topic.into()),
                    "content": "fixture",
                    "required_permissions": [],
                }))
                .to_request();
            request.extensions_mut().insert(session.clone());
            let response = test::call_service(&app, request).await;
            assert_eq!(response.status(), expected, "target {topic}");
        }
    }
}
