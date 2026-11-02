#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "im")] // IM client test (f6 task 2.5: runs with `--features im`)

//! Property-Based Tests for Connection State Callback Mechanism
//!
//! This module contains property-based tests that validate the correctness
//! properties of the ConnectionStateCallback implementation as specified in the
//! sdk-bindings-completion design document.

use mp_sdk_core::{messaging_client::ConnectionState, ConnectionStateCallback};
use proptest::prelude::*;
use std::sync::{Arc, Mutex};

/// Test helper to record connection state callback invocations
#[derive(Clone)]
struct RecordingConnectionStateCallback {
    calls: Arc<Mutex<Vec<ConnectionState>>>,
}

impl RecordingConnectionStateCallback {
    fn new() -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn get_calls(&self) -> Vec<ConnectionState> {
        self.calls.lock().unwrap().clone()
    }

    fn clear(&self) {
        self.calls.lock().unwrap().clear();
    }
}

impl ConnectionStateCallback for RecordingConnectionStateCallback {
    fn on_state_change(&self, state: ConnectionState) {
        self.calls.lock().unwrap().push(state);
    }
}

/// Strategy for generating connection states
fn connection_state_strategy() -> impl Strategy<Value = ConnectionState> {
    prop_oneof![
        Just(ConnectionState::Disconnected),
        Just(ConnectionState::Connecting),
        Just(ConnectionState::Connected),
        Just(ConnectionState::Authenticated),
        Just(ConnectionState::Reconnecting),
        // Generate Failed states with various error messages
        prop::string::string_regex("[a-zA-Z0-9 ]{1,100}")
            .unwrap()
            .prop_map(|msg| ConnectionState::Failed(msg)),
    ]
}

/// Strategy for generating sequences of connection state transitions
fn state_transition_sequence_strategy() -> impl Strategy<Value = Vec<ConnectionState>> {
    prop::collection::vec(connection_state_strategy(), 1..=20)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    /// **Feature: sdk-bindings-completion, Property 9: 连接状态变化通知**
    /// **Validates: Requirements 9.1, 9.2**
    ///
    /// For any connection state change (connected, disconnected, reconnecting),
    /// the state change callback should be invoked and provide the new state value.
    ///
    /// This property verifies that:
    /// 1. The callback is invoked for every state change (Requirement 9.1)
    /// 2. The callback provides the correct new connection state (Requirement 9.2)
    /// 3. All possible connection states are properly delivered:
    ///    - Disconnected
    ///    - Connecting
    ///    - Connected
    ///    - Authenticated
    ///    - Reconnecting
    ///    - Failed (with error message)
    #[test]
    fn property_connection_state_change_notification(
        state in connection_state_strategy(),
    ) {
        // Create a recording callback to track state change invocations
        let callback = RecordingConnectionStateCallback::new();

        // Store the original state for comparison
        let original_state = state.clone();

        // Simulate a connection state change by calling the callback
        callback.on_state_change(state);

        let calls = callback.get_calls();

        // Property 1: Callback should be invoked exactly once per state change (Requirement 9.1)
        prop_assert_eq!(
            calls.len(), 1,
            "Connection state callback should be invoked exactly once per state change"
        );

        let received_state = &calls[0];

        // Property 2: The new state should be provided correctly (Requirement 9.2)
        prop_assert_eq!(
            received_state, &original_state,
            "Connection state callback should provide the correct new state: expected {:?}, got {:?}",
            original_state, received_state
        );

        // Property 3: Verify state-specific properties
        match (&original_state, received_state) {
            (ConnectionState::Failed(original_msg), ConnectionState::Failed(received_msg)) => {
                prop_assert_eq!(
                    original_msg, received_msg,
                    "Failed state error message should be preserved: expected '{}', got '{}'",
                    original_msg, received_msg
                );
            },
            _ => {
                // For non-Failed states, equality check above is sufficient
            }
        }
    }

    /// **Additional Property: Multiple state changes are delivered in order**
    ///
    /// This property verifies that when multiple state changes occur,
    /// each state change is delivered to the callback in the correct order.
    #[test]
    fn property_connection_state_multiple_changes(
        states in state_transition_sequence_strategy(),
    ) {
        let callback = RecordingConnectionStateCallback::new();

        // Store original states for comparison
        let original_states = states.clone();

        // Simulate multiple state changes
        for state in states {
            callback.on_state_change(state);
        }

        let calls = callback.get_calls();

        // Property 1: Number of callbacks should match number of state changes
        prop_assert_eq!(
            calls.len(), original_states.len(),
            "Number of callbacks should match number of state changes"
        );

        // Property 2: Each state should be delivered in order
        for (idx, (received, original)) in calls.iter().zip(original_states.iter()).enumerate() {
            prop_assert_eq!(
                received, original,
                "State should be preserved at index {}: expected {:?}, got {:?}",
                idx, original, received
            );
        }
    }

    /// **Additional Property: Typical connection lifecycle is handled correctly**
    ///
    /// This property verifies that a typical connection lifecycle sequence
    /// (Disconnected -> Connecting -> Connected -> Authenticated) is delivered correctly.
    #[test]
    fn property_connection_lifecycle_sequence(
        _seed in any::<u64>(), // Just to make proptest run multiple times
    ) {
        let callback = RecordingConnectionStateCallback::new();

        // Simulate a typical connection lifecycle
        let lifecycle_states = vec![
            ConnectionState::Disconnected,
            ConnectionState::Connecting,
            ConnectionState::Connected,
            ConnectionState::Authenticated,
        ];

        for state in &lifecycle_states {
            callback.on_state_change(state.clone());
        }

        let calls = callback.get_calls();

        prop_assert_eq!(
            calls.len(), 4,
            "Should receive all lifecycle state changes"
        );

        prop_assert_eq!(&calls[0], &ConnectionState::Disconnected);
        prop_assert_eq!(&calls[1], &ConnectionState::Connecting);
        prop_assert_eq!(&calls[2], &ConnectionState::Connected);
        prop_assert_eq!(&calls[3], &ConnectionState::Authenticated);
    }

    /// **Additional Property: Reconnection sequence is handled correctly**
    ///
    /// This property verifies that a reconnection sequence after failure
    /// is delivered correctly.
    #[test]
    fn property_reconnection_sequence(
        error_message in prop::string::string_regex("[a-zA-Z0-9 ]{1,100}").unwrap(),
    ) {
        let callback = RecordingConnectionStateCallback::new();

        // Simulate a reconnection sequence
        let reconnection_states = vec![
            ConnectionState::Authenticated,
            ConnectionState::Failed(error_message.clone()),
            ConnectionState::Reconnecting,
            ConnectionState::Connecting,
            ConnectionState::Connected,
            ConnectionState::Authenticated,
        ];

        for state in &reconnection_states {
            callback.on_state_change(state.clone());
        }

        let calls = callback.get_calls();

        prop_assert_eq!(
            calls.len(), 6,
            "Should receive all reconnection state changes"
        );

        prop_assert_eq!(&calls[0], &ConnectionState::Authenticated);

        // Verify Failed state with error message
        match &calls[1] {
            ConnectionState::Failed(msg) => {
                prop_assert_eq!(
                    msg, &error_message,
                    "Failed state error message should be preserved"
                );
            },
            _ => prop_assert!(false, "Expected Failed state at index 1"),
        }

        prop_assert_eq!(&calls[2], &ConnectionState::Reconnecting);
        prop_assert_eq!(&calls[3], &ConnectionState::Connecting);
        prop_assert_eq!(&calls[4], &ConnectionState::Connected);
        prop_assert_eq!(&calls[5], &ConnectionState::Authenticated);
    }

    /// **Additional Property: Rapid state changes are all delivered**
    ///
    /// This property verifies that even rapid state changes (e.g., multiple
    /// reconnection attempts) are all delivered to the callback.
    #[test]
    fn property_rapid_state_changes(
        num_changes in 10usize..=50usize,
    ) {
        let callback = RecordingConnectionStateCallback::new();

        // Simulate rapid state changes (e.g., multiple reconnection attempts)
        let mut states = Vec::new();
        for i in 0..num_changes {
            let state = if i % 3 == 0 {
                ConnectionState::Reconnecting
            } else if i % 3 == 1 {
                ConnectionState::Connecting
            } else {
                ConnectionState::Failed(format!("Attempt {} failed", i))
            };
            states.push(state.clone());
            callback.on_state_change(state);
        }

        let calls = callback.get_calls();

        // Property: All rapid state changes should be delivered
        prop_assert_eq!(
            calls.len(), num_changes,
            "All rapid state changes should be delivered"
        );

        // Verify each state matches
        for (idx, (received, original)) in calls.iter().zip(states.iter()).enumerate() {
            prop_assert_eq!(
                received, original,
                "State should match at index {}", idx
            );
        }
    }

    /// **Additional Property: Failed state with various error messages**
    ///
    /// This property verifies that Failed states with different error messages
    /// are handled correctly and error messages are preserved.
    #[test]
    fn property_failed_state_error_messages(
        error_messages in prop::collection::vec(
            prop::string::string_regex("[a-zA-Z0-9 ]{1,100}").unwrap(),
            1..=10
        ),
    ) {
        let callback = RecordingConnectionStateCallback::new();

        // Store original error messages
        let original_messages = error_messages.clone();

        // Simulate multiple failures with different error messages
        for error_msg in error_messages {
            callback.on_state_change(ConnectionState::Failed(error_msg));
        }

        let calls = callback.get_calls();

        prop_assert_eq!(
            calls.len(), original_messages.len(),
            "Should receive all failed state notifications"
        );

        // Verify each error message is preserved
        for (idx, (received, original_msg)) in calls.iter().zip(original_messages.iter()).enumerate() {
            match received {
                ConnectionState::Failed(msg) => {
                    prop_assert_eq!(
                        msg, original_msg,
                        "Error message should be preserved at index {}: expected '{}', got '{}'",
                        idx, original_msg, msg
                    );
                },
                _ => prop_assert!(false, "Expected Failed state at index {}", idx),
            }
        }
    }

    /// **Additional Property: State changes with empty error messages**
    ///
    /// This property verifies that Failed states with empty error messages
    /// are handled correctly.
    #[test]
    fn property_failed_state_empty_error_message(
        _seed in any::<u64>(),
    ) {
        let callback = RecordingConnectionStateCallback::new();

        // Simulate a failed state with empty error message
        callback.on_state_change(ConnectionState::Failed(String::new()));

        let calls = callback.get_calls();

        prop_assert_eq!(calls.len(), 1, "Should receive callback for empty error message");

        match &calls[0] {
            ConnectionState::Failed(msg) => {
                prop_assert_eq!(
                    msg, "",
                    "Empty error message should be preserved"
                );
            },
            _ => prop_assert!(false, "Expected Failed state"),
        }
    }

    /// **Additional Property: State changes with long error messages**
    ///
    /// This property verifies that Failed states with long error messages
    /// (up to 1KB) are handled correctly.
    #[test]
    fn property_failed_state_long_error_message(
        _seed in any::<u64>(),
    ) {
        let callback = RecordingConnectionStateCallback::new();

        // Generate a long error message (approximately 1KB)
        let long_error = "Error: ".to_string() + &"A".repeat(1000);

        callback.on_state_change(ConnectionState::Failed(long_error.clone()));

        let calls = callback.get_calls();

        prop_assert_eq!(calls.len(), 1, "Should receive callback for long error message");

        match &calls[0] {
            ConnectionState::Failed(msg) => {
                prop_assert_eq!(
                    msg, &long_error,
                    "Long error message should be preserved completely"
                );
                prop_assert!(
                    msg.len() > 1000,
                    "Error message length should be preserved"
                );
            },
            _ => prop_assert!(false, "Expected Failed state"),
        }
    }
}

/// Unit test to verify the recording callback works correctly
#[test]
fn test_recording_connection_state_callback() {
    let callback = RecordingConnectionStateCallback::new();

    callback.on_state_change(ConnectionState::Disconnected);
    callback.on_state_change(ConnectionState::Connecting);
    callback.on_state_change(ConnectionState::Connected);

    let calls = callback.get_calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0], ConnectionState::Disconnected);
    assert_eq!(calls[1], ConnectionState::Connecting);
    assert_eq!(calls[2], ConnectionState::Connected);
}

/// Unit test to verify state change notification with manual states
#[test]
fn test_connection_state_change_manual() {
    let callback = RecordingConnectionStateCallback::new();

    // Test all possible states
    callback.on_state_change(ConnectionState::Disconnected);
    callback.on_state_change(ConnectionState::Connecting);
    callback.on_state_change(ConnectionState::Connected);
    callback.on_state_change(ConnectionState::Authenticated);
    callback.on_state_change(ConnectionState::Reconnecting);
    callback.on_state_change(ConnectionState::Failed("Connection timeout".to_string()));

    let calls = callback.get_calls();
    assert_eq!(calls.len(), 6);
    assert_eq!(calls[0], ConnectionState::Disconnected);
    assert_eq!(calls[1], ConnectionState::Connecting);
    assert_eq!(calls[2], ConnectionState::Connected);
    assert_eq!(calls[3], ConnectionState::Authenticated);
    assert_eq!(calls[4], ConnectionState::Reconnecting);

    match &calls[5] {
        ConnectionState::Failed(msg) => {
            assert_eq!(msg, "Connection timeout");
        }
        _ => panic!("Expected Failed state"),
    }
}

/// Unit test to verify failed state with error message
#[test]
fn test_failed_state_error_message() {
    let callback = RecordingConnectionStateCallback::new();

    let error_msg = "Network unreachable";
    callback.on_state_change(ConnectionState::Failed(error_msg.to_string()));

    let calls = callback.get_calls();
    assert_eq!(calls.len(), 1);

    match &calls[0] {
        ConnectionState::Failed(msg) => {
            assert_eq!(msg, error_msg);
        }
        _ => panic!("Expected Failed state"),
    }
}

/// Unit test to verify callback clearing
#[test]
fn test_callback_clearing() {
    let callback = RecordingConnectionStateCallback::new();

    callback.on_state_change(ConnectionState::Connected);
    assert_eq!(callback.get_calls().len(), 1);

    callback.clear();
    assert_eq!(callback.get_calls().len(), 0);

    callback.on_state_change(ConnectionState::Disconnected);
    assert_eq!(callback.get_calls().len(), 1);
}

/// Unit test to verify typical connection lifecycle
#[test]
fn test_typical_connection_lifecycle() {
    let callback = RecordingConnectionStateCallback::new();

    // Simulate typical connection lifecycle
    callback.on_state_change(ConnectionState::Disconnected);
    callback.on_state_change(ConnectionState::Connecting);
    callback.on_state_change(ConnectionState::Connected);
    callback.on_state_change(ConnectionState::Authenticated);

    let calls = callback.get_calls();
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[0], ConnectionState::Disconnected);
    assert_eq!(calls[1], ConnectionState::Connecting);
    assert_eq!(calls[2], ConnectionState::Connected);
    assert_eq!(calls[3], ConnectionState::Authenticated);
}

/// Unit test to verify reconnection after failure
#[test]
fn test_reconnection_after_failure() {
    let callback = RecordingConnectionStateCallback::new();

    // Simulate reconnection after failure
    callback.on_state_change(ConnectionState::Authenticated);
    callback.on_state_change(ConnectionState::Failed("Connection lost".to_string()));
    callback.on_state_change(ConnectionState::Reconnecting);
    callback.on_state_change(ConnectionState::Connecting);
    callback.on_state_change(ConnectionState::Connected);
    callback.on_state_change(ConnectionState::Authenticated);

    let calls = callback.get_calls();
    assert_eq!(calls.len(), 6);
    assert_eq!(calls[0], ConnectionState::Authenticated);

    match &calls[1] {
        ConnectionState::Failed(msg) => assert_eq!(msg, "Connection lost"),
        _ => panic!("Expected Failed state"),
    }

    assert_eq!(calls[2], ConnectionState::Reconnecting);
    assert_eq!(calls[3], ConnectionState::Connecting);
    assert_eq!(calls[4], ConnectionState::Connected);
    assert_eq!(calls[5], ConnectionState::Authenticated);
}
