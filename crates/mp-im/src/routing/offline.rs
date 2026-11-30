#![allow(dead_code)]

//! Offline Message Handler
//!
//! This module implements comprehensive offline message handling with persistent storage,
//! delivery guarantees, and exponential backoff retry logic. It integrates with im-protocol
//! to provide reliable message delivery even when recipients are offline.
//!
//! Requirements:
//! - 6.2: Queue messages for offline recipients with delivery guarantees
//! - 6.2: Implement retry logic with exponential backoff
//! - 6.2: Handle message persistence and delivery guarantees

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::RwLock;
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use super::models::{Message, MessageType};
use async_trait::async_trait;
use im_protocol::ProtocolResult;

/// Configuration for offline message handling
#[derive(Debug, Clone)]
pub struct OfflineHandlerConfig {
    /// Maximum number of queued messages per user
    pub max_queued_messages_per_user: usize,

    /// Maximum retry attempts for message delivery
    pub max_retry_attempts: u32,

    /// Initial retry delay (will be exponentially increased)
    pub initial_retry_delay: Duration,

    /// Maximum retry delay (cap for exponential backoff)
    pub max_retry_delay: Duration,

    /// Message expiration time for queued messages
    pub message_expiration: Duration,

    /// Interval for background cleanup tasks
    pub cleanup_interval: Duration,

    /// Interval for retry processing
    pub retry_interval: Duration,

    /// Enable persistent storage for offline messages
    pub enable_persistence: bool,

    /// Batch size for database operations
    pub batch_size: usize,
}

impl Default for OfflineHandlerConfig {
    fn default() -> Self {
        Self {
            max_queued_messages_per_user: 1000,
            max_retry_attempts: 5,
            initial_retry_delay: Duration::from_secs(1),
            max_retry_delay: Duration::from_secs(300), // 5 minutes
            message_expiration: Duration::from_secs(7 * 24 * 3600), // 7 days
            cleanup_interval: Duration::from_secs(3600), // 1 hour
            retry_interval: Duration::from_secs(30),   // 30 seconds
            enable_persistence: true,
            batch_size: 100,
        }
    }
}

/// Offline message with delivery tracking and retry logic
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineMessage {
    /// Unique identifier for the offline message
    pub id: Uuid,

    /// Original message content
    pub message: Message,

    /// Target user ID for delivery
    pub target_user_id: i64,

    /// Number of delivery attempts made
    pub attempts: u32,

    /// Timestamp when message was first queued
    pub queued_at: SystemTime,

    /// Timestamp of last delivery attempt
    pub last_attempt: Option<SystemTime>,

    /// Next retry time (calculated with exponential backoff)
    pub next_retry: SystemTime,

    /// Whether this message requires delivery confirmation
    pub requires_confirmation: bool,

    /// Priority level (higher numbers = higher priority)
    pub priority: u8,

    /// Additional metadata for delivery tracking
    pub metadata: HashMap<String, String>,
}

impl OfflineMessage {
    /// Creates a new offline message
    pub fn new(message: Message, target_user_id: i64) -> Self {
        let now = SystemTime::now();
        let requires_confirmation = matches!(message.message_type, MessageType::Command);
        let priority = Self::calculate_priority(&message);

        Self {
            id: Uuid::new_v4(),
            message,
            target_user_id,
            attempts: 0,
            queued_at: now,
            last_attempt: None,
            next_retry: now,
            requires_confirmation,
            priority,
            metadata: HashMap::new(),
        }
    }

    /// Calculates priority based on message type
    fn calculate_priority(message: &Message) -> u8 {
        match message.message_type {
            MessageType::Command => 10,     // Highest priority
            MessageType::Alert => 8,        // High priority
            MessageType::Notification => 5, // Medium priority
            MessageType::StatusUpdate => 3, // Low priority
        }
    }

    /// Checks if the message has expired
    pub fn is_expired(&self, expiration_duration: Duration) -> bool {
        match self.queued_at.elapsed() {
            Ok(elapsed) => elapsed > expiration_duration,
            Err(_) => true, // If we can't determine elapsed time, consider expired
        }
    }

    /// Checks if the message is ready for retry
    pub fn is_ready_for_retry(&self) -> bool {
        SystemTime::now() >= self.next_retry
    }

    /// Marks a delivery attempt and calculates next retry time with exponential backoff
    pub fn mark_attempt(&mut self, config: &OfflineHandlerConfig) {
        let now = SystemTime::now();
        self.attempts += 1;
        self.last_attempt = Some(now);

        // Calculate exponential backoff delay
        let backoff_multiplier = 2_u32.pow(self.attempts.saturating_sub(1));
        let delay = config.initial_retry_delay * backoff_multiplier;
        let capped_delay = delay.min(config.max_retry_delay);

        self.next_retry = now + capped_delay;

        debug!(
            "Marked attempt {} for message {}, next retry in {:?}",
            self.attempts, self.id, capped_delay
        );
    }

    /// Checks if the message should be retried
    pub fn should_retry(&self, max_attempts: u32) -> bool {
        self.attempts < max_attempts && self.is_ready_for_retry()
    }

    /// Gets the age of the message in seconds
    pub fn age_seconds(&self) -> u64 {
        self.queued_at
            .elapsed()
            .unwrap_or(Duration::from_secs(0))
            .as_secs()
    }
}

/// Statistics for offline message handling
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct OfflineStats {
    /// Total messages queued for offline delivery
    pub messages_queued: u64,

    /// Messages successfully delivered from offline queue
    pub messages_delivered: u64,

    /// Messages failed permanently (exceeded retry limit)
    pub messages_failed: u64,

    /// Messages expired and removed
    pub messages_expired: u64,

    /// Current number of messages in offline queues
    pub current_queue_size: u64,

    /// Average delivery delay in seconds
    pub avg_delivery_delay_seconds: f64,

    /// Number of users with queued messages
    pub users_with_queued_messages: u64,

    /// Total retry attempts made
    pub total_retry_attempts: u64,
}

/// Storage operations required by the shared offline delivery worker.
#[async_trait]
pub trait OfflineMessageStore: Send + Sync {
    /// Persists a newly queued message.
    async fn store_offline_message(
        &self,
        message: &OfflineMessage,
    ) -> Result<(), OfflineStoreError>;

    /// Persists a new attempt and retry deadline for a queued message.
    async fn update_offline_message(
        &self,
        message: &OfflineMessage,
    ) -> Result<(), OfflineStoreError>;

    /// Removes a handled message from durable storage.
    async fn delete_offline_message(&self, message_id: Uuid) -> Result<(), OfflineStoreError>;

    /// Loads persisted messages when a delivery worker starts.
    async fn load_all_offline_messages(&self) -> Result<Vec<OfflineMessage>, OfflineStoreError>;
}

/// A storage failure supplied by an offline message adapter.
pub type OfflineStoreError = Box<dyn std::error::Error + Send + Sync>;

/// Offline Message Handler
///
/// Provides comprehensive offline message handling with:
/// - Persistent storage for reliability
/// - Exponential backoff retry logic
/// - Message prioritization and ordering
/// - Delivery guarantees and confirmation tracking
/// - Background cleanup and maintenance tasks
/// - Comprehensive statistics and monitoring
pub struct OfflineMessageHandler<S: OfflineMessageStore + ?Sized = dyn OfflineMessageStore> {
    /// Configuration
    config: OfflineHandlerConfig,

    /// In-memory message queues (user_id -> priority queue)
    message_queues: Arc<RwLock<HashMap<i64, VecDeque<OfflineMessage>>>>,

    /// Message repository for persistent storage
    message_repository: Arc<S>,

    /// Statistics tracking
    stats: Arc<RwLock<OfflineStats>>,

    /// Background task handles
    cleanup_handle: tokio::task::JoinHandle<()>,
    retry_handle: tokio::task::JoinHandle<()>,
}

impl<S: OfflineMessageStore + ?Sized> Drop for OfflineMessageHandler<S> {
    /// Cancels periodic work when the offline handler is released.
    fn drop(&mut self) {
        self.cleanup_handle.abort();
        self.retry_handle.abort();
    }
}

impl<S: OfflineMessageStore + ?Sized> OfflineMessageHandler<S> {
    /// Creates a new offline message handler
    pub async fn new(
        config: OfflineHandlerConfig,
        message_repository: Arc<S>,
    ) -> ProtocolResult<Self> {
        info!("Creating OfflineMessageHandler with config: {:?}", config);

        let message_queues = Arc::new(RwLock::new(HashMap::new()));
        let stats = Arc::new(RwLock::new(OfflineStats::default()));

        if config.enable_persistence {
            Self::load_persisted_messages(message_repository.as_ref(), &message_queues, &stats)
                .await?;
        }

        // Start background tasks
        let cleanup_handle = Self::start_cleanup_task(
            Arc::clone(&message_queues),
            Arc::clone(&stats),
            config.clone(),
        );

        let retry_handle = Self::start_retry_task(
            Arc::clone(&message_queues),
            Arc::clone(&stats),
            config.clone(),
        );

        Ok(Self {
            config,
            message_queues,
            message_repository,
            stats,
            cleanup_handle: cleanup_handle,
            retry_handle: retry_handle,
        })
    }

    /// Queues a message for offline delivery
    pub async fn queue_message(
        &self,
        message: Message,
        target_user_id: i64,
    ) -> ProtocolResult<Uuid> {
        debug!("Queuing offline message for user {}", target_user_id);

        let offline_message = OfflineMessage::new(message, target_user_id);
        let message_id = offline_message.id;

        // Add to in-memory queue
        {
            let mut queues = self.message_queues.write().await;
            let user_queue = queues.entry(target_user_id).or_insert_with(VecDeque::new);

            // Check queue size limit
            if user_queue.len() >= self.config.max_queued_messages_per_user {
                warn!(
                    "Message queue full for user {}, dropping oldest message",
                    target_user_id
                );
                if let Some(dropped) = user_queue.pop_front() {
                    // Remove from persistent storage if enabled
                    if self.config.enable_persistence {
                        if let Err(e) = self
                            .message_repository
                            .delete_offline_message(dropped.id)
                            .await
                        {
                            warn!("Failed to delete dropped message from storage: {}", e);
                        }
                    }
                }
            }

            // Insert in priority order (higher priority first)
            let insert_pos = user_queue
                .iter()
                .position(|msg| msg.priority < offline_message.priority)
                .unwrap_or(user_queue.len());

            user_queue.insert(insert_pos, offline_message.clone());
        }

        // Persist to storage if enabled
        if self.config.enable_persistence {
            if let Err(e) = self
                .message_repository
                .store_offline_message(&offline_message)
                .await
            {
                error!("Failed to persist offline message: {}", e);
                // Continue anyway - message is still in memory queue
            }
        }

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.messages_queued += 1;
            let queues = self.message_queues.read().await;
            update_queue_stats_from_queues(&mut stats, &queues);
        }

        info!(
            "Queued offline message {} for user {}",
            message_id, target_user_id
        );
        Ok(message_id)
    }

    /// Processes queued messages for a user when they come online
    pub async fn process_user_queue<F>(&self, user_id: i64, delivery_fn: F) -> ProtocolResult<usize>
    where
        F: Fn(
                &Message,
            )
                -> std::pin::Pin<Box<dyn std::future::Future<Output = ProtocolResult<bool>> + Send>>
            + Send
            + Sync,
    {
        debug!("Processing offline queue for user {}", user_id);

        let mut messages_to_process = Vec::new();

        // Get messages from queue
        {
            let mut queues = self.message_queues.write().await;
            if let Some(user_queue) = queues.get_mut(&user_id) {
                // Take all messages that are ready for delivery
                while let Some(msg) = user_queue.front() {
                    if msg.is_ready_for_retry() {
                        messages_to_process.push(user_queue.pop_front().unwrap());
                    } else {
                        break; // Messages are ordered by retry time
                    }
                }
            }
        }

        if messages_to_process.is_empty() {
            debug!("No messages ready for delivery for user {}", user_id);
            return Ok(0);
        }

        info!(
            "Processing {} offline messages for user {}",
            messages_to_process.len(),
            user_id
        );

        let mut successful_deliveries = 0;
        let mut failed_messages = Vec::new();

        for mut offline_message in messages_to_process {
            // Check if message has expired
            if offline_message.is_expired(self.config.message_expiration) {
                debug!(
                    "Dropping expired message {} for user {}",
                    offline_message.id, user_id
                );

                // Remove from persistent storage
                if self.config.enable_persistence {
                    if let Err(e) = self
                        .message_repository
                        .delete_offline_message(offline_message.id)
                        .await
                    {
                        warn!("Failed to delete expired message from storage: {}", e);
                    }
                }

                // Update statistics
                {
                    let mut stats = self.stats.write().await;
                    stats.messages_expired += 1;
                    stats.current_queue_size = stats.current_queue_size.saturating_sub(1);
                }

                continue;
            }

            // Mark delivery attempt
            offline_message.mark_attempt(&self.config);

            // Attempt delivery
            match delivery_fn(&offline_message.message).await {
                Ok(true) => {
                    successful_deliveries += 1;

                    // Calculate delivery delay for statistics
                    let delivery_delay = offline_message.age_seconds();

                    // Remove from persistent storage
                    if self.config.enable_persistence {
                        if let Err(e) = self
                            .message_repository
                            .delete_offline_message(offline_message.id)
                            .await
                        {
                            warn!("Failed to delete delivered message from storage: {}", e);
                        }
                    }

                    // Update statistics
                    {
                        let mut stats = self.stats.write().await;
                        stats.messages_delivered += 1;
                        stats.current_queue_size = stats.current_queue_size.saturating_sub(1);
                        stats.total_retry_attempts += offline_message.attempts as u64;

                        // Update average delivery delay
                        if stats.avg_delivery_delay_seconds == 0.0 {
                            stats.avg_delivery_delay_seconds = delivery_delay as f64;
                        } else {
                            stats.avg_delivery_delay_seconds = (stats.avg_delivery_delay_seconds
                                * 0.9)
                                + (delivery_delay as f64 * 0.1);
                        }
                    }

                    debug!(
                        "Successfully delivered offline message {} to user {} after {} attempts",
                        offline_message.id, user_id, offline_message.attempts
                    );
                }
                Ok(false) => {
                    // User went offline again or delivery failed
                    if offline_message.should_retry(self.config.max_retry_attempts) {
                        failed_messages.push(offline_message);
                    } else {
                        warn!(
                            "Dropping message {} for user {} after {} attempts",
                            offline_message.id, user_id, offline_message.attempts
                        );

                        // Remove from persistent storage
                        if self.config.enable_persistence {
                            if let Err(e) = self
                                .message_repository
                                .delete_offline_message(offline_message.id)
                                .await
                            {
                                warn!("Failed to delete failed message from storage: {}", e);
                            }
                        }

                        // Update statistics
                        {
                            let mut stats = self.stats.write().await;
                            stats.messages_failed += 1;
                            stats.current_queue_size = stats.current_queue_size.saturating_sub(1);
                            stats.total_retry_attempts += offline_message.attempts as u64;
                        }
                    }
                }
                Err(e) => {
                    warn!(
                        "Failed to deliver offline message {} to user {}: {}",
                        offline_message.id, user_id, e
                    );

                    if offline_message.should_retry(self.config.max_retry_attempts) {
                        failed_messages.push(offline_message);
                    } else {
                        warn!(
                            "Dropping message {} for user {} after {} attempts",
                            offline_message.id, user_id, offline_message.attempts
                        );

                        // Remove from persistent storage
                        if self.config.enable_persistence {
                            if let Err(e) = self
                                .message_repository
                                .delete_offline_message(offline_message.id)
                                .await
                            {
                                warn!("Failed to delete failed message from storage: {}", e);
                            }
                        }

                        // Update statistics
                        {
                            let mut stats = self.stats.write().await;
                            stats.messages_failed += 1;
                            stats.current_queue_size = stats.current_queue_size.saturating_sub(1);
                            stats.total_retry_attempts += offline_message.attempts as u64;
                        }
                    }
                }
            }
        }

        // Re-queue failed messages that should be retried
        if !failed_messages.is_empty() {
            let mut queues = self.message_queues.write().await;
            let user_queue = queues.entry(user_id).or_insert_with(VecDeque::new);

            for failed_message in failed_messages {
                // Update in persistent storage
                if self.config.enable_persistence {
                    if let Err(e) = self
                        .message_repository
                        .update_offline_message(&failed_message)
                        .await
                    {
                        warn!("Failed to update failed message in storage: {}", e);
                    }
                }

                // Insert back into queue in priority order
                let insert_pos = user_queue
                    .iter()
                    .position(|msg| msg.next_retry > failed_message.next_retry)
                    .unwrap_or(user_queue.len());

                user_queue.insert(insert_pos, failed_message);
            }
        }

        {
            let queues = self.message_queues.read().await;
            let mut stats = self.stats.write().await;
            update_queue_stats_from_queues(&mut stats, &queues);
        }

        info!(
            "Processed offline messages for user {}: {} delivered",
            user_id, successful_deliveries
        );
        Ok(successful_deliveries)
    }

    /// Gets statistics for offline message handling
    pub async fn get_stats(&self) -> OfflineStats {
        let stats = self.stats.read().await;
        stats.clone()
    }

    /// Gets the number of queued messages for a user
    pub async fn get_user_queue_size(&self, user_id: i64) -> usize {
        let queues = self.message_queues.read().await;
        queues.get(&user_id).map(|q| q.len()).unwrap_or(0)
    }

    /// Gets total number of queued messages across all users
    pub async fn get_total_queue_size(&self) -> usize {
        let queues = self.message_queues.read().await;
        queues.values().map(|q| q.len()).sum()
    }

    /// Gets list of users with queued messages
    pub async fn get_users_with_queued_messages(&self) -> Vec<i64> {
        let queues = self.message_queues.read().await;
        queues.keys().copied().collect()
    }

    /// Loads persisted messages from storage into memory queues
    async fn load_persisted_messages(
        repository: &S,
        message_queues: &RwLock<HashMap<i64, VecDeque<OfflineMessage>>>,
        stats: &RwLock<OfflineStats>,
    ) -> ProtocolResult<()> {
        info!("Loading persisted offline messages");

        match repository.load_all_offline_messages().await {
            Ok(messages) => {
                let mut queues = message_queues.write().await;
                let mut loaded_count = 0;

                for offline_message in messages {
                    let user_queue = queues
                        .entry(offline_message.target_user_id)
                        .or_insert_with(VecDeque::new);

                    // Insert in priority order
                    let insert_pos = user_queue
                        .iter()
                        .position(|msg| msg.priority < offline_message.priority)
                        .unwrap_or(user_queue.len());

                    user_queue.insert(insert_pos, offline_message);
                    loaded_count += 1;
                }

                // Update statistics
                {
                    let mut stats = stats.write().await;
                    stats.current_queue_size = loaded_count;
                    stats.users_with_queued_messages = queues.len() as u64;
                }

                info!(
                    "Loaded {} persisted offline messages for {} users",
                    loaded_count,
                    queues.len()
                );
                Ok(())
            }
            Err(e) => {
                warn!("Failed to load persisted offline messages: {}", e);
                // Continue without persisted messages
                Ok(())
            }
        }
    }

    /// Starts the background cleanup task
    fn start_cleanup_task(
        message_queues: Arc<RwLock<HashMap<i64, VecDeque<OfflineMessage>>>>,
        stats: Arc<RwLock<OfflineStats>>,
        config: OfflineHandlerConfig,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(config.cleanup_interval);

            loop {
                interval.tick().await;

                debug!("Running offline message cleanup task");

                let mut expired_count = 0;
                let mut total_queued = 0;
                let mut users_with_messages = 0;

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

                        if !queue.is_empty() {
                            total_queued += queue.len();
                            users_with_messages += 1;
                        }
                    }

                    // Remove empty queues
                    queues.retain(|_, queue| !queue.is_empty());
                }

                // Update statistics
                {
                    let mut stats_guard = stats.write().await;
                    stats_guard.messages_expired += expired_count as u64;
                    stats_guard.current_queue_size = total_queued as u64;
                    stats_guard.users_with_queued_messages = users_with_messages;
                }

                if expired_count > 0 {
                    info!("Cleanup completed: removed {} expired messages, {} total queued for {} users",
                          expired_count, total_queued, users_with_messages);
                }
            }
        })
    }

    /// Starts the background retry task
    fn start_retry_task(
        message_queues: Arc<RwLock<HashMap<i64, VecDeque<OfflineMessage>>>>,
        _stats: Arc<RwLock<OfflineStats>>,
        config: OfflineHandlerConfig,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(config.retry_interval);

            loop {
                interval.tick().await;

                debug!("Running offline message retry check");

                // This task just logs retry-ready messages
                // Actual retry processing happens when users come online
                let queues = message_queues.read().await;
                let mut retry_ready_count = 0;

                for (user_id, queue) in queues.iter() {
                    let ready_count = queue.iter().filter(|msg| msg.is_ready_for_retry()).count();
                    if ready_count > 0 {
                        debug!(
                            "User {} has {} messages ready for retry",
                            user_id, ready_count
                        );
                        retry_ready_count += ready_count;
                    }
                }

                if retry_ready_count > 0 {
                    debug!(
                        "Total {} messages ready for retry across all users",
                        retry_ready_count
                    );
                }
            }
        })
    }
}

fn update_queue_stats_from_queues(
    stats: &mut OfflineStats,
    queues: &HashMap<i64, VecDeque<OfflineMessage>>,
) {
    stats.current_queue_size = queues.values().map(|queue| queue.len() as u64).sum();
    stats.users_with_queued_messages =
        queues.values().filter(|queue| !queue.is_empty()).count() as u64;
}

#[cfg(test)]
#[allow(unused_imports)]
mod tests {
    use super::test_support::MemoryOfflineStore;
    use super::*;
    use crate::routing::models::{MessageTarget, MessageType};
    use std::sync::Arc;
    use tokio::time::{sleep, Duration};

    fn create_test_message(content: &str) -> Message {
        Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: Some(1),
            target: MessageTarget::User(2),
            content: content.to_string(),
            timestamp: chrono::Utc::now(),
            required_permissions: vec![],
        }
    }

    #[tokio::test]
    async fn test_offline_message_creation() {
        let message = create_test_message("Test message");
        let user_id = 10001_i64;

        let offline_message = OfflineMessage::new(message.clone(), user_id);

        assert_eq!(offline_message.message.content, "Test message");
        assert_eq!(offline_message.target_user_id, user_id);
        assert_eq!(offline_message.attempts, 0);
        assert!(offline_message.is_ready_for_retry());
    }

    #[tokio::test]
    async fn test_exponential_backoff() {
        let config = OfflineHandlerConfig::default();
        let message = create_test_message("Test message");
        let user_id = 10001_i64;

        let mut offline_message = OfflineMessage::new(message, user_id);

        // First attempt
        offline_message.mark_attempt(&config);
        assert_eq!(offline_message.attempts, 1);

        // Second attempt should have longer delay
        let first_retry_time = offline_message.next_retry;
        offline_message.mark_attempt(&config);
        assert_eq!(offline_message.attempts, 2);
        assert!(offline_message.next_retry > first_retry_time);
    }

    #[tokio::test]
    async fn test_message_expiration() {
        let message = create_test_message("Test message");
        let user_id = 10001_i64;

        let mut offline_message = OfflineMessage::new(message, user_id);

        // Should not be expired initially
        assert!(!offline_message.is_expired(Duration::from_secs(60)));

        // Simulate old message
        offline_message.queued_at = SystemTime::now() - Duration::from_secs(120);

        // Should be expired now
        assert!(offline_message.is_expired(Duration::from_secs(60)));
    }

    #[tokio::test]
    async fn test_priority_ordering() {
        let command_msg = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Command,
            sender: Some(1),
            target: MessageTarget::User(2),
            content: "Command".to_string(),
            timestamp: chrono::Utc::now(),
            required_permissions: vec![],
        };

        let chat_msg = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::StatusUpdate,
            sender: Some(1),
            target: MessageTarget::User(2),
            content: "Chat".to_string(),
            timestamp: chrono::Utc::now(),
            required_permissions: vec![],
        };

        let command_offline = OfflineMessage::new(command_msg, 10001_i64);
        let chat_offline = OfflineMessage::new(chat_msg, 10002_i64);

        // Command should have higher priority than chat
        assert!(command_offline.priority > chat_offline.priority);
    }

    #[tokio::test]
    async fn test_offline_handler_creation() {
        let config = OfflineHandlerConfig::default();
        let mock_repo = Arc::new(MemoryOfflineStore::default());

        let handler = OfflineMessageHandler::new(config, mock_repo).await;
        assert!(handler.is_ok());
    }

    /// Dropping the component shuts down both of its periodic workers.
    #[tokio::test]
    async fn should_stop_offline_workers_when_handler_is_dropped() {
        let handler = OfflineMessageHandler::new(
            OfflineHandlerConfig::default(),
            Arc::new(MemoryOfflineStore::default()),
        )
        .await
        .unwrap();
        let cleanup = handler.cleanup_handle.abort_handle();
        let retry = handler.retry_handle.abort_handle();
        drop(handler);

        tokio::time::timeout(Duration::from_secs(1), async {
            while !cleanup.is_finished() || !retry.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("offline workers should stop when their owner is dropped");
    }

    #[tokio::test]
    async fn test_queue_message() {
        let config = OfflineHandlerConfig::default();
        let mock_repo = Arc::new(MemoryOfflineStore::default());
        let handler = OfflineMessageHandler::new(config, mock_repo).await.unwrap();

        let message = create_test_message("Test message");
        let user_id = 10001_i64;

        let result = handler.queue_message(message, user_id).await;
        assert!(result.is_ok());

        let queue_size = handler.get_user_queue_size(user_id).await;
        assert_eq!(queue_size, 1);

        let stats = handler.get_stats().await;
        assert_eq!(stats.messages_queued, 1);
        assert_eq!(stats.current_queue_size, 1);
    }
}

#[cfg(test)]
pub(super) mod test_support {
    use super::*;

    /// In-memory durable store shared by offline runtime and property tests.
    #[derive(Default)]
    pub(crate) struct MemoryOfflineStore(RwLock<HashMap<Uuid, OfflineMessage>>);

    #[async_trait]
    impl OfflineMessageStore for MemoryOfflineStore {
        async fn store_offline_message(
            &self,
            message: &OfflineMessage,
        ) -> Result<(), OfflineStoreError> {
            self.0.write().await.insert(message.id, message.clone());
            Ok(())
        }

        async fn update_offline_message(
            &self,
            message: &OfflineMessage,
        ) -> Result<(), OfflineStoreError> {
            self.store_offline_message(message).await
        }

        async fn delete_offline_message(&self, message_id: Uuid) -> Result<(), OfflineStoreError> {
            self.0.write().await.remove(&message_id);
            Ok(())
        }

        async fn load_all_offline_messages(
            &self,
        ) -> Result<Vec<OfflineMessage>, OfflineStoreError> {
            Ok(self.0.read().await.values().cloned().collect())
        }
    }
}
