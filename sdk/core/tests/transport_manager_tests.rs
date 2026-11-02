#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "im")] // IM client test (f6 task 2.5: runs with `--features im`)

//! Transport Manager Integration Tests
//!
//! Tests for the TransportManager with automatic selection and resilience.

use mp_sdk_core::{
    get_current_platform, PlatformType, TransportConfig, TransportManager, TransportState,
    TransportType,
};

#[tokio::test]
#[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
async fn test_transport_manager_basic_lifecycle() {
    // Create transport manager with default config
    let config = TransportConfig::default();
    let mut manager = TransportManager::new(config)
        .await
        .expect("Failed to create transport manager");

    // Verify initial state
    assert_eq!(manager.get_state().await, TransportState::Disconnected);
    assert!(!manager.is_connected().await);

    // Connect
    let connect_result = manager.connect().await;
    assert!(connect_result.is_ok(), "Connection should succeed");

    // Verify connected state
    assert!(manager.is_connected().await);
    assert_eq!(manager.get_state().await, TransportState::Connected);

    // Verify transport was selected
    let current_transport = manager.get_current_transport().await;
    assert!(current_transport.is_some());

    // Disconnect
    let disconnect_result = manager.disconnect().await;
    assert!(disconnect_result.is_ok(), "Disconnection should succeed");

    // Verify disconnected state
    assert!(!manager.is_connected().await);
    assert_eq!(manager.get_state().await, TransportState::Disconnected);
}

#[tokio::test]
#[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
async fn test_transport_manager_platform_specific_selection() {
    let config = TransportConfig::default();
    let mut manager = TransportManager::new(config)
        .await
        .expect("Failed to create transport manager");

    // Connect and verify platform-appropriate transport is selected
    manager.connect().await.expect("Connection should succeed");

    let current_transport = manager.get_current_transport().await;
    assert!(current_transport.is_some());

    let platform = get_current_platform();
    match platform {
        PlatformType::Native => {
            // Native should prefer TCP
            assert_eq!(current_transport.unwrap(), TransportType::Tcp);
        }
        PlatformType::Wasm => {
            // WASM should use WebSocket
            assert_eq!(current_transport.unwrap(), TransportType::WebSocket);
        }
    }
}

#[tokio::test]
#[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
async fn test_transport_manager_with_preferred_transport() {
    let mut config = TransportConfig::default();
    config.preferred_transport = Some(TransportType::WebSocket);

    let mut manager = TransportManager::new(config)
        .await
        .expect("Failed to create transport manager");

    manager.connect().await.expect("Connection should succeed");

    let current_transport = manager.get_current_transport().await;
    // The transport should be WebSocket since it's supported on all platforms
    // and we specified it as preferred
    assert_eq!(current_transport, Some(TransportType::WebSocket));
}

#[tokio::test]
#[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
async fn test_transport_manager_statistics() {
    let config = TransportConfig::default();
    let mut manager = TransportManager::new(config)
        .await
        .expect("Failed to create transport manager");

    // Initial stats
    let stats = manager.get_stats().await;
    assert_eq!(stats.successful_connections, 0);
    assert_eq!(stats.bytes_sent, 0);
    assert_eq!(stats.bytes_received, 0);

    // Connect
    manager.connect().await.expect("Connection should succeed");

    // Stats after connection
    let stats = manager.get_stats().await;
    assert_eq!(stats.successful_connections, 1);
    assert!(stats.last_connected.is_some());

    // Send data
    let test_data = b"Hello, transport!";
    manager.send(test_data).await.expect("Send should succeed");

    // Stats after send
    let stats = manager.get_stats().await;
    assert_eq!(stats.bytes_sent, test_data.len() as u64);
}

#[tokio::test]
async fn test_transport_manager_send_without_connection() {
    let config = TransportConfig::default();
    let mut manager = TransportManager::new(config)
        .await
        .expect("Failed to create transport manager");

    // Try to send without connecting
    let result = manager.send(b"test data").await;
    assert!(result.is_err());
}

#[tokio::test]
async fn test_transport_manager_receive_without_connection() {
    let config = TransportConfig::default();
    let mut manager = TransportManager::new(config)
        .await
        .expect("Failed to create transport manager");

    // Try to receive without connecting
    let result = manager.receive().await;
    assert!(result.is_err());
}

#[tokio::test]
#[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
async fn test_transport_manager_connection_info() {
    let config = TransportConfig::default();
    let mut manager = TransportManager::new(config)
        .await
        .expect("Failed to create transport manager");

    // Before connection
    let info = manager.get_connection_info().await;
    assert_eq!(info, "No transport connected");

    // After connection
    manager.connect().await.expect("Connection should succeed");
    let info = manager.get_connection_info().await;
    assert!(info.contains("connection"));
}

#[tokio::test]
#[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
async fn test_transport_manager_multiple_send_operations() {
    let config = TransportConfig::default();
    let mut manager = TransportManager::new(config)
        .await
        .expect("Failed to create transport manager");

    manager.connect().await.expect("Connection should succeed");

    // Send multiple messages
    for i in 0..5 {
        let data = format!("Message {}", i);
        let result = manager.send(data.as_bytes()).await;
        assert!(result.is_ok(), "Send {} should succeed", i);
    }

    // Verify stats
    let stats = manager.get_stats().await;
    assert!(stats.bytes_sent > 0);
}

#[tokio::test]
#[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
async fn test_transport_manager_reconnect_after_disconnect() {
    let config = TransportConfig::default();
    let mut manager = TransportManager::new(config)
        .await
        .expect("Failed to create transport manager");

    // First connection
    manager
        .connect()
        .await
        .expect("First connection should succeed");
    assert!(manager.is_connected().await);

    // Disconnect
    manager
        .disconnect()
        .await
        .expect("Disconnection should succeed");
    assert!(!manager.is_connected().await);

    // Reconnect
    manager
        .connect()
        .await
        .expect("Reconnection should succeed");
    assert!(manager.is_connected().await);

    // Verify stats show multiple connections
    let stats = manager.get_stats().await;
    assert_eq!(stats.successful_connections, 2);
}
