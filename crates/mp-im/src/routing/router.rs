//! IM routing, ordered delivery and in-process offline queues.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::{stream, StreamExt};
use im_protocol::{protocol::UkUpdates, ProtocolError, ProtocolResult};
use tokio::sync::RwLock;
use tracing::{debug, info, warn};

use super::{
    models::{Message, MessageTarget, MessageType},
    ordering::{MessageOrderingManager, OrderingConfig, OrderingStats, TransportType},
    topic::ChannelTopic,
};

const MESSAGE_ROUTE_SPAN: &str = "message.route";
const OFFLINE_QUEUE_SPAN: &str = "offline.queue";
const RETRY_SCAN_INTERVAL: Duration = Duration::from_secs(1);
const MAX_CONCURRENT_RETRY_QUEUES: usize = 16;

/// Connection directory, permission checks and transport for the shared message router.
#[async_trait]
pub trait MessageRouterHost: Send + Sync {
    /// Maps a connection-side recipient identifier to the protocol account used for authorization.
    fn protocol_user_id(&self, user_id: i64) -> Option<i64>;

    /// Looks up recipients subscribed to the given role or group topic.
    fn topic_subscribers(&self, topic: &str) -> Vec<i64>;

    /// Lists recipients surfaced by the active connection directory.
    fn connected_user_ids(&self) -> Vec<i64>;

    /// Checks the sender, target and explicit application scope for a channel topic.
    async fn can_send_to_target(
        &self,
        sender_id: i64,
        target: &MessageTarget,
        app_id: Option<i64>,
    ) -> bool;

    /// Checks permission to receive this message type for a mapped protocol account.
    async fn can_receive_message_type(&self, user_id: i64, message_type: &MessageType) -> bool;

    /// Records the update for an authorized protocol account and returns its reusable packet.
    async fn prepare_user_delivery(
        &self,
        protocol_user_id: i64,
        message: &Message,
    ) -> ProtocolResult<PreparedUserDelivery>;

    /// Checks whether the original account has a push-ready connection in the delivery app.
    /// An unprepared delivery uses the host's default routing application.
    async fn user_delivery_is_ready(&self, protocol_user_id: i64, app_id: Option<i64>) -> bool;

    /// Sends the recorded packet without allocating another protocol update.
    async fn send_user_delivery(&self, delivery: &PreparedUserDelivery) -> ProtocolResult<usize>;

    /// Broadcasts to protocol accounts in a tenant-scoped channel.
    async fn broadcast_to_channel(
        &self,
        channel: ChannelTopic,
        protocol_user_ids: &[i64],
        content: &str,
    ) -> ProtocolResult<usize>;
}

/// An update and the original application and protocol account selected for delivery.
#[derive(Debug, Clone)]
pub struct PreparedUserDelivery {
    /// Application under which the update was recorded.
    pub app_id: i64,
    /// Authorized destination protocol account.
    pub protocol_user_id: i64,
    /// Complete packet to reuse on retries.
    pub updates: UkUpdates,
}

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

    authorized_account: Option<i64>,
    prepared: Option<PreparedUserDelivery>,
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
            authorized_account: None,
            prepared: None,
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

    /// Returns the original application for an already prepared delivery.
    fn delivery_app(&self) -> Option<i64> {
        self.prepared.as_ref().map(|delivery| delivery.app_id)
    }

    /// Tests the backoff before consuming another attempt.
    fn retry_due(&self, config: &MessageRouterConfig) -> bool {
        self.last_attempt.is_none()
            || self.should_retry(config.max_retry_attempts, config.retry_delay)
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

/// Shared delivery state lets the worker own only the data it uses.
struct QueuedDeliveryState {
    config: MessageRouterConfig,
    host: Arc<dyn MessageRouterHost>,
    message_queues: Arc<RwLock<HashMap<i64, VecDeque<QueuedMessage>>>>,
    stats: Arc<RwLock<DeliveryStats>>,
}

/// Routes IM messages through an injected host and owns its queue workers.
pub struct MessageRouter {
    delivery: Arc<QueuedDeliveryState>,
    ordering_manager: Arc<MessageOrderingManager>,
    cleanup_handle: tokio::task::JoinHandle<()>,
    retry_handle: parking_lot::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Drop for MessageRouter {
    /// Stops queue workers when the last router owner releases it.
    fn drop(&mut self) {
        self.cleanup_handle.abort();
        if let Some(worker) = self.retry_handle.get_mut().take() {
            worker.abort();
        }
    }
}

impl MessageRouter {
    /// Creates a router backed by the supplied connection, authorization and transport services.
    pub async fn new(
        config: MessageRouterConfig,
        host: Arc<dyn MessageRouterHost>,
    ) -> ProtocolResult<Self> {
        info!("Creating MessageRouter with config: {:?}", config);

        // The router dispatches arrivals synchronously. A hold window would require a later
        // route call to release an otherwise idle recipient's first message.
        let ordering_config = OrderingConfig {
            max_wait_time: Duration::ZERO,
            ..OrderingConfig::default()
        };
        let ordering_manager = Arc::new(MessageOrderingManager::new(ordering_config).await);
        let delivery = Arc::new(QueuedDeliveryState {
            config,
            host,
            message_queues: Arc::new(RwLock::new(HashMap::new())),
            stats: Arc::new(RwLock::new(DeliveryStats::default())),
        });
        let cleanup_handle = Self::start_cleanup_task(
            Arc::clone(&delivery.message_queues),
            Arc::clone(&delivery.stats),
            delivery.config.clone(),
        );

        let router = Self {
            delivery,
            ordering_manager,
            cleanup_handle,
            retry_handle: parking_lot::Mutex::new(None),
        };
        router.start_queue_retries();
        Ok(router)
    }

    /// Ensures the router has one worker scanning queued notifications for ready connections.
    pub fn start_queue_retries(&self) {
        let mut slot = self.retry_handle.lock();
        if slot.as_ref().is_some_and(|worker| !worker.is_finished()) {
            return;
        }
        *slot = Some(Arc::clone(&self.delivery).spawn_retry_worker());
    }

    /// Stops and reaps the retry worker before the host tears down its protocol server.
    pub async fn stop_queue_retries(&self) {
        let worker = self.retry_handle.lock().take();
        if let Some(worker) = worker {
            worker.abort();
            if let Err(error) = worker.await {
                if !error.is_cancelled() {
                    warn!(%error, "Message router retry worker failed");
                }
            }
        }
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
            chat.type = %(match &message.target {
                MessageTarget::User(_) => "private",
                MessageTarget::Group(group) if ChannelTopic::parse(group).is_some() => "channel",
                MessageTarget::Group(_) => "group",
                _ => "other",
            }),
            status = tracing::field::Empty,
            error.type = tracing::field::Empty
        );
        let start_time = Instant::now();

        debug!(message_id = %message.id, message_type = ?message.message_type, "Routing message");

        // Update statistics
        {
            let mut stats = self.delivery.stats.write().await;
            stats.messages_processed += 1;
        }

        // Step 1: Validate sender permissions
        if let Some(sender_id) = message.sender {
            let app_id = match &message.target {
                MessageTarget::Group(group) => {
                    ChannelTopic::parse(group).map(|channel| channel.app_id)
                }
                _ => None,
            };
            let can_send = self
                .delivery
                .host
                .can_send_to_target(sender_id, &message.target, app_id)
                .await;

            if !can_send {
                warn!(
                    "Permission denied for sender {} to target {:?}",
                    sender_id, message.target
                );

                // Update statistics
                {
                    let mut stats = self.delivery.stats.write().await;
                    stats.permission_denials += 1;
                }

                route_span.record("status", tracing::field::display("error"));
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
            route_span.record("status", tracing::field::display("skipped"));
            route_span.record("error.type", tracing::field::display("no_recipients"));
            return Ok(0);
        }

        debug!("Resolved {} target users for message", target_users.len());

        // Channel fast path requires a canonical tenant-scoped channel topic.
        if let MessageTarget::Group(group) = &message.target {
            if let Some(channel) = ChannelTopic::parse(group) {
                let user_ids: Vec<i64> = target_users
                    .iter()
                    .filter_map(|user_id| self.delivery.host.protocol_user_id(*user_id))
                    .collect();

                let delivery_time = start_time.elapsed();
                let successful_deliveries = self
                    .delivery
                    .host
                    .broadcast_to_channel(channel, &user_ids, &message.content)
                    .await?;

                {
                    let mut stats = self.delivery.stats.write().await;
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

                route_span.record("status", tracing::field::display("ok"));
                route_span.record("error.type", tracing::field::display("none"));
                return Ok(successful_deliveries as usize);
            }
        }

        // Step 3: Route to each target user
        let mut successful_deliveries = 0;
        let target_user_count = target_users.len();

        for user_id in target_users {
            let Some(protocol_user_id) = self.delivery.host.protocol_user_id(user_id) else {
                debug!("Missing protocol user mapping for recipient {}", user_id);
                continue;
            };
            // Check if recipient can receive this message type
            let can_receive = self
                .delivery
                .host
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
                    self.queue_message_for_user(user_id, protocol_user_id, &message, None)
                        .await?;
                }
            }
        }

        // Update delivery statistics
        let delivery_time = start_time.elapsed();
        {
            let mut stats = self.delivery.stats.write().await;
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

        route_span.record("status", tracing::field::display("ok"));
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
                for user_id in self.delivery.host.topic_subscribers(role) {
                    user_ids.insert(user_id);
                }
                let prefixed_topic = format!("role:{}", role);
                for user_id in self.delivery.host.topic_subscribers(&prefixed_topic) {
                    user_ids.insert(user_id);
                }

                if user_ids.is_empty() {
                    debug!("No subscribers found for role: {}", role);
                }

                Ok(user_ids.into_iter().collect())
            }
            MessageTarget::Group(group) => {
                let subscribers = self.delivery.host.topic_subscribers(group);
                if subscribers.is_empty() {
                    debug!("No subscribers found for group: {}", group);
                }
                Ok(subscribers)
            }
            MessageTarget::Broadcast => {
                let user_ids = self.delivery.host.connected_user_ids();
                if user_ids.is_empty() {
                    debug!("No connected users found for broadcast");
                }
                Ok(user_ids)
            }
        }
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
            let mut prepared = None;
            match self
                .delivery
                .deliver_to_user(protocol_user_id, &ordered_message, &mut prepared)
                .await
            {
                Ok(true) => {
                    delivered_count += 1;
                    debug!("Delivered ordered message to user {}", user_id);
                }
                Ok(false) => {
                    // User is offline, queue the message
                    self.queue_message_for_user(
                        user_id,
                        protocol_user_id,
                        &ordered_message,
                        prepared,
                    )
                    .await?;
                    debug!("Queued ordered message for offline user {}", user_id);
                }
                Err(e) => {
                    warn!(
                        "Failed to deliver ordered message to user {}: {}",
                        user_id, e
                    );
                    // Queue for retry
                    self.queue_message_for_user(
                        user_id,
                        protocol_user_id,
                        &ordered_message,
                        prepared,
                    )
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
    async fn queue_message_for_user(
        &self,
        user_id: i64,
        protocol_user_id: i64,
        message: &Message,
        prepared: Option<PreparedUserDelivery>,
    ) -> ProtocolResult<()> {
        let queue_span = tracing::info_span!(
            OFFLINE_QUEUE_SPAN,
            delivery.stage = "offline_queue",
            chat.type = %(match &message.target {
                MessageTarget::User(_) => "private",
                MessageTarget::Group(group) if parse_channel_id_from_group(group).is_some() => "channel",
                MessageTarget::Group(_) => "group",
                _ => "other",
            }),
            status = tracing::field::Empty,
            error.type = "none"
        );
        debug!("Queuing message for user {}", user_id);

        let mut queued_message = QueuedMessage::new(
            message.clone(),
            user_id,
            matches!(message.message_type, MessageType::Command), // Commands require confirmation
        );

        queued_message.authorized_account = Some(protocol_user_id);
        queued_message.prepared = prepared;

        {
            let mut queues = self.delivery.message_queues.write().await;
            let user_queue = queues.entry(user_id).or_default();

            // Check queue size limit
            let mut replaced = false;
            if user_queue.len() >= self.delivery.config.max_queued_messages_per_user {
                warn!(
                    "Message queue full for user {}, dropping oldest message",
                    user_id
                );
                replaced = user_queue.pop_front().is_some();
            }

            user_queue.push_back(queued_message);
            if !replaced {
                self.delivery.stats.write().await.messages_queued += 1;
            }
        }

        queue_span.record("status", tracing::field::display("queued"));
        debug!("Message queued for user {}", user_id);
        Ok(())
    }

    /// Attempts queued delivery when the caller explicitly requests it.
    pub async fn process_queued_messages(&self, user_id: i64) -> ProtocolResult<usize> {
        self.delivery.process_queued_messages(user_id, false).await
    }

    /// Gets current delivery statistics
    pub async fn get_stats(&self) -> DeliveryStats {
        let stats = self.delivery.stats.read().await;
        stats.clone()
    }

    /// Gets the number of queued messages for a user
    pub async fn get_queue_size(&self, user_id: i64) -> usize {
        let queues = self.delivery.message_queues.read().await;
        queues.get(&user_id).map(|q| q.len()).unwrap_or(0)
    }

    /// Gets total number of queued messages across all users
    pub async fn get_total_queue_size(&self) -> usize {
        let queues = self.delivery.message_queues.read().await;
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
                    stats.write().await.messages_queued = total_queued as u64;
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
    pub async fn get_ordering_stats(&self) -> OrderingStats {
        self.ordering_manager.get_stats().await
    }

    /// Gets the number of pending messages for ordering for a user
    pub async fn get_pending_ordering_count(&self, user_id: i64) -> usize {
        match self.delivery.host.protocol_user_id(user_id) {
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
        match self.delivery.host.protocol_user_id(user_id) {
            Some(protocol_user_id) => {
                self.ordering_manager
                    .flush_pending_messages(protocol_user_id)
                    .await
            }
            None => Vec::new(),
        }
    }
}

impl QueuedDeliveryState {
    /// Runs periodic retries with bounded concurrency and no catch-up bursts.
    fn spawn_retry_worker(self: Arc<Self>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval_at(
                tokio::time::Instant::now() + RETRY_SCAN_INTERVAL,
                RETRY_SCAN_INTERVAL,
            );
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                let users: Vec<i64> = self
                    .message_queues
                    .read()
                    .await
                    .iter()
                    .filter_map(|(&user_id, queue)| (!queue.is_empty()).then_some(user_id))
                    .collect();
                let delivery = self.as_ref();
                stream::iter(users)
                    .for_each_concurrent(MAX_CONCURRENT_RETRY_QUEUES, |user_id| async move {
                        if let Err(error) = delivery.process_queued_messages(user_id, true).await {
                            warn!(user_id, %error, "Automatic queued delivery failed");
                        }
                    })
                    .await;
            }
        })
    }

    /// Probes only applications with due notices for the originally authorized account.
    async fn ready_retry_apps(&self, user_id: i64, protocol_user_id: i64) -> HashSet<Option<i64>> {
        let apps: HashSet<_> = self
            .message_queues
            .read()
            .await
            .get(&user_id)
            .into_iter()
            .flatten()
            .filter(|queued| {
                queued.authorized_account == Some(protocol_user_id)
                    && !queued.is_expired(self.config.message_expiration)
                    && queued.retry_due(&self.config)
            })
            .map(QueuedMessage::delivery_app)
            .collect();
        let mut ready = HashSet::new();
        for app_id in apps {
            if self
                .host
                .user_delivery_is_ready(protocol_user_id, app_id)
                .await
            {
                ready.insert(app_id);
            }
        }
        ready
    }

    /// Prepares the update once and makes a delivery attempt using that same packet.
    async fn deliver_to_user(
        &self,
        protocol_user_id: i64,
        message: &Message,
        prepared: &mut Option<PreparedUserDelivery>,
    ) -> ProtocolResult<bool> {
        let delivery = match prepared {
            Some(delivery) => delivery,
            None => prepared.insert(
                self.host
                    .prepare_user_delivery(protocol_user_id, message)
                    .await?,
            ),
        };
        let reached = self.host.send_user_delivery(delivery).await?;
        debug!(
            protocol_user_id,
            reached, "Completed portable user delivery"
        );
        Ok(reached > 0)
    }

    /// Attempts queued delivery after a connection becomes available.
    async fn process_queued_messages(
        &self,
        user_id: i64,
        require_ready: bool,
    ) -> ProtocolResult<usize> {
        let Some(protocol_user_id) = self.host.protocol_user_id(user_id) else {
            return Ok(0);
        };
        let ready_apps = if require_ready {
            let ready = self.ready_retry_apps(user_id, protocol_user_id).await;
            if ready.is_empty() {
                return Ok(0);
            }
            Some(ready)
        } else {
            None
        };
        let mut ready = Vec::new();
        let mut failed = 0;
        {
            let mut queues = self.message_queues.write().await;
            let Some(queue) = queues.get_mut(&user_id) else {
                return Ok(0);
            };
            let before = queue.len();
            for _ in 0..before {
                let Some(message) = queue.pop_front() else {
                    break;
                };
                if message.is_expired(self.config.message_expiration) {
                    continue;
                }
                if message.authorized_account != Some(protocol_user_id) {
                    failed += 1;
                    continue;
                }
                if message.retry_due(&self.config)
                    && ready_apps
                        .as_ref()
                        .is_none_or(|apps| apps.contains(&message.delivery_app()))
                {
                    ready.push(message);
                } else {
                    queue.push_back(message);
                }
            }
            let mut stats = self.stats.write().await;
            stats.messages_queued = stats
                .messages_queued
                .saturating_sub((before - queue.len()) as u64);
            stats.messages_failed += failed;
        }
        if ready.is_empty() {
            return Ok(0);
        }

        let mut delivered = 0;
        let mut failed = 0;
        let mut retry = Vec::new();
        for mut queued in ready {
            queued.mark_attempt();
            let result = self
                .deliver_to_user(protocol_user_id, &queued.message, &mut queued.prepared)
                .await;
            if let Err(error) = &result {
                warn!(user_id, %error, "Queued message delivery failed");
            }
            if matches!(result, Ok(true)) {
                delivered += 1;
            } else if queued.attempts < self.config.max_retry_attempts {
                retry.push(queued);
            } else {
                failed += 1;
            }
        }

        let mut queues = self.message_queues.write().await;
        let queue = queues.entry(user_id).or_default();
        let available = self
            .config
            .max_queued_messages_per_user
            .max(1)
            .saturating_sub(queue.len());
        let requeued = available.min(retry.len());
        failed += retry.len() - requeued;
        queue.extend(retry.into_iter().take(requeued));
        let mut stats = self.stats.write().await;
        stats.messages_delivered += delivered as u64;
        stats.messages_failed += failed as u64;
        stats.messages_queued += requeued as u64;
        Ok(delivered)
    }
}

/// Preserves labeling of historical offline queue metrics for unscoped channel topics.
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
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::Subscriber;
    use tracing_subscriber::layer::{Context as LayerContext, SubscriberExt};
    use tracing_subscriber::Layer;
    use uuid::Uuid;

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

    #[derive(Default)]
    struct TestRouterHost {
        user_ids: HashMap<i64, i64>,
        subscriptions: HashMap<String, Vec<i64>>,
        channel_broadcast: Mutex<Option<(ChannelTopic, Vec<i64>)>>,
        user_preparations: Mutex<Vec<i64>>,
        user_broadcasts: Mutex<Vec<i64>>,
        devices_reached: AtomicUsize,
    }

    #[async_trait]
    impl MessageRouterHost for TestRouterHost {
        fn protocol_user_id(&self, user_id: i64) -> Option<i64> {
            self.user_ids.get(&user_id).copied()
        }

        fn topic_subscribers(&self, topic: &str) -> Vec<i64> {
            self.subscriptions.get(topic).cloned().unwrap_or_default()
        }

        fn connected_user_ids(&self) -> Vec<i64> {
            self.user_ids.keys().copied().collect()
        }

        async fn can_send_to_target(
            &self,
            _sender_id: i64,
            target: &MessageTarget,
            app_id: Option<i64>,
        ) -> bool {
            match target {
                MessageTarget::Group(group) => group == "channel:7:42" && app_id == Some(7),
                MessageTarget::Role(role) => role == "support" && app_id.is_none(),
                _ => false,
            }
        }

        async fn can_receive_message_type(&self, user_id: i64, message_type: &MessageType) -> bool {
            self.user_ids.values().any(|account| *account == user_id)
                && *message_type == MessageType::Notification
        }

        async fn prepare_user_delivery(
            &self,
            protocol_user_id: i64,
            _message: &Message,
        ) -> ProtocolResult<PreparedUserDelivery> {
            self.user_preparations
                .lock()
                .unwrap()
                .push(protocol_user_id);
            Ok(PreparedUserDelivery {
                app_id: 7,
                protocol_user_id,
                updates: UkUpdates::default(),
            })
        }

        async fn user_delivery_is_ready(
            &self,
            _protocol_user_id: i64,
            app_id: Option<i64>,
        ) -> bool {
            app_id.is_none_or(|app| app == 7) && self.devices_reached.load(Ordering::Relaxed) > 0
        }

        async fn send_user_delivery(
            &self,
            delivery: &PreparedUserDelivery,
        ) -> ProtocolResult<usize> {
            self.user_broadcasts
                .lock()
                .unwrap()
                .push(delivery.protocol_user_id);
            Ok(self.devices_reached.load(Ordering::Relaxed))
        }

        async fn broadcast_to_channel(
            &self,
            channel: ChannelTopic,
            protocol_user_ids: &[i64],
            _content: &str,
        ) -> ProtocolResult<usize> {
            *self.channel_broadcast.lock().unwrap() = Some((channel, protocol_user_ids.to_vec()));
            Ok(protocol_user_ids.len())
        }
    }

    /// Builds the reusable router with a local host.
    async fn create_test_router() -> ProtocolResult<MessageRouter> {
        MessageRouter::new(
            MessageRouterConfig::default(),
            Arc::new(TestRouterHost::default()),
        )
        .await
    }

    #[tokio::test]
    async fn test_message_router_creation() {
        let router = create_test_router().await;
        assert!(router.is_ok());
    }

    /// A role notice reaches the authorized protocol account on its first route.
    #[tokio::test]
    async fn should_deliver_first_role_notice_to_mapped_protocol_account() {
        let host = Arc::new(TestRouterHost {
            user_ids: HashMap::from([(102, 502)]),
            subscriptions: HashMap::from([
                ("support".into(), vec![102]),
                ("role:support".into(), vec![102]),
            ]),
            devices_reached: AtomicUsize::new(1),
            ..Default::default()
        });
        let router = MessageRouter::new(MessageRouterConfig::default(), host.clone())
            .await
            .unwrap();
        let delivered = router
            .route_message(Message {
                id: Uuid::new_v4(),
                message_type: MessageType::Notification,
                sender: Some(101),
                target: MessageTarget::Role("support".into()),
                content: "first role notice".into(),
                timestamp: chrono::Utc::now(),
                required_permissions: vec![],
            })
            .await
            .unwrap();

        assert_eq!(delivered, 1);
        assert_eq!(*host.user_broadcasts.lock().unwrap(), vec![502]);
        assert_eq!(router.get_pending_ordering_count(102).await, 0);
    }

    /// The router owns retries and uses the original packet when a recipient becomes ready.
    #[tokio::test(start_paused = true)]
    async fn should_retry_queued_role_notice_when_connection_becomes_ready() {
        let host = Arc::new(TestRouterHost {
            user_ids: HashMap::from([(102, 502)]),
            subscriptions: HashMap::from([("role:support".into(), vec![102])]),
            ..Default::default()
        });
        let router = MessageRouter::new(MessageRouterConfig::default(), host.clone())
            .await
            .unwrap();
        let message = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: Some(101),
            target: MessageTarget::Role("support".into()),
            content: "retry when ready".into(),
            timestamp: chrono::Utc::now(),
            required_permissions: vec![],
        };
        assert_eq!(router.route_message(message).await.unwrap(), 0);
        assert_eq!(router.get_queue_size(102).await, 1);

        tokio::time::sleep(Duration::from_secs(20)).await;
        assert_eq!(*host.user_broadcasts.lock().unwrap(), vec![502]);
        assert_eq!(router.get_queue_size(102).await, 1);

        router.stop_queue_retries().await;
        host.devices_reached.store(1, Ordering::Relaxed);
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(router.get_queue_size(102).await, 1);
        router.start_queue_retries();
        router.start_queue_retries();
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(router.get_queue_size(102).await, 0);
        assert_eq!(*host.user_broadcasts.lock().unwrap(), vec![502, 502]);
        assert_eq!(*host.user_preparations.lock().unwrap(), vec![502]);
    }

    /// An offline attempt keeps the notice queued and leaves the next attempt to the retry delay.
    #[tokio::test]
    async fn should_keep_failed_delivery_until_the_next_retry_is_due() {
        let host = Arc::new(TestRouterHost {
            user_ids: HashMap::from([(102, 502)]),
            subscriptions: HashMap::from([("role:support".into(), vec![102])]),
            ..Default::default()
        });
        let router = MessageRouter::new(
            MessageRouterConfig {
                max_retry_attempts: 2,
                ..MessageRouterConfig::default()
            },
            host.clone(),
        )
        .await
        .unwrap();
        assert_eq!(
            router
                .route_message(Message {
                    id: Uuid::new_v4(),
                    message_type: MessageType::Notification,
                    sender: Some(101),
                    target: MessageTarget::Role("support".into()),
                    content: "offline role notice".into(),
                    timestamp: chrono::Utc::now(),
                    required_permissions: vec![],
                })
                .await
                .unwrap(),
            0
        );
        assert_eq!(router.get_queue_size(102).await, 1);
        assert_eq!(router.process_queued_messages(102).await.unwrap(), 0);
        assert_eq!(router.get_queue_size(102).await, 1);
        assert_eq!(router.process_queued_messages(102).await.unwrap(), 0);
        assert_eq!(*host.user_broadcasts.lock().unwrap(), vec![502, 502]);
        assert_eq!(*host.user_preparations.lock().unwrap(), vec![502]);
        assert_eq!(router.get_stats().await.messages_queued, 1);

        {
            let mut queues = router.delivery.message_queues.write().await;
            queues
                .get_mut(&102)
                .unwrap()
                .front_mut()
                .unwrap()
                .last_attempt = Some(Instant::now() - router.delivery.config.retry_delay);
        }
        assert_eq!(router.process_queued_messages(102).await.unwrap(), 0);
        assert_eq!(*host.user_broadcasts.lock().unwrap(), vec![502, 502, 502]);
        assert_eq!(*host.user_preparations.lock().unwrap(), vec![502]);
        assert_eq!(router.get_queue_size(102).await, 0);
        let stats = router.get_stats().await;
        assert_eq!(stats.messages_queued, 0);
        assert_eq!(stats.messages_failed, 1);
    }

    /// Stopping the router releases its periodic queue cleanup.
    #[tokio::test]
    async fn should_stop_queue_cleanup_when_router_is_dropped() {
        let router = create_test_router().await.unwrap();
        let cleanup = router.cleanup_handle.abort_handle();
        let retry = router.retry_handle.lock().as_ref().unwrap().abort_handle();
        drop(router);

        tokio::time::timeout(Duration::from_secs(1), async {
            while !cleanup.is_finished() || !retry.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("queue cleanup should stop when its router is dropped");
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

        let result = router
            .queue_message_for_user(user_id, user_id, &message, None)
            .await;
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
            .queue_message_for_user(1001, 1001, &message, None)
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
        let target = MessageTarget::User(protocol_user_id);
        let result = router.resolve_message_targets(&target).await;

        assert!(result.is_ok());
        let users = result.unwrap();
        assert_eq!(users.len(), 1);
        assert_eq!(users[0], protocol_user_id);
    }

    /// The same app scope reaches authorization and the channel transport.
    #[tokio::test]
    async fn should_route_channel_using_its_app_and_mapped_protocol_accounts() {
        let host = Arc::new(TestRouterHost {
            user_ids: HashMap::from([(100, 101), (102, 103)]),
            subscriptions: HashMap::from([("channel:7:42".into(), vec![100, 99, 102])]),
            ..Default::default()
        });
        let router = MessageRouter::new(MessageRouterConfig::default(), host.clone())
            .await
            .unwrap();
        let delivered = router
            .route_message(Message {
                id: Uuid::new_v4(),
                message_type: MessageType::Notification,
                sender: Some(90),
                target: MessageTarget::Group("channel:7:42".into()),
                content: "channel update".into(),
                timestamp: chrono::Utc::now(),
                required_permissions: vec![],
            })
            .await
            .unwrap();

        assert_eq!(delivered, 2);
        assert_eq!(
            *host.channel_broadcast.lock().unwrap(),
            Some((ChannelTopic::new(7, 42).unwrap(), vec![101, 103]))
        );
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
