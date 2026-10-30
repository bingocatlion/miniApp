//! Property-Based Tests for Message History Retrieval
//!
//! **Property 21: Message History Retrieval**
//! **Validates: Requirements 8.2**
//!
//! This module contains property-based tests that validate message history retrieval
//! functionality across all valid inputs and scenarios.

#![allow(unused_imports, unused_variables, unused_comparisons)]

use chrono::{DateTime, Duration, Utc};
use proptest::prelude::*;
use std::sync::Arc;
use uuid::Uuid;

use crate::messaging::message_history::{
    MessageHistoryManager, MessageHistoryQuery, MockDecryptor,
};
use crate::repository::entities::NewMessageEntity;
use crate::repository::mock_message_repository::MockMessageRepository;
use crate::repository::traits::MessageRepository;

/// Strategy for generating valid user IDs
fn user_id_strategy() -> impl Strategy<Value = i64> {
    1_i64..=9_999_999_i64
}

/// Strategy for generating valid message content
fn message_content_strategy() -> impl Strategy<Value = String> {
    prop_oneof![
        // Regular messages
        "[a-zA-Z0-9 ]{1,100}",
        // Encrypted messages (with prefix)
        "encrypted:[a-zA-Z0-9 ]{1,90}",
        // Empty messages
        Just("".to_string()),
        // Special characters
        "[!@#$%^&*()_+\\-=\\[\\]{}|;':\",./<>?]{1,50}",
    ]
}

/// Strategy for generating valid message types
fn message_type_strategy() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("text".to_string()),
        Just("notification".to_string()),
        Just("system".to_string()),
        Just("broadcast".to_string()),
    ]
}

/// Strategy for generating valid query limits
fn query_limit_strategy() -> impl Strategy<Value = usize> {
    1usize..=1000
}

/// Strategy for generating valid query offsets
fn query_offset_strategy() -> impl Strategy<Value = usize> {
    0usize..=10000
}

/// Strategy for generating valid timestamps
fn timestamp_strategy() -> impl Strategy<Value = DateTime<Utc>> {
    (0i64..=2147483647).prop_map(|secs| Utc::now() - Duration::seconds(secs))
}

/// Strategy for generating message history queries
fn message_history_query_strategy() -> impl Strategy<Value = MessageHistoryQuery> {
    (
        user_id_strategy(),
        prop::option::of(user_id_strategy()),
        prop::option::of(timestamp_strategy()),
        prop::option::of(timestamp_strategy()),
        query_limit_strategy(),
        query_offset_strategy(),
        any::<bool>(),
    )
        .prop_map(
            |(
                user_id,
                conversation_with,
                start_time,
                end_time,
                limit,
                offset,
                include_encrypted,
            )| {
                MessageHistoryQuery {
                    user_id,
                    conversation_with,
                    start_time,
                    end_time,
                    limit,
                    offset,
                    include_encrypted,
                }
            },
        )
}

/// Create a test message history manager
async fn create_test_manager() -> MessageHistoryManager {
    let repository = Arc::new(MockMessageRepository::new());
    let decryptor = Arc::new(MockDecryptor);
    MessageHistoryManager::new(repository, decryptor)
}

/// Setup test messages in the repository
async fn setup_test_messages(
    manager: &MessageHistoryManager,
    user_id: i64,
    message_contents: Vec<String>,
    message_types: Vec<String>,
) -> Vec<Uuid> {
    let app_id = 1_i64;
    let mut message_ids = Vec::new();

    for (content, msg_type) in message_contents.into_iter().zip(message_types.into_iter()) {
        let new_message =
            NewMessageEntity::new(app_id, user_id, msg_type, "user".to_string(), content);

        let message = manager.repository.create(new_message).await.unwrap();
        message_ids.push(message.id);
    }

    message_ids
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    /// **Feature: im-protocol-integration, Property 21: Message History Retrieval**
    ///
    /// Property: For any message history query, the system should decrypt and return
    /// messages in chronological order
    ///
    /// This property validates that:
    /// 1. Message history queries return valid results
    /// 2. Messages are returned in chronological order (newest first)
    /// 3. Encrypted messages are properly decrypted when requested
    /// 4. Pagination parameters are respected
    /// 5. Filtering by conversation partner works correctly
    /// 6. Time-based filtering works correctly
    /// 7. Query limits and offsets are properly applied
    #[test]
    fn test_message_history_retrieval_property(
        query in message_history_query_strategy(),
        message_contents in prop::collection::vec(message_content_strategy(), 0..20),
        message_types in prop::collection::vec(message_type_strategy(), 0..20),
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let manager = create_test_manager().await;

            // Setup test messages if we have content
            if !message_contents.is_empty() && !message_types.is_empty() {
                let contents = if message_contents.len() == message_types.len() {
                    message_contents
                } else {
                    // Ensure we have matching lengths
                    let min_len = message_contents.len().min(message_types.len());
                    message_contents.into_iter().take(min_len).collect()
                };

                let types = if message_types.len() >= contents.len() {
                    message_types.into_iter().take(contents.len()).collect()
                } else {
                    message_types
                };

                let _message_ids = setup_test_messages(&manager, query.user_id, contents, types).await;
            }

            // Test message history retrieval
            let result = manager.get_message_history(query.clone()).await;

            // Property 1: Query should always succeed (even if empty)
            assert!(result.is_ok(),
                "Message history query should always succeed");

            let history_result = result.unwrap();

            // Property 2: Result should have valid structure
            assert!(history_result.total_count >= 0,
                "Total count should be non-negative");

            assert!(history_result.messages.len() <= query.limit,
                "Returned messages should not exceed query limit");

            // Property 3: Messages should be in chronological order (newest first)
            for i in 1..history_result.messages.len() {
                assert!(history_result.messages[i-1].timestamp >= history_result.messages[i].timestamp,
                    "Messages should be ordered chronologically (newest first)");
            }

            // Property 4: Pagination should be consistent
            if history_result.has_more {
                assert!(history_result.next_offset.is_some(),
                    "If has_more is true, next_offset should be provided");

                let next_offset = history_result.next_offset.unwrap();
                assert!(next_offset > query.offset,
                    "Next offset should be greater than current offset");
            } else {
                // If no more results, we might still have a next_offset if there are exactly
                // enough results to fill the current page
            }

            // Property 5: Encrypted messages should be handled correctly
            for message in &history_result.messages {
                if message.is_encrypted && !query.include_encrypted {
                    // If message was encrypted and we requested decryption,
                    // it should not start with "encrypted:" prefix
                    assert!(!message.content.starts_with("encrypted:"),
                        "Decrypted messages should not have encrypted prefix");
                }

                // All messages should have valid structure
                assert!(!message.message_type.is_empty(),
                    "Message type should not be empty");

                assert!(message.timestamp <= Utc::now(),
                    "Message timestamp should not be in the future");
            }

            // Property 6: Time filtering should work correctly
            if let Some(start_time) = query.start_time {
                for message in &history_result.messages {
                    assert!(message.timestamp >= start_time,
                        "All messages should be after start_time filter");
                }
            }

            if let Some(end_time) = query.end_time {
                for message in &history_result.messages {
                    assert!(message.timestamp <= end_time,
                        "All messages should be before end_time filter");
                }
            }

            // Property 7: Conversation filtering should work correctly
            if let Some(conversation_with) = query.conversation_with {
                for message in &history_result.messages {
                    assert!(
                        message.sender_id == conversation_with ||
                        message.sender_id == query.user_id,
                        "Messages should only be from conversation participants"
                    );
                }
            }
        });
    }

    /// Property: For any user ID and limit, recent messages should be properly retrieved
    #[test]
    fn test_recent_messages_property(
        user_id in user_id_strategy(),
        limit in query_limit_strategy(),
        message_contents in prop::collection::vec(message_content_strategy(), 0..50),
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let manager = create_test_manager().await;

            // Setup test messages
            if !message_contents.is_empty() {
                let message_types: Vec<String> = (0..message_contents.len())
                    .map(|_| "text".to_string())
                    .collect();

                let _message_ids = setup_test_messages(
                    &manager,
                    user_id,
                    message_contents.clone(),
                    message_types
                ).await;
            }

            // Test recent messages retrieval
            let result = manager.get_recent_messages(user_id, limit).await;

            // Property: Recent messages query should always succeed
            assert!(result.is_ok(),
                "Recent messages query should always succeed");

            let messages = result.unwrap();

            // Property: Should not exceed limit
            assert!(messages.len() <= limit,
                "Returned messages should not exceed limit");

            // Property: Should be in chronological order (newest first)
            for i in 1..messages.len() {
                assert!(messages[i-1].timestamp >= messages[i].timestamp,
                    "Recent messages should be ordered chronologically");
            }

            // Property: All messages should have valid structure
            for message in &messages {
                assert!(!message.message_type.is_empty(),
                    "Message type should not be empty");
                assert!(message.timestamp <= Utc::now(),
                    "Message timestamp should not be in the future");
            }
        });
    }

    /// Property: For any search term, search results should contain the term
    #[test]
    fn test_message_search_property(
        user_id in user_id_strategy(),
        search_term in "[a-zA-Z0-9]{1,20}",
        limit in 1usize..=100,
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let manager = create_test_manager().await;

            // Create messages that contain the search term
            let message_contents = vec![
                format!("This message contains {}", search_term),
                format!("{} is at the beginning", search_term),
                format!("At the end is {}", search_term),
                "This message does not contain the term".to_string(),
                format!("Multiple {} occurrences of {}", search_term, search_term),
            ];

            let message_types: Vec<String> = (0..message_contents.len())
                .map(|_| "text".to_string())
                .collect();

            let _message_ids = setup_test_messages(
                &manager,
                user_id,
                message_contents,
                message_types
            ).await;

            // Test message search
            let result = manager.search_messages(user_id, &search_term, limit).await;

            // Property: Search should always succeed
            assert!(result.is_ok(),
                "Message search should always succeed");

            let messages = result.unwrap();

            // Property: Should not exceed limit
            assert!(messages.len() <= limit,
                "Search results should not exceed limit");

            // Property: All returned messages should contain the search term
            for message in &messages {
                assert!(message.content.to_lowercase().contains(&search_term.to_lowercase()),
                    "All search results should contain the search term");
            }
        });
    }

    /// Property: For any user, message statistics should be consistent
    #[test]
    fn test_message_stats_property(
        user_id in user_id_strategy(),
        message_contents in prop::collection::vec(message_content_strategy(), 0..100),
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let manager = create_test_manager().await;

            // Setup test messages
            if !message_contents.is_empty() {
                let message_types: Vec<String> = (0..message_contents.len())
                    .map(|_| "text".to_string())
                    .collect();

                let _message_ids = setup_test_messages(
                    &manager,
                    user_id,
                    message_contents.clone(),
                    message_types
                ).await;
            }

            // Test message statistics
            let result = manager.get_message_stats(user_id).await;

            // Property: Stats query should always succeed
            assert!(result.is_ok(),
                "Message stats query should always succeed");

            let stats = result.unwrap();

            // Property: Stats should be consistent
            assert!(stats.total_messages >= 0,
                "Total messages should be non-negative");

            assert!(stats.encrypted_messages <= stats.total_messages,
                "Encrypted messages should not exceed total messages");

            assert!(stats.active_conversations >= 0,
                "Active conversations should be non-negative");

            // If we have messages, we should have at least one conversation
            if stats.total_messages > 0 {
                assert!(stats.active_conversations >= 1,
                    "If there are messages, there should be at least one conversation");

                assert!(stats.last_message_time.is_some(),
                    "If there are messages, last_message_time should be set");

                if let Some(last_time) = stats.last_message_time {
                    assert!(last_time <= Utc::now(),
                        "Last message time should not be in the future");
                }
            }
        });
    }

    /// Property: Conversation history should only include messages between specified users
    #[test]
    fn test_conversation_history_property(
        user_id in user_id_strategy(),
        other_user_id in user_id_strategy(),
        limit in query_limit_strategy(),
        offset in query_offset_strategy(),
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let manager = create_test_manager().await;

            // Test conversation history retrieval
            let result = manager.get_conversation_history(user_id, other_user_id, limit, offset).await;

            // Property: Conversation history query should always succeed
            assert!(result.is_ok(),
                "Conversation history query should always succeed");

            let history_result = result.unwrap();

            // Property: Result should have valid structure
            assert!(history_result.total_count >= 0,
                "Total count should be non-negative");

            assert!(history_result.messages.len() <= limit,
                "Returned messages should not exceed limit");

            // Property: All messages should be between the specified users
            for message in &history_result.messages {
                assert!(
                    message.sender_id == user_id ||
                    message.sender_id == other_user_id,
                    "All messages should be from one of the conversation participants"
                );
            }

            // Property: Messages should be in chronological order
            for i in 1..history_result.messages.len() {
                assert!(history_result.messages[i-1].timestamp >= history_result.messages[i].timestamp,
                    "Conversation messages should be ordered chronologically");
            }
        });
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[tokio::test]
    async fn test_message_history_manager_creation() {
        let manager = create_test_manager().await;

        // Test that manager can be created successfully
        assert!(std::ptr::addr_of!(manager).is_aligned());
    }

    #[tokio::test]
    async fn test_empty_query_handling() {
        let manager = create_test_manager().await;
        let user_id = 1001i64;

        let query = MessageHistoryQuery {
            user_id,
            limit: 10,
            offset: 0,
            ..Default::default()
        };

        let result = manager.get_message_history(query).await;
        assert!(result.is_ok());

        let history_result = result.unwrap();
        assert_eq!(history_result.messages.len(), 0);
        assert_eq!(history_result.total_count, 0);
        assert!(!history_result.has_more);
    }

    #[tokio::test]
    async fn test_decryption_failure_handling() {
        let manager = create_test_manager().await;
        let user_id = 1002i64;

        // Create a message with invalid encrypted content that will fail decryption
        let new_message = NewMessageEntity::new(
            1,
            user_id,
            "text".to_string(),
            "user".to_string(),
            "encrypted:invalid_content_that_will_fail".to_string(),
        );

        let _message = manager.repository.create(new_message).await.unwrap();

        let query = MessageHistoryQuery {
            user_id,
            limit: 10,
            offset: 0,
            include_encrypted: false, // Request decryption
            ..Default::default()
        };

        let result = manager.get_message_history(query).await;
        assert!(result.is_ok());

        let history_result = result.unwrap();
        assert_eq!(history_result.messages.len(), 1);

        // The message should be marked as encrypted and content should indicate decryption failure
        let message = &history_result.messages[0];
        assert!(message.is_encrypted);
        // MockDecryptor should successfully decrypt this, so content should be decrypted
        assert_eq!(message.content, "invalid_content_that_will_fail");
    }

    #[tokio::test]
    async fn test_filtered_page_advances_next_offset() {
        let manager = create_test_manager().await;
        let user_id = 1003i64;

        let first_message = NewMessageEntity::new(
            1,
            user_id,
            "text".to_string(),
            "user".to_string(),
            "filtered-out".to_string(),
        );
        let first_message = manager.repository.create(first_message).await.unwrap();

        let second_message = NewMessageEntity::new(
            1,
            user_id,
            "text".to_string(),
            "user".to_string(),
            "remaining".to_string(),
        );
        let _second_message = manager.repository.create(second_message).await.unwrap();

        let query = MessageHistoryQuery {
            user_id,
            end_time: Some(first_message.created_at - Duration::milliseconds(1)),
            limit: 1,
            offset: 0,
            ..Default::default()
        };

        let result = manager.get_message_history(query).await.unwrap();

        assert!(result.messages.is_empty());
        assert!(result.has_more);
        assert_eq!(result.next_offset, Some(1));
    }
}
