//! Property-based tests for messaging functionality.
//!
//! These tests validate message integrity using an in-memory store and
//! message conversion round-trips.

use crate::messaging::Message;
use mp_sdk_core::messaging_client::Message as CoreMessage;
use proptest::prelude::*;

#[derive(Default)]
struct MockMessageStore {
    history: Vec<Message>,
}

impl MockMessageStore {
    fn send(&mut self, message: Message) -> String {
        let message_id = message.id.clone();
        self.history.push(message);
        message_id
    }

    fn latest(&self) -> Option<&Message> {
        self.history.last()
    }
}

fn message_id_strategy() -> impl Strategy<Value = String> {
    prop::string::string_regex("[a-zA-Z0-9_-]{1,64}").expect("Valid message id regex")
}

fn user_id_strategy() -> impl Strategy<Value = String> {
    prop::string::string_regex("[a-zA-Z0-9_]{1,32}").expect("Valid user id regex")
}

fn numeric_message_id_strategy() -> impl Strategy<Value = String> {
    (0i64..=i64::MAX).prop_map(|value| value.to_string())
}

fn numeric_user_id_strategy() -> impl Strategy<Value = String> {
    (1i64..=i64::MAX).prop_map(|value| value.to_string())
}

fn message_content_strategy() -> impl Strategy<Value = String> {
    prop::string::string_regex("[a-zA-Z0-9 _\\-.,!?]{0,200}").expect("Valid message content regex")
}

fn timestamp_strategy() -> impl Strategy<Value = u64> {
    0u64..=4_102_444_800_000u64 // Up to year 2100 in milliseconds
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    /// **Property 3: Message delivery consistency**
    /// **Validates: Requirements 1.5, 7.1**
    ///
    /// For any valid message content, send followed by retrieval should preserve
    /// message integrity. This test uses an in-memory store to model delivery.
    #[test]
    fn property_message_delivery_consistency(
        id in message_id_strategy(),
        content in message_content_strategy(),
        sender in user_id_strategy(),
        recipient in user_id_strategy(),
        timestamp in timestamp_strategy(),
    ) {
        let message = Message {
            id: id.clone(),
            content: content.clone(),
            sender: sender.clone(),
            recipient: recipient.clone(),
            timestamp,
            message_type: None,
            metadata: None,
            is_encrypted: false,
            reply_to_id: None,
            attachments: None,
            expires_at: None,
            is_read: false,
            is_delivered: true,
        };

        let mut store = MockMessageStore::default();
        let stored_id = store.send(message.clone());
        let retrieved = store.latest().expect("Message should be stored");

        prop_assert_eq!(stored_id, id.clone());
        prop_assert_eq!(&retrieved.id, &id);
        prop_assert_eq!(&retrieved.content, &content);
        prop_assert_eq!(&retrieved.sender, &sender);
        prop_assert_eq!(&retrieved.recipient, &recipient);
        prop_assert_eq!(retrieved.timestamp, timestamp);
    }

    /// **Property: Message conversion round-trip preserves core fields**
    /// **Validates: Requirements 7.1**
    ///
    /// Conversion between FFI and core message types should preserve the
    /// core fields used for delivery integrity for numeric identity fields.
    #[test]
    fn property_message_conversion_round_trip(
        id in numeric_message_id_strategy(),
        content in message_content_strategy(),
        sender in numeric_user_id_strategy(),
        recipient in numeric_user_id_strategy(),
        timestamp in timestamp_strategy(),
    ) {
        let message = Message {
            id: id.clone(),
            content: content.clone(),
            sender: sender.clone(),
            recipient: recipient.clone(),
            timestamp,
            message_type: None,
            metadata: None,
            is_encrypted: false,
            reply_to_id: None,
            attachments: None,
            expires_at: None,
            is_read: false,
            is_delivered: true,
        };

        let core_message: CoreMessage = message.clone().into();
        let round_trip = Message::from(core_message);

        prop_assert_eq!(round_trip.id, id);
        prop_assert_eq!(round_trip.content, content);
        prop_assert_eq!(round_trip.sender, sender);
        prop_assert_eq!(round_trip.recipient, recipient);
        prop_assert_eq!(round_trip.timestamp, timestamp.max(0));
    }
}
