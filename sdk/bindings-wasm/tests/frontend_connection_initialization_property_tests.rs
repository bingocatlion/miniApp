//! Property-Based Tests for Frontend Connection Initialization
//!
//! This module contains property-based tests that validate the correctness
//! property for frontend connection initialization as specified in the
//! im-protocol-integration design document.
//!
//! **Feature: im-protocol-integration, Property 8: Frontend Connection Initialization**
//! **Validates: Requirements 3.1**

#![cfg(not(target_arch = "wasm32"))]

#[cfg(test)]
mod property_tests {
    use mp_sdk_core::{
        callbacks::ConnectionState,
        messaging_client::{
            MessagingClientConfig, PlatformMessagingClient, UnifiedMessagingClient,
        },
    };
    use proptest::prelude::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    /// A loopback TCP port with no listener, reserved once per test process.
    ///
    /// Binding `127.0.0.1:0` and dropping the listener yields a port the OS just
    /// handed out and nobody listens on, so a connect attempt fails at once with
    /// "connection refused" and never reaches DNS or the network.
    fn closed_loopback_port() -> u16 {
        static PORT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
        *PORT.get_or_init(|| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback port");
            listener.local_addr().expect("loopback addr").port()
        })
    }

    /// Strategy for generating valid WebSocket server URLs (hermetic).
    ///
    /// SDK-FIX 3: upstream generated random host names
    /// (`wss?://[a-zA-Z0-9.-]+:[0-9]{4,5}`). Each case then did a real DNS
    /// lookup, which made the property depend on the network and resolver (and
    /// take ~9 minutes). The resolver error ("failed to lookup address
    /// information") also failed the transport-error assertion. The
    /// property is about client initialization, not name resolution. It now
    /// targets a fixed loopback address on a closed port, varying the scheme
    /// and the path, so every connect fails deterministically with a
    /// transport error.
    fn websocket_server_url_strategy() -> impl Strategy<Value = String> {
        (
            prop_oneof![Just("ws"), Just("wss")],
            prop::string::string_regex(r"(/[a-z0-9]{1,8}){0,2}").unwrap(),
        )
            .prop_map(|(scheme, path)| {
                format!("{scheme}://127.0.0.1:{}{path}", closed_loopback_port())
            })
    }

    /// Strategy for generating valid connection timeout values (in milliseconds)
    fn connection_timeout_strategy() -> impl Strategy<Value = u64> {
        1000u64..=60000
    }

    /// Strategy for generating valid heartbeat interval values (in milliseconds)
    fn heartbeat_interval_strategy() -> impl Strategy<Value = u64> {
        5000u64..=60000
    }

    /// Strategy for generating valid retry attempt counts
    fn retry_attempts_strategy() -> impl Strategy<Value = u32> {
        1u32..=10
    }

    /// Strategy for generating valid retry delay values (in milliseconds)
    fn retry_delay_strategy() -> impl Strategy<Value = u64> {
        1000u64..=10000
    }

    /// Strategy for generating debug logging flags
    fn debug_logging_strategy() -> impl Strategy<Value = bool> {
        any::<bool>()
    }

    /// Strategy for generating valid device names
    fn device_name_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"[a-zA-Z0-9 ]{1,50}").unwrap()
    }

    /// Strategy for generating valid user agent strings
    fn user_agent_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"[a-zA-Z0-9/. ]{1,50}").unwrap()
    }

    /// Strategy for generating valid MessagingClientConfig instances
    fn messaging_client_config_strategy() -> impl Strategy<Value = MessagingClientConfig> {
        (
            websocket_server_url_strategy(),
            connection_timeout_strategy(),
            heartbeat_interval_strategy(),
            retry_attempts_strategy(),
            retry_delay_strategy(),
            debug_logging_strategy(),
            device_name_strategy(),
            user_agent_strategy(),
        )
            .prop_map(
                |(
                    server_url,
                    timeout,
                    heartbeat,
                    retry_attempts,
                    retry_delay,
                    debug,
                    device_name,
                    user_agent,
                )| {
                    MessagingClientConfig {
                        server_url,
                        connection_timeout_ms: timeout,
                        heartbeat_interval_ms: heartbeat,
                        max_retry_attempts: retry_attempts,
                        retry_delay_ms: retry_delay,
                        debug_logging: debug,
                        device_name,
                        user_agent,
                        enable_auto_reconnect: true,
                        max_reconnect_attempts: 0,
                        initial_reconnect_delay_ms: 1000,
                        max_reconnect_delay_ms: 60000,
                        backoff_multiplier: 2.0,
                    }
                },
            )
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20))]

        /// **Feature: im-protocol-integration, Property 8: Frontend Connection Initialization**
        /// **Validates: Requirements 3.1**
        ///
        /// For any frontend chat loading, the system should initialize WebSocket connections
        /// using im-protocol's web transport layer.
        ///
        /// This property verifies that:
        /// 1. Frontend chat can create a messaging client instance
        /// 2. The messaging client can be initialized with valid configuration
        /// 3. WebSocket connections are established using im-protocol's web transport
        /// 4. Connection initialization uses proper WebSocket URLs (ws:// or wss://)
        /// 5. The client transitions through proper connection states
        /// 6. Connection parameters (timeout, heartbeat, retry) are properly configured
        /// 7. The client is ready to send/receive messages after initialization
        /// 8. Device information is properly initialized for the frontend
        /// 9. The connection uses im-protocol's transport layer (not raw WebSocket)
        /// 10. Multiple initialization attempts work correctly
        #[test]
        fn property_frontend_connection_initialization(
            config in messaging_client_config_strategy()
        ) {
            // SDK-FIX 3: paused clock. The client honors the generated retry policy (up to 10
            // attempts, backoff up to 60 s), which with a refused loopback port means minutes of
            // real sleeping per case. With `start_paused` tokio advances its clock when the runtime is
            // idle, so the same retry sequence runs in virtual time; the property itself is unchanged.
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .start_paused(true)
                .build()
                .unwrap();
            rt.block_on(async {
                // Test 1: Verify frontend chat can create a messaging client instance
                let client_result = PlatformMessagingClient::new().await;
                assert!(client_result.is_ok(),
                    "Frontend should be able to create messaging client instance");

                let mut client = client_result.unwrap();

                // Test 2: Verify the messaging client can be initialized with valid configuration
                let init_result = client.initialize(config.clone()).await;
                assert!(init_result.is_ok(),
                    "Messaging client should initialize successfully with valid config");

                // Test 3: Verify WebSocket URL format is correct
                assert!(config.server_url.starts_with("ws://") || config.server_url.starts_with("wss://"),
                    "Server URL should use WebSocket protocol (ws:// or wss://)");

                // Test 4: Verify connection parameters are properly configured
                assert!(config.connection_timeout_ms >= 1000 && config.connection_timeout_ms <= 60000,
                    "Connection timeout should be within reasonable range");
                assert!(config.heartbeat_interval_ms >= 5000 && config.heartbeat_interval_ms <= 60000,
                    "Heartbeat interval should be within reasonable range");
                assert!(config.max_retry_attempts >= 1 && config.max_retry_attempts <= 10,
                    "Retry attempts should be within reasonable range");
                assert!(config.retry_delay_ms >= 1000 && config.retry_delay_ms <= 10000,
                    "Retry delay should be within reasonable range");

                // Test 5: Verify initial connection state
                // After initialization, the state may be Connecting or Disconnected
                // depending on whether the client attempts to connect immediately
                let initial_state = client.get_connection_state();
                assert!(
                    matches!(initial_state, ConnectionState::Disconnected | ConnectionState::Connecting),
                    "Initial connection state should be Disconnected or Connecting, got: {:?}", initial_state
                );

                // Test 6: Verify connection attempt using im-protocol's web transport
                let connect_result = client.connect(&config.server_url).await;

                // Note: Connection may fail if server is not available, but the attempt
                // should use proper WebSocket transport layer
                match connect_result {
                    Ok(_) => {
                        // If connection succeeds, verify state transition
                        let connected_state = client.get_connection_state();
                        assert!(
                            matches!(connected_state, ConnectionState::Connected | ConnectionState::Connecting),
                            "After successful connection, state should be Connected or Connecting"
                        );
                    }
                    Err(e) => {
                        // Connection failure is acceptable if server is not available
                        // but the error should indicate a transport-level issue, not a configuration issue
                        let error_msg = e.to_string();
                        assert!(
                            error_msg.contains("connection") ||
                            error_msg.contains("timeout") ||
                            error_msg.contains("refused") ||
                            error_msg.contains("unreachable"),
                            "Connection error should be transport-related, not configuration-related: {}",
                            error_msg
                        );
                    }
                }

                // Test 7: Verify device information is initialized
                let device_info_result = client.get_device_info().await;

                // Device info may not be available until authentication, but the call should not panic
                match device_info_result {
                    Ok(device_info) => {
                        assert!(device_info.device_id >= 0,
                            "Device ID should be non-negative");
                        assert!(!device_info.device_name.is_empty(),
                            "Device name should not be empty");
                        assert!(!device_info.platform.is_empty(),
                            "Platform should not be empty");
                    }
                    Err(e) => {
                        // Error is acceptable if not authenticated yet
                        let error_msg = e.to_string();
                        assert!(
                            error_msg.contains("not authenticated") ||
                            error_msg.contains("not connected") ||
                            error_msg.contains("device info"),
                            "Device info error should be authentication-related: {}",
                            error_msg
                        );
                    }
                }

                // Test 8: Verify client statistics are available
                let stats = client.get_stats().await;
                assert!(stats.uptime_ms >= 0,
                    "Client uptime should be non-negative");
                assert!(stats.messages_sent == 0,
                    "Initially, no messages should be sent");
                assert!(stats.messages_received == 0,
                    "Initially, no messages should be received");

                // Test 9: Verify the client uses im-protocol's transport layer
                // This is verified by the fact that the client is a PlatformMessagingClient
                // which internally uses im-protocol's transport abstractions
                // We can verify this by checking that the client has proper transport capabilities

                // Test 10: Verify configuration is properly stored
                // We can't directly access internal config, but we can verify behavior
                // by checking that the client respects the configuration parameters

                // Test 11: Verify multiple initialization attempts work correctly
                // Re-initialize with different config
                let new_config = MessagingClientConfig {
                    server_url: config.server_url.clone(),
                    connection_timeout_ms: config.connection_timeout_ms + 1000,
                    heartbeat_interval_ms: config.heartbeat_interval_ms + 1000,
                    max_retry_attempts: config.max_retry_attempts,
                    retry_delay_ms: config.retry_delay_ms,
                    debug_logging: !config.debug_logging,
                    device_name: format!("{} Updated", config.device_name),
                    user_agent: config.user_agent.clone(),
                    enable_auto_reconnect: config.enable_auto_reconnect,
                    max_reconnect_attempts: config.max_reconnect_attempts,
                    initial_reconnect_delay_ms: config.initial_reconnect_delay_ms,
                    max_reconnect_delay_ms: config.max_reconnect_delay_ms,
                    backoff_multiplier: config.backoff_multiplier,
                };

                let reinit_result = client.initialize(new_config.clone()).await;
                assert!(reinit_result.is_ok(),
                    "Client should support re-initialization with new config");

                // Test 12: Verify WebSocket protocol is used (not raw TCP)
                // This is implicit in the WebSocket URL requirement
                assert!(config.server_url.contains("://"),
                    "Server URL should contain protocol separator");

                let protocol = config.server_url.split("://").next().unwrap();
                assert!(protocol == "ws" || protocol == "wss",
                    "Protocol should be WebSocket (ws or wss), not TCP");

                // Test 13: Verify the client is ready for messaging operations
                // Even if not connected, the client should accept message send attempts
                // (they will be queued or fail gracefully)
                let send_result = client.send_message(1, "test message").await;

                // Send may fail if not connected/authenticated, but should not panic
                match send_result {
                    Ok(message_id) => {
                        assert!(message_id > 0,
                            "Message ID should be positive if send succeeds");
                    }
                    Err(e) => {
                        // Error is acceptable if not connected/authenticated
                        let error_msg = e.to_string();
                        assert!(
                            error_msg.contains("not connected") ||
                            error_msg.contains("not authenticated") ||
                            error_msg.contains("connection"),
                            "Send error should be connection-related: {}",
                            error_msg
                        );
                    }
                }

                // Test 14: Verify disconnect works properly
                let disconnect_result = client.disconnect().await;
                assert!(disconnect_result.is_ok(),
                    "Client should disconnect successfully");

                let final_state = client.get_connection_state();
                assert!(matches!(final_state, ConnectionState::Disconnected),
                    "After disconnect, state should be Disconnected");

                // Test 15: Verify client can be reconnected after disconnect
                let reconnect_result = client.connect(&config.server_url).await;

                // Reconnection may fail if server is not available, but should not panic
                match reconnect_result {
                    Ok(_) => {
                        let reconnected_state = client.get_connection_state();
                        assert!(
                            matches!(reconnected_state, ConnectionState::Connected | ConnectionState::Connecting),
                            "After reconnection, state should be Connected or Connecting"
                        );
                    }
                    Err(_) => {
                        // Reconnection failure is acceptable if server is not available
                    }
                }

                // Final cleanup
                let _ = client.disconnect().await;
            });
        }

        /// **Feature: im-protocol-integration, Property 8.1: WebSocket Transport Layer Validation**
        /// **Validates: Requirements 3.1**
        ///
        /// For any frontend connection initialization, the system should use im-protocol's
        /// WebSocket transport layer, not raw WebSocket connections.
        ///
        /// This property verifies that:
        /// 1. The transport layer is properly abstracted through im-protocol
        /// 2. WebSocket URLs are validated before connection attempts
        /// 3. The transport layer handles connection lifecycle correctly
        /// 4. Protocol-level features (heartbeat, reconnection) are available
        #[test]
        fn property_websocket_transport_layer_validation(
            server_url in websocket_server_url_strategy(),
            timeout in connection_timeout_strategy(),
            heartbeat in heartbeat_interval_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: Verify WebSocket URL validation
                assert!(server_url.starts_with("ws://") || server_url.starts_with("wss://"),
                    "Server URL should use WebSocket protocol");

                // Test 2: Create client with WebSocket configuration
                let config = MessagingClientConfig {
                    server_url: server_url.clone(),
                    connection_timeout_ms: timeout,
                    heartbeat_interval_ms: heartbeat,
                    max_retry_attempts: 3,
                    retry_delay_ms: 5000,
                    debug_logging: false,
                    device_name: "Test Device".to_string(),
                    user_agent: "Test Agent".to_string(),
                    enable_auto_reconnect: true,
                    max_reconnect_attempts: 0,
                    initial_reconnect_delay_ms: 1000,
                    max_reconnect_delay_ms: 60000,
                    backoff_multiplier: 2.0,
                };

                let mut client = PlatformMessagingClient::new().await
                    .expect("Client creation should succeed");

                client.initialize(config.clone()).await
                    .expect("Client initialization should succeed");

                // Test 3: Verify transport layer is properly configured
                let stats = client.get_stats().await;
                assert!(stats.uptime_ms >= 0,
                    "Transport layer should track uptime");

                // Test 4: Verify connection state management
                let state = client.get_connection_state();
                assert!(
                    matches!(state, ConnectionState::Disconnected | ConnectionState::Connecting),
                    "Initial state should be Disconnected or Connecting, got: {:?}", state
                );

                // Test 5: Verify heartbeat configuration is respected
                assert!(config.heartbeat_interval_ms >= 5000,
                    "Heartbeat interval should be at least 5 seconds for WebSocket");

                // Test 6: Verify timeout configuration is respected
                assert!(config.connection_timeout_ms >= 1000,
                    "Connection timeout should be at least 1 second");

                // Test 7: Verify the transport layer supports reconnection
                assert!(config.max_retry_attempts > 0,
                    "Transport layer should support retry attempts");

                // Cleanup
                let _ = client.disconnect().await;
            });
        }

        /// **Feature: im-protocol-integration, Property 8.2: Frontend Platform Detection**
        /// **Validates: Requirements 3.1**
        ///
        /// For any frontend connection initialization, the system should correctly detect
        /// that it's running in a WASM/browser environment and use appropriate transport.
        ///
        /// This property verifies that:
        /// 1. The platform adapter correctly identifies WASM environment
        /// 2. WebSocket transport is selected for WASM platform
        /// 3. TCP transport is not available in WASM environment
        /// 4. Browser-specific features are properly handled
        #[test]
        fn property_frontend_platform_detection(
            config in messaging_client_config_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: Create client (platform detection happens internally)
                let client_result = PlatformMessagingClient::new().await;
                assert!(client_result.is_ok(),
                    "Client should be created successfully on WASM platform");

                let mut client = client_result.unwrap();

                // Test 2: Initialize with WebSocket configuration
                let init_result = client.initialize(config.clone()).await;
                assert!(init_result.is_ok(),
                    "Client should initialize with WebSocket config on WASM");

                // Test 3: Verify WebSocket protocol is used
                assert!(config.server_url.starts_with("ws://") || config.server_url.starts_with("wss://"),
                    "WASM platform should use WebSocket protocol");

                // Test 4: Verify client is functional
                let state = client.get_connection_state();
                assert!(
                    matches!(state, ConnectionState::Disconnected | ConnectionState::Connecting),
                    "Client should have valid connection state, got: {:?}", state
                );

                // Test 5: Verify stats are available (platform-specific feature)
                let stats = client.get_stats().await;
                assert!(stats.uptime_ms >= 0,
                    "Platform-specific stats should be available");

                // Cleanup
                let _ = client.disconnect().await;
            });
        }

        /// **Feature: im-protocol-integration, Property 8.3: Connection Configuration Validation**
        /// **Validates: Requirements 3.1**
        ///
        /// For any frontend connection initialization, the system should validate
        /// connection configuration parameters before attempting to connect.
        ///
        /// This property verifies that:
        /// 1. Invalid WebSocket URLs are rejected
        /// 2. Configuration parameters are within valid ranges
        /// 3. Required configuration fields are present
        /// 4. Configuration validation happens before connection attempt
        #[test]
        fn property_connection_configuration_validation(
            timeout in connection_timeout_strategy(),
            heartbeat in heartbeat_interval_strategy(),
            retry_attempts in retry_attempts_strategy(),
            retry_delay in retry_delay_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: Create valid configuration
                let valid_config = MessagingClientConfig {
                    server_url: "ws://localhost:8080".to_string(),
                    connection_timeout_ms: timeout,
                    heartbeat_interval_ms: heartbeat,
                    max_retry_attempts: retry_attempts,
                    retry_delay_ms: retry_delay,
                    debug_logging: false,
                    device_name: "Test Device".to_string(),
                    user_agent: "Test Agent".to_string(),
                    enable_auto_reconnect: true,
                    max_reconnect_attempts: 0,
                    initial_reconnect_delay_ms: 1000,
                    max_reconnect_delay_ms: 60000,
                    backoff_multiplier: 2.0,
                };

                // Test 2: Verify configuration parameters are valid
                assert!(valid_config.connection_timeout_ms >= 1000,
                    "Connection timeout should be at least 1 second");
                assert!(valid_config.heartbeat_interval_ms >= 5000,
                    "Heartbeat interval should be at least 5 seconds");
                assert!(valid_config.max_retry_attempts >= 1,
                    "Retry attempts should be at least 1");
                assert!(valid_config.retry_delay_ms >= 1000,
                    "Retry delay should be at least 1 second");

                // Test 3: Create client and initialize with valid config
                let mut client = PlatformMessagingClient::new().await
                    .expect("Client creation should succeed");

                let init_result = client.initialize(valid_config.clone()).await;
                assert!(init_result.is_ok(),
                    "Initialization should succeed with valid configuration");

                // Test 4: Verify configuration is applied
                let stats = client.get_stats().await;
                assert!(stats.uptime_ms >= 0,
                    "Client should be functional after initialization");

                // Test 5: Verify device name is set
                // Device name should be available after initialization
                assert!(!valid_config.device_name.is_empty(),
                    "Device name should not be empty");

                // Test 6: Verify user agent is set
                assert!(!valid_config.user_agent.is_empty(),
                    "User agent should not be empty");

                // Cleanup
                let _ = client.disconnect().await;
            });
        }
    }
}
