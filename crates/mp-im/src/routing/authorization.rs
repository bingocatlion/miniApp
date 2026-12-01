//! Shared target authorization for compatibility IM hosts.

use async_trait::async_trait;
use uuid::Uuid;

use super::{
    models::{MessageTarget, MessageType},
    topic::ChannelTopic,
};

/// Explains why an application-scoped target was rejected before policy evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopedChannelError {
    InvalidApplication,
    InvalidTopic,
    OtherApplication,
}

/// Identifies a channel in the verified application, or a target in another namespace.
pub fn scoped_channel_target(
    app_id: i64,
    target: &MessageTarget,
) -> Result<Option<ChannelTopic>, ScopedChannelError> {
    if app_id <= 0 {
        return Err(ScopedChannelError::InvalidApplication);
    }
    let MessageTarget::Group(group) = target else {
        return Ok(None);
    };
    let topic = group.trim_start();
    if !topic.starts_with("channel:") && !topic.starts_with("channel/") {
        return Ok(None);
    }
    let channel = ChannelTopic::parse(topic).ok_or(ScopedChannelError::InvalidTopic)?;
    if channel.app_id != app_id {
        return Err(ScopedChannelError::OtherApplication);
    }
    Ok(Some(channel))
}

/// Returns the original policy resource for sending to the target type.
pub fn send_permission(target: &MessageTarget) -> &'static str {
    match target {
        MessageTarget::User(_) => "message:send:user",
        MessageTarget::Role(_) => "message:send:role",
        MessageTarget::Group(_) => "message:send:group",
        MessageTarget::Broadcast => "message:send:broadcast",
    }
}

/// Returns the original policy resource for receiving a message type.
pub fn receive_permission(message_type: &MessageType) -> String {
    format!("message:receive:{message_type:?}").to_lowercase()
}

/// Reads the account, membership and subscription facts used by the shared rules.
#[async_trait]
pub trait MessageAuthorizationHost: Send + Sync {
    /// Resolves a mapped, active and undeleted protocol account's tenant.
    async fn active_account_tenant(&self, user_id: i64) -> Option<Uuid>;

    /// Checks membership with both identifiers of the verified channel.
    async fn is_channel_member(&self, channel: ChannelTopic, user_id: i64) -> bool;

    /// Checks channel membership for the historical unscoped route.
    async fn is_legacy_channel_member(&self, channel_id: i64, user_id: i64) -> bool;

    /// Checks membership in a compatibility chat.
    async fn is_chat_member(&self, chat_id: i64, user_id: i64) -> bool;

    /// Checks the protocol account's subscription to an IM topic.
    fn is_subscribed_to_topic(&self, user_id: i64, topic: &str) -> bool;
}

/// Authorizes the target using the caller's application, when one is available.
pub async fn can_send_in_domain(
    host: &dyn MessageAuthorizationHost,
    sender_id: i64,
    target: &MessageTarget,
    app_id: Option<i64>,
) -> bool {
    if let Some(app_id) = app_id {
        match scoped_channel_target(app_id, target) {
            Ok(Some(channel)) => {
                let allowed = host.is_channel_member(channel, sender_id).await;
                tracing::debug!(
                    app_id,
                    channel_id = channel.channel_id,
                    sender_id,
                    allowed,
                    "checked channel send permission"
                );
                return allowed;
            }
            Ok(None) => {}
            Err(_) => return false,
        }
    }

    let Some(sender_tenant) = host.active_account_tenant(sender_id).await else {
        return false;
    };
    match target {
        MessageTarget::User(target_id) => {
            host.active_account_tenant(*target_id).await == Some(sender_tenant)
        }
        MessageTarget::Group(group) => {
            if ChannelTopic::parse(group).is_some() {
                return false;
            }
            if let Some(channel_id) = legacy_channel_id(group) {
                return host.is_legacy_channel_member(channel_id, sender_id).await;
            }
            if let Some(chat_id) = legacy_group_id(group, "chat:", "chat/") {
                return host.is_chat_member(chat_id, sender_id).await;
            }
            host.is_subscribed_to_topic(sender_id, group)
        }
        MessageTarget::Role(role) => {
            let role = role.trim();
            !role.is_empty()
                && (host.is_subscribed_to_topic(sender_id, role)
                    || host.is_subscribed_to_topic(sender_id, &format!("role:{role}"))
                    || host.is_subscribed_to_topic(sender_id, "admin")
                    || host.is_subscribed_to_topic(sender_id, "role:admin"))
        }
        MessageTarget::Broadcast => can_broadcast(host, sender_id),
    }
}

/// Authorizes a message type for an active recipient.
pub async fn can_receive_in_domain(
    host: &dyn MessageAuthorizationHost,
    user_id: i64,
    message_type: &MessageType,
) -> bool {
    if host.active_account_tenant(user_id).await.is_none() {
        return false;
    }
    match message_type {
        MessageType::Notification | MessageType::Alert | MessageType::StatusUpdate => true,
        MessageType::Command => can_broadcast(host, user_id),
    }
}

/// Checks the historical administrator and publisher topic aliases.
fn can_broadcast(host: &dyn MessageAuthorizationHost, user_id: i64) -> bool {
    [
        "admin",
        "role:admin",
        "broadcast:publisher",
        "role:broadcast:publisher",
    ]
    .iter()
    .any(|topic| host.is_subscribed_to_topic(user_id, topic))
}

/// Parses a historical channel ID for the unscoped route and its queue metrics.
pub(super) fn legacy_channel_id(group: &str) -> Option<i64> {
    legacy_group_id(group, "channel:", "channel/")
}

/// Parses and trims a numeric identifier from either historical separator.
fn legacy_group_id(group: &str, colon: &str, slash: &str) -> Option<i64> {
    let group = group.trim();
    group
        .strip_prefix(colon)
        .or_else(|| group.strip_prefix(slash))?
        .trim()
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Debug, PartialEq, Eq)]
    enum MembershipQuery {
        ScopedChannel(ChannelTopic, i64),
        LegacyChannel(i64, i64),
        Chat(i64, i64),
    }

    #[derive(Default)]
    struct LocalDirectory(Mutex<Vec<MembershipQuery>>);

    #[async_trait]
    impl MessageAuthorizationHost for LocalDirectory {
        async fn active_account_tenant(&self, user_id: i64) -> Option<Uuid> {
            match user_id {
                1 | 2 => Some(Uuid::from_u128(1)),
                3 => Some(Uuid::from_u128(2)),
                _ => None,
            }
        }

        async fn is_channel_member(&self, channel: ChannelTopic, user_id: i64) -> bool {
            self.0
                .lock()
                .unwrap()
                .push(MembershipQuery::ScopedChannel(channel, user_id));
            ChannelTopic::new(7, 12) == Some(channel) && user_id == 1
        }

        async fn is_legacy_channel_member(&self, channel_id: i64, user_id: i64) -> bool {
            self.0
                .lock()
                .unwrap()
                .push(MembershipQuery::LegacyChannel(channel_id, user_id));
            channel_id == 12 && user_id == 1
        }

        async fn is_chat_member(&self, chat_id: i64, user_id: i64) -> bool {
            self.0
                .lock()
                .unwrap()
                .push(MembershipQuery::Chat(chat_id, user_id));
            chat_id == 20 && user_id == 1
        }

        fn is_subscribed_to_topic(&self, user_id: i64, topic: &str) -> bool {
            matches!(
                (user_id, topic),
                (1, "team-notices" | "role:support") | (2, "broadcast:publisher")
            )
        }
    }

    /// A scoped channel reads exactly the canonical app partition.
    #[tokio::test]
    async fn scoped_channel_permission_uses_only_the_verified_membership() {
        let directory = LocalDirectory::default();
        let channel = MessageTarget::Group("channel:7:12".into());
        let legacy = MessageTarget::Group("channel/12".into());
        assert!(can_send_in_domain(&directory, 1, &channel, Some(7)).await);
        assert!(!can_send_in_domain(&directory, 2, &channel, Some(7)).await);
        assert!(!can_send_in_domain(&directory, 1, &channel, Some(8)).await);
        assert!(!can_send_in_domain(&directory, 1, &channel, None).await);
        assert!(!can_send_in_domain(&directory, 1, &legacy, Some(7)).await);
        assert!(can_send_in_domain(&directory, 1, &legacy, None).await);
        assert_eq!(
            std::mem::take(&mut *directory.0.lock().unwrap()),
            vec![
                MembershipQuery::ScopedChannel(ChannelTopic::new(7, 12).unwrap(), 1),
                MembershipQuery::ScopedChannel(ChannelTopic::new(7, 12).unwrap(), 2),
                MembershipQuery::LegacyChannel(12, 1),
            ]
        );
    }

    /// Reuses the platform's account and topic decisions through an isolated host.
    #[tokio::test]
    async fn legacy_target_and_recipient_rules_share_the_host_facts() {
        let directory = LocalDirectory::default();
        for (sender, target, expected) in [
            (1, MessageTarget::User(2), true),
            (1, MessageTarget::User(3), false),
            (1, MessageTarget::User(4), false),
            (4, MessageTarget::User(2), false),
            (1, MessageTarget::Group("chat/20".into()), true),
            (1, MessageTarget::Group("team-notices".into()), true),
            (1, MessageTarget::Role(" support ".into()), true),
            (1, MessageTarget::Role(" ".into()), false),
            (1, MessageTarget::Broadcast, false),
            (2, MessageTarget::Broadcast, true),
        ] {
            assert_eq!(
                can_send_in_domain(&directory, sender, &target, None).await,
                expected,
                "target {target:?} for sender {sender}"
            );
        }
        assert_eq!(*directory.0.lock().unwrap(), [MembershipQuery::Chat(20, 1)]);
        assert!(can_receive_in_domain(&directory, 1, &MessageType::Notification).await);
        assert!(!can_receive_in_domain(&directory, 4, &MessageType::Alert).await);
        assert!(!can_receive_in_domain(&directory, 1, &MessageType::Command).await);
        assert!(can_receive_in_domain(&directory, 2, &MessageType::Command).await);
    }
}
