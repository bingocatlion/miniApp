#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "im")] // IM client test (f6 task 2.5: runs with `--features im`)

//! Property-based tests for Connection Management and Auto-Reconnect
//!
//! Feature: sdk-bindings-completion
//! Tests connection state management and auto-reconnect with exponential backoff

use mp_sdk_core::messaging_client::{
    ConnectionState, MessagingClientConfig, PlatformMessagingClient, UnifiedMessagingClient,
};
use tokio::time::{sleep, Duration};

/// Feature: sdk-bindings-completion, Property 9: 连接状态变化通知
///
/// For any connection state change (connected, disconnected, reconnecting),
/// the state change callback should be called with the new state value.
///
/// Validates: Requirements 9.1, 9.2
#[tokio::test]
#[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
async fn test_connection_state_change_notification() {
    let mut client = PlatformMessagingClient::new().await.unwrap();

    // Track state changes
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

    client
        .on_connection_state_changed(Box::new(move |state| {
            let _ = tx.send(state);
        }))
        .await;

    // Initialize client
    let config = MessagingClientConfig::default();
    client.initialize(config).await.unwrap();

    // Connect
    client.connect("ws://localhost:8081").await.unwrap();

    // Collect state changes
    let mut states = Vec::new();
    while let Ok(state) = rx.try_recv() {
        states.push(state);
    }

    // Property: Should have received state change notifications
    assert!(
        !states.is_empty(),
        "Should have received state change notifications"
    );

    // Should include Connecting and Connected states
    let has_connecting = states
        .iter()
        .any(|s| matches!(s, ConnectionState::Connecting));
    let has_connected = states
        .iter()
        .any(|s| matches!(s, ConnectionState::Connected));

    assert!(
        has_connecting || has_connected,
        "Should have received connection-related state changes"
    );

    println!("✓ Property 9 verified: Connection state changes trigger notifications");
    println!("  Received {} state changes", states.len());
}

/// Feature: sdk-bindings-completion, Property 11: 重连指数退避
///
/// For any sequence of consecutive reconnection failures, the reconnection
/// interval should grow exponentially.
///
/// Validates: Requirements 9.4
#[test]
fn test_exponential_backoff_calculation() {
    let initial_delay = 1000u64; // 1 second
    let multiplier = 2.0;
    let max_delay = 60000u64; // 60 seconds

    // Test exponential growth
    // Format: (current_delay, expected_next_delay)
    let delays = vec![
        (1000, 2000),    // Initial: 1000 * 2 = 2000
        (2000, 4000),    // 1st retry: 2000 * 2 = 4000
        (4000, 8000),    // 2nd retry: 4000 * 2 = 8000
        (8000, 16000),   // 3rd retry: 8000 * 2 = 16000
        (16000, 32000),  // 4th retry: 16000 * 2 = 32000
        (32000, 60000),  // 5th retry: 32000 * 2 = 64000, capped at 60000
        (60000, 60000),  // 6th retry: already at max, stays at max
        (120000, 60000), // 7th retry: should be capped at max_delay
    ];

    for (input_delay, expected_output) in delays {
        let next_delay =
            PlatformMessagingClient::calculate_next_delay(input_delay, multiplier, max_delay);

        assert_eq!(
            next_delay, expected_output,
            "Delay calculation failed for input {}: expected {}, got {}",
            input_delay, expected_output, next_delay
        );
    }

    println!("✓ Property 11 verified: Exponential backoff grows correctly and respects max delay");
}

/// Test that reconnect delay respects maximum
#[test]
fn test_reconnect_delay_maximum() {
    let max_delay = 30000u64;
    let multiplier = 2.0;

    // Start with a large delay
    let mut current_delay = 20000u64;

    // Apply backoff multiple times
    for _ in 0..10 {
        current_delay =
            PlatformMessagingClient::calculate_next_delay(current_delay, multiplier, max_delay);

        // Property: Should never exceed max delay
        assert!(
            current_delay <= max_delay,
            "Delay {} exceeds maximum {}",
            current_delay,
            max_delay
        );
    }

    // Property: Should eventually reach max delay
    assert_eq!(current_delay, max_delay, "Should reach maximum delay");

    println!("✓ Reconnect delay correctly capped at maximum");
}

/// Test exponential backoff with different multipliers
#[test]
fn test_exponential_backoff_with_different_multipliers() {
    let initial_delay = 1000u64;
    let max_delay = 100000u64;

    let test_cases = vec![
        (1.5, vec![1000, 1500, 2250, 3375, 5062]),
        (2.0, vec![1000, 2000, 4000, 8000, 16000]),
        (3.0, vec![1000, 3000, 9000, 27000, 81000]),
    ];

    for (multiplier, expected_sequence) in test_cases {
        let mut current_delay = initial_delay;
        let mut actual_sequence = vec![current_delay];

        for _ in 0..4 {
            current_delay =
                PlatformMessagingClient::calculate_next_delay(current_delay, multiplier, max_delay);
            actual_sequence.push(current_delay);
        }

        assert_eq!(
            actual_sequence, expected_sequence,
            "Backoff sequence incorrect for multiplier {}",
            multiplier
        );

        println!(
            "✓ Exponential backoff verified for multiplier {}: {:?}",
            multiplier, actual_sequence
        );
    }
}

/// Test configuration defaults
#[test]
fn test_messaging_config_defaults() {
    let config = MessagingClientConfig::default();

    // Verify auto-reconnect is enabled by default
    assert!(
        config.enable_auto_reconnect,
        "Auto-reconnect should be enabled by default"
    );

    // Verify reasonable defaults
    assert_eq!(
        config.initial_reconnect_delay_ms, 1000,
        "Initial delay should be 1 second"
    );
    assert_eq!(
        config.max_reconnect_delay_ms, 60000,
        "Max delay should be 60 seconds"
    );
    assert_eq!(
        config.backoff_multiplier, 2.0,
        "Backoff multiplier should be 2.0"
    );
    assert_eq!(
        config.max_reconnect_attempts, 0,
        "Max attempts should be 0 (infinite)"
    );

    println!("✓ Messaging config defaults are correct");
}

/// Test that backoff is monotonically increasing
#[test]
fn test_backoff_monotonic_increase() {
    let initial_delay = 100u64;
    let multiplier = 1.5;
    let max_delay = 10000u64;

    let mut current_delay = initial_delay;
    let mut previous_delay = 0u64;

    for _ in 0..20 {
        current_delay =
            PlatformMessagingClient::calculate_next_delay(current_delay, multiplier, max_delay);

        // Property: Delay should be monotonically increasing (or stay at max)
        assert!(
            current_delay >= previous_delay,
            "Delay decreased from {} to {}",
            previous_delay,
            current_delay
        );

        previous_delay = current_delay;

        // Once we hit max, should stay there
        if current_delay == max_delay {
            break;
        }
    }

    println!("✓ Backoff delay is monotonically increasing");
}
