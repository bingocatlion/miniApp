//! Local connection directory for compatible Actix message delivery.

use super::models::{Message, MessageTarget, MessageType, ADMIN_DISCONNECT_COMMAND};
use actix::Recipient;
use dashmap::DashMap;
use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Debug)]
pub enum MessageDeliveryError {
    UserNotConnected,
    SendFailed(String),
}

impl std::fmt::Display for MessageDeliveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self)
    }
}

impl std::error::Error for MessageDeliveryError {}

#[derive(Default)]
pub struct ConnectionMetrics {
    pub active_connections: usize,
}

/// Runtime role for a websocket/RPC connection.
///
/// Business push paths must only deliver to `Normal`; `Pending` and
/// `FileTransferOnly` are isolated from updates/topic/system broadcasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionRole {
    Pending,
    Normal,
    FileTransferOnly,
}

impl ConnectionRole {
    /// Returns true when this connection may receive business updates/pushes.
    pub fn accepts_updates(self) -> bool {
        matches!(self, Self::Normal)
    }

    /// Returns true when this connection is restricted to file-transfer RPC.
    pub fn is_file_transfer_only(self) -> bool {
        matches!(self, Self::FileTransferOnly)
    }
}

impl From<im_protocol::server::ConnectionRole> for ConnectionRole {
    fn from(role: im_protocol::server::ConnectionRole) -> Self {
        match role {
            im_protocol::server::ConnectionRole::Pending => Self::Pending,
            im_protocol::server::ConnectionRole::Normal => Self::Normal,
            im_protocol::server::ConnectionRole::FileTransferOnly => Self::FileTransferOnly,
        }
    }
}

impl From<ConnectionRole> for im_protocol::server::ConnectionRole {
    fn from(role: ConnectionRole) -> Self {
        match role {
            ConnectionRole::Pending => Self::Pending,
            ConnectionRole::Normal => Self::Normal,
            ConnectionRole::FileTransferOnly => Self::FileTransferOnly,
        }
    }
}

pub struct Connection {
    pub connection_id: String,
    pub device_id: i64,
    /// Tenant-local application domain, assigned only after server verification.
    pub app_id: Option<i64>,
    /// Server-issued authorization session used for exact cluster invalidation.
    pub auth_session_id: Option<Uuid>,
    pub node_id: Option<String>,
    pub role: ConnectionRole,
    pub recipient: Recipient<Message>,
}

/// Copyable connection metadata used by local and cluster routing audits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionMetadata {
    pub connection_id: String,
    pub device_id: i64,
    pub user_id: i64,
    pub app_id: Option<i64>,
    pub auth_session_id: Option<Uuid>,
    pub node_id: Option<String>,
    pub role: ConnectionRole,
}

impl Connection {
    /// Returns the trusted app for normal online delivery.
    fn online_app(&self) -> Option<i64> {
        if !self.role.accepts_updates()
            || self.auth_session_id.is_none_or(|session| session.is_nil())
        {
            return None;
        }
        self.app_id.filter(|app_id| *app_id > 0)
    }

    /// Creates a normal business connection for legacy call sites.
    ///
    /// New websocket/RPC paths should prefer `new_with_metadata` so
    /// `connection_id`, `device_id`, and role are explicit.
    pub fn new(recipient: Recipient<Message>) -> Self {
        Self::new_with_metadata(
            Uuid::new_v4().to_string(),
            0,
            ConnectionRole::Normal,
            recipient,
        )
    }

    /// Creates a connection entry with explicit isolation metadata.
    pub fn new_with_metadata(
        connection_id: impl Into<String>,
        device_id: i64,
        role: ConnectionRole,
        recipient: Recipient<Message>,
    ) -> Self {
        Self::new_with_node_metadata(
            connection_id,
            device_id,
            local_connection_node_id(),
            role,
            recipient,
        )
    }

    /// Creates a connection entry with explicit node and isolation metadata.
    pub fn new_with_node_metadata(
        connection_id: impl Into<String>,
        device_id: i64,
        node_id: Option<String>,
        role: ConnectionRole,
        recipient: Recipient<Message>,
    ) -> Self {
        Self {
            connection_id: connection_id.into(),
            device_id,
            app_id: None,
            auth_session_id: None,
            node_id,
            role,
            recipient,
        }
    }

    /// Attaches server-verified authorization metadata to a newly authenticated
    /// connection. Client control payload values must not populate these fields.
    pub fn with_authorization_session(mut self, app_id: i64, auth_session_id: Uuid) -> Self {
        self.app_id = (app_id > 0).then_some(app_id);
        self.auth_session_id = (!auth_session_id.is_nil()).then_some(auth_session_id);
        self
    }

    pub async fn send_message(&self, message: &Message) -> Result<(), String> {
        self.recipient.do_send(message.clone());
        Ok(())
    }

    pub fn mark_as_failed(&self) {
        // Logic to mark as failed
    }
}

fn local_connection_node_id() -> Option<String> {
    im_protocol::server::configured_cluster_node_label().or_else(|| Some("local".to_string()))
}

/// Host metrics recorded by local registration and message delivery.
pub trait ConnectionMetricsSink: Send + Sync {
    /// Adjusts the active connection count by the number of registrations or removals.
    fn connection_delta(&self, delta: isize);
    /// Counts a delivery attempt.
    fn message_sent(&self);
    /// Counts a message accepted for delivery.
    fn message_delivered(&self);
    /// Counts a failed delivery attempt.
    fn delivery_error(&self);
}

impl ConnectionMetricsSink for () {
    fn connection_delta(&self, _delta: isize) {}
    fn message_sent(&self) {}
    fn message_delivered(&self) {}
    fn delivery_error(&self) {}
}

/// Tracks local connections, protocol identities and topic subscriptions.
pub struct ConnectionManager<M: ConnectionMetricsSink = ()> {
    // 用户ID到连接列表的映射（支持多设备登录）
    user_connections: Arc<DashMap<i64, Vec<Connection>>>,
    // 主题到用户列表的映射（用于群组消息）
    topic_subscriptions: Arc<DashMap<String, HashSet<i64>>>,
    // 用户到主题列表的映射（用于快速清理）
    user_topics: Arc<DashMap<i64, HashSet<String>>>,
    // 业务用户 ID 与协议用户 ID 的兼容映射。未显式映射时回退到统一 ID。
    user_protocol_ids: Arc<DashMap<i64, i64>>,
    protocol_user_ids: Arc<DashMap<i64, i64>>,
    // 活跃连接统计
    connection_metrics: Arc<Mutex<ConnectionMetrics>>,
    system_metrics: Option<Arc<M>>,
}

pub trait UserIdLike {
    fn to_i64(&self) -> i64;

    fn fallback_protocol_id(&self) -> Option<i64> {
        None
    }
}

impl UserIdLike for i64 {
    fn to_i64(&self) -> i64 {
        *self
    }

    fn fallback_protocol_id(&self) -> Option<i64> {
        Some(*self)
    }
}

impl UserIdLike for &i64 {
    fn to_i64(&self) -> i64 {
        **self
    }

    fn fallback_protocol_id(&self) -> Option<i64> {
        Some(**self)
    }
}

impl UserIdLike for Uuid {
    fn to_i64(&self) -> i64 {
        uuid_to_i64(self)
    }
}

impl UserIdLike for &Uuid {
    fn to_i64(&self) -> i64 {
        uuid_to_i64(self)
    }
}

fn uuid_to_i64(value: &Uuid) -> i64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in value.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    (hash & 0x7fff_ffff_ffff_ffff) as i64
}

impl<M: ConnectionMetricsSink> Default for ConnectionManager<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: ConnectionMetricsSink> ConnectionManager<M> {
    /// Creates an empty directory without a metrics sink.
    pub fn new() -> Self {
        Self {
            user_connections: Arc::new(DashMap::new()),
            topic_subscriptions: Arc::new(DashMap::new()),
            user_topics: Arc::new(DashMap::new()),
            user_protocol_ids: Arc::new(DashMap::new()),
            protocol_user_ids: Arc::new(DashMap::new()),
            connection_metrics: Arc::new(Mutex::new(ConnectionMetrics::default())),
            system_metrics: None,
        }
    }

    /// Creates an empty directory that reports to the supplied host metrics.
    pub fn new_with_metrics(system_metrics: Arc<M>) -> Self {
        let mut manager = Self::new();
        manager.system_metrics = Some(system_metrics);
        manager
    }

    /// Returns the host metrics instance shared with this directory.
    pub fn system_metrics(&self) -> Option<Arc<M>> {
        self.system_metrics.clone()
    }

    pub fn get_protocol_user_id<T: UserIdLike + ?Sized>(&self, user_id: &T) -> Option<i64> {
        let fallback = user_id.fallback_protocol_id();
        let user_id = user_id.to_i64();
        self.user_protocol_ids
            .get(&user_id)
            .map(|entry| *entry)
            .or(fallback)
    }

    pub fn get_explicit_protocol_user_id<T: UserIdLike + ?Sized>(
        &self,
        user_id: &T,
    ) -> Option<i64> {
        let user_id = user_id.to_i64();
        self.user_protocol_ids.get(&user_id).map(|entry| *entry)
    }

    pub fn set_protocol_user_id<T: UserIdLike>(&self, user_id: T, protocol_user_id: i64) {
        let user_id = user_id.to_i64();
        self.user_protocol_ids.insert(user_id, protocol_user_id);
        self.protocol_user_ids.insert(protocol_user_id, user_id);
    }

    pub fn remove_protocol_user_id<T: UserIdLike>(&self, user_id: T) {
        let user_id = user_id.to_i64();
        if let Some((_, protocol_user_id)) = self.user_protocol_ids.remove(&user_id) {
            self.protocol_user_ids.remove(&protocol_user_id);
        }
    }

    pub fn remove_user_id_by_protocol_id(&self, protocol_user_id: i64) {
        if let Some((_, user_id)) = self.protocol_user_ids.remove(&protocol_user_id) {
            self.user_protocol_ids.remove(&user_id);
        }
    }

    pub fn get_user_id_by_protocol_id(&self, protocol_user_id: i64) -> Option<i64> {
        self.protocol_user_ids
            .get(&protocol_user_id)
            .map(|entry| *entry)
    }

    // 注册新连接
    pub fn register_connection<T: UserIdLike>(&self, user_id: T, connection: Connection) {
        self.register_connection_entry(user_id, connection);
    }

    /// Registers a connection with explicit metadata.
    pub fn register_connection_entry<T: UserIdLike>(&self, user_id: T, connection: Connection) {
        let user_id = user_id.to_i64();
        self.user_connections
            .entry(user_id)
            .or_default()
            .push(connection);

        self.hydrate_user_topics(user_id);

        self.update_metrics_delta(1);
    }

    /// Marks a specific connection role without affecting sibling connections.
    pub fn mark_connection_role(&self, connection_id: &str, role: ConnectionRole) -> bool {
        for mut entry in self.user_connections.iter_mut() {
            if let Some(connection) = entry
                .value_mut()
                .iter_mut()
                .find(|connection| connection.connection_id == connection_id)
            {
                if connection.role.is_file_transfer_only()
                    && role != ConnectionRole::FileTransferOnly
                {
                    return false;
                }
                connection.role = role;
                return true;
            }
        }
        false
    }

    /// Returns the role of a connection by id.
    pub fn connection_role(&self, connection_id: &str) -> Option<ConnectionRole> {
        self.user_connections.iter().find_map(|entry| {
            entry
                .value()
                .iter()
                .find(|connection| connection.connection_id == connection_id)
                .map(|connection| connection.role)
        })
    }

    /// Returns a copy of connection metadata for local/cluster routing audits.
    pub fn connection_metadata(&self, connection_id: &str) -> Option<ConnectionMetadata> {
        self.user_connections.iter().find_map(|entry| {
            let user_id = *entry.key();
            entry
                .value()
                .iter()
                .find(|connection| connection.connection_id == connection_id)
                .map(|connection| ConnectionMetadata {
                    connection_id: connection.connection_id.clone(),
                    device_id: connection.device_id,
                    user_id,
                    app_id: connection.app_id,
                    auth_session_id: connection.auth_session_id,
                    node_id: connection.node_id.clone(),
                    role: connection.role,
                })
        })
    }

    /// Lists all registered connection IDs for the user, regardless of role.
    pub fn connection_ids_for_user<T: UserIdLike>(&self, user_id: T) -> Vec<String> {
        self.user_connections
            .get(&user_id.to_i64())
            .map(|connections| {
                connections
                    .iter()
                    .map(|connection| connection.connection_id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn unregister_connection<T: UserIdLike>(&self, user_id: T) -> usize {
        let user_id = user_id.to_i64();
        let connection_ids = self
            .user_connections
            .get(&user_id)
            .map(|connections| {
                connections
                    .iter()
                    .map(|connection| connection.connection_id.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let mut removed_connections = 0;
        for connection_id in connection_ids {
            removed_connections += self.unregister_connection_by_id(&connection_id);
        }

        removed_connections
    }

    /// Unregisters exactly one connection by its stable connection id.
    pub fn unregister_connection_by_id(&self, connection_id: &str) -> usize {
        let mut removed_user_id = None;
        let mut removed_count = 0;

        for mut entry in self.user_connections.iter_mut() {
            let user_id = *entry.key();
            let before = entry.value().len();
            entry
                .value_mut()
                .retain(|connection| connection.connection_id != connection_id);
            let removed = before.saturating_sub(entry.value().len());
            if removed > 0 {
                removed_user_id = Some(user_id);
                removed_count = removed;
                break;
            }
        }

        if let Some(user_id) = removed_user_id {
            let should_remove_user = self
                .user_connections
                .get(&user_id)
                .map(|connections| connections.is_empty())
                .unwrap_or(false);
            if should_remove_user {
                self.user_connections.remove(&user_id);
            }
            if should_remove_user || !self.user_has_normal_connection(user_id) {
                self.remove_user_from_all_topics(user_id);
            }
            self.update_metrics_delta(-(removed_count as isize));
        }

        removed_count
    }

    pub fn unregister_connection_for_user_by_id<T: UserIdLike>(
        &self,
        user_id: T,
        connection_id: &str,
    ) -> usize {
        let user_id = user_id.to_i64();
        let mut removed_count = 0;
        if let Some(mut connections) = self.user_connections.get_mut(&user_id) {
            let before = connections.len();
            connections.retain(|connection| connection.connection_id != connection_id);
            removed_count = before.saturating_sub(connections.len());
        }

        if removed_count == 0 {
            return 0;
        }

        let should_remove_user = self
            .user_connections
            .get(&user_id)
            .map(|connections| connections.is_empty())
            .unwrap_or(false);
        if should_remove_user {
            self.user_connections.remove(&user_id);
        }
        if should_remove_user || !self.user_has_normal_connection(user_id) {
            self.remove_user_from_all_topics(user_id);
        }

        self.update_metrics_delta(-(removed_count as isize));
        removed_count
    }

    /// Sends an administrative disconnect command to all user connections.
    ///
    /// This is an operator/account-lifecycle action and intentionally reaches
    /// every connection role before unregistering each connection precisely.
    pub fn disconnect_user_connections<T: UserIdLike>(&self, user_id: T) -> usize {
        let user_id = user_id.to_i64();
        if let Some(connections) = self.user_connections.get(&user_id) {
            let disconnect_message = Message {
                id: Uuid::new_v4(),
                message_type: MessageType::Command,
                sender: None,
                target: MessageTarget::User(user_id),
                content: ADMIN_DISCONNECT_COMMAND.to_string(),
                timestamp: chrono::Utc::now(),
                required_permissions: Vec::new(),
            };
            for connection in connections.iter() {
                connection.recipient.do_send(disconnect_message.clone());
            }
        }
        self.unregister_connection(user_id)
    }

    /// Sends a logout disconnect command to one local connection and removes only that entry.
    ///
    /// A user can have multiple active devices, so a self-service logout must not use
    /// `disconnect_user_connections`: that API intentionally disconnects every device.
    pub fn disconnect_connection_by_id(&self, connection_id: &str) -> usize {
        let connection = self.user_connections.iter().find_map(|entry| {
            let user_id = *entry.key();
            entry
                .value()
                .iter()
                .find(|connection| connection.connection_id == connection_id)
                .map(|connection| (user_id, connection.recipient.clone()))
        });

        if let Some((user_id, recipient)) = connection {
            recipient.do_send(Message {
                id: Uuid::new_v4(),
                message_type: MessageType::Command,
                sender: None,
                target: MessageTarget::User(user_id),
                content: ADMIN_DISCONNECT_COMMAND.to_string(),
                timestamp: chrono::Utc::now(),
                required_permissions: Vec::new(),
            });
        }

        self.unregister_connection_by_id(connection_id)
    }

    /// Disconnect only local connections bound to one verified authorization
    /// session. A user can legitimately have sibling connections on one device.
    pub fn disconnect_authorization_session(
        &self,
        app_id: i64,
        user_id: i64,
        auth_session_id: Uuid,
    ) -> usize {
        if app_id <= 0 || user_id <= 0 || auth_session_id.is_nil() {
            return 0;
        }
        let connection_ids = self
            .user_connections
            .get(&user_id)
            .map(|connections| {
                connections
                    .iter()
                    .filter(|connection| {
                        connection.app_id == Some(app_id)
                            && connection.auth_session_id == Some(auth_session_id)
                    })
                    .map(|connection| connection.connection_id.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        // `disconnect_connection_by_id` sends to an Actix recipient, whose
        // stop callback can unregister the entry before this synchronous call
        // reaches its explicit unregister step. Return the exact matched scope
        // count so cluster dispatch metrics do not depend on that race.
        for connection_id in &connection_ids {
            self.disconnect_connection_by_id(connection_id);
        }
        connection_ids.len()
    }

    fn update_metrics_delta(&self, delta: isize) {
        if let Ok(mut metrics) = self.connection_metrics.lock() {
            if delta >= 0 {
                metrics.active_connections =
                    metrics.active_connections.saturating_add(delta as usize);
            } else {
                metrics.active_connections =
                    metrics.active_connections.saturating_sub((-delta) as usize);
            }
        }

        if let Some(system_metrics) = &self.system_metrics {
            system_metrics.connection_delta(delta);
        }
    }

    fn user_has_normal_connection(&self, user_id: i64) -> bool {
        self.user_connections
            .get(&user_id)
            .map(|connections| {
                connections
                    .iter()
                    .any(|connection| connection.role.accepts_updates())
            })
            .unwrap_or(false)
    }

    // 向特定用户发送消息
    pub async fn send_to_user(
        &self,
        user_id: i64,
        message: Message,
    ) -> Result<(), MessageDeliveryError> {
        if let Some(connections) = self.user_connections.get(&user_id) {
            let mut attempted = 0usize;
            for connection in connections
                .iter()
                .filter(|connection| connection.role.accepts_updates())
            {
                attempted += 1;
                if let Some(metrics) = &self.system_metrics {
                    metrics.message_sent();
                }
                if let Err(e) = connection.send_message(&message).await {
                    log::warn!("向用户 {} 发送消息失败: {}", user_id, e);
                    // 标记连接为失效，后续清理
                    connection.mark_as_failed();
                    if let Some(metrics) = &self.system_metrics {
                        metrics.delivery_error();
                    }
                } else if let Some(metrics) = &self.system_metrics {
                    metrics.message_delivered();
                }
            }
            if attempted == 0 {
                return Err(MessageDeliveryError::UserNotConnected);
            }
            Ok(())
        } else {
            Err(MessageDeliveryError::UserNotConnected)
        }
    }

    /// 向协议层用户ID发送消息（优先使用 protocol_user_id 作为业务标识）
    pub async fn send_to_protocol_user(
        &self,
        protocol_user_id: i64,
        message: Message,
    ) -> Result<(), MessageDeliveryError> {
        self.send_to_user(protocol_user_id, message).await
    }

    /// 同步推送消息到指定用户（fire-and-forget，不等待投递结果）。
    ///
    /// 使用 actix `Recipient::do_send` 非阻塞发送，适用于事件消费者线程。
    pub fn send_to_user_sync(
        &self,
        user_id: i64,
        message: Message,
    ) -> Result<(), MessageDeliveryError> {
        if let Some(connections) = self.user_connections.get(&user_id) {
            let mut attempted = 0usize;
            for connection in connections
                .iter()
                .filter(|connection| connection.role.accepts_updates())
            {
                attempted += 1;
                if let Some(metrics) = &self.system_metrics {
                    metrics.message_sent();
                }
                connection.recipient.do_send(message.clone());
                if let Some(metrics) = &self.system_metrics {
                    metrics.message_delivered();
                }
            }
            if attempted == 0 {
                return Err(MessageDeliveryError::UserNotConnected);
            }
            Ok(())
        } else {
            Err(MessageDeliveryError::UserNotConnected)
        }
    }

    /// 同步向协议层用户ID发送消息（fire-and-forget）
    pub fn send_to_protocol_user_sync(
        &self,
        protocol_user_id: i64,
        message: Message,
    ) -> Result<(), MessageDeliveryError> {
        self.send_to_user_sync(protocol_user_id, message)
    }

    // 向主题订阅者广播消息
    pub async fn broadcast_to_topic(&self, topic: &str, message: Message) {
        if let Some(subscribers) = self.topic_subscriptions.get(topic) {
            for user_id in subscribers.iter() {
                let _ = self.send_to_user(*user_id, message.clone()).await;
            }
        }
    }

    pub fn get_topic_subscribers(&self, topic: &str) -> Vec<i64> {
        self.topic_subscriptions
            .get(topic)
            .map(|subscribers| subscribers.iter().copied().collect())
            .unwrap_or_default()
    }

    pub fn unsubscribe_user_from_topic<T: UserIdLike>(&self, user_id: T, topic: &str) {
        let user_id = user_id.to_i64();
        let remove_user_topics = if let Some(mut topics) = self.user_topics.get_mut(&user_id) {
            topics.remove(topic);
            topics.is_empty()
        } else {
            false
        };
        if remove_user_topics {
            self.user_topics.remove(&user_id);
        }

        let remove_topic_subscribers =
            if let Some(mut subscribers) = self.topic_subscriptions.get_mut(topic) {
                subscribers.remove(&user_id);
                subscribers.is_empty()
            } else {
                false
            };
        if remove_topic_subscribers {
            self.topic_subscriptions.remove(topic);
        }

        self.persist_user_topics(user_id);
    }

    fn remove_user_from_all_topics(&self, user_id: i64) {
        let topics = self
            .user_topics
            .remove(&user_id)
            .map(|(_, topics)| topics)
            .unwrap_or_default();

        for topic in topics {
            let remove_topic =
                if let Some(mut subscribers) = self.topic_subscriptions.get_mut(&topic) {
                    subscribers.remove(&user_id);
                    subscribers.is_empty()
                } else {
                    false
                };
            if remove_topic {
                self.topic_subscriptions.remove(&topic);
            }
        }
    }

    fn hydrate_user_topics(&self, _user_id: i64) {}

    fn subscribe_user_to_topic_internal(&self, user_id: i64, topic: &str, persist: bool) {
        let mut topics = self.user_topics.entry(user_id).or_default();
        topics.insert(topic.to_string());

        let mut subscribers = self
            .topic_subscriptions
            .entry(topic.to_string())
            .or_default();
        subscribers.insert(user_id);

        if persist {
            self.persist_user_topics(user_id);
        }
    }

    fn persist_user_topics(&self, _user_id: i64) {}

    pub fn subscribe_user_to_topic<T: UserIdLike>(&self, user_id: T, topic: &str) {
        let user_id = user_id.to_i64();
        self.subscribe_user_to_topic_internal(user_id, topic, true);
    }

    pub async fn broadcast_to_role(&self, role: &str, message: Message) {
        let plain_topic = role.to_string();
        let prefixed_topic = format!("role:{}", role);

        let mut user_ids = BTreeSet::new();
        for user_id in self.get_topic_subscribers(&plain_topic) {
            user_ids.insert(user_id);
        }
        for user_id in self.get_topic_subscribers(&prefixed_topic) {
            user_ids.insert(user_id);
        }

        for user_id in user_ids {
            let _ = self.send_to_user(user_id, message.clone()).await;
        }
    }

    pub async fn broadcast_to_all(&self, message: Message) {
        let user_ids: Vec<i64> = self
            .user_connections
            .iter()
            .map(|entry| *entry.key())
            .collect();

        for user_id in user_ids {
            let _ = self.send_to_user(user_id, message.clone()).await;
        }
    }

    // Get total connection count
    pub async fn get_connection_count(&self) -> usize {
        self.user_connections
            .iter()
            .map(|entry| entry.value().len())
            .sum()
    }

    pub fn get_connected_user_ids(&self) -> Vec<i64> {
        self.user_connections
            .iter()
            .filter_map(|entry| {
                if entry
                    .value()
                    .iter()
                    .any(|connection| connection.role.accepts_updates())
                {
                    Some(*entry.key())
                } else {
                    None
                }
            })
            .collect()
    }

    /// Returns users with at least one authenticated normal connection in one app domain.
    pub fn get_connected_user_ids_for_app(&self, app_id: i64) -> Vec<i64> {
        if app_id <= 0 {
            return Vec::new();
        }
        self.user_connections
            .iter()
            .filter_map(|entry| {
                entry
                    .value()
                    .iter()
                    .any(|connection| connection.online_app() == Some(app_id))
                    .then_some(*entry.key())
            })
            .collect()
    }

    /// Returns every app with an authenticated business connection on this node.
    pub fn connected_app_ids(&self) -> BTreeSet<i64> {
        let mut apps = BTreeSet::new();
        for entry in self.user_connections.iter() {
            apps.extend(entry.value().iter().filter_map(Connection::online_app));
        }
        apps
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix::{Actor, Context, Handler};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct RecordingActor {
        count: Arc<AtomicUsize>,
    }

    impl Actor for RecordingActor {
        type Context = Context<Self>;
    }

    impl Handler<Message> for RecordingActor {
        type Result = ();

        fn handle(&mut self, _msg: Message, _ctx: &mut Self::Context) {
            self.count.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn test_message(user_id: i64) -> Message {
        Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: Some(1),
            target: MessageTarget::User(user_id),
            content: "test".to_string(),
            timestamp: chrono::Utc::now(),
            required_permissions: Vec::new(),
        }
    }

    fn test_connection(
        connection_id: &str,
        device_id: i64,
        role: ConnectionRole,
    ) -> (Connection, Arc<AtomicUsize>) {
        let count = Arc::new(AtomicUsize::new(0));
        let recipient = RecordingActor {
            count: Arc::clone(&count),
        }
        .start()
        .recipient();
        (
            Connection::new_with_metadata(connection_id, device_id, role, recipient),
            count,
        )
    }

    #[test]
    fn connection_role_converts_to_and_from_im_protocol_without_drift() {
        let mappings = [
            (
                im_protocol::server::ConnectionRole::Pending,
                ConnectionRole::Pending,
            ),
            (
                im_protocol::server::ConnectionRole::Normal,
                ConnectionRole::Normal,
            ),
            (
                im_protocol::server::ConnectionRole::FileTransferOnly,
                ConnectionRole::FileTransferOnly,
            ),
        ];

        for (protocol_role, backend_role) in mappings {
            assert_eq!(ConnectionRole::from(protocol_role), backend_role);
            assert_eq!(
                im_protocol::server::ConnectionRole::from(backend_role),
                protocol_role
            );
            assert_eq!(
                protocol_role.accepts_updates(),
                backend_role.accepts_updates()
            );
            assert_eq!(
                protocol_role.is_file_transfer_only(),
                backend_role.is_file_transfer_only()
            );
        }
    }

    #[actix::test]
    async fn send_to_user_skips_file_transfer_and_pending_connections() {
        let manager = ConnectionManager::<()>::new();
        let (normal, normal_count) = test_connection("normal-1", 10, ConnectionRole::Normal);
        let (file, file_count) = test_connection("file-1", 10, ConnectionRole::FileTransferOnly);
        let (pending, pending_count) = test_connection("pending-1", 10, ConnectionRole::Pending);

        manager.register_connection_entry(42, normal);
        manager.register_connection_entry(42, file);
        manager.register_connection_entry(42, pending);

        manager
            .send_to_user(42, test_message(42))
            .await
            .expect("normal connection should receive business push");
        tokio::task::yield_now().await;

        assert_eq!(normal_count.load(Ordering::SeqCst), 1);
        assert_eq!(file_count.load(Ordering::SeqCst), 0);
        assert_eq!(pending_count.load(Ordering::SeqCst), 0);
    }

    #[actix::test]
    async fn send_to_user_returns_not_connected_when_only_isolated_connections_exist() {
        let manager = ConnectionManager::<()>::new();
        let (file, _file_count) = test_connection("file-1", 10, ConnectionRole::FileTransferOnly);
        let (pending, _pending_count) = test_connection("pending-1", 10, ConnectionRole::Pending);

        manager.register_connection_entry(42, file);
        manager.register_connection_entry(42, pending);

        let result = manager.send_to_user(42, test_message(42)).await;

        assert!(matches!(
            result,
            Err(MessageDeliveryError::UserNotConnected)
        ));
    }

    #[actix::test]
    async fn send_to_user_sync_skips_file_transfer_and_pending_connections() {
        let manager = ConnectionManager::<()>::new();
        let (normal, normal_count) = test_connection("normal-1", 10, ConnectionRole::Normal);
        let (file, file_count) = test_connection("file-1", 10, ConnectionRole::FileTransferOnly);
        let (pending, pending_count) = test_connection("pending-1", 10, ConnectionRole::Pending);

        manager.register_connection_entry(42, normal);
        manager.register_connection_entry(42, file);
        manager.register_connection_entry(42, pending);

        manager
            .send_to_user_sync(42, test_message(42))
            .expect("normal connection should receive sync business push");
        tokio::task::yield_now().await;

        assert_eq!(normal_count.load(Ordering::SeqCst), 1);
        assert_eq!(file_count.load(Ordering::SeqCst), 0);
        assert_eq!(pending_count.load(Ordering::SeqCst), 0);
    }

    #[actix::test]
    async fn broadcast_to_topic_skips_file_transfer_connections() {
        let manager = ConnectionManager::<()>::new();
        let (normal, normal_count) = test_connection("normal-1", 10, ConnectionRole::Normal);
        let (file, file_count) = test_connection("file-1", 10, ConnectionRole::FileTransferOnly);

        manager.register_connection_entry(42, normal);
        manager.register_connection_entry(42, file);
        manager.subscribe_user_to_topic(42, "room:1");

        manager.broadcast_to_topic("room:1", test_message(42)).await;
        tokio::task::yield_now().await;

        assert_eq!(normal_count.load(Ordering::SeqCst), 1);
        assert_eq!(file_count.load(Ordering::SeqCst), 0);
    }

    #[actix::test]
    async fn broadcast_to_role_skips_file_transfer_and_pending_connections() {
        let manager = ConnectionManager::<()>::new();
        let (normal, normal_count) = test_connection("normal-1", 10, ConnectionRole::Normal);
        let (file, file_count) = test_connection("file-1", 10, ConnectionRole::FileTransferOnly);
        let (pending, pending_count) = test_connection("pending-1", 10, ConnectionRole::Pending);

        manager.register_connection_entry(42, normal);
        manager.register_connection_entry(42, file);
        manager.register_connection_entry(42, pending);
        manager.subscribe_user_to_topic(42, "role:admin");

        manager.broadcast_to_role("admin", test_message(42)).await;
        tokio::task::yield_now().await;

        assert_eq!(normal_count.load(Ordering::SeqCst), 1);
        assert_eq!(file_count.load(Ordering::SeqCst), 0);
        assert_eq!(pending_count.load(Ordering::SeqCst), 0);
    }

    #[actix::test]
    async fn broadcast_to_all_skips_file_transfer_and_pending_connections() {
        let manager = ConnectionManager::<()>::new();
        let (normal, normal_count) = test_connection("normal-1", 10, ConnectionRole::Normal);
        let (file, file_count) = test_connection("file-1", 10, ConnectionRole::FileTransferOnly);
        let (pending, pending_count) = test_connection("pending-1", 10, ConnectionRole::Pending);

        manager.register_connection_entry(42, normal);
        manager.register_connection_entry(42, file);
        manager.register_connection_entry(43, pending);

        manager.broadcast_to_all(test_message(42)).await;
        tokio::task::yield_now().await;

        assert_eq!(normal_count.load(Ordering::SeqCst), 1);
        assert_eq!(file_count.load(Ordering::SeqCst), 0);
        assert_eq!(pending_count.load(Ordering::SeqCst), 0);
    }

    #[actix::test]
    async fn connected_user_ids_only_include_normal_connections() {
        let manager = ConnectionManager::<()>::new();
        let (normal, _normal_count) = test_connection("normal-1", 10, ConnectionRole::Normal);
        let (file, _file_count) = test_connection("file-1", 11, ConnectionRole::FileTransferOnly);
        let (pending, _pending_count) = test_connection("pending-1", 12, ConnectionRole::Pending);

        manager.register_connection_entry(42, normal);
        manager.register_connection_entry(43, file);
        manager.register_connection_entry(44, pending);

        let mut user_ids = manager.get_connected_user_ids();
        user_ids.sort_unstable();
        assert_eq!(user_ids, vec![42]);
    }

    #[actix::test]
    async fn connected_user_ids_for_app_requires_matching_authorization_scope() {
        let manager = ConnectionManager::<()>::new();
        let (mut same_app, _) = test_connection("app-7", 10, ConnectionRole::Normal);
        same_app.app_id = Some(7);
        same_app.auth_session_id = Some(Uuid::new_v4());
        let (mut other_app, _) = test_connection("app-8", 11, ConnectionRole::Normal);
        other_app.app_id = Some(8);
        other_app.auth_session_id = Some(Uuid::new_v4());
        let (legacy, _) = test_connection("legacy", 12, ConnectionRole::Normal);
        let (mut unauthenticated, _) =
            test_connection("unauthenticated", 13, ConnectionRole::Normal);
        unauthenticated.app_id = Some(7);
        manager.register_connection_entry(42, same_app);
        manager.register_connection_entry(43, other_app);
        manager.register_connection_entry(44, legacy);
        manager.register_connection_entry(45, unauthenticated);

        assert_eq!(manager.get_connected_user_ids_for_app(7), vec![42]);
        assert_eq!(manager.get_connected_user_ids_for_app(8), vec![43]);
        assert!(manager.get_connected_user_ids_for_app(0).is_empty());
        assert_eq!(manager.connected_app_ids(), BTreeSet::from([7, 8]));
    }

    #[actix::test]
    async fn unregister_connection_by_id_keeps_same_user_other_connections() {
        let manager = ConnectionManager::<()>::new();
        let (normal, _normal_count) = test_connection("normal-1", 10, ConnectionRole::Normal);
        let (file, _file_count) = test_connection("file-1", 10, ConnectionRole::FileTransferOnly);

        manager.register_connection_entry(42, normal);
        manager.register_connection_entry(42, file);

        assert_eq!(manager.unregister_connection_by_id("file-1"), 1);
        assert_eq!(manager.get_connection_count().await, 1);
        assert_eq!(
            manager.connection_role("normal-1"),
            Some(ConnectionRole::Normal)
        );
        assert_eq!(manager.connection_role("file-1"), None);
    }

    #[actix::test]
    async fn disconnect_authorization_session_keeps_sibling_session_on_same_device() {
        let manager = ConnectionManager::<()>::new();
        let auth_session_a = Uuid::new_v4();
        let auth_session_b = Uuid::new_v4();
        let (mut first, _first_count) =
            test_connection("auth-session-a", 10, ConnectionRole::Normal);
        first.app_id = Some(7);
        first.auth_session_id = Some(auth_session_a);
        let (mut sibling, _sibling_count) =
            test_connection("auth-session-b", 10, ConnectionRole::Normal);
        sibling.app_id = Some(7);
        sibling.auth_session_id = Some(auth_session_b);
        manager.register_connection_entry(42, first);
        manager.register_connection_entry(42, sibling);

        assert_eq!(
            manager.disconnect_authorization_session(7, 42, auth_session_a),
            1
        );
        assert_eq!(manager.connection_ids_for_user(42), vec!["auth-session-b"]);
    }

    #[actix::test]
    async fn unregister_normal_connection_by_id_keeps_same_device_file_connection() {
        let manager = ConnectionManager::<()>::new();
        let (normal, _normal_count) = test_connection("normal-1", 10, ConnectionRole::Normal);
        let (file, _file_count) = test_connection("file-1", 10, ConnectionRole::FileTransferOnly);

        manager.register_connection_entry(42, normal);
        manager.register_connection_entry(42, file);

        assert_eq!(manager.unregister_connection_by_id("normal-1"), 1);
        assert_eq!(manager.get_connection_count().await, 1);
        assert_eq!(manager.connection_role("normal-1"), None);
        assert_eq!(
            manager.connection_role("file-1"),
            Some(ConnectionRole::FileTransferOnly)
        );
    }

    #[actix::test]
    async fn connection_metadata_includes_node_role_and_connection_id() {
        let manager = ConnectionManager::<()>::new();
        let (normal, _normal_count) = test_connection("normal-1", 10, ConnectionRole::Normal);
        let (file, _file_count) = test_connection("file-1", 10, ConnectionRole::FileTransferOnly);

        manager.register_connection_entry(42, normal);
        manager.register_connection_entry(42, file);

        let normal_meta = manager
            .connection_metadata("normal-1")
            .expect("normal metadata");
        assert_eq!(normal_meta.connection_id, "normal-1");
        assert_eq!(normal_meta.device_id, 10);
        assert_eq!(normal_meta.user_id, 42);
        assert_eq!(normal_meta.node_id.as_deref(), Some("local"));
        assert_eq!(normal_meta.role, ConnectionRole::Normal);

        let file_meta = manager
            .connection_metadata("file-1")
            .expect("file metadata");
        assert_eq!(file_meta.connection_id, "file-1");
        assert_eq!(file_meta.node_id.as_deref(), Some("local"));
        assert_eq!(file_meta.role, ConnectionRole::FileTransferOnly);

        assert_eq!(manager.unregister_connection_by_id("file-1"), 1);
        assert_eq!(
            manager
                .connection_metadata("normal-1")
                .map(|meta| meta.role),
            Some(ConnectionRole::Normal)
        );
    }

    #[actix::test]
    async fn unregister_connection_by_id_removes_topics_only_for_last_user_connection() {
        let manager = ConnectionManager::<()>::new();
        let (normal, _normal_count) = test_connection("normal-1", 10, ConnectionRole::Normal);
        let (file, _file_count) = test_connection("file-1", 10, ConnectionRole::FileTransferOnly);

        manager.register_connection_entry(42, normal);
        manager.register_connection_entry(42, file);
        manager.subscribe_user_to_topic(42, "room:1");

        assert_eq!(manager.unregister_connection_by_id("file-1"), 1);
        assert_eq!(manager.get_topic_subscribers("room:1"), vec![42]);

        assert_eq!(manager.unregister_connection_by_id("normal-1"), 1);
        assert!(manager.get_topic_subscribers("room:1").is_empty());
    }

    #[actix::test]
    async fn unregister_last_normal_connection_removes_topic_visibility_even_if_file_remains() {
        let manager = ConnectionManager::<()>::new();
        let (normal, _normal_count) = test_connection("normal-1", 10, ConnectionRole::Normal);
        let (file, _file_count) = test_connection("file-1", 10, ConnectionRole::FileTransferOnly);

        manager.register_connection_entry(42, normal);
        manager.register_connection_entry(42, file);
        manager.subscribe_user_to_topic(42, "room:1");

        assert_eq!(manager.unregister_connection_by_id("normal-1"), 1);
        assert_eq!(
            manager.connection_role("file-1"),
            Some(ConnectionRole::FileTransferOnly)
        );
        assert!(manager.get_topic_subscribers("room:1").is_empty());
        assert!(manager.get_connected_user_ids().is_empty());
    }
}
