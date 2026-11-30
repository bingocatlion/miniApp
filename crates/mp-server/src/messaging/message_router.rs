#![allow(dead_code)]

//! Message Router with IM-Protocol Integration
//!
//! This module implements the MessageRouter that integrates im-protocol's routing logic
//! with the backend messaging stack. It provides message routing, queuing, and delivery
//! guarantees while maintaining compatibility with the existing messaging infrastructure.
//!
//! Requirements:
//! - 1.3: Message processing using im-protocol's decryption and routing capabilities
//! - 1.4: Message routing using im-protocol's routing logic
//! - 1.5: Compatibility with existing Actix Web infrastructure

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use tracing::{debug, info, warn};
#[cfg(test)]
use uuid::Uuid;

use crate::observability::tracing::{
    normalize_im_chat_type, normalize_im_status, MESSAGE_ROUTE_SPAN, OFFLINE_QUEUE_SPAN,
};
use im_protocol::{message::UpdateBuilder, protocol::UkUpdates, ProtocolError, ProtocolResult};

use mp_im::routing::topic::ChannelTopic;

use crate::messaging::{
    connection_manager::ConnectionManager,
    models::{Message, MessageTarget, MessageType},
    ordering_deduplication::{MessageOrderingManager, OrderingConfig, TransportType},
    protocol_server::ProtocolServer,
};
use crate::services::message_auth::MessageAuthService;

/// Configuration for the MessageRouter
#[derive(Debug, Clone)]
pub struct MessageRouterConfig {
    /// Maximum number of queued messages per user
    pub max_queued_messages_per_user: usize,

    /// Message retry attempts for failed deliveries
    pub max_retry_attempts: u32,

    /// Retry delay between attempts
    pub retry_delay: Duration,

    /// Message expiration time for queued messages
    pub message_expiration: Duration,

    /// Enable debug logging for routing operations
    pub debug_logging: bool,

    /// Batch size for bulk message operations
    pub batch_size: usize,
}

impl Default for MessageRouterConfig {
    fn default() -> Self {
        Self {
            max_queued_messages_per_user: 1000,
            max_retry_attempts: 3,
            retry_delay: Duration::from_secs(5),
            message_expiration: Duration::from_secs(24 * 3600), // 24 hours
            debug_logging: false,
            batch_size: 100,
        }
    }
}

/// Queued message with metadata for delivery tracking
#[derive(Debug, Clone)]
pub struct QueuedMessage {
    /// Original message
    pub message: Message,

    /// Target user ID for delivery
    pub target_user_id: i64,

    /// Number of delivery attempts made
    pub attempts: u32,

    /// Timestamp when message was queued
    pub queued_at: Instant,

    /// Timestamp of last delivery attempt
    pub last_attempt: Option<Instant>,

    /// Whether this message requires delivery confirmation
    pub requires_confirmation: bool,
}

impl QueuedMessage {
    /// Creates a new queued message
    pub fn new(message: Message, target_user_id: i64, requires_confirmation: bool) -> Self {
        Self {
            message,
            target_user_id,
            attempts: 0,
            queued_at: Instant::now(),
            last_attempt: None,
            requires_confirmation,
        }
    }

    /// Checks if the message has expired
    pub fn is_expired(&self, expiration_duration: Duration) -> bool {
        self.queued_at.elapsed() > expiration_duration
    }

    /// Checks if the message should be retried
    pub fn should_retry(&self, max_attempts: u32, retry_delay: Duration) -> bool {
        if self.attempts >= max_attempts {
            return false;
        }

        match self.last_attempt {
            Some(last) => last.elapsed() >= retry_delay,
            None => true,
        }
    }

    /// Marks an attempt as made
    pub fn mark_attempt(&mut self) {
        self.attempts += 1;
        self.last_attempt = Some(Instant::now());
    }
}

/// Delivery statistics for monitoring
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct DeliveryStats {
    /// Total messages processed
    pub messages_processed: u64,

    /// Messages successfully delivered
    pub messages_delivered: u64,

    /// Messages failed to deliver
    pub messages_failed: u64,

    /// Messages currently queued
    pub messages_queued: u64,

    /// Permission denials
    pub permission_denials: u64,

    /// Average delivery latency in milliseconds
    pub avg_delivery_latency_ms: f64,
}

/// Message Router that integrates im-protocol routing with message-domain permission checks
///
/// The MessageRouter provides:
/// - Integration with im-protocol's message routing and broadcasting
/// - Permission checking via `MessageAuthService`
/// - Message queuing for offline users with delivery guarantees
/// - Retry logic for failed message deliveries
/// - Statistics and monitoring for message routing operations
/// - Support for different message targets (user, role, group, broadcast)
///
/// # Thread Safety
/// This structure is thread-safe and designed to be shared across the application
/// using Arc<MessageRouter>.
///
/// # Example
/// ```rust,ignore
/// use mp_server::messaging::message_router::{MessageRouter, MessageRouterConfig};
/// use std::sync::Arc;
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let config = MessageRouterConfig::default();
/// let router = MessageRouter::new(
///     config,
///     protocol_server,
///     connection_manager,
///     message_auth_service,
/// ).await?;
///
/// // Route a message
/// let message = Message { /* ... */ };
/// router.route_message(message).await?;
/// # Ok(())
/// # }
/// ```
pub struct MessageRouter {
    /// Configuration for the router
    config: MessageRouterConfig,

    /// Reference to the protocol server for im-protocol integration
    protocol_server: Arc<ProtocolServer>,

    /// Connection manager for existing messaging compatibility
    connection_manager: Arc<ConnectionManager>,

    /// Message authentication service for permission checking
    message_auth_service: Arc<MessageAuthService>,

    /// Message queue for offline users (user_id -> queue)
    message_queues: Arc<RwLock<HashMap<i64, VecDeque<QueuedMessage>>>>,

    /// Message ordering and deduplication manager
    ordering_manager: Arc<MessageOrderingManager>,

    /// Delivery statistics
    stats: Arc<RwLock<DeliveryStats>>,

    /// Background task handles for cleanup
    _cleanup_handle: tokio::task::JoinHandle<()>,
}

impl MessageRouter {
    /// Creates a new MessageRouter with the given configuration and dependencies
    ///
    /// # Arguments
    /// * `config` - Router configuration
    /// * `protocol_server` - Reference to the protocol server
    /// * `connection_manager` - Connection manager for existing messaging
    /// * `message_auth_service` - Message authentication service
    ///
    /// # Returns
    /// * `Ok(MessageRouter)` - Successfully created router
    /// * `Err(ProtocolError)` - Failed to create router
    ///
    /// # Requirements
    /// Validates: Requirements 1.3, 1.4
    pub async fn new(
        config: MessageRouterConfig,
        protocol_server: Arc<ProtocolServer>,
        connection_manager: Arc<ConnectionManager>,
        message_auth_service: Arc<MessageAuthService>,
    ) -> ProtocolResult<Self> {
        info!("Creating MessageRouter with config: {:?}", config);

        let message_queues = Arc::new(RwLock::new(HashMap::new()));
        let stats = Arc::new(RwLock::new(DeliveryStats::default()));

        // Create ordering manager with default configuration
        let ordering_config = OrderingConfig::default();
        let ordering_manager = Arc::new(MessageOrderingManager::new(ordering_config).await);

        // Start background cleanup task
        let cleanup_handle = Self::start_cleanup_task(
            Arc::clone(&message_queues),
            Arc::clone(&stats),
            config.clone(),
        );

        Ok(Self {
            config,
            protocol_server,
            connection_manager,
            message_auth_service,
            message_queues,
            ordering_manager,
            stats,
            _cleanup_handle: cleanup_handle,
        })
    }

    /// Routes a message to its intended recipients
    ///
    /// This method implements the complete message routing flow:
    /// 1. Validates sender permissions via message-domain auth service
    /// 2. Determines target recipients based on message target
    /// 3. Routes messages using im-protocol's routing logic
    /// 4. Handles queuing for offline recipients
    /// 5. Provides delivery guarantees and retry logic
    ///
    /// # Arguments
    /// * `message` - The message to route
    ///
    /// # Returns
    /// * `Ok(usize)` - Number of recipients successfully reached
    /// * `Err(ProtocolError)` - Routing error
    ///
    /// # Requirements
    /// Validates: Requirements 1.3, 1.4
    pub async fn route_message(&self, message: Message) -> ProtocolResult<usize> {
        let route_span = tracing::info_span!(
            MESSAGE_ROUTE_SPAN,
            delivery.stage = "route",
            chat.type = %normalize_im_chat_type(match &message.target {
                MessageTarget::User(_) => "user",
                MessageTarget::Group(group) if ChannelTopic::parse(group).is_some() => "channel",
                MessageTarget::Group(_) => "group",
                _ => "other",
            }),
            status = tracing::field::Empty,
            error.type = tracing::field::Empty
        );
        let start_time = Instant::now();

        debug!("Routing message: {:?}", message);

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.messages_processed += 1;
        }

        // Step 1: Validate sender permissions
        if let Some(sender_id) = message.sender {
            let can_send = match &message.target {
                MessageTarget::Group(group) => match ChannelTopic::parse(group) {
                    Some(channel) => {
                        self.message_auth_service
                            .can_send_to_target_for_app(sender_id, channel.app_id, &message.target)
                            .await
                    }
                    None => {
                        self.message_auth_service
                            .can_send_to_target(sender_id, &message.target)
                            .await
                    }
                },
                _ => {
                    self.message_auth_service
                        .can_send_to_target(sender_id, &message.target)
                        .await
                }
            };

            if !can_send {
                warn!(
                    "Permission denied for sender {} to target {:?}",
                    sender_id, message.target
                );

                // Update statistics
                {
                    let mut stats = self.stats.write().await;
                    stats.permission_denials += 1;
                }

                route_span.record(
                    "status",
                    tracing::field::display(normalize_im_status("error")),
                );
                route_span.record("error.type", tracing::field::display("permission_denied"));
                return Err(ProtocolError::InternalError(
                    "Permission denied to send message".to_string(),
                ));
            }
        }

        // Step 2: Determine target recipients
        let target_users = self.resolve_message_targets(&message.target).await?;

        if target_users.is_empty() {
            warn!(
                "No target users found for message target: {:?}",
                message.target
            );
            route_span.record(
                "status",
                tracing::field::display(normalize_im_status("skipped")),
            );
            route_span.record("error.type", tracing::field::display("no_recipients"));
            return Ok(0);
        }

        debug!("Resolved {} target users for message", target_users.len());

        // Channel fast path requires a canonical tenant-scoped channel topic.
        if let MessageTarget::Group(group) = &message.target {
            if let Some(channel) = ChannelTopic::parse(group) {
                let user_ids: Vec<i64> = target_users
                    .iter()
                    .filter_map(|user_id| self.connection_manager.get_protocol_user_id(user_id))
                    .collect();

                let delivery_time = start_time.elapsed();
                let successful_deliveries = self
                    .protocol_server
                    .broadcast_channel_message_for_app(
                        channel.app_id,
                        channel.channel_id,
                        &user_ids,
                        &message.content,
                    )
                    .await?;

                {
                    let mut stats = self.stats.write().await;
                    stats.messages_delivered += successful_deliveries as u64;
                    let new_latency_ms = delivery_time.as_millis() as f64;
                    if stats.avg_delivery_latency_ms == 0.0 {
                        stats.avg_delivery_latency_ms = new_latency_ms;
                    } else {
                        stats.avg_delivery_latency_ms =
                            (stats.avg_delivery_latency_ms * 0.9) + (new_latency_ms * 0.1);
                    }
                }

                info!(
                    "Channel routing completed: {}/{} users reached in {:?}",
                    successful_deliveries,
                    user_ids.len(),
                    delivery_time
                );

                route_span.record("status", tracing::field::display(normalize_im_status("ok")));
                route_span.record("error.type", tracing::field::display("none"));
                return Ok(successful_deliveries as usize);
            }
        }

        // Step 3: Route to each target user
        let mut successful_deliveries = 0;
        let target_user_count = target_users.len();

        for user_id in target_users {
            let Some(protocol_user_id) = self.connection_manager.get_protocol_user_id(&user_id)
            else {
                debug!("Missing protocol user mapping for recipient {}", user_id);
                continue;
            };
            // Check if recipient can receive this message type
            let can_receive = self
                .message_auth_service
                .can_receive_message_type(protocol_user_id, &message.message_type)
                .await;

            if !can_receive {
                debug!(
                    "User {} cannot receive message type {:?}",
                    user_id, message.message_type
                );
                continue;
            }

            // Attempt to deliver the message with ordering and deduplication
            match self
                .deliver_to_user_with_ordering(
                    user_id,
                    protocol_user_id,
                    &message,
                    TransportType::WebSocket,
                )
                .await
            {
                Ok(delivered_count) => {
                    successful_deliveries += delivered_count;
                }
                Err(e) => {
                    warn!("Failed to deliver message to user {}: {}", user_id, e);
                    // Queue for retry
                    self.queue_message_for_user(user_id, &message).await?;
                }
            }
        }

        // Update delivery statistics
        let delivery_time = start_time.elapsed();
        {
            let mut stats = self.stats.write().await;
            stats.messages_delivered += successful_deliveries as u64;

            // Update average latency (simple moving average)
            let new_latency_ms = delivery_time.as_millis() as f64;
            if stats.avg_delivery_latency_ms == 0.0 {
                stats.avg_delivery_latency_ms = new_latency_ms;
            } else {
                stats.avg_delivery_latency_ms =
                    (stats.avg_delivery_latency_ms * 0.9) + (new_latency_ms * 0.1);
            }
        }

        info!(
            "Message routing completed: {}/{} users reached in {:?}",
            successful_deliveries, target_user_count, delivery_time
        );

        route_span.record("status", tracing::field::display(normalize_im_status("ok")));
        route_span.record("error.type", tracing::field::display("none"));
        Ok(successful_deliveries)
    }

    /// Resolves message targets to a list of user IDs
    ///
    /// # Arguments
    /// * `target` - The message target to resolve
    ///
    /// # Returns
    /// * `Ok(Vec<i64>)` - List of target user IDs
    /// * `Err(ProtocolError)` - Resolution error
    async fn resolve_message_targets(&self, target: &MessageTarget) -> ProtocolResult<Vec<i64>> {
        match target {
            MessageTarget::User(user_id) => Ok(vec![*user_id]),
            MessageTarget::Role(role) => {
                let mut user_ids = std::collections::BTreeSet::new();
                for user_id in self.connection_manager.get_topic_subscribers(role) {
                    user_ids.insert(user_id);
                }
                let prefixed_topic = format!("role:{}", role);
                for user_id in self
                    .connection_manager
                    .get_topic_subscribers(&prefixed_topic)
                {
                    user_ids.insert(user_id);
                }

                if user_ids.is_empty() {
                    debug!("No subscribers found for role: {}", role);
                }

                Ok(user_ids.into_iter().collect())
            }
            MessageTarget::Group(group) => {
                let subscribers = self.connection_manager.get_topic_subscribers(group);
                if subscribers.is_empty() {
                    debug!("No subscribers found for group: {}", group);
                }
                Ok(subscribers)
            }
            MessageTarget::Broadcast => {
                let user_ids = self.connection_manager.get_connected_user_ids();
                if user_ids.is_empty() {
                    debug!("No connected users found for broadcast");
                }
                Ok(user_ids)
            }
        }
    }

    /// Delivers a message to a specific user using im-protocol
    ///
    /// # Arguments
    /// * `user_id` - Target user ID
    /// * `message` - Message to deliver
    ///
    /// # Returns
    /// * `Ok(true)` - Message delivered successfully
    /// * `Ok(false)` - User is offline, message should be queued
    /// * `Err(ProtocolError)` - Delivery error
    ///
    /// # Requirements
    /// Validates: Requirements 1.3, 1.4
    async fn deliver_to_user(&self, user_id: i64, message: &Message) -> ProtocolResult<bool> {
        debug!("Attempting to deliver message to user {}", user_id);

        let user_id_i64 = user_id;

        // Create an Update message from the Message
        let _update = self.create_update_from_message(message)?;

        // Try to broadcast to user using im-protocol
        match self
            .protocol_server
            .broadcast_message(&[user_id_i64], &message.content)
            .await
        {
            Ok(devices_reached) => {
                if devices_reached > 0 {
                    debug!(
                        "Message delivered to {} devices for user {}",
                        devices_reached, user_id
                    );
                    Ok(true)
                } else {
                    debug!("User {} has no online devices", user_id);
                    Ok(false)
                }
            }
            Err(e) => {
                warn!("Failed to deliver message to user {}: {}", user_id, e);
                Err(e)
            }
        }
    }

    /// Creates an im-protocol Update from a Message
    ///
    /// # Arguments
    /// * `message` - The message to convert
    ///
    /// # Returns
    /// * `Ok(UkUpdates)` - Successfully created update
    /// * `Err(ProtocolError)` - Conversion error
    fn create_update_from_message(&self, message: &Message) -> ProtocolResult<UkUpdates> {
        // Convert message to im-protocol Update format
        // This is a simplified conversion - in a real implementation,
        // you would have proper message type mapping

        let pts = message.timestamp.timestamp();
        let update_id = message.id.as_u128() as i64;

        // Use UpdateBuilder to create the update
        // For now, we'll create a simple NewMessage update
        UpdateBuilder::new(1, pts, update_id)
            .build_new_message(
                update_id,
                message.sender.unwrap_or(0),
                0, // peer_id - would be resolved from target
                message.content.clone(),
            )
            .map_err(|e| ProtocolError::InternalError(format!("Failed to create update: {}", e)))
    }

    /// Delivers a message to a user with ordering and deduplication
    ///
    /// This method integrates message ordering and deduplication before actual delivery.
    /// It processes the message through the ordering manager and delivers any messages
    /// that are ready for delivery in the correct order.
    ///
    /// # Arguments
    /// * `user_id` - Target user ID
    /// * `message` - Message to deliver
    /// * `transport_type` - Transport type used for delivery
    ///
    /// # Returns
    /// * `Ok(usize)` - Number of messages delivered (may be 0 if message is queued for ordering)
    /// * `Err(ProtocolError)` - Delivery error
    ///
    /// # Requirements
    /// Validates: Requirements 6.5 (message ordering and deduplication)
    async fn deliver_to_user_with_ordering(
        &self,
        user_id: i64,
        protocol_user_id: i64,
        message: &Message,
        transport_type: TransportType,
    ) -> ProtocolResult<usize> {
        debug!(
            "Delivering message with ordering to user {} (protocol_user_id={}) via {}",
            user_id, protocol_user_id, transport_type
        );

        // Process message through ordering manager
        let ordered_messages = self
            .ordering_manager
            .process_message(message.clone(), protocol_user_id, transport_type)
            .await
            .map_err(|e| ProtocolError::InternalError(format!("Ordering error: {}", e)))?;

        let mut delivered_count = 0;

        // Deliver all messages that are ready for delivery
        for ordered_message in ordered_messages {
            match self.deliver_to_user(user_id, &ordered_message).await {
                Ok(true) => {
                    delivered_count += 1;
                    debug!("Delivered ordered message to user {}", user_id);
                }
                Ok(false) => {
                    // User is offline, queue the message
                    self.queue_message_for_user(user_id, &ordered_message)
                        .await?;
                    debug!("Queued ordered message for offline user {}", user_id);
                }
                Err(e) => {
                    warn!(
                        "Failed to deliver ordered message to user {}: {}",
                        user_id, e
                    );
                    // Queue for retry
                    self.queue_message_for_user(user_id, &ordered_message)
                        .await?;
                }
            }
        }

        Ok(delivered_count)
    }

    /// Queues a message for later delivery to a user
    ///
    /// # Arguments
    /// * `user_id` - Target user ID
    /// * `message` - Message to queue
    ///
    /// # Returns
    /// * `Ok(())` - Message queued successfully
    /// * `Err(ProtocolError)` - Queuing error
    async fn queue_message_for_user(&self, user_id: i64, message: &Message) -> ProtocolResult<()> {
        let queue_span = tracing::info_span!(
            OFFLINE_QUEUE_SPAN,
            delivery.stage = "offline_queue",
            chat.type = %normalize_im_chat_type(match &message.target {
                MessageTarget::User(_) => "user",
                MessageTarget::Group(group) if parse_channel_id_from_group(group).is_some() => "channel",
                MessageTarget::Group(_) => "group",
                _ => "other",
            }),
            status = tracing::field::Empty,
            error.type = "none"
        );
        debug!("Queuing message for user {}", user_id);

        let queued_message = QueuedMessage::new(
            message.clone(),
            user_id,
            matches!(message.message_type, MessageType::Command), // Commands require confirmation
        );

        {
            let mut queues = self.message_queues.write().await;
            let user_queue = queues.entry(user_id).or_insert_with(VecDeque::new);

            // Check queue size limit
            if user_queue.len() >= self.config.max_queued_messages_per_user {
                warn!(
                    "Message queue full for user {}, dropping oldest message",
                    user_id
                );
                user_queue.pop_front();
            }

            user_queue.push_back(queued_message);
        }

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.messages_queued += 1;
        }

        queue_span.record(
            "status",
            tracing::field::display(normalize_im_status("queued")),
        );
        debug!("Message queued for user {}", user_id);
        Ok(())
    }

    /// Processes queued messages for a user (called when user comes online)
    ///
    /// # Arguments
    /// * `user_id` - User ID to process queued messages for
    ///
    /// # Returns
    /// * `Ok(usize)` - Number of messages successfully delivered
    /// * `Err(ProtocolError)` - Processing error
    pub async fn process_queued_messages(&self, user_id: i64) -> ProtocolResult<usize> {
        debug!("Processing queued messages for user {}", user_id);

        let mut messages_to_process = Vec::new();

        // Get queued messages for the user
        {
            let mut queues = self.message_queues.write().await;
            if let Some(user_queue) = queues.get_mut(&user_id) {
                // Take all messages from the queue
                while let Some(queued_message) = user_queue.pop_front() {
                    messages_to_process.push(queued_message);
                }
            }
        }

        if messages_to_process.is_empty() {
            debug!("No queued messages for user {}", user_id);
            return Ok(0);
        }

        info!(
            "Processing {} queued messages for user {}",
            messages_to_process.len(),
            user_id
        );

        let mut successful_deliveries = 0;
        let mut failed_messages = Vec::new();

        for mut queued_message in messages_to_process {
            // Check if message has expired
            if queued_message.is_expired(self.config.message_expiration) {
                debug!("Dropping expired message for user {}", user_id);
                continue;
            }

            // Mark delivery attempt
            queued_message.mark_attempt();

            // Attempt delivery
            match self.deliver_to_user(user_id, &queued_message.message).await {
                Ok(true) => {
                    successful_deliveries += 1;
                    debug!("Successfully delivered queued message to user {}", user_id);
                }
                Ok(false) => {
                    // User went offline again, re-queue if not exceeded retry limit
                    if queued_message
                        .should_retry(self.config.max_retry_attempts, self.config.retry_delay)
                    {
                        failed_messages.push(queued_message);
                    } else {
                        warn!(
                            "Dropping message for user {} after {} attempts",
                            user_id, queued_message.attempts
                        );
                    }
                }
                Err(e) => {
                    warn!(
                        "Failed to deliver queued message to user {}: {}",
                        user_id, e
                    );
                    if queued_message
                        .should_retry(self.config.max_retry_attempts, self.config.retry_delay)
                    {
                        failed_messages.push(queued_message);
                    } else {
                        warn!(
                            "Dropping message for user {} after {} attempts",
                            user_id, queued_message.attempts
                        );
                    }
                }
            }
        }

        // Re-queue failed messages
        if !failed_messages.is_empty() {
            let mut queues = self.message_queues.write().await;
            let user_queue = queues.entry(user_id).or_insert_with(VecDeque::new);

            for failed_message in failed_messages {
                user_queue.push_back(failed_message);
            }
        }

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.messages_delivered += successful_deliveries as u64;
            stats.messages_queued = stats
                .messages_queued
                .saturating_sub(successful_deliveries as u64);
        }

        info!(
            "Processed queued messages for user {}: {} delivered",
            user_id, successful_deliveries
        );
        Ok(successful_deliveries)
    }

    /// Gets current delivery statistics
    pub async fn get_stats(&self) -> DeliveryStats {
        let stats = self.stats.read().await;
        stats.clone()
    }

    /// Gets the number of queued messages for a user
    pub async fn get_queue_size(&self, user_id: i64) -> usize {
        let queues = self.message_queues.read().await;
        queues.get(&user_id).map(|q| q.len()).unwrap_or(0)
    }

    /// Gets total number of queued messages across all users
    pub async fn get_total_queue_size(&self) -> usize {
        let queues = self.message_queues.read().await;
        queues.values().map(|q| q.len()).sum()
    }

    /// Starts the background cleanup task for expired messages and statistics
    fn start_cleanup_task(
        message_queues: Arc<RwLock<HashMap<i64, VecDeque<QueuedMessage>>>>,
        stats: Arc<RwLock<DeliveryStats>>,
        config: MessageRouterConfig,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(300)); // 5 minutes

            loop {
                interval.tick().await;

                debug!("Running message router cleanup task");

                let mut expired_count = 0;
                let mut total_queued = 0;

                // Clean up expired messages
                {
                    let mut queues = message_queues.write().await;

                    for (user_id, queue) in queues.iter_mut() {
                        let original_len = queue.len();

                        // Remove expired messages
                        queue.retain(|msg| !msg.is_expired(config.message_expiration));

                        let removed = original_len - queue.len();
                        if removed > 0 {
                            debug!("Removed {} expired messages for user {}", removed, user_id);
                            expired_count += removed;
                        }

                        total_queued += queue.len();
                    }

                    // Remove empty queues
                    queues.retain(|_, queue| !queue.is_empty());
                }

                // Update statistics
                {
                    let mut stats_guard = stats.write().await;
                    stats_guard.messages_queued = total_queued as u64;
                }

                if expired_count > 0 {
                    info!(
                        "Cleanup completed: removed {} expired messages, {} total queued",
                        expired_count, total_queued
                    );
                } else if config.debug_logging {
                    debug!("Cleanup completed: {} total queued messages", total_queued);
                }
            }
        })
    }

    /// Gets ordering and deduplication statistics
    pub async fn get_ordering_stats(
        &self,
    ) -> crate::messaging::ordering_deduplication::OrderingStats {
        self.ordering_manager.get_stats().await
    }

    /// Gets the number of pending messages for ordering for a user
    pub async fn get_pending_ordering_count(&self, user_id: i64) -> usize {
        match self.connection_manager.get_protocol_user_id(&user_id) {
            Some(protocol_user_id) => {
                self.ordering_manager
                    .get_pending_message_count(protocol_user_id)
                    .await
            }
            None => 0,
        }
    }

    /// Gets total number of pending messages for ordering across all users
    pub async fn get_total_pending_ordering_count(&self) -> usize {
        self.ordering_manager.get_total_pending_count().await
    }

    /// Flushes all pending ordered messages for a user (used when user goes offline)
    pub async fn flush_pending_ordered_messages(&self, user_id: i64) -> Vec<Message> {
        match self.connection_manager.get_protocol_user_id(&user_id) {
            Some(protocol_user_id) => {
                self.ordering_manager
                    .flush_pending_messages(protocol_user_id)
                    .await
            }
            None => Vec::new(),
        }
    }
}

fn parse_channel_id_from_group(group: &str) -> Option<i64> {
    let trimmed = group.trim();
    if let Some(rest) = trimmed.strip_prefix("channel:") {
        return rest.trim().parse::<i64>().ok();
    }
    if let Some(rest) = trimmed.strip_prefix("channel/") {
        return rest.trim().parse::<i64>().ok();
    }
    None
}

#[cfg(test)]
#[allow(unused_imports)]
mod tests {
    use super::*;
    use crate::messaging::{
        protocol_server::ProtocolServerConfig, protocol_storage::SharedServerStorage,
    };
    use crate::services::message_auth::MessageAuthService;
    use casbin::CoreApi;
    use im_protocol::server::InMemoryServerStorage;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::Mutex;
    use tokio::time::{sleep, Duration};
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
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
            let mut visitor = FieldCaptureVisitor::default();
            attrs.record(&mut visitor);
            self.spans
                .lock()
                .unwrap()
                .push(attrs.metadata().name().to_string());
        }

        fn on_record(&self, _id: &Id, values: &Record<'_>, _ctx: LayerContext<'_, S>) {
            let mut visitor = FieldCaptureVisitor::default();
            values.record(&mut visitor);
        }
    }

    #[derive(Default)]
    struct FieldCaptureVisitor {
        fields: HashMap<String, String>,
    }

    impl Visit for FieldCaptureVisitor {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            self.fields
                .insert(field.name().to_string(), format!("{value:?}"));
        }
    }

    async fn create_test_router() -> Result<MessageRouter, Box<dyn std::error::Error>> {
        // Create mock dependencies
        let protocol_config = ProtocolServerConfig::default();
        let protocol_storage = Arc::new(SharedServerStorage::new(Arc::new(
            InMemoryServerStorage::new(),
        )));
        let mut protocol_server =
            ProtocolServer::new_with_storage(protocol_config, protocol_storage).await?;
        protocol_server.initialize().await?;
        let protocol_server = Arc::new(protocol_server);

        let connection_manager = Arc::new(ConnectionManager::new());

        let enforcer = Arc::new(
            casbin::Enforcer::new(
                casbin::DefaultModel::from_str(
                    r#"
                    [request_definition]
                    r = sub, obj, act
                    
                    [policy_definition]
                    p = sub, obj, act
                    
                    [policy_effect]
                    e = some(where (p.eft == allow))
                    
                    [matchers]
                    m = r.sub == p.sub && r.obj == p.obj && r.act == p.act
                "#,
                )
                .await?,
                casbin::MemoryAdapter::default(),
            )
            .await?,
        );
        let message_auth_service = Arc::new(MessageAuthService::new(enforcer));

        let config = MessageRouterConfig::default();

        let router = MessageRouter::new(
            config,
            protocol_server,
            connection_manager,
            message_auth_service,
        )
        .await?;

        Ok(router)
    }

    #[tokio::test]
    async fn test_message_router_creation() {
        let router = create_test_router().await;
        assert!(router.is_ok());
    }

    #[tokio::test]
    async fn test_queue_message_for_user() {
        let router = create_test_router().await.unwrap();
        let user_id = 1001_i64;
        let target_protocol_user_id = 90001i64;

        let message = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: Some(90000),
            target: MessageTarget::User(target_protocol_user_id),
            content: "Test message".to_string(),
            timestamp: chrono::Utc::now(),
            required_permissions: vec![],
        };

        let result = router.queue_message_for_user(user_id, &message).await;
        assert!(result.is_ok());

        let queue_size = router.get_queue_size(user_id).await;
        assert_eq!(queue_size, 1);
    }

    #[tokio::test]
    async fn queue_message_for_user_creates_offline_queue_span() {
        let router = create_test_router().await.unwrap();
        let message = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: Some(90000),
            target: MessageTarget::User(90001),
            content: "Test message".to_string(),
            timestamp: chrono::Utc::now(),
            required_permissions: vec![],
        };
        let capture = CaptureLayer::default();
        let subscriber = tracing_subscriber::registry().with(capture.clone());

        let _subscriber_guard = tracing::subscriber::set_default(subscriber);
        router
            .queue_message_for_user(1001, &message)
            .await
            .expect("queue should succeed");

        let spans = capture.spans.lock().unwrap();
        assert!(
            spans.iter().any(|name| name == OFFLINE_QUEUE_SPAN),
            "offline queue path should create offline.queue span"
        );
    }

    #[tokio::test]
    async fn test_get_stats() {
        let router = create_test_router().await.unwrap();
        let stats = router.get_stats().await;

        assert_eq!(stats.messages_processed, 0);
        assert_eq!(stats.messages_delivered, 0);
        assert_eq!(stats.messages_failed, 0);
        assert_eq!(stats.messages_queued, 0);
    }

    #[tokio::test]
    async fn test_resolve_user_target() {
        let router = create_test_router().await.unwrap();
        let protocol_user_id = 12345i64;
        router
            .connection_manager
            .set_protocol_user_id(1002_i64, protocol_user_id);

        let target = MessageTarget::User(protocol_user_id);
        let result = router.resolve_message_targets(&target).await;

        assert!(result.is_ok());
        let users = result.unwrap();
        assert_eq!(users.len(), 1);
        assert_eq!(users[0], protocol_user_id);
    }

    #[tokio::test]
    async fn test_queued_message_expiration() {
        let mut queued_message = QueuedMessage::new(
            Message {
                id: Uuid::new_v4(),
                message_type: MessageType::Notification,
                sender: Some(10001),
                target: MessageTarget::User(10002),
                content: "Test".to_string(),
                timestamp: chrono::Utc::now(),
                required_permissions: vec![],
            },
            1003_i64,
            false,
        );

        // Should not be expired initially
        assert!(!queued_message.is_expired(Duration::from_secs(60)));

        // Simulate old message by setting queued_at to past
        queued_message.queued_at = Instant::now() - Duration::from_secs(120);

        // Should be expired now
        assert!(queued_message.is_expired(Duration::from_secs(60)));
    }

    #[tokio::test]
    async fn test_queued_message_retry_logic() {
        let mut queued_message = QueuedMessage::new(
            Message {
                id: Uuid::new_v4(),
                message_type: MessageType::Notification,
                sender: Some(10001),
                target: MessageTarget::User(10002),
                content: "Test".to_string(),
                timestamp: chrono::Utc::now(),
                required_permissions: vec![],
            },
            1004_i64,
            false,
        );

        // Should be able to retry initially
        assert!(queued_message.should_retry(3, Duration::from_secs(5)));

        // Mark attempts
        queued_message.mark_attempt();
        queued_message.mark_attempt();
        queued_message.mark_attempt();

        // Should not retry after max attempts
        assert!(!queued_message.should_retry(3, Duration::from_secs(5)));
    }
}
