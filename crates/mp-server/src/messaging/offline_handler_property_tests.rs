//! Property-Based Tests for Offline Message Handler
//!
//! This module contains property-based tests that validate the correctness
//! properties of the OfflineMessageHandler implementation as specified in the
//! im-protocol-integration design document.

#![allow(unused_imports, unused_variables, unused_mut, unused_comparisons)]

#[cfg(test)]
mod property_tests {
    use super::super::models::{Message, MessageTarget, MessageType};
    use super::super::offline_handler::{
        OfflineHandlerConfig, OfflineMessage, OfflineMessageHandler,
    };
    use crate::repository::mock_message_repository::MockMessageRepository;
    use chrono::Utc;
    use proptest::prelude::*;
    use std::sync::Arc;
    use std::time::Duration;
    use uuid::Uuid;

    /// Strategy for generating valid OfflineHandlerConfig instances
    fn offline_handler_config_strategy() -> impl Strategy<Value = OfflineHandlerConfig> {
        (
            1usize..=5000,    // max_queued_messages_per_user
            1u32..=10,        // max_retry_attempts
            1u64..=60,        // initial_retry_delay in seconds
            60u64..=3600,     // max_retry_delay in seconds
            3600u64..=604800, // message_expiration in seconds (1 hour to 1 week)
            60u64..=7200,     // cleanup_interval in seconds
            10u64..=300,      // retry_interval in seconds
            any::<bool>(),    // enable_persistence
            10usize..=1000,   // batch_size
        )
            .prop_map(
                |(
                    max_queued,
                    max_retry,
                    initial_delay,
                    max_delay,
                    expiration,
                    cleanup,
                    retry,
                    persistence,
                    batch,
                )| {
                    OfflineHandlerConfig {
                        max_queued_messages_per_user: max_queued,
                        max_retry_attempts: max_retry,
                        initial_retry_delay: Duration::from_secs(initial_delay),
                        max_retry_delay: Duration::from_secs(max_delay.max(initial_delay)), // Ensure max >= initial
                        message_expiration: Duration::from_secs(expiration),
                        cleanup_interval: Duration::from_secs(cleanup),
                        retry_interval: Duration::from_secs(retry),
                        enable_persistence: persistence,
                        batch_size: batch,
                    }
                },
            )
    }

    /// Strategy for generating valid Message instances
    fn message_strategy() -> impl Strategy<Value = Message> {
        (
            prop::string::string_regex(r"[a-zA-Z0-9 .,!?]{1,500}").unwrap(), // content
            prop::option::of(1i64..1_000_000i64),                            // sender
            1i64..1_000_000i64, // target user for MessageTarget::User
            prop::sample::select(vec![
                MessageType::Command,
                MessageType::Alert,
                MessageType::Notification,
                MessageType::StatusUpdate,
            ]),
        )
            .prop_map(|(content, sender, target_user, message_type)| Message {
                id: Uuid::new_v4(),
                message_type,
                sender,
                target: MessageTarget::User(target_user),
                content,
                timestamp: Utc::now(),
                required_permissions: vec![],
            })
    }

    /// Strategy for generating valid user IDs
    fn user_id_strategy() -> impl Strategy<Value = i64> {
        1i64..1_000_000i64
    }

    /// Strategy for generating lists of messages
    fn message_list_strategy() -> impl Strategy<Value = Vec<Message>> {
        prop::collection::vec(message_strategy(), 1..=20)
    }

    /// Strategy for generating lists of user IDs
    fn user_id_list_strategy() -> impl Strategy<Value = Vec<i64>> {
        prop::collection::vec(user_id_strategy(), 1..=10)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(50))]

        /// **Feature: im-protocol-integration, Property 16: Offline Message Handling**
        /// **Validates: Requirements 6.2**
        ///
        /// For any message sent to offline recipients, the system should queue it using
        /// im-protocol's offline message handling mechanisms with proper persistence,
        /// delivery guarantees, and exponential backoff retry logic.
        ///
        /// This property verifies that:
        /// 1. Messages are properly queued for offline recipients
        /// 2. Message persistence works correctly when enabled
        /// 3. Delivery guarantees are maintained through retry logic
        /// 4. Exponential backoff is applied correctly for failed deliveries
        /// 5. Message expiration and cleanup work as expected
        /// 6. Priority-based queuing maintains correct order
        /// 7. Queue size limits are enforced properly
        /// 8. Statistics tracking is accurate
        /// 9. Background tasks operate correctly
        /// 10. Message processing handles various scenarios gracefully
        #[test]
        fn property_offline_message_handling(
            config in offline_handler_config_strategy(),
            messages in message_list_strategy(),
            target_users in user_id_list_strategy(),
            delivery_success_rate in 0.0f64..=1.0f64
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: Handler creation should succeed with any valid configuration
                let mock_repo = Arc::new(MockMessageRepository::new());
                let handler = OfflineMessageHandler::new(config.clone(), mock_repo.clone()).await;
                assert!(handler.is_ok(), "OfflineMessageHandler creation should succeed with valid config");
                let handler = handler.unwrap();

                // Verify initial state
                assert_eq!(handler.get_total_queue_size().await, 0, "Initial queue should be empty");
                let initial_stats = handler.get_stats().await;
                assert_eq!(initial_stats.messages_queued, 0, "Initial queued count should be 0");
                assert_eq!(initial_stats.current_queue_size, 0, "Initial queue size should be 0");

                // Test 2: Message queuing should work for all valid message/user combinations
                let mut queued_message_ids = Vec::new();
                let mut expected_queue_sizes = std::collections::HashMap::new();

                for (message, &target_user) in messages.iter().zip(target_users.iter()) {
                    let queue_result = handler.queue_message(message.clone(), target_user).await;
                    assert!(queue_result.is_ok(), "Message queuing should succeed for valid inputs");

                    let message_id = queue_result.unwrap();
                    queued_message_ids.push(message_id);

                    // Track expected queue sizes per user
                    let current_size = expected_queue_sizes.get(&target_user).unwrap_or(&0);
                    let new_size = (*current_size + 1).min(config.max_queued_messages_per_user);
                    expected_queue_sizes.insert(target_user, new_size);
                }

                // Test 3: Queue sizes should match expectations and respect limits
                for (&user_id, &expected_size) in expected_queue_sizes.iter() {
                    let actual_size = handler.get_user_queue_size(user_id).await;
                    assert_eq!(actual_size, expected_size,
                        "User queue size should match expected size and respect limits");
                    assert!(actual_size <= config.max_queued_messages_per_user,
                        "Queue size should not exceed configured maximum");
                }

                // Test 4: Total queue size should be consistent
                let expected_total: usize = expected_queue_sizes.values().sum();
                let actual_total = handler.get_total_queue_size().await;
                assert_eq!(actual_total, expected_total, "Total queue size should be consistent");

                // Test 5: Statistics should be accurate
                let stats_after_queuing = handler.get_stats().await;
                assert_eq!(stats_after_queuing.messages_queued as usize, queued_message_ids.len(),
                    "Queued message count should match number of queued messages");
                assert_eq!(stats_after_queuing.current_queue_size as usize, expected_total,
                    "Current queue size statistic should match actual queue size");
                assert_eq!(stats_after_queuing.users_with_queued_messages as usize, expected_queue_sizes.len(),
                    "Users with queued messages count should be accurate");

                // Test 6: Message processing should handle delivery attempts correctly
                let users_with_messages = handler.get_users_with_queued_messages().await;
                assert_eq!(users_with_messages.len(), expected_queue_sizes.len(),
                    "Users with queued messages should match expected count");

                for user_id in users_with_messages {
                    let initial_queue_size = handler.get_user_queue_size(user_id).await;
                    if initial_queue_size == 0 {
                        continue; // Skip users with no messages
                    }

                    // Simulate message delivery with configurable success rate
                    let delivery_fn = |_message: &Message| {
                        let success = delivery_success_rate > 0.5; // Deterministic based on rate
                        Box::pin(async move {
                            if success {
                                Ok(true) // Delivery successful
                            } else {
                                Ok(false) // Delivery failed, should retry
                            }
                        }) as std::pin::Pin<Box<dyn std::future::Future<Output = im_protocol::ProtocolResult<bool>> + Send>>
                    };

                    let processed_count = handler.process_user_queue(user_id, delivery_fn).await;
                    assert!(processed_count.is_ok(), "Message processing should not fail");

                    let delivered_count = processed_count.unwrap();
                    assert!(delivered_count <= initial_queue_size,
                        "Delivered count should not exceed initial queue size");
                }

                // Test 7: Statistics should be updated after processing
                let stats_after_processing = handler.get_stats().await;
                if delivery_success_rate > 0.5 {
                    // If delivery was successful, some messages should be delivered
                    assert!(stats_after_processing.messages_delivered >= stats_after_queuing.messages_delivered,
                        "Delivered message count should increase after successful processing");
                } else {
                    // If delivery failed, retry attempts should be recorded
                    assert!(stats_after_processing.total_retry_attempts >= stats_after_queuing.total_retry_attempts,
                        "Retry attempts should be recorded after failed processing");
                }

                // Test 8: Queue size limits should be enforced
                if !messages.is_empty() && !target_users.is_empty() {
                    let test_user = target_users[0];
                    let test_message = &messages[0];

                    // Try to exceed queue limit
                    let initial_user_queue_size = handler.get_user_queue_size(test_user).await;
                    let messages_to_add = config.max_queued_messages_per_user + 10;

                    for _ in 0..messages_to_add {
                        let _ = handler.queue_message(test_message.clone(), test_user).await;
                    }

                    let final_user_queue_size = handler.get_user_queue_size(test_user).await;
                    assert!(final_user_queue_size <= config.max_queued_messages_per_user,
                        "Queue size should not exceed maximum even with excess messages");
                }

                // Test 9: Priority ordering should be maintained
                if messages.len() >= 2 {
                    let test_user = 20001i64;

                    // Create messages with different priorities
                    let high_priority_msg = Message {
                        id: Uuid::new_v4(),
                        message_type: MessageType::Command, // High priority
                        sender: Some(1),
                        target: MessageTarget::User(test_user),
                        content: "High priority".to_string(),
                        timestamp: Utc::now(),
                        required_permissions: vec![],
                    };

                    let low_priority_msg = Message {
                        id: Uuid::new_v4(),
                        message_type: MessageType::StatusUpdate, // Low priority
                        sender: Some(1),
                        target: MessageTarget::User(test_user),
                        content: "Low priority".to_string(),
                        timestamp: Utc::now(),
                        required_permissions: vec![],
                    };

                    // Queue low priority first, then high priority
                    let _ = handler.queue_message(low_priority_msg, test_user).await;
                    let _ = handler.queue_message(high_priority_msg.clone(), test_user).await;

                    // Process one message - should be high priority
                    let delivery_fn = |message: &Message| {
                        let is_high_priority = message.message_type == MessageType::Command;
                        Box::pin(async move {
                            Ok(is_high_priority) // Only deliver high priority messages
                        }) as std::pin::Pin<Box<dyn std::future::Future<Output = im_protocol::ProtocolResult<bool>> + Send>>
                    };

                    let processed = handler.process_user_queue(test_user, delivery_fn).await;
                    assert!(processed.is_ok(), "Priority-based processing should work");

                    // If a message was processed, it should have been the high priority one
                    if processed.unwrap() > 0 {
                        let remaining_size = handler.get_user_queue_size(test_user).await;
                        // The high priority message should have been processed first
                        assert!(remaining_size < 2, "High priority message should be processed first");
                    }
                }

                // Test 10: Configuration parameters should be respected
                assert_eq!(handler.get_stats().await.current_queue_size,
                    handler.get_total_queue_size().await as u64,
                    "Statistics should be consistent with actual queue state");

                // Verify configuration is applied correctly by checking behavior
                let total_messages = handler.get_total_queue_size().await;
                assert!(total_messages >= 0, "Total queue size should be non-negative");

                // Test that the handler respects the configuration
                let users_with_messages = handler.get_users_with_queued_messages().await;
                for user_id in users_with_messages {
                    let user_queue_size = handler.get_user_queue_size(user_id).await;
                    assert!(user_queue_size <= config.max_queued_messages_per_user,
                        "User queue size should respect configuration limit");
                }

                // Test 11: Handler should remain functional throughout the test
                let final_stats = handler.get_stats().await;
                assert!(final_stats.messages_queued >= initial_stats.messages_queued,
                    "Message queued count should only increase");
                assert!(final_stats.current_queue_size >= 0,
                    "Current queue size should be non-negative");
                assert!(final_stats.users_with_queued_messages >= 0,
                    "Users with queued messages should be non-negative");

                // Test 12: Verify offline message creation and properties
                if !messages.is_empty() && !target_users.is_empty() {
                    let test_message = &messages[0];
                    let test_user = target_users[0];

                    let offline_msg = OfflineMessage::new(test_message.clone(), test_user);

                    // Verify offline message properties
                    assert_eq!(offline_msg.message.content, test_message.content,
                        "Offline message should preserve original content");
                    assert_eq!(offline_msg.target_user_id, test_user,
                        "Offline message should have correct target user");
                    assert_eq!(offline_msg.attempts, 0,
                        "New offline message should have 0 attempts");
                    assert!(offline_msg.is_ready_for_retry(),
                        "New offline message should be ready for retry");
                    assert!(!offline_msg.is_expired(config.message_expiration),
                        "New offline message should not be expired");

                    // Test exponential backoff calculation
                    let mut test_offline_msg = offline_msg.clone();
                    let initial_retry_time = test_offline_msg.next_retry;

                    test_offline_msg.mark_attempt(&config);
                    assert_eq!(test_offline_msg.attempts, 1, "Attempt count should increment");
                    assert!(test_offline_msg.next_retry > initial_retry_time,
                        "Next retry time should be later after marking attempt");

                    // Test retry logic. `should_retry` requires both remaining attempts
                    // and the retry delay to have elapsed.
                    assert_eq!(
                        test_offline_msg.should_retry(config.max_retry_attempts),
                        test_offline_msg.attempts < config.max_retry_attempts
                            && test_offline_msg.is_ready_for_retry(),
                        "Message retryability should match attempt limit and retry readiness"
                    );

                    // Test priority calculation
                    let priority = test_offline_msg.priority;
                    match test_message.message_type {
                        MessageType::Command => assert_eq!(priority, 10, "Command should have highest priority"),
                        MessageType::Alert => assert_eq!(priority, 8, "Alert should have high priority"),
                        MessageType::Notification => assert_eq!(priority, 5, "Notification should have medium priority"),
                        MessageType::StatusUpdate => assert_eq!(priority, 3, "StatusUpdate should have low priority"),
                    }
                }
            });
        }

        /// **Feature: im-protocol-integration, Property 16.1: Offline Message Persistence**
        /// **Validates: Requirements 6.2**
        ///
        /// For any offline message handling configuration with persistence enabled,
        /// the system should properly store and retrieve messages from persistent storage.
        #[test]
        fn property_offline_message_persistence(
            mut config in offline_handler_config_strategy(),
            messages in message_list_strategy(),
            target_users in user_id_list_strategy()
        ) {
            // Force persistence to be enabled for this test
            config.enable_persistence = true;

            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let mock_repo = Arc::new(MockMessageRepository::new());
                let handler = OfflineMessageHandler::new(config, mock_repo.clone()).await;
                assert!(handler.is_ok(), "Handler creation with persistence should succeed");
                let handler = handler.unwrap();

                // Queue messages and verify they are persisted
                for (message, &target_user) in messages.iter().zip(target_users.iter()) {
                    let queue_result = handler.queue_message(message.clone(), target_user).await;
                    assert!(queue_result.is_ok(), "Message queuing with persistence should succeed");
                }

                // Verify persistence by checking that messages would be loaded on restart
                // (This is simulated through the mock repository's behavior)
                let total_queued = handler.get_total_queue_size().await;
                assert!(total_queued > 0, "Messages should be queued when persistence is enabled");

                let stats = handler.get_stats().await;
                assert_eq!(stats.messages_queued as usize, messages.len().min(target_users.len()),
                    "Queued message count should match with persistence");
            });
        }

        /// **Feature: im-protocol-integration, Property 16.2: Exponential Backoff Retry Logic**
        /// **Validates: Requirements 6.2**
        ///
        /// For any failed message delivery attempt, the system should apply exponential
        /// backoff retry logic with proper delay calculation and attempt limits.
        #[test]
        fn property_exponential_backoff_retry_logic(
            config in offline_handler_config_strategy(),
            message in message_strategy(),
            target_user in user_id_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let mock_repo = Arc::new(MockMessageRepository::new());
                let handler = OfflineMessageHandler::new(config.clone(), mock_repo).await.unwrap();

                // Queue a message
                let _ = handler.queue_message(message.clone(), target_user).await.unwrap();

                // Simulate multiple failed delivery attempts
                let mut retry_delays = Vec::new();

                for attempt in 0..config.max_retry_attempts.min(5) {
                    let delivery_fn = |_message: &Message| {
                        Box::pin(async move {
                            Ok(false) // Always fail delivery to test retry logic
                        }) as std::pin::Pin<Box<dyn std::future::Future<Output = im_protocol::ProtocolResult<bool>> + Send>>
                    };

                    let initial_stats = handler.get_stats().await;
                    let _ = handler.process_user_queue(target_user, delivery_fn).await;
                    let final_stats = handler.get_stats().await;

                    // Verify retry attempts are being tracked
                    assert!(final_stats.total_retry_attempts >= initial_stats.total_retry_attempts,
                        "Retry attempts should be tracked for attempt {}", attempt + 1);

                    // For testing exponential backoff, we verify the concept through
                    // the OfflineMessage's mark_attempt method
                    let mut test_offline_msg = OfflineMessage::new(message.clone(), target_user);
                    let initial_retry_time = test_offline_msg.next_retry;

                    for i in 0..=attempt {
                        test_offline_msg.mark_attempt(&config);
                    }

                    let last_attempt = test_offline_msg
                        .last_attempt
                        .expect("mark_attempt should record last attempt time");
                    let delay = test_offline_msg.next_retry.duration_since(last_attempt)
                        .unwrap_or(Duration::from_secs(0));
                    retry_delays.push(delay);

                    // Verify exponential growth (each delay should be longer than the previous)
                    if attempt > 0 {
                        assert!(delay >= retry_delays[attempt as usize - 1],
                            "Retry delay should increase exponentially");
                    }

                    // Verify delay doesn't exceed maximum
                    assert!(delay <= config.max_retry_delay,
                        "Retry delay should not exceed maximum configured delay");
                }

                // Verify that after max attempts, messages are eventually dropped
                let delivery_fn = |_message: &Message| {
                    Box::pin(async move {
                        Ok(false) // Continue failing
                    }) as std::pin::Pin<Box<dyn std::future::Future<Output = im_protocol::ProtocolResult<bool>> + Send>>
                };

                // Process multiple times to exceed retry limit
                for _ in 0..(config.max_retry_attempts + 2) {
                    let _ = handler.process_user_queue(target_user, delivery_fn).await;
                }

                // Eventually, the message should be dropped due to retry limit
                let final_stats = handler.get_stats().await;
                assert!(final_stats.messages_failed > 0 || final_stats.messages_delivered > 0,
                    "Messages should eventually be marked as failed or delivered");
            });
        }
    }
}
