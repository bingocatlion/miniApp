#![allow(dead_code)]

//! Message Ordering and Deduplication Module
//!
//! This module implements comprehensive message ordering and deduplication functionality
//! to ensure proper message ordering across all transports and prevent duplicate message
//! delivery as required by the im-protocol integration.
//!
//! Requirements:
//! - 6.5: Ensure proper message ordering across all transports
//! - 6.5: Prevent duplicate message delivery
//! - 6.5: Handle out-of-order message reconciliation

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::RwLock;
use tracing::{debug, info, warn};
#[cfg(test)]
use uuid::Uuid;

use super::models::Message;

/// Configuration for message ordering and deduplication
#[derive(Debug, Clone)]
pub struct OrderingConfig {
    /// Maximum number of messages to track per user for deduplication
    pub max_tracked_messages_per_user: usize,

    /// Time window for message ordering (messages outside this window are considered ordered)
    pub ordering_window: Duration,

    /// Maximum time to wait for out-of-order messages before delivering
    pub max_wait_time: Duration,

    /// Cleanup interval for expired tracking data
    pub cleanup_interval: Duration,

    /// Enable debug logging for ordering operations
    pub debug_logging: bool,
}

impl Default for OrderingConfig {
    fn default() -> Self {
        Self {
            max_tracked_messages_per_user: 10000,
            ordering_window: Duration::from_secs(300), // 5 minutes
            max_wait_time: Duration::from_secs(30),    // 30 seconds
            cleanup_interval: Duration::from_secs(60), // 1 minute
            debug_logging: false,
        }
    }
}

/// Message with ordering metadata
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderedMessage {
    /// Original message
    pub message: Message,

    /// Sequence number for ordering (timestamp-based)
    pub sequence_number: u64,

    /// Transport type that delivered this message
    pub transport_type: TransportType,

    /// Timestamp when message was received by the ordering system
    pub received_at: SystemTime,

    /// Hash for deduplication
    pub message_hash: String,

    /// Whether this message has been delivered
    pub delivered: bool,
}

impl OrderedMessage {
    /// Creates a new ordered message
    pub fn new(message: Message, transport_type: TransportType) -> Self {
        let sequence_number = Self::generate_sequence_number(&message);
        let message_hash = Self::calculate_message_hash(&message);

        Self {
            message,
            sequence_number,
            transport_type,
            received_at: SystemTime::now(),
            message_hash,
            delivered: false,
        }
    }

    /// Generates a sequence number based on message timestamp and ID
    fn generate_sequence_number(message: &Message) -> u64 {
        // Use message timestamp as primary ordering, with message ID as tiebreaker
        let timestamp_ms = message.timestamp.timestamp_millis() as u64;
        let id_hash = message.id.as_u128() as u64;

        // Combine timestamp and ID hash for unique sequence number
        (timestamp_ms << 16) | (id_hash & 0xFFFF)
    }

    /// Calculates a hash for message deduplication
    ///
    /// This hash is based on message content, sender, timestamp, and target -
    /// but NOT the message ID, since duplicate messages should have the same
    /// content but different IDs.
    fn calculate_message_hash(message: &Message) -> String {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut hasher = DefaultHasher::new();
        // Do NOT hash message.id - it's always unique and prevents duplicate detection
        message.content.hash(&mut hasher);
        if let Some(sender) = message.sender {
            sender.hash(&mut hasher);
        }
        message.timestamp.timestamp().hash(&mut hasher);
        message.target.hash(&mut hasher);
        message.message_type.hash(&mut hasher);

        format!("{:x}", hasher.finish())
    }

    /// Checks if this message is a duplicate of another
    pub fn is_duplicate(&self, other: &OrderedMessage) -> bool {
        self.message_hash == other.message_hash
    }

    /// Checks if this message is expired based on the ordering window
    pub fn is_expired(&self, ordering_window: Duration) -> bool {
        match self.received_at.elapsed() {
            Ok(elapsed) => elapsed > ordering_window,
            Err(_) => true, // If we can't determine elapsed time, consider expired
        }
    }
}

/// Transport type for message ordering
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TransportType {
    /// TCP transport
    Tcp,
    /// WebSocket transport
    WebSocket,
    /// HTTP transport
    Http,
    /// Internal/Local transport
    Internal,
}

impl std::fmt::Display for TransportType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransportType::Tcp => write!(f, "TCP"),
            TransportType::WebSocket => write!(f, "WebSocket"),
            TransportType::Http => write!(f, "HTTP"),
            TransportType::Internal => write!(f, "Internal"),
        }
    }
}

/// User-specific message ordering state
#[derive(Debug)]
struct UserOrderingState {
    /// Messages waiting for ordering (sequence_number -> message)
    pending_messages: BTreeMap<u64, OrderedMessage>,

    /// Set of delivered message hashes for deduplication
    delivered_hashes: HashSet<String>,

    /// Last delivered sequence number
    last_delivered_sequence: u64,

    /// Timestamp of last activity for cleanup
    last_activity: SystemTime,
}

impl UserOrderingState {
    fn new() -> Self {
        Self {
            pending_messages: BTreeMap::new(),
            delivered_hashes: HashSet::new(),
            last_delivered_sequence: 0,
            last_activity: SystemTime::now(),
        }
    }

    /// Updates the last activity timestamp
    fn update_activity(&mut self) {
        self.last_activity = SystemTime::now();
    }

    /// Checks if this state is expired and can be cleaned up
    fn is_expired(&self, cleanup_threshold: Duration) -> bool {
        match self.last_activity.elapsed() {
            Ok(elapsed) => elapsed > cleanup_threshold,
            Err(_) => true,
        }
    }
}

/// Statistics for message ordering and deduplication
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct OrderingStats {
    /// Total messages processed
    pub messages_processed: u64,

    /// Messages delivered in order
    pub messages_delivered_in_order: u64,

    /// Messages delivered out of order (after reordering)
    pub messages_delivered_out_of_order: u64,

    /// Duplicate messages detected and dropped
    pub duplicate_messages_dropped: u64,

    /// Messages currently pending ordering
    pub messages_pending_ordering: u64,

    /// Average ordering delay in milliseconds
    pub avg_ordering_delay_ms: f64,

    /// Number of users with pending messages
    pub users_with_pending_messages: u64,

    /// Messages expired and dropped
    pub messages_expired: u64,
}

/// Message Ordering and Deduplication Manager
///
/// Provides comprehensive message ordering and deduplication with:
/// - Sequence-based message ordering across all transport types
/// - Hash-based deduplication to prevent duplicate delivery
/// - Out-of-order message reconciliation with configurable wait times
/// - Automatic cleanup of expired tracking data
/// - Comprehensive statistics and monitoring
/// - Thread-safe operation for concurrent access
pub struct MessageOrderingManager {
    /// Configuration
    config: OrderingConfig,

    /// Per-user ordering state (user_id -> state)
    user_states: Arc<RwLock<HashMap<i64, UserOrderingState>>>,

    /// Statistics tracking
    stats: Arc<RwLock<OrderingStats>>,

    /// Background task handles
    cleanup_handle: tokio::task::JoinHandle<()>,
}

impl Drop for MessageOrderingManager {
    /// Cancels periodic work when the last owner releases the ordering manager.
    fn drop(&mut self) {
        self.cleanup_handle.abort();
    }
}

impl MessageOrderingManager {
    /// Creates a new message ordering manager
    pub async fn new(config: OrderingConfig) -> Self {
        info!("Creating MessageOrderingManager with config: {:?}", config);

        let user_states = Arc::new(RwLock::new(HashMap::new()));
        let stats = Arc::new(RwLock::new(OrderingStats::default()));

        // Start background cleanup task
        let cleanup_handle =
            Self::start_cleanup_task(Arc::clone(&user_states), Arc::clone(&stats), config.clone());

        Self {
            config,
            user_states,
            stats,
            cleanup_handle: cleanup_handle,
        }
    }

    /// Processes a message for ordering and deduplication
    ///
    /// Returns a list of messages that are ready for delivery in the correct order.
    /// Messages may be held for ordering or dropped if they are duplicates.
    ///
    /// # Arguments
    /// * `message` - The message to process
    /// * `target_user_id` - The target user ID
    /// * `transport_type` - The transport type that delivered the message
    ///
    /// # Returns
    /// * `Ok(Vec<Message>)` - List of messages ready for delivery (may be empty)
    /// * `Err(String)` - Processing error
    pub async fn process_message(
        &self,
        message: Message,
        target_user_id: i64,
        transport_type: TransportType,
    ) -> Result<Vec<Message>, String> {
        if self.config.debug_logging {
            debug!(
                "Processing message for ordering: user={}, transport={}",
                target_user_id, transport_type
            );
        }

        let ordered_message = OrderedMessage::new(message, transport_type);

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.messages_processed += 1;
        }

        let mut user_states = self.user_states.write().await;
        let user_state = user_states
            .entry(target_user_id)
            .or_insert_with(UserOrderingState::new);
        user_state.update_activity();

        // Check for already delivered duplicates.
        if user_state
            .delivered_hashes
            .contains(&ordered_message.message_hash)
        {
            debug!(
                "Dropping duplicate message: hash={}",
                ordered_message.message_hash
            );

            // Update statistics
            {
                let mut stats = self.stats.write().await;
                stats.duplicate_messages_dropped += 1;
            }

            return Ok(vec![]); // Drop duplicate
        }

        if user_state
            .pending_messages
            .values()
            .any(|pending| pending.message_hash == ordered_message.message_hash)
        {
            debug!(
                "Dropping duplicate pending message: hash={}",
                ordered_message.message_hash
            );

            {
                let mut stats = self.stats.write().await;
                stats.duplicate_messages_dropped += 1;
            }

            return Ok(vec![]);
        }

        // Check if message is already expired
        if ordered_message.is_expired(self.config.ordering_window) {
            warn!(
                "Dropping expired message: sequence={}",
                ordered_message.sequence_number
            );

            // Update statistics
            {
                let mut stats = self.stats.write().await;
                stats.messages_expired += 1;
            }

            return Ok(vec![]);
        }

        // Add message to pending queue
        user_state
            .pending_messages
            .insert(ordered_message.sequence_number, ordered_message);

        // Try to deliver messages in order
        let deliverable_messages = self.extract_deliverable_messages(user_state).await;

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.messages_pending_ordering = user_state.pending_messages.len() as u64;

            if !deliverable_messages.is_empty() {
                let in_order_count = deliverable_messages.len() as u64;
                stats.messages_delivered_in_order += in_order_count;

                // Calculate average ordering delay
                let total_delay_ms: f64 = deliverable_messages
                    .iter()
                    .map(|msg| {
                        msg.received_at
                            .elapsed()
                            .unwrap_or(Duration::from_secs(0))
                            .as_millis() as f64
                    })
                    .sum();

                if in_order_count > 0 {
                    let avg_delay = total_delay_ms / in_order_count as f64;
                    if stats.avg_ordering_delay_ms == 0.0 {
                        stats.avg_ordering_delay_ms = avg_delay;
                    } else {
                        stats.avg_ordering_delay_ms =
                            (stats.avg_ordering_delay_ms * 0.9) + (avg_delay * 0.1);
                    }
                }
            }
        }

        // Convert OrderedMessage back to Message for delivery
        let messages_to_deliver: Vec<Message> = deliverable_messages
            .into_iter()
            .map(|ordered_msg| ordered_msg.message)
            .collect();

        if self.config.debug_logging && !messages_to_deliver.is_empty() {
            debug!(
                "Delivering {} ordered messages for user {}",
                messages_to_deliver.len(),
                target_user_id
            );
        }

        Ok(messages_to_deliver)
    }

    /// Extracts messages that are ready for delivery in sequence order
    async fn extract_deliverable_messages(
        &self,
        user_state: &mut UserOrderingState,
    ) -> Vec<OrderedMessage> {
        let mut deliverable = Vec::new();

        // Check for messages that have waited too long and should be delivered out of order
        let max_wait_time = self.config.max_wait_time;
        let immediate = max_wait_time.is_zero();
        let mut out_of_order_messages = Vec::new();

        user_state
            .pending_messages
            .retain(|&sequence, ordered_message| {
                if immediate
                    || ordered_message
                        .received_at
                        .elapsed()
                        .unwrap_or(Duration::from_secs(0))
                        > max_wait_time
                {
                    // Deliver out of order
                    out_of_order_messages.push((sequence, ordered_message.clone()));
                    false // Remove from pending
                } else {
                    true // Keep in pending
                }
            });

        // Add out-of-order messages to deliverable list
        for (sequence, mut ordered_message) in out_of_order_messages {
            if !immediate {
                warn!(
                    "Delivering message out of order: sequence={}, waited={:?}",
                    sequence,
                    ordered_message
                        .received_at
                        .elapsed()
                        .unwrap_or(Duration::from_secs(0))
                );
            }

            // Mark as delivered for deduplication
            user_state
                .delivered_hashes
                .insert(ordered_message.message_hash.clone());
            ordered_message.delivered = true;
            user_state.last_delivered_sequence = sequence;
            deliverable.push(ordered_message);

            // Update statistics
            if !immediate {
                self.stats.write().await.messages_delivered_out_of_order += 1;
            }
        }

        sort_ordered_messages_for_delivery(&mut deliverable);
        trim_delivered_hashes(user_state, self.config.max_tracked_messages_per_user);
        deliverable
    }

    /// Forces delivery of all pending messages for a user (used when user goes offline)
    pub async fn flush_pending_messages(&self, user_id: i64) -> Vec<Message> {
        debug!("Flushing pending messages for user {}", user_id);

        let mut user_states = self.user_states.write().await;
        if let Some(user_state) = user_states.get_mut(&user_id) {
            let mut ordered_messages = Vec::new();

            // Extract all pending messages
            let pending_messages: Vec<(u64, OrderedMessage)> = user_state
                .pending_messages
                .iter()
                .map(|(seq, msg)| (*seq, msg.clone()))
                .collect();

            user_state.pending_messages.clear();

            for (sequence, ordered_message) in pending_messages {
                debug!("Flushing message with sequence {}", sequence);
                user_state.last_delivered_sequence = sequence;
                user_state
                    .delivered_hashes
                    .insert(ordered_message.message_hash.clone());
                ordered_messages.push(ordered_message);
            }

            sort_ordered_messages_for_delivery(&mut ordered_messages);
            let all_messages = ordered_messages
                .into_iter()
                .map(|ordered_message| ordered_message.message)
                .collect::<Vec<_>>();
            trim_delivered_hashes(user_state, self.config.max_tracked_messages_per_user);

            // Update statistics
            {
                let mut stats = self.stats.write().await;
                stats.messages_delivered_in_order += all_messages.len() as u64;
                stats.messages_pending_ordering = 0;
            }

            all_messages
        } else {
            Vec::new()
        }
    }

    /// Gets statistics for message ordering and deduplication
    pub async fn get_stats(&self) -> OrderingStats {
        let stats = self.stats.read().await;
        stats.clone()
    }

    /// Gets the number of pending messages for a user
    pub async fn get_pending_message_count(&self, user_id: i64) -> usize {
        let user_states = self.user_states.read().await;
        user_states
            .get(&user_id)
            .map(|state| state.pending_messages.len())
            .unwrap_or(0)
    }

    /// Gets total number of pending messages across all users
    pub async fn get_total_pending_count(&self) -> usize {
        let user_states = self.user_states.read().await;
        user_states
            .values()
            .map(|state| state.pending_messages.len())
            .sum()
    }

    /// Starts the background cleanup task
    fn start_cleanup_task(
        user_states: Arc<RwLock<HashMap<i64, UserOrderingState>>>,
        stats: Arc<RwLock<OrderingStats>>,
        config: OrderingConfig,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(config.cleanup_interval);

            loop {
                interval.tick().await;

                debug!("Running message ordering cleanup task");

                let cleanup_threshold = config.ordering_window * 2; // Clean up states older than 2x ordering window
                let mut expired_count = 0;
                let mut total_pending = 0;
                let mut active_users = 0;

                {
                    let mut states = user_states.write().await;

                    // Clean up expired user states
                    states.retain(|user_id, state| {
                        if state.is_expired(cleanup_threshold) && state.pending_messages.is_empty()
                        {
                            debug!("Cleaning up expired state for user {}", user_id);
                            false
                        } else {
                            // Clean up expired messages within active states
                            let original_count = state.pending_messages.len();
                            state
                                .pending_messages
                                .retain(|_, msg| !msg.is_expired(config.ordering_window));
                            let removed = original_count - state.pending_messages.len();
                            expired_count += removed;

                            total_pending += state.pending_messages.len();
                            active_users += 1;
                            true
                        }
                    });
                }

                // Update statistics
                {
                    let mut stats_guard = stats.write().await;
                    stats_guard.messages_expired += expired_count as u64;
                    stats_guard.messages_pending_ordering = total_pending as u64;
                    stats_guard.users_with_pending_messages = active_users;
                }

                if expired_count > 0 {
                    info!("Cleanup completed: removed {} expired messages, {} total pending for {} users",
                          expired_count, total_pending, active_users);
                }
            }
        })
    }
}

fn sort_ordered_messages_for_delivery(messages: &mut [OrderedMessage]) {
    messages.sort_by(|left, right| {
        left.message
            .timestamp
            .cmp(&right.message.timestamp)
            .then_with(|| left.sequence_number.cmp(&right.sequence_number))
    });
}

fn trim_delivered_hashes(user_state: &mut UserOrderingState, max_tracked_messages_per_user: usize) {
    if user_state.delivered_hashes.len() <= max_tracked_messages_per_user {
        return;
    }
    let hashes_to_remove = user_state
        .delivered_hashes
        .iter()
        .take(user_state.delivered_hashes.len() / 2)
        .cloned()
        .collect::<Vec<_>>();
    for hash in hashes_to_remove {
        user_state.delivered_hashes.remove(&hash);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routing::models::{MessageTarget, MessageType};
    use chrono::Utc;

    fn create_test_message(content: &str, sender_id: Option<i64>) -> Message {
        Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: sender_id,
            target: MessageTarget::User(2),
            content: content.to_string(),
            timestamp: Utc::now(),
            required_permissions: vec![],
        }
    }

    #[tokio::test]
    async fn test_message_ordering_manager_creation() {
        let config = OrderingConfig::default();
        let manager = MessageOrderingManager::new(config).await;

        let stats = manager.get_stats().await;
        assert_eq!(stats.messages_processed, 0);
        assert_eq!(stats.messages_pending_ordering, 0);
    }

    /// A restarted router must release the old ordering worker and its state.
    #[tokio::test]
    async fn should_stop_ordering_worker_when_manager_is_dropped() {
        let manager = MessageOrderingManager::new(OrderingConfig::default()).await;
        let worker = manager.cleanup_handle.abort_handle();
        drop(manager);

        tokio::time::timeout(Duration::from_secs(1), async {
            while !worker.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("ordering worker should stop when its owner is dropped");
    }

    #[tokio::test]
    async fn test_duplicate_message_detection() {
        let config = OrderingConfig::default();
        let manager = MessageOrderingManager::new(config).await;

        let message = create_test_message("Test message", Some(10001_i64));
        let user_id = 10001_i64;

        // Process the same message twice
        let result1 = manager
            .process_message(message.clone(), user_id, TransportType::WebSocket)
            .await;
        let result2 = manager
            .process_message(message.clone(), user_id, TransportType::Tcp)
            .await;

        assert!(result1.is_ok());
        assert!(result2.is_ok());

        // First call buffers the message; duplicate input is dropped before final flush.
        assert_eq!(result1.unwrap().len(), 0);
        assert_eq!(result2.unwrap().len(), 0);
        let flushed = manager.flush_pending_messages(user_id).await;
        assert_eq!(flushed.len(), 1);

        let stats = manager.get_stats().await;
        assert_eq!(stats.duplicate_messages_dropped, 1);
    }

    #[tokio::test]
    async fn test_message_ordering() {
        let config = OrderingConfig::default();
        let manager = MessageOrderingManager::new(config).await;

        let user_id = 10001_i64;

        // Create messages with different timestamps to test ordering
        let mut message1 = create_test_message("Message 1", Some(10002_i64));
        let mut message2 = create_test_message("Message 2", Some(10003_i64));
        let mut message3 = create_test_message("Message 3", Some(10004_i64));

        // Set timestamps to ensure specific ordering
        message1.timestamp = Utc::now() - chrono::Duration::seconds(3);
        message2.timestamp = Utc::now() - chrono::Duration::seconds(2);
        message3.timestamp = Utc::now() - chrono::Duration::seconds(1);

        // Process messages out of order
        let result3 = manager
            .process_message(message3.clone(), user_id, TransportType::WebSocket)
            .await
            .unwrap();
        let result1 = manager
            .process_message(message1.clone(), user_id, TransportType::Tcp)
            .await
            .unwrap();
        let result2 = manager
            .process_message(message2.clone(), user_id, TransportType::WebSocket)
            .await
            .unwrap();

        // Messages are buffered until the ordering window is flushed.
        assert_eq!(result1.len(), 0);
        assert_eq!(result2.len(), 0);
        assert_eq!(result3.len(), 0);
        let flushed = manager.flush_pending_messages(user_id).await;

        // Verify the content matches expected order
        assert_eq!(flushed[0].content, "Message 1");
        assert_eq!(flushed[1].content, "Message 2");
        assert_eq!(flushed[2].content, "Message 3");
    }

    #[tokio::test]
    async fn test_pending_message_count() {
        let config = OrderingConfig::default();
        let manager = MessageOrderingManager::new(config).await;

        let user_id = 10001_i64;
        let message = create_test_message("Test message", Some(10002_i64));

        // Initially no pending messages
        assert_eq!(manager.get_pending_message_count(user_id).await, 0);

        // Process a message
        let _ = manager
            .process_message(message, user_id, TransportType::WebSocket)
            .await;

        // Message remains pending until the ordering window is flushed.
        assert_eq!(manager.get_pending_message_count(user_id).await, 1);
    }

    #[tokio::test]
    async fn test_flush_pending_messages() {
        let config = OrderingConfig::default();
        let manager = MessageOrderingManager::new(config).await;

        let user_id = 10001_i64;
        let message = create_test_message("Test message", Some(10002_i64));

        // Process a message
        let _ = manager
            .process_message(message.clone(), user_id, TransportType::WebSocket)
            .await;

        // Flush pending messages
        let flushed = manager.flush_pending_messages(user_id).await;

        assert_eq!(flushed.len(), 1);
    }
}
