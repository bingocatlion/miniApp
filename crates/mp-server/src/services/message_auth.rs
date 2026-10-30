#![allow(dead_code)]

use crate::messaging::channel_topic::ChannelTopic;
use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::models::{MessageTarget, MessageType};
use crate::repository::chat_channel_traits::{
    ChannelParticipantRepository, ChatParticipantRepository,
};
use crate::repository::traits::UserRepository;
use casbin::CoreApi;
use std::sync::Arc;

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

    // 验证用户是否有权发送消息到目标
    pub async fn can_send_to_target(&self, sender_id: i64, target: &MessageTarget) -> bool {
        match &self.backend {
            MessageAuthBackend::Casbin(enforcer) => {
                let permission = match target {
                    MessageTarget::User(_) => "message:send:user",
                    MessageTarget::Role(_) => "message:send:role",
                    MessageTarget::Group(_) => "message:send:group",
                    MessageTarget::Broadcast => "message:send:broadcast",
                };

                enforcer
                    .enforce((sender_id.to_string(), permission))
                    .unwrap_or(false)
            }
            MessageAuthBackend::Domain(ctx) => {
                self.can_send_to_target_by_domain(ctx, sender_id, target)
                    .await
            }
        }
    }

    /// Authorizes a target in an explicit application scope.
    pub async fn can_send_to_target_for_app(
        &self,
        sender_id: i64,
        app_id: i64,
        target: &MessageTarget,
    ) -> bool {
        if app_id <= 0 {
            return false;
        }
        if let MessageTarget::Group(group) = target {
            if group.trim_start().starts_with("channel:") {
                let Some(channel) = ChannelTopic::parse(group) else {
                    return false;
                };
                if channel.app_id != app_id {
                    return false;
                }
            }
        }
        match &self.backend {
            MessageAuthBackend::Casbin(enforcer) => {
                let permission = match target {
                    MessageTarget::User(_) => "message:send:user",
                    MessageTarget::Role(_) => "message:send:role",
                    MessageTarget::Group(_) => "message:send:group",
                    MessageTarget::Broadcast => "message:send:broadcast",
                };
                enforcer
                    .enforce((sender_id.to_string(), permission))
                    .unwrap_or(false)
            }
            MessageAuthBackend::Domain(ctx) => {
                if let MessageTarget::Group(group) = target {
                    if let Some(channel) = ChannelTopic::parse(group) {
                        return ctx
                            .channel_participant_repository
                            .is_member_for_app(app_id, channel.channel_id, sender_id)
                            .await
                            .unwrap_or(false);
                    }
                }
                self.can_send_to_target_by_domain(ctx, sender_id, target)
                    .await
            }
        }
    }

    // 验证用户是否有权接收特定类型的消息
    pub async fn can_receive_message_type(&self, user_id: i64, message_type: &MessageType) -> bool {
        match &self.backend {
            MessageAuthBackend::Casbin(enforcer) => {
                let permission = format!("message:receive:{:?}", message_type).to_lowercase();
                enforcer
                    .enforce((user_id.to_string(), &permission))
                    .unwrap_or(false)
            }
            MessageAuthBackend::Domain(ctx) => {
                let Some(user_uuid) = ctx.connection_manager.get_user_id_by_protocol_id(user_id)
                else {
                    return false;
                };
                let Ok(Some(user)) = ctx.user_repository.find_by_id(user_uuid).await else {
                    return false;
                };
                if !is_active_user(&user) {
                    return false;
                }

                match message_type {
                    MessageType::Notification | MessageType::Alert | MessageType::StatusUpdate => {
                        true
                    }
                    MessageType::Command => self.can_broadcast_by_domain(ctx, user_id),
                }
            }
        }
    }

    async fn can_send_to_target_by_domain(
        &self,
        ctx: &DomainAuthContext,
        sender_id: i64,
        target: &MessageTarget,
    ) -> bool {
        let Some(sender_uuid) = ctx.connection_manager.get_user_id_by_protocol_id(sender_id) else {
            return false;
        };
        let Ok(Some(sender)) = ctx.user_repository.find_by_id(sender_uuid).await else {
            return false;
        };
        if !is_active_user(&sender) {
            return false;
        }

        match target {
            MessageTarget::User(target_user_id) => {
                let Some(target_uuid) = ctx
                    .connection_manager
                    .get_user_id_by_protocol_id(*target_user_id)
                else {
                    return false;
                };
                let Ok(Some(target_user)) = ctx.user_repository.find_by_id(target_uuid).await
                else {
                    return false;
                };
                is_active_user(&target_user) && target_user.tenant_id == sender.tenant_id
            }
            MessageTarget::Group(group) => {
                self.can_send_to_group_by_domain(ctx, sender_id, group)
                    .await
            }
            MessageTarget::Role(role) => self.can_send_to_role_by_domain(ctx, sender_id, role),
            MessageTarget::Broadcast => self.can_broadcast_by_domain(ctx, sender_id),
        }
    }

    async fn can_send_to_group_by_domain(
        &self,
        ctx: &DomainAuthContext,
        sender_id: i64,
        group: &str,
    ) -> bool {
        if ChannelTopic::parse(group).is_some() {
            return false;
        }
        if let Some(channel_id) = parse_channel_id(group) {
            return ctx
                .channel_participant_repository
                .is_member(channel_id, sender_id)
                .await
                .unwrap_or(false);
        }

        if let Some(chat_id) = parse_chat_id(group) {
            return ctx
                .chat_participant_repository
                .is_member(chat_id, sender_id)
                .await
                .unwrap_or(false);
        }

        is_user_subscribed_to_topic(ctx, sender_id, group)
    }

    fn can_send_to_role_by_domain(
        &self,
        ctx: &DomainAuthContext,
        sender_id: i64,
        role: &str,
    ) -> bool {
        let normalized_role = role.trim();
        if normalized_role.is_empty() {
            return false;
        }

        is_user_subscribed_to_topic(ctx, sender_id, normalized_role)
            || is_user_subscribed_to_topic(ctx, sender_id, &format!("role:{}", normalized_role))
            || is_user_subscribed_to_topic(ctx, sender_id, "admin")
            || is_user_subscribed_to_topic(ctx, sender_id, "role:admin")
    }

    fn can_broadcast_by_domain(&self, ctx: &DomainAuthContext, sender_id: i64) -> bool {
        is_user_subscribed_to_topic(ctx, sender_id, "admin")
            || is_user_subscribed_to_topic(ctx, sender_id, "role:admin")
            || is_user_subscribed_to_topic(ctx, sender_id, "broadcast:publisher")
            || is_user_subscribed_to_topic(ctx, sender_id, "role:broadcast:publisher")
    }
}

fn parse_channel_id(group: &str) -> Option<i64> {
    let trimmed = group.trim();
    if let Some(rest) = trimmed.strip_prefix("channel:") {
        return rest.trim().parse::<i64>().ok();
    }
    if let Some(rest) = trimmed.strip_prefix("channel/") {
        return rest.trim().parse::<i64>().ok();
    }
    None
}

fn parse_chat_id(group: &str) -> Option<i64> {
    let trimmed = group.trim();
    if let Some(rest) = trimmed.strip_prefix("chat:") {
        return rest.trim().parse::<i64>().ok();
    }
    if let Some(rest) = trimmed.strip_prefix("chat/") {
        return rest.trim().parse::<i64>().ok();
    }
    None
}

fn is_user_subscribed_to_topic(ctx: &DomainAuthContext, user_id: i64, topic: &str) -> bool {
    let Some(user_uuid) = ctx.connection_manager.get_user_id_by_protocol_id(user_id) else {
        return false;
    };
    ctx.connection_manager
        .get_topic_subscribers(topic)
        .iter()
        .any(|id| *id == user_uuid)
}

fn is_active_user(user: &crate::repository::entities::UserEntity) -> bool {
    user.is_active && user.deleted_at.is_none()
}
