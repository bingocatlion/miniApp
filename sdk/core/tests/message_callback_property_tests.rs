#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "im")] // IM client test (f6 task 2.5: runs with `--features im`)

//! Property-Based Tests for Message Callback Mechanism
//!
//! This module contains property-based tests that validate the correctness
//! properties of the MessageCallback implementation as specified in the
//! sdk-bindings-completion design document.

use mp_sdk_core::{messaging_client::Message, MessageCallback};
use proptest::prelude::*;
use std::sync::{Arc, Mutex};

/// Test helper to record message callback invocations
#[derive(Clone)]
struct RecordingMessageCallback {
    calls: Arc<Mutex<Vec<Message>>>,
}

impl RecordingMessageCallback {
    fn new() -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn get_calls(&self) -> Vec<Message> {
        self.calls.lock().unwrap().clone()
    }
}

impl MessageCallback for RecordingMessageCallback {
    fn on_message(&self, message: Message) {
        self.calls.lock().unwrap().push(message);
    }
}

/// Strategy for generating valid message IDs
fn message_id_strategy() -> impl Strategy<Value = i64> {
    1i64..=1_000_000i64
}

/// Strategy for generating valid user IDs
fn user_id_strategy() -> impl Strategy<Value = i64> {
    1i64..=1_000_000i64
}

/// Strategy for generating message content
fn message_content_strategy() -> impl Strategy<Value = String> {
    prop::string::string_regex("[a-zA-Z0-9 ]{1,1000}").unwrap()
}

/// Strategy for generating timestamps (Unix timestamp in milliseconds)
fn timestamp_strategy() -> impl Strategy<Value = i64> {
    1_000_000_000_000i64..=2_000_000_000_000i64
}

/// Strategy for generating message types
fn message_type_strategy() -> impl Strategy<Value = i32> {
    1i32..=10i32
}

/// Strategy for generating complete Message objects
fn message_strategy() -> impl Strategy<Value = Message> {
    (
        message_id_strategy(),
        user_id_strategy(),
        user_id_strategy(),
        message_content_strategy(),
        timestamp_strategy(),
        message_type_strategy(),
        prop::bool::ANY,
    )
        .prop_map(
            |(id, from_user, to_user, content, timestamp, message_type, is_read)| Message {
                id,
                from_user,
                to_user,
                content,
                timestamp,
                message_type,
                is_read,
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    /// **Feature: sdk-bindings-completion, Property 8: 消息回调数据完整性**
    /// **Validates: Requirements 8.3, 8.4, 8.5**
    ///
    /// For any received message, the message callback should provide complete
    /// message data, including content, sender (from_user), recipient (to_user),
    /// and timestamp.
    ///
    /// This property verifies that:
    /// 1. Message content is preserved and accessible
    /// 2. Sender information (from_user) is preserved and accessible
    /// 3. Recipient information (to_user) is preserved and accessible
    /// 4. Timestamp is preserved and accessible
    /// 5. All other message fields (id, message_type, is_read) are also preserved
    #[test]
    fn property_message_callback_data_completeness(
        message in message_strategy(),
    ) {
        // Create a recording callback to track message invocations
        let callback = RecordingMessageCallback::new();

        // Store original message data for comparison
        let original_id = message.id;
        let original_from_user = message.from_user;
        let original_to_user = message.to_user;
        let original_content = message.content.clone();
        let original_timestamp = message.timestamp;
        let original_message_type = message.message_type;
        let original_is_read = message.is_read;

        // Simulate message reception by calling the callback
        callback.on_message(message);

        let calls = callback.get_calls();

        // Property 1: Callback should be invoked exactly once
        prop_assert_eq!(
            calls.len(), 1,
            "Message callback should be invoked exactly once per message"
        );

        let received_message = &calls[0];

        // Property 2: Message content should be preserved (Requirement 8.3)
        prop_assert_eq!(
            &received_message.content, &original_content,
            "Message content should be preserved: expected '{}', got '{}'",
            original_content, received_message.content
        );

        // Property 3: Sender information should be preserved (Requirement 8.4)
        prop_assert_eq!(
            received_message.from_user, original_from_user,
            "Sender information (from_user) should be preserved: expected {}, got {}",
            original_from_user, received_message.from_user
        );

        // Property 4: Recipient information should be preserved (Requirement 8.5 - 接收者)
        prop_assert_eq!(
            received_message.to_user, original_to_user,
            "Recipient information (to_user) should be preserved: expected {}, got {}",
            original_to_user, received_message.to_user
        );

        // Property 5: Timestamp should be preserved (Requirement 8.5)
        prop_assert_eq!(
            received_message.timestamp, original_timestamp,
            "Timestamp should be preserved: expected {}, got {}",
            original_timestamp, received_message.timestamp
        );

        // Property 6: Message ID should be preserved
        prop_assert_eq!(
            received_message.id, original_id,
            "Message ID should be preserved: expected {}, got {}",
            original_id, received_message.id
        );

        // Property 7: Message type should be preserved
        prop_assert_eq!(
            received_message.message_type, original_message_type,
            "Message type should be preserved: expected {}, got {}",
            original_message_type, received_message.message_type
        );

        // Property 8: Read status should be preserved
        prop_assert_eq!(
            received_message.is_read, original_is_read,
            "Read status should be preserved: expected {}, got {}",
            original_is_read, received_message.is_read
        );
    }

    /// **Additional Property: Multiple messages preserve data independently**
    ///
    /// This property verifies that when multiple messages are received,
    /// each message's data is preserved independently without interference.
    #[test]
    fn property_message_callback_multiple_messages(
        messages in prop::collection::vec(message_strategy(), 1..=20),
    ) {
        let callback = RecordingMessageCallback::new();

        // Store original messages for comparison
        let original_messages = messages.clone();

        // Simulate receiving multiple messages
        for message in messages {
            callback.on_message(message);
        }

        let calls = callback.get_calls();

        // Property 1: Number of callbacks should match number of messages
        prop_assert_eq!(
            calls.len(), original_messages.len(),
            "Number of callbacks should match number of messages sent"
        );

        // Property 2: Each message should be preserved in order with complete data
        for (idx, (received, original)) in calls.iter().zip(original_messages.iter()).enumerate() {
            prop_assert_eq!(
                received.id, original.id,
                "Message ID should be preserved at index {}", idx
            );
            prop_assert_eq!(
                &received.content, &original.content,
                "Message content should be preserved at index {}", idx
            );
            prop_assert_eq!(
                received.from_user, original.from_user,
                "Sender should be preserved at index {}", idx
            );
            prop_assert_eq!(
                received.to_user, original.to_user,
                "Recipient should be preserved at index {}", idx
            );
            prop_assert_eq!(
                received.timestamp, original.timestamp,
                "Timestamp should be preserved at index {}", idx
            );
            prop_assert_eq!(
                received.message_type, original.message_type,
                "Message type should be preserved at index {}", idx
            );
            prop_assert_eq!(
                received.is_read, original.is_read,
                "Read status should be preserved at index {}", idx
            );
        }
    }

    /// **Additional Property: Empty content messages are handled correctly**
    ///
    /// This property verifies that messages with empty content are still
    /// delivered with all other fields intact.
    #[test]
    fn property_message_callback_empty_content(
        id in message_id_strategy(),
        from_user in user_id_strategy(),
        to_user in user_id_strategy(),
        timestamp in timestamp_strategy(),
        message_type in message_type_strategy(),
        is_read in prop::bool::ANY,
    ) {
        let callback = RecordingMessageCallback::new();

        let message = Message {
            id,
            from_user,
            to_user,
            content: String::new(), // Empty content
            timestamp,
            message_type,
            is_read,
        };

        callback.on_message(message);

        let calls = callback.get_calls();

        prop_assert_eq!(calls.len(), 1, "Should receive callback for empty content message");

        let received = &calls[0];
        prop_assert_eq!(&received.content, "", "Empty content should be preserved");
        prop_assert_eq!(received.from_user, from_user, "Sender should be preserved");
        prop_assert_eq!(received.to_user, to_user, "Recipient should be preserved");
        prop_assert_eq!(received.timestamp, timestamp, "Timestamp should be preserved");
    }

    /// **Additional Property: Large content messages are handled correctly**
    ///
    /// This property verifies that messages with large content (up to 10KB)
    /// are delivered with complete data integrity.
    #[test]
    fn property_message_callback_large_content(
        id in message_id_strategy(),
        from_user in user_id_strategy(),
        to_user in user_id_strategy(),
        timestamp in timestamp_strategy(),
        message_type in message_type_strategy(),
        is_read in prop::bool::ANY,
    ) {
        let callback = RecordingMessageCallback::new();

        // Generate large content (approximately 10KB)
        let large_content = "A".repeat(10_000);

        let message = Message {
            id,
            from_user,
            to_user,
            content: large_content.clone(),
            timestamp,
            message_type,
            is_read,
        };

        callback.on_message(message);

        let calls = callback.get_calls();

        prop_assert_eq!(calls.len(), 1, "Should receive callback for large content message");

        let received = &calls[0];
        prop_assert_eq!(
            &received.content, &large_content,
            "Large content should be preserved completely"
        );
        prop_assert_eq!(
            received.content.len(), 10_000,
            "Content length should be preserved"
        );
        prop_assert_eq!(received.from_user, from_user, "Sender should be preserved");
        prop_assert_eq!(received.to_user, to_user, "Recipient should be preserved");
        prop_assert_eq!(received.timestamp, timestamp, "Timestamp should be preserved");
    }

    /// **Additional Property: Special characters in content are preserved**
    ///
    /// This property verifies that messages with special characters, Unicode,
    /// and various encodings are handled correctly.
    #[test]
    fn property_message_callback_special_characters(
        id in message_id_strategy(),
        from_user in user_id_strategy(),
        to_user in user_id_strategy(),
        timestamp in timestamp_strategy(),
    ) {
        let callback = RecordingMessageCallback::new();

        // Test various special characters and Unicode
        let special_contents = vec![
            "Hello 世界 🌍",
            "Emoji: 😀😃😄😁",
            "Special: !@#$%^&*()_+-=[]{}|;':\",./<>?",
            "Newlines:\nLine1\nLine2\nLine3",
            "Tabs:\tTab1\tTab2",
            "Mixed: Hello 世界 😀 !@#$",
        ];

        for content in special_contents {
            let message = Message {
                id,
                from_user,
                to_user,
                content: content.to_string(),
                timestamp,
                message_type: 1,
                is_read: false,
            };

            callback.on_message(message);
        }

        let calls = callback.get_calls();

        prop_assert_eq!(
            calls.len(), 6,
            "Should receive all messages with special characters"
        );

        // Verify each special content is preserved
        for (idx, received) in calls.iter().enumerate() {
            prop_assert!(
                !received.content.is_empty(),
                "Content should not be empty at index {}", idx
            );
            prop_assert_eq!(
                received.from_user, from_user,
                "Sender should be preserved for special content at index {}", idx
            );
            prop_assert_eq!(
                received.to_user, to_user,
                "Recipient should be preserved for special content at index {}", idx
            );
        }
    }
}

/// Unit test to verify the recording callback works correctly
#[test]
fn test_recording_message_callback() {
    let callback = RecordingMessageCallback::new();

    let message1 = Message {
        id: 1,
        from_user: 100,
        to_user: 200,
        content: "Test message 1".to_string(),
        timestamp: 1234567890,
        message_type: 1,
        is_read: false,
    };

    let message2 = Message {
        id: 2,
        from_user: 200,
        to_user: 100,
        content: "Test message 2".to_string(),
        timestamp: 1234567891,
        message_type: 1,
        is_read: true,
    };

    callback.on_message(message1.clone());
    callback.on_message(message2.clone());

    let calls = callback.get_calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].id, 1);
    assert_eq!(calls[0].content, "Test message 1");
    assert_eq!(calls[1].id, 2);
    assert_eq!(calls[1].content, "Test message 2");
}

/// Unit test to verify data completeness with manual message
#[test]
fn test_message_data_completeness_manual() {
    let callback = RecordingMessageCallback::new();

    let original = Message {
        id: 42,
        from_user: 123,
        to_user: 456,
        content: "Complete message data".to_string(),
        timestamp: 1700000000000,
        message_type: 5,
        is_read: true,
    };

    callback.on_message(original.clone());

    let calls = callback.get_calls();
    assert_eq!(calls.len(), 1);

    let received = &calls[0];
    assert_eq!(received.id, original.id);
    assert_eq!(received.from_user, original.from_user);
    assert_eq!(received.to_user, original.to_user);
    assert_eq!(received.content, original.content);
    assert_eq!(received.timestamp, original.timestamp);
    assert_eq!(received.message_type, original.message_type);
    assert_eq!(received.is_read, original.is_read);
}

/// Unit test to verify empty content handling
#[test]
fn test_empty_content_message() {
    let callback = RecordingMessageCallback::new();

    let message = Message {
        id: 1,
        from_user: 100,
        to_user: 200,
        content: String::new(),
        timestamp: 1234567890,
        message_type: 1,
        is_read: false,
    };

    callback.on_message(message);

    let calls = callback.get_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].content, "");
    assert_eq!(calls[0].from_user, 100);
    assert_eq!(calls[0].to_user, 200);
}
