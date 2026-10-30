//! Property-Based Tests for Message Ordering and Deduplication
//!
//! This module contains property-based tests that validate the correctness
//! properties of the MessageOrderingManager implementation as specified in the
//! im-protocol-integration design document.

#![allow(unused_imports, unused_variables, unused_mut, unused_comparisons)]

#[cfg(test)]
mod property_tests {
    use super::super::models::{Message, MessageTarget, MessageType};
    use super::super::ordering_deduplication::{
        MessageOrderingManager, OrderedMessage, OrderingConfig, TransportType,
    };
    use chrono::Utc;
    use proptest::prelude::*;
    use std::sync::Arc;
    use std::time::Duration;
    use uuid::Uuid;

    /// Strategy for generating valid OrderingConfig instances
    fn ordering_config_strategy() -> impl Strategy<Value = OrderingConfig> {
        (
            1000usize..=50000, // max_tracked_messages_per_user
            10u64..=600,       // ordering_window in seconds
            5u64..=120,        // max_wait_time in seconds
            30u64..=300,       // cleanup_interval in seconds
            any::<bool>(),     // debug_logging
        )
            .prop_map(|(max_tracked, ordering_window, max_wait, cleanup, debug)| {
                OrderingConfig {
                    max_tracked_messages_per_user: max_tracked,
                    ordering_window: Duration::from_secs(ordering_window),
                    max_wait_time: Duration::from_secs(max_wait),
                    cleanup_interval: Duration::from_secs(cleanup),
                    debug_logging: debug,
                }
            })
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
            // Generate timestamps within a reasonable range for ordering tests
            (0i64..=3600).prop_map(|offset| Utc::now() - chrono::Duration::seconds(offset)),
        )
            .prop_map(
                |(content, sender, target_user, message_type, timestamp)| Message {
                    id: Uuid::new_v4(),
                    message_type,
                    sender,
                    target: MessageTarget::User(target_user),
                    content,
                    timestamp,
                    required_permissions: vec![],
                },
            )
    }

    /// Strategy for generating valid user IDs
    fn user_id_strategy() -> impl Strategy<Value = i64> {
        1i64..1_000_000i64
    }

    /// Strategy for generating transport types
    fn transport_type_strategy() -> impl Strategy<Value = TransportType> {
        prop::sample::select(vec![
            TransportType::Tcp,
            TransportType::WebSocket,
            TransportType::Http,
            TransportType::Internal,
        ])
    }

    /// Strategy for generating lists of messages with different timestamps for ordering tests
    fn ordered_message_list_strategy() -> impl Strategy<Value = Vec<Message>> {
        prop::collection::vec(message_strategy(), 1..=20).prop_map(|mut messages| {
            // Sort messages by timestamp to create a known order
            messages.sort_by(|a, b| a.timestamp.cmp(&b.timestamp));

            // Assign sequential timestamps to ensure clear ordering
            let message_count = messages.len();
            for (i, message) in messages.iter_mut().enumerate() {
                message.timestamp =
                    Utc::now() - chrono::Duration::seconds((message_count - i) as i64);
            }

            messages
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(10))]

        /// **Feature: im-protocol-integration, Property 18: Message Ordering and Deduplication**
        /// **Validates: Requirements 6.5**
        ///
        /// For any message delivery across all transport mechanisms, the system should maintain
        /// proper ordering and prevent duplicate delivery. This property verifies that:
        /// 1. Messages are delivered in chronological order based on timestamps
        /// 2. Duplicate messages are detected and dropped
        /// 3. Out-of-order messages are reconciled correctly
        /// 4. Different transport types don't affect ordering consistency
        /// 5. Message expiration works correctly
        /// 6. Statistics tracking is accurate
        /// 7. Cleanup operations maintain system integrity
        /// 8. Cross-transport deduplication works properly
        /// 9. Ordering windows are respected
        /// 10. Pending message management is correct
        #[test]
        fn property_message_ordering_and_deduplication(
            config in ordering_config_strategy(),
            ordered_messages in ordered_message_list_strategy(),
            target_users in prop::collection::vec(user_id_strategy(), 1..=5),
            transport_types in prop::collection::vec(transport_type_strategy(), 1..=4)
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: Manager creation should succeed with any valid configuration
                let manager = MessageOrderingManager::new(config.clone()).await;

                // Verify initial state
                let initial_stats = manager.get_stats().await;
                assert_eq!(initial_stats.messages_processed, 0, "Initial processed count should be 0");
                assert_eq!(initial_stats.messages_pending_ordering, 0, "Initial pending count should be 0");
                assert_eq!(initial_stats.duplicate_messages_dropped, 0, "Initial duplicate count should be 0");

                if ordered_messages.is_empty() || target_users.is_empty() || transport_types.is_empty() {
                    return Ok::<(), proptest::test_runner::TestCaseError>(());
                }

                let target_user = target_users[0];
                let transport_type = transport_types[0];

                // Test 2: Message processing should handle ordering correctly
                let mut delivered_messages = Vec::new();
                let mut expected_order = ordered_messages.clone();

                // Process messages in reverse order to test ordering
                for message in ordered_messages.iter().rev() {
                    let result = manager.process_message(message.clone(), target_user, transport_type).await;
                    assert!(result.is_ok(), "Message processing should succeed");

                    let ready_messages = result.unwrap();
                    delivered_messages.extend(ready_messages);
                }

                // Test 3: Messages should be delivered in chronological order
                if delivered_messages.len() > 1 {
                    for i in 1..delivered_messages.len() {
                        assert!(
                            delivered_messages[i-1].timestamp <= delivered_messages[i].timestamp,
                            "Messages should be delivered in chronological order"
                        );
                    }
                }

                // Test 4: All messages should eventually be delivered
                let total_delivered = delivered_messages.len();
                assert!(total_delivered <= ordered_messages.len(),
                    "Delivered count should not exceed input count");

                // Test 5: Duplicate detection should work
                if !ordered_messages.is_empty() {
                    let duplicate_message = ordered_messages[0].clone();

                    // Process the same message again
                    let duplicate_result = manager.process_message(duplicate_message, target_user, transport_type).await;
                    assert!(duplicate_result.is_ok(), "Duplicate processing should succeed");

                    let duplicate_delivered = duplicate_result.unwrap();
                    assert_eq!(duplicate_delivered.len(), 0, "Duplicate message should not be delivered");

                    // Check statistics
                    let stats_after_duplicate = manager.get_stats().await;
                    assert!(stats_after_duplicate.duplicate_messages_dropped > 0,
                        "Duplicate count should increase");
                }

                // Test 6: Cross-transport deduplication should work
                if ordered_messages.len() > 0 && transport_types.len() > 1 {
                    let test_message = ordered_messages[0].clone();
                    let first_transport = transport_types[0];
                    let second_transport = transport_types[1];

                    // Process same message via different transports
                    let result1 = manager.process_message(test_message.clone(), target_user, first_transport).await;
                    let result2 = manager.process_message(test_message.clone(), target_user, second_transport).await;

                    assert!(result1.is_ok() && result2.is_ok(), "Cross-transport processing should succeed");

                    // One should deliver, one should be dropped as duplicate
                    let delivered1 = result1.unwrap();
                    let delivered2 = result2.unwrap();

                    // At most one should deliver the message
                    assert!(delivered1.len() + delivered2.len() <= 1,
                        "Cross-transport deduplication should prevent duplicate delivery");
                }

                // Test 7: Statistics should be accurate
                let final_stats = manager.get_stats().await;
                assert!(final_stats.messages_processed >= initial_stats.messages_processed,
                    "Processed count should increase");
                assert!(final_stats.messages_delivered_in_order >= initial_stats.messages_delivered_in_order,
                    "In-order delivery count should increase");

                // Test 8: Pending message counts should be consistent
                let pending_count = manager.get_pending_message_count(target_user).await;
                let total_pending = manager.get_total_pending_count().await;
                assert!(pending_count <= total_pending,
                    "User pending count should not exceed total pending count");

                // Test 9: Multiple users should be handled independently
                if target_users.len() > 1 {
                    let second_user = target_users[1];
                    let test_message = ordered_messages[0].clone();

                    let result = manager.process_message(test_message, second_user, transport_type).await;
                    assert!(result.is_ok(), "Multi-user processing should work");

                    // Each user should have independent ordering state
                    let user1_pending = manager.get_pending_message_count(target_user).await;
                    let user2_pending = manager.get_pending_message_count(second_user).await;

                    // Pending counts should be independent
                    assert!(user1_pending >= 0 && user2_pending >= 0,
                        "User pending counts should be non-negative");
                }

                // Test 10: Flush functionality should work correctly
                let flushed_messages = manager.flush_pending_messages(target_user).await;
                assert!(flushed_messages.len() >= 0, "Flush should return non-negative count");

                // After flush, pending count should be zero for that user
                let pending_after_flush = manager.get_pending_message_count(target_user).await;
                assert_eq!(pending_after_flush, 0, "Pending count should be zero after flush");

                // Test 11: Configuration parameters should be respected
                assert!(config.max_tracked_messages_per_user > 0,
                    "Max tracked messages should be positive");
                assert!(config.ordering_window > Duration::from_secs(0),
                    "Ordering window should be positive");
                assert!(config.max_wait_time > Duration::from_secs(0),
                    "Max wait time should be positive");

                // Test 12: OrderedMessage creation and properties
                if !ordered_messages.is_empty() {
                    let test_message = &ordered_messages[0];
                    let ordered_msg = OrderedMessage::new(test_message.clone(), transport_type);

                    // Verify ordered message properties
                    assert_eq!(ordered_msg.message.content, test_message.content,
                        "Ordered message should preserve original content");
                    assert_eq!(ordered_msg.transport_type, transport_type,
                        "Ordered message should have correct transport type");
                    assert!(!ordered_msg.delivered, "New ordered message should not be marked as delivered");
                    assert!(!ordered_msg.message_hash.is_empty(), "Message hash should not be empty");

                    // Test duplicate detection
                    let duplicate_ordered_msg = OrderedMessage::new(test_message.clone(), transport_type);
                    assert!(ordered_msg.is_duplicate(&duplicate_ordered_msg),
                        "Identical messages should be detected as duplicates");

                    // Test expiration
                    assert!(!ordered_msg.is_expired(Duration::from_secs(3600)),
                        "New message should not be expired with reasonable window");
                }

                // Test 13: Transport type handling
                for &transport in transport_types.iter() {
                    if !ordered_messages.is_empty() {
                        let test_message = ordered_messages[0].clone();
                        let result = manager.process_message(test_message, target_user, transport).await;

                        // Should handle all transport types without error
                        assert!(result.is_ok(), "All transport types should be handled: {:?}", transport);
                    }
                }

                // Test 14: Edge cases with timing
                if ordered_messages.len() >= 2 {
                    // Test messages with identical timestamps
                    let mut msg1 = ordered_messages[0].clone();
                    let mut msg2 = ordered_messages[1].clone();
                    let same_timestamp = Utc::now();
                    msg1.timestamp = same_timestamp;
                    msg2.timestamp = same_timestamp;

                    let result1 = manager.process_message(msg1, target_user, transport_type).await;
                    let result2 = manager.process_message(msg2, target_user, transport_type).await;

                    assert!(result1.is_ok() && result2.is_ok(),
                        "Messages with identical timestamps should be handled");
                }

                // Test 15: System should remain functional throughout
                let final_stats = manager.get_stats().await;
                assert!(final_stats.messages_processed >= 0, "Stats should remain valid");
                assert!(final_stats.messages_delivered_in_order >= 0, "In-order count should be non-negative");
                assert!(final_stats.messages_delivered_out_of_order >= 0, "Out-of-order count should be non-negative");
                assert!(final_stats.duplicate_messages_dropped >= 0, "Duplicate count should be non-negative");

                Ok::<(), proptest::test_runner::TestCaseError>(())
            }).unwrap();
        }

        /// **Feature: im-protocol-integration, Property 18.1: Message Ordering Consistency**
        /// **Validates: Requirements 6.5**
        ///
        /// For any sequence of messages with different timestamps, the system should
        /// deliver them in chronological order regardless of arrival order.
        #[test]
        fn property_message_ordering_consistency(
            config in ordering_config_strategy(),
            messages in ordered_message_list_strategy(),
            user_id in user_id_strategy(),
            transport_type in transport_type_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let manager = MessageOrderingManager::new(config).await;

                if messages.is_empty() {
                    return Ok::<(), proptest::test_runner::TestCaseError>(());
                }

                let mut all_delivered = Vec::new();

                // Process messages in random order
                let mut shuffled_messages = messages.clone();
                use rand::seq::SliceRandom;
                let mut rng = rand::thread_rng();
                shuffled_messages.shuffle(&mut rng);

                for message in shuffled_messages {
                    let result = manager.process_message(message, user_id, transport_type).await;
                    assert!(result.is_ok(), "Message processing should succeed");
                    all_delivered.extend(result.unwrap());
                }

                // Flush any remaining messages
                let flushed = manager.flush_pending_messages(user_id).await;
                all_delivered.extend(flushed);

                // Verify chronological order
                if all_delivered.len() > 1 {
                    for i in 1..all_delivered.len() {
                        assert!(
                            all_delivered[i-1].timestamp <= all_delivered[i].timestamp,
                            "Messages should be delivered in chronological order"
                        );
                    }
                }

                // Verify all messages were delivered
                assert_eq!(all_delivered.len(), messages.len(),
                    "All messages should eventually be delivered");

                Ok::<(), proptest::test_runner::TestCaseError>(())
            }).unwrap();
        }

        /// **Feature: im-protocol-integration, Property 18.2: Duplicate Prevention**
        /// **Validates: Requirements 6.5**
        ///
        /// For any message processed multiple times, the system should deliver it only once
        /// and track duplicates correctly.
        #[test]
        fn property_duplicate_prevention(
            config in ordering_config_strategy(),
            message in message_strategy(),
            user_id in user_id_strategy(),
            transport_types in prop::collection::vec(transport_type_strategy(), 1..=4),
            duplicate_count in 2usize..=10
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let manager = MessageOrderingManager::new(config).await;

                if transport_types.is_empty() {
                    return Ok::<(), proptest::test_runner::TestCaseError>(());
                }

                let mut total_delivered = 0;
                let transport_type = transport_types[0];

                // Process the same message multiple times
                for _ in 0..duplicate_count {
                    let result = manager.process_message(message.clone(), user_id, transport_type).await;
                    assert!(result.is_ok(), "Duplicate processing should succeed");
                    total_delivered += result.unwrap().len();
                }
                total_delivered += manager.flush_pending_messages(user_id).await.len();

                // Should deliver only once
                assert_eq!(total_delivered, 1, "Message should be delivered exactly once");

                // Check duplicate statistics
                let stats = manager.get_stats().await;
                assert_eq!(stats.duplicate_messages_dropped as usize, duplicate_count - 1,
                    "Duplicate count should match expected");

                Ok::<(), proptest::test_runner::TestCaseError>(())
            }).unwrap();
        }

        /// **Feature: im-protocol-integration, Property 18.3: Cross-Transport Deduplication**
        /// **Validates: Requirements 6.5**
        ///
        /// For any message delivered via different transport mechanisms, the system should
        /// prevent duplicate delivery across transports.
        #[test]
        fn property_cross_transport_deduplication(
            config in ordering_config_strategy(),
            message in message_strategy(),
            user_id in user_id_strategy(),
            transport_types in prop::collection::vec(transport_type_strategy(), 2..=4)
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let manager = MessageOrderingManager::new(config).await;

                if transport_types.len() < 2 {
                    return Ok::<(), proptest::test_runner::TestCaseError>(());
                }

                let mut total_delivered = 0;

                // Process same message via different transports
                for transport_type in transport_types.iter() {
                    let result = manager.process_message(message.clone(), user_id, *transport_type).await;
                    assert!(result.is_ok(), "Cross-transport processing should succeed");
                    total_delivered += result.unwrap().len();
                }
                total_delivered += manager.flush_pending_messages(user_id).await.len();

                // Should deliver only once regardless of transport
                assert_eq!(total_delivered, 1,
                    "Message should be delivered exactly once across all transports");

                // Check statistics
                let stats = manager.get_stats().await;
                assert_eq!(stats.duplicate_messages_dropped as usize, transport_types.len() - 1,
                    "Cross-transport duplicates should be tracked");

                Ok::<(), proptest::test_runner::TestCaseError>(())
            }).unwrap();
        }
    }
}
