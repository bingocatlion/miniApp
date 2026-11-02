#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "im")] // IM client test (f6 task 2.5: runs with `--features im`)

//! Property-Based Tests for Messaging Client API Exposure and Functionality
//!
//! This module contains property-based tests that validate the correctness
//! properties of the UnifiedMessagingClient implementation as specified in the
//! im-protocol-integration design document.

#[cfg(test)]
mod property_tests {
    use mp_sdk_core::messaging_client::{
        ConnectionState, MessagingClientConfig, PlatformMessagingClient, UnifiedMessagingClient,
    };
    use proptest::prelude::*;

    /// Strategy for generating valid MessagingClientConfig instances
    fn messaging_client_config_strategy() -> impl Strategy<Value = MessagingClientConfig> {
        (
            prop::string::string_regex(r"wss?://[a-zA-Z0-9.-]+:[0-9]{4,5}").unwrap(), // server_url
            1000u64..=60000, // connection_timeout_ms
            5000u64..=60000, // heartbeat_interval_ms
            1u32..=10,       // max_retry_attempts
            1000u64..=10000, // retry_delay_ms
            any::<bool>(),   // debug_logging
            prop::string::string_regex(r"[a-zA-Z0-9 ]{1,50}").unwrap(), // device_name
            prop::string::string_regex(r"[a-zA-Z0-9/. ]{1,50}").unwrap(), // user_agent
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

    /// Strategy for generating valid user IDs
    fn user_id_strategy() -> impl Strategy<Value = i64> {
        1i64..=i64::MAX
    }

    /// Strategy for generating valid message content
    fn message_content_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"[a-zA-Z0-9 .,!?]{1,500}").unwrap()
    }

    /// Strategy for generating valid credentials
    fn credentials_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"[a-zA-Z0-9_]{1,50}").unwrap()
    }

    /// Strategy for generating valid server URLs
    fn server_url_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"wss?://[a-zA-Z0-9.-]+:[0-9]{4,5}").unwrap()
    }

    /// Strategy for generating valid message history limits
    fn message_limit_strategy() -> impl Strategy<Value = usize> {
        1usize..=1000
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20))]

        /// **Feature: im-protocol-integration, Property 7: API Exposure and Functionality**
        /// **Validates: Requirements 2.3**
        ///
        /// For any SDK initialization, the system should expose im-protocol's device management
        /// and user authentication APIs and make them available for use.
        ///
        /// This property verifies that:
        /// 1. SDK initialization exposes all required device management APIs
        /// 2. User authentication APIs are available and functional after initialization
        /// 3. Device information APIs are accessible and return valid data
        /// 4. Connection management APIs work correctly across different configurations
        /// 5. Message APIs are exposed and functional for sending/receiving
        /// 6. All APIs maintain consistent behavior across different initialization parameters
        /// 7. APIs integrate properly with im-protocol's underlying functionality
        #[test]
        #[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
        fn property_api_exposure_and_functionality(
            config in messaging_client_config_strategy(),
            user_id in user_id_strategy(),
            credentials in credentials_strategy(),
            server_url in server_url_strategy(),
            message_content in message_content_strategy(),
            target_user_id in user_id_strategy(),
            history_limit in message_limit_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: SDK initialization should expose all required APIs
                let mut client = PlatformMessagingClient::new().await
                    .expect("SDK client creation should succeed with any valid configuration");

                // Verify initial state is accessible through APIs
                let initial_state = client.get_connection_state();
                assert_eq!(initial_state, ConnectionState::Disconnected,
                    "Initial connection state should be accessible via API");

                let initial_stats = client.get_stats().await;
                assert_eq!(initial_stats.messages_sent, 0,
                    "Initial stats should be accessible via API");
                assert_eq!(initial_stats.messages_received, 0,
                    "Initial message count should be accessible via API");

                // Test 2: Device management APIs should be exposed and functional
                let device_info_result = client.get_device_info().await;
                assert!(device_info_result.is_ok(),
                    "Device info API should be exposed and functional");

                let device_info = device_info_result.unwrap();
                assert!(!device_info.device_name.is_empty(),
                    "Device management API should return valid device information");
                assert!(!device_info.platform.is_empty(),
                    "Device platform information should be accessible via API");
                assert!(device_info.is_active,
                    "Device status should be accessible via API");
                assert!(device_info.last_seen > 0,
                    "Device timestamp information should be accessible via API");

                // Test 3: Initialization API should work with any valid configuration
                let init_result = client.initialize(config.clone()).await;
                assert!(init_result.is_ok(),
                    "Initialization API should work with any valid configuration");

                // Verify configuration is applied and accessible
                let post_init_state = client.get_connection_state();
                assert!(matches!(post_init_state, ConnectionState::Connecting | ConnectionState::Disconnected),
                    "Connection state API should reflect initialization");

                // Test 4: Connection management APIs should be exposed and functional
                let connect_result = client.connect(&server_url).await;
                assert!(connect_result.is_ok(),
                    "Connection API should be exposed and handle connection attempts");

                let connected_state = client.get_connection_state();
                assert!(matches!(connected_state, ConnectionState::Connected | ConnectionState::Connecting),
                    "Connection state API should reflect connection attempts");

                // Test 5: User authentication APIs should be available and functional
                let auth_result = client.authenticate(user_id, &credentials).await;
                assert!(auth_result.is_ok(),
                    "Authentication API should be exposed and functional");

                // Verify authentication affects device info through API
                let post_auth_device_info = client.get_device_info().await
                    .expect("Device info API should remain functional after authentication");

                if !credentials.is_empty() {
                    assert_eq!(post_auth_device_info.user_id, user_id,
                        "Authentication API should update device info accessible via API");
                    assert!(post_auth_device_info.device_id > 0,
                        "Device management API should reflect authentication state");
                }

                // Verify authentication affects connection state through API
                let auth_state = client.get_connection_state();
                if !credentials.is_empty() {
                    assert!(matches!(auth_state, ConnectionState::Authenticated | ConnectionState::Connected),
                        "Connection state API should reflect authentication");
                }

                // Test 6: Message APIs should be exposed and functional
                let send_result = client.send_message(target_user_id, &message_content).await;
                assert!(send_result.is_ok(),
                    "Message sending API should be exposed and functional");

                let message_id = send_result.unwrap();
                assert!(message_id > 0,
                    "Message API should return valid message identifiers");

                // Test message receiving API
                let receive_result = client.receive_messages().await;
                assert!(receive_result.is_ok(),
                    "Message receiving API should be exposed and functional");

                let received_messages = receive_result.unwrap();
                assert!(received_messages.len() >= 0,
                    "Message receiving API should return valid message collections");

                // Test message history API
                let history_result = client.get_message_history(target_user_id, history_limit).await;
                assert!(history_result.is_ok(),
                    "Message history API should be exposed and functional");

                let message_history = history_result.unwrap();
                assert!(message_history.len() <= history_limit,
                    "Message history API should respect limit parameters");

                // Test 7: Statistics API should reflect message activity
                let post_message_stats = client.get_stats().await;
                assert!(post_message_stats.messages_sent >= initial_stats.messages_sent,
                    "Statistics API should reflect message sending activity");
                assert!(post_message_stats.connection_state == client.get_connection_state(),
                    "Statistics API should be consistent with connection state API");

                // Test 8: Callback APIs should be exposed and functional
                let _callback_called = false;
                let callback_test = Box::new(move |_state: ConnectionState| {
                    // Callback functionality test - this verifies the API is exposed
                });

                client.on_connection_state_changed(callback_test).await;
                // The fact that this doesn't panic or error means the callback API is exposed

                let message_callback_test = Box::new(move |_message| {
                    // Message callback functionality test
                });

                client.on_message_received(message_callback_test).await;
                // The fact that this doesn't panic or error means the message callback API is exposed

                // Test 9: Disconnection API should be exposed and functional
                let disconnect_result = client.disconnect().await;
                assert!(disconnect_result.is_ok(),
                    "Disconnection API should be exposed and functional");

                let disconnected_state = client.get_connection_state();
                assert_eq!(disconnected_state, ConnectionState::Disconnected,
                    "Disconnection API should properly update connection state");

                // Test 10: All APIs should remain functional after disconnection
                let post_disconnect_stats = client.get_stats().await;
                assert!(post_disconnect_stats.messages_sent >= 0,
                    "Statistics API should remain functional after disconnection");

                let post_disconnect_device_info = client.get_device_info().await;
                assert!(post_disconnect_device_info.is_ok(),
                    "Device info API should remain functional after disconnection");

                // Test 11: APIs should handle edge cases gracefully
                // Test with empty message content
                let empty_message_result = client.send_message(target_user_id, "").await;
                assert!(empty_message_result.is_ok(),
                    "Message API should handle empty content gracefully");

                // Test with zero history limit
                let zero_limit_result = client.get_message_history(target_user_id, 0).await;
                assert!(zero_limit_result.is_ok(),
                    "Message history API should handle zero limit gracefully");

                // Test 12: API consistency across multiple operations
                for iteration in 0..3 {
                    let iteration_stats = client.get_stats().await;
                    assert!(iteration_stats.messages_sent >= 0,
                        "Statistics API should be consistent across iteration {}", iteration + 1);

                    let iteration_device_info = client.get_device_info().await;
                    assert!(iteration_device_info.is_ok(),
                        "Device info API should be consistent across iteration {}", iteration + 1);

                    let iteration_state = client.get_connection_state();
                    assert!(matches!(iteration_state, ConnectionState::Disconnected),
                        "Connection state API should be consistent across iteration {}", iteration + 1);
                }

                // Test 13: Verify im-protocol integration through API behavior
                // The APIs should behave consistently with im-protocol expectations

                // Re-initialize and verify API behavior is consistent
                let reinit_result = client.initialize(config).await;
                assert!(reinit_result.is_ok(),
                    "Re-initialization should work through API");

                let final_device_info = client.get_device_info().await
                    .expect("Device info API should work after re-initialization");
                assert!(!final_device_info.platform.is_empty(),
                    "Device management API should maintain platform information");

                // Verify platform-specific API behavior
                #[cfg(target_arch = "wasm32")]
                {
                    assert_eq!(final_device_info.platform, "WASM",
                        "Device API should correctly identify WASM platform");
                }

                #[cfg(not(target_arch = "wasm32"))]
                {
                    assert_eq!(final_device_info.platform, "Native",
                        "Device API should correctly identify Native platform");
                }

                // Test 14: Verify all required APIs are exposed (compilation test)
                // This test ensures all the required APIs from the trait are implemented
                // and accessible. The fact that we can call all these methods without
                // compilation errors proves the APIs are properly exposed.

                let _: Result<(), _> = client.initialize(MessagingClientConfig::default()).await;
                let _: Result<(), _> = client.connect("ws://test").await;
                let _: Result<(), _> = client.disconnect().await;
                let _: Result<i64, _> = client.send_message(1, "test").await;
                let _: Result<Vec<_>, _> = client.receive_messages().await;
                let _: Result<Vec<_>, _> = client.get_message_history(1, 10).await;
                let _: ConnectionState = client.get_connection_state();
                let _: _ = client.get_stats().await;
                let _: Result<_, _> = client.get_device_info().await;
                let _: Result<(), _> = client.authenticate(1, "test").await;

                // Callback APIs
                client.on_message_received(Box::new(|_| {})).await;
                client.on_connection_state_changed(Box::new(|_| {})).await;

                // If we reach this point, all APIs are properly exposed and functional
            });
        }

        /// **Feature: im-protocol-integration, Property 7.1: Device Management API Consistency**
        /// **Validates: Requirements 2.3**
        ///
        /// For any SDK initialization, device management APIs should provide consistent
        /// and accurate device information across different configurations and states.
        ///
        /// This property verifies that:
        /// 1. Device information is consistent across API calls
        /// 2. Device state changes are properly reflected in API responses
        /// 3. Platform-specific device information is correctly exposed
        /// 4. Device management integrates properly with im-protocol
        #[test]
        #[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
        fn property_device_management_api_consistency(
            configs in prop::collection::vec(messaging_client_config_strategy(), 1..=3),
            user_ids in prop::collection::vec(user_id_strategy(), 1..=3),
            credentials_list in prop::collection::vec(credentials_strategy(), 1..=3)
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                for (config_idx, config) in configs.iter().enumerate() {
                    let mut client = PlatformMessagingClient::new().await
                        .expect("Client creation should succeed");

                    // Test 1: Device info should be consistent before initialization
                    let pre_init_device_info = client.get_device_info().await
                        .expect("Device info API should work before initialization");

                    let pre_init_device_info_2 = client.get_device_info().await
                        .expect("Device info API should be consistent");

                    assert_eq!(pre_init_device_info.platform, pre_init_device_info_2.platform,
                        "Device platform should be consistent across API calls (config {})", config_idx + 1);
                    assert_eq!(pre_init_device_info.is_active, pre_init_device_info_2.is_active,
                        "Device active status should be consistent across API calls (config {})", config_idx + 1);

                    // Test 2: Device info should reflect initialization
                    client.initialize(config.clone()).await
                        .expect("Initialization should succeed");

                    let post_init_device_info = client.get_device_info().await
                        .expect("Device info API should work after initialization");

                    assert_eq!(post_init_device_info.platform, pre_init_device_info.platform,
                        "Device platform should remain consistent after initialization (config {})", config_idx + 1);
                    assert_eq!(post_init_device_info.device_name, config.device_name,
                        "Device name should reflect configuration (config {})", config_idx + 1);

                    // Test 3: Device info should reflect authentication state changes
                    for (auth_idx, (user_id, credentials)) in user_ids.iter().zip(credentials_list.iter()).enumerate() {
                        let pre_auth_device_info = client.get_device_info().await
                            .expect("Device info should be accessible before authentication");

                        client.authenticate(*user_id, credentials).await
                            .expect("Authentication should succeed");

                        let post_auth_device_info = client.get_device_info().await
                            .expect("Device info should be accessible after authentication");

                        if !credentials.is_empty() {
                            assert_eq!(post_auth_device_info.user_id, *user_id,
                                "Device info should reflect authenticated user ID (config {}, auth {})",
                                config_idx + 1, auth_idx + 1);
                            assert!(post_auth_device_info.device_id > 0,
                                "Device ID should be assigned after authentication (config {}, auth {})",
                                config_idx + 1, auth_idx + 1);
                        }

                        // Platform should remain consistent
                        assert_eq!(post_auth_device_info.platform, pre_auth_device_info.platform,
                            "Platform should remain consistent across authentication (config {}, auth {})",
                            config_idx + 1, auth_idx + 1);
                    }

                    // Test 4: Device info should be consistent across connection state changes
                    let server_url = format!("ws://localhost:{}", 8080 + config_idx);

                    client.connect(&server_url).await
                        .expect("Connection should succeed");

                    let connected_device_info = client.get_device_info().await
                        .expect("Device info should be accessible while connected");

                    client.disconnect().await
                        .expect("Disconnection should succeed");

                    let disconnected_device_info = client.get_device_info().await
                        .expect("Device info should be accessible after disconnection");

                    // Core device properties should remain consistent
                    assert_eq!(connected_device_info.platform, disconnected_device_info.platform,
                        "Platform should remain consistent across connection changes (config {})", config_idx + 1);
                    assert_eq!(connected_device_info.device_name, disconnected_device_info.device_name,
                        "Device name should remain consistent across connection changes (config {})", config_idx + 1);

                    // Test 5: Platform-specific behavior should be consistent
                    let final_device_info = client.get_device_info().await
                        .expect("Final device info should be accessible");

                    #[cfg(target_arch = "wasm32")]
                    {
                        assert_eq!(final_device_info.platform, "WASM",
                            "WASM platform should be correctly identified (config {})", config_idx + 1);
                    }

                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        assert_eq!(final_device_info.platform, "Native",
                            "Native platform should be correctly identified (config {})", config_idx + 1);
                    }

                    assert!(final_device_info.is_active,
                        "Device should be marked as active (config {})", config_idx + 1);
                    assert!(final_device_info.last_seen > 0,
                        "Last seen timestamp should be valid (config {})", config_idx + 1);
                }
            });
        }

        /// **Feature: im-protocol-integration, Property 7.2: Authentication API Integration**
        /// **Validates: Requirements 2.3**
        ///
        /// For any SDK initialization, user authentication APIs should integrate properly
        /// with im-protocol's authentication mechanisms and provide consistent behavior.
        ///
        /// This property verifies that:
        /// 1. Authentication APIs work consistently across different credentials
        /// 2. Authentication state is properly managed and accessible
        /// 3. Authentication integrates with device management
        /// 4. Authentication errors are handled gracefully
        #[test]
        #[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
        fn property_authentication_api_integration(
            config in messaging_client_config_strategy(),
            user_ids in prop::collection::vec(user_id_strategy(), 1..=5),
            credentials_list in prop::collection::vec(credentials_strategy(), 1..=5),
            server_url in server_url_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let mut client = PlatformMessagingClient::new().await
                    .expect("Client creation should succeed");

                client.initialize(config).await
                    .expect("Initialization should succeed");

                client.connect(&server_url).await
                    .expect("Connection should succeed");

                // Test 1: Authentication API should handle various credential combinations
                for (auth_idx, (user_id, credentials)) in user_ids.iter().zip(credentials_list.iter()).enumerate() {
                    let pre_auth_state = client.get_connection_state();
                    let pre_auth_device_info = client.get_device_info().await
                        .expect("Device info should be accessible before authentication");

                    // Test authentication API
                    let auth_result = client.authenticate(*user_id, credentials).await;
                    assert!(auth_result.is_ok(),
                        "Authentication API should handle credentials gracefully (auth {})", auth_idx + 1);

                    let post_auth_state = client.get_connection_state();
                    let post_auth_device_info = client.get_device_info().await
                        .expect("Device info should be accessible after authentication");

                    // Test 2: Authentication should affect connection state appropriately
                    if !credentials.is_empty() {
                        assert!(matches!(post_auth_state, ConnectionState::Authenticated | ConnectionState::Connected),
                            "Valid authentication should update connection state (auth {})", auth_idx + 1);

                        // Test 3: Authentication should update device information
                        assert_eq!(post_auth_device_info.user_id, *user_id,
                            "Authentication should update device user ID (auth {})", auth_idx + 1);
                        assert!(post_auth_device_info.device_id > 0,
                            "Authentication should assign device ID (auth {})", auth_idx + 1);
                    } else {
                        // Empty credentials should not change state significantly
                        assert_eq!(post_auth_device_info.user_id, pre_auth_device_info.user_id,
                            "Invalid authentication should not change user ID (auth {})", auth_idx + 1);
                    }

                    // Test 4: Authentication should be consistent across multiple calls
                    let repeat_auth_result = client.authenticate(*user_id, credentials).await;
                    assert!(repeat_auth_result.is_ok(),
                        "Repeated authentication should work consistently (auth {})", auth_idx + 1);

                    let repeat_auth_state = client.get_connection_state();
                    assert_eq!(repeat_auth_state, post_auth_state,
                        "Repeated authentication should maintain consistent state (auth {})", auth_idx + 1);

                    // Test 5: Device info should remain consistent after repeated authentication
                    let repeat_device_info = client.get_device_info().await
                        .expect("Device info should remain accessible");

                    assert_eq!(repeat_device_info.user_id, post_auth_device_info.user_id,
                        "User ID should remain consistent after repeated auth (auth {})", auth_idx + 1);
                    assert_eq!(repeat_device_info.device_id, post_auth_device_info.device_id,
                        "Device ID should remain consistent after repeated auth (auth {})", auth_idx + 1);
                }

                // Test 6: Authentication should work with different user IDs
                let unique_user_ids: std::collections::HashSet<_> = user_ids.iter().collect();
                for &unique_user_id in &unique_user_ids {
                    if let Some(valid_credentials) = credentials_list.iter().find(|c| !c.is_empty()) {
                        let auth_result = client.authenticate(*unique_user_id, valid_credentials).await;
                        assert!(auth_result.is_ok(),
                            "Authentication should work for different user IDs (user {})", unique_user_id);

                        let device_info = client.get_device_info().await
                            .expect("Device info should be accessible for different users");
                        assert_eq!(device_info.user_id, *unique_user_id,
                            "Device info should reflect current authenticated user (user {})", unique_user_id);
                    }
                }

                // Test 7: Authentication state should persist across other operations
                if let (Some(&test_user_id), Some(test_credentials)) = (user_ids.first(), credentials_list.iter().find(|c| !c.is_empty())) {
                    client.authenticate(test_user_id, test_credentials).await
                        .expect("Test authentication should succeed");

                    // Perform other operations
                    let _ = client.send_message(test_user_id + 1, "test message").await;
                    let _ = client.receive_messages().await;
                    let _ = client.get_message_history(test_user_id + 1, 10).await;
                    let _ = client.get_stats().await;

                    // Authentication state should persist
                    let final_device_info = client.get_device_info().await
                        .expect("Device info should remain accessible after operations");
                    assert_eq!(final_device_info.user_id, test_user_id,
                        "Authentication state should persist across operations");

                    let final_state = client.get_connection_state();
                    assert!(matches!(final_state, ConnectionState::Authenticated | ConnectionState::Connected),
                        "Authentication state should persist in connection state");
                }

                // Test 8: Authentication should handle edge cases
                let edge_case_auth_result = client.authenticate(0, "").await;
                assert!(edge_case_auth_result.is_ok(),
                    "Authentication API should handle edge cases gracefully");

                let max_user_auth_result = client.authenticate(i64::MAX, "test").await;
                assert!(max_user_auth_result.is_ok(),
                    "Authentication API should handle large user IDs gracefully");

                // Test 9: Authentication should integrate with connection lifecycle
                client.disconnect().await
                    .expect("Disconnection should succeed");

                let disconnected_device_info = client.get_device_info().await
                    .expect("Device info should be accessible after disconnection");

                // Device info should retain authentication information even after disconnection
                if let Some(last_valid_user) = user_ids.iter().find(|&&uid| uid > 0) {
                    if credentials_list.iter().any(|c| !c.is_empty()) {
                        // The device should remember the last authenticated user
                        assert!(disconnected_device_info.user_id >= 0,
                            "Device should retain user information after disconnection");
                    }
                }
            });
        }

        /// **Feature: im-protocol-integration, Property 4: Platform-Appropriate Transport Selection**
        /// **Validates: Requirements 2.1, 2.2, 7.1, 7.2**
        ///
        /// For any platform compilation (native or WASM), the system should automatically select
        /// the appropriate transport mechanism (TCP for native, WebSocket for WASM) with
        /// corresponding im-protocol features.
        ///
        /// This property verifies that:
        /// 1. Platform detection correctly identifies native vs WASM compilation
        /// 2. Native platforms automatically select TCP as the recommended transport
        /// 3. WASM platforms automatically select WebSocket as the recommended transport
        /// 4. Platform capabilities accurately reflect transport support
        /// 5. Transport selection integrates properly with im-protocol features
        /// 6. Platform adapter provides correct transport recommendations
        /// 7. Unsupported transports are properly rejected on each platform
        /// 8. Transport selection is consistent across different configurations
        #[test]
        #[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
        fn property_platform_appropriate_transport_selection(
            configs in prop::collection::vec(messaging_client_config_strategy(), 1..=5),
            server_urls in prop::collection::vec(server_url_strategy(), 1..=5)
        ) {
            use mp_sdk_core::platform_adapter::{
                create_platform_adapter, get_current_platform, is_transport_supported,
                PlatformType, TransportType, PlatformConfig
            };

            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: Platform detection should correctly identify the compilation target
                let current_platform = get_current_platform();

                #[cfg(target_arch = "wasm32")]
                {
                    assert_eq!(current_platform, PlatformType::Wasm,
                        "Platform detection should identify WASM compilation");
                }

                #[cfg(not(target_arch = "wasm32"))]
                {
                    assert_eq!(current_platform, PlatformType::Native,
                        "Platform detection should identify Native compilation");
                }

                // Test 2: Platform adapter should provide correct capabilities for the platform
                let adapter = create_platform_adapter();
                let capabilities = adapter.get_capabilities();

                assert_eq!(capabilities.platform_type, current_platform,
                    "Platform adapter capabilities should match detected platform");

                #[cfg(target_arch = "wasm32")]
                {
                    // WASM platform should only support WebSocket
                    assert!(!capabilities.supports_tcp,
                        "WASM platform should not support TCP transport");
                    assert!(capabilities.supports_websocket,
                        "WASM platform should support WebSocket transport");
                    assert_eq!(capabilities.supported_transports, vec!["WebSocket".to_string()],
                        "WASM platform should list only WebSocket in supported transports");
                    assert!(!capabilities.supports_server,
                        "WASM platform should not support server functionality");
                    assert!(!capabilities.supports_filesystem,
                        "WASM platform should not support filesystem access");
                }

                #[cfg(not(target_arch = "wasm32"))]
                {
                    // Native platform should support both TCP and WebSocket
                    assert!(capabilities.supports_tcp,
                        "Native platform should support TCP transport");
                    assert!(capabilities.supports_websocket,
                        "Native platform should support WebSocket transport");
                    assert!(capabilities.supported_transports.contains(&"TCP".to_string()),
                        "Native platform should list TCP in supported transports");
                    assert!(capabilities.supported_transports.contains(&"WebSocket".to_string()),
                        "Native platform should list WebSocket in supported transports");
                    assert!(capabilities.supports_server,
                        "Native platform should support server functionality");
                    assert!(capabilities.supports_filesystem,
                        "Native platform should support filesystem access");
                }

                // Test 3: Platform adapter should recommend the appropriate transport
                let recommended_transport = adapter.get_recommended_transport();

                #[cfg(target_arch = "wasm32")]
                {
                    assert_eq!(recommended_transport, TransportType::WebSocket,
                        "WASM platform should recommend WebSocket transport");
                }

                #[cfg(not(target_arch = "wasm32"))]
                {
                    assert_eq!(recommended_transport, TransportType::Tcp,
                        "Native platform should recommend TCP transport");
                }

                // Test 4: Transport support checks should be accurate for the platform
                let tcp_supported = is_transport_supported(TransportType::Tcp);
                let websocket_supported = is_transport_supported(TransportType::WebSocket);

                #[cfg(target_arch = "wasm32")]
                {
                    assert!(!tcp_supported,
                        "TCP should not be supported on WASM platform");
                    assert!(websocket_supported,
                        "WebSocket should be supported on WASM platform");
                }

                #[cfg(not(target_arch = "wasm32"))]
                {
                    assert!(tcp_supported,
                        "TCP should be supported on Native platform");
                    assert!(websocket_supported,
                        "WebSocket should be supported on Native platform");
                }

                // Test 5: Transport selection should be consistent across different configurations
                for (config_idx, config) in configs.iter().enumerate() {
                    let mut test_adapter = create_platform_adapter();

                    // Initialize with different configurations
                    let platform_config = PlatformConfig {
                        server_url: config.server_url.clone(),
                        connection_timeout_ms: config.connection_timeout_ms,
                        max_retry_attempts: config.max_retry_attempts,
                        retry_delay_ms: config.retry_delay_ms,
                        storage_path: Some(format!("./test_storage_{}.db", config_idx)),
                        database_name: Some(format!("test_db_{}", config_idx)),
                        debug_logging: config.debug_logging,
                    };

                    let init_result = test_adapter.initialize(platform_config.clone()).await;
                    assert!(init_result.is_ok(),
                        "Platform adapter initialization should succeed (config {})", config_idx + 1);

                    // Verify transport recommendation remains consistent
                    let transport = test_adapter.get_recommended_transport();
                    assert_eq!(transport, recommended_transport,
                        "Transport recommendation should be consistent across configurations (config {})",
                        config_idx + 1);

                    // Verify capabilities remain consistent
                    let test_capabilities = test_adapter.get_capabilities();
                    assert_eq!(test_capabilities.platform_type, current_platform,
                        "Platform type should remain consistent (config {})", config_idx + 1);
                    assert_eq!(test_capabilities.supports_tcp, capabilities.supports_tcp,
                        "TCP support should remain consistent (config {})", config_idx + 1);
                    assert_eq!(test_capabilities.supports_websocket, capabilities.supports_websocket,
                        "WebSocket support should remain consistent (config {})", config_idx + 1);

                    // Test 6: Transport creation should succeed for supported transports
                    let transport_result = test_adapter.create_transport(
                        recommended_transport.clone(),
                        &config.server_url
                    ).await;
                    assert!(transport_result.is_ok(),
                        "Creating recommended transport should succeed (config {})", config_idx + 1);

                    // Test 7: Transport creation should fail for unsupported transports
                    #[cfg(target_arch = "wasm32")]
                    {
                        let tcp_result = test_adapter.create_transport(
                            TransportType::Tcp,
                            &config.server_url
                        ).await;
                        assert!(tcp_result.is_err(),
                            "Creating TCP transport should fail on WASM platform (config {})",
                            config_idx + 1);
                    }

                    // Cleanup
                    let cleanup_result = test_adapter.cleanup().await;
                    assert!(cleanup_result.is_ok(),
                        "Platform adapter cleanup should succeed (config {})", config_idx + 1);
                }

                // Test 8: Messaging client should use platform-appropriate transport
                for (url_idx, server_url) in server_urls.iter().enumerate() {
                    let mut client = PlatformMessagingClient::new().await
                        .expect("Client creation should succeed");

                    let config = MessagingClientConfig {
                        server_url: server_url.clone(),
                        connection_timeout_ms: 30000,
                        heartbeat_interval_ms: 30000,
                        max_retry_attempts: 3,
                        retry_delay_ms: 5000,
                        debug_logging: false,
                        device_name: format!("Test Device {}", url_idx + 1),
                        user_agent: "Test Agent".to_string(),
                        enable_auto_reconnect: true,
                        max_reconnect_attempts: 0,
                        initial_reconnect_delay_ms: 1000,
                        max_reconnect_delay_ms: 60000,
                        backoff_multiplier: 2.0,
                    };

                    // Initialize client
                    let init_result = client.initialize(config.clone()).await;
                    assert!(init_result.is_ok(),
                        "Client initialization should succeed (url {})", url_idx + 1);

                    // Connect using platform-appropriate transport
                    let connect_result = client.connect(server_url).await;
                    assert!(connect_result.is_ok(),
                        "Client connection should succeed with platform-appropriate transport (url {})",
                        url_idx + 1);

                    // Verify device info reflects correct platform
                    let device_info = client.get_device_info().await
                        .expect("Device info should be accessible");

                    #[cfg(target_arch = "wasm32")]
                    {
                        assert_eq!(device_info.platform, "WASM",
                            "Device info should reflect WASM platform (url {})", url_idx + 1);
                    }

                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        assert_eq!(device_info.platform, "Native",
                            "Device info should reflect Native platform (url {})", url_idx + 1);
                    }

                    // Disconnect
                    let disconnect_result = client.disconnect().await;
                    assert!(disconnect_result.is_ok(),
                        "Client disconnection should succeed (url {})", url_idx + 1);
                }

                // Test 9: Platform-appropriate transport should integrate with im-protocol features
                let mut integration_client = PlatformMessagingClient::new().await
                    .expect("Integration client creation should succeed");

                let integration_config = MessagingClientConfig::default();
                integration_client.initialize(integration_config.clone()).await
                    .expect("Integration client initialization should succeed");

                integration_client.connect(&integration_config.server_url).await
                    .expect("Integration client connection should succeed");

                // Verify im-protocol features work with platform-appropriate transport
                let auth_result = integration_client.authenticate(12345, "test_credentials").await;
                assert!(auth_result.is_ok(),
                    "Authentication should work with platform-appropriate transport");

                let send_result = integration_client.send_message(67890, "Test message").await;
                assert!(send_result.is_ok(),
                    "Message sending should work with platform-appropriate transport");

                let receive_result = integration_client.receive_messages().await;
                assert!(receive_result.is_ok(),
                    "Message receiving should work with platform-appropriate transport");

                let history_result = integration_client.get_message_history(67890, 10).await;
                assert!(history_result.is_ok(),
                    "Message history should work with platform-appropriate transport");

                // Test 10: Platform detection should be consistent throughout client lifecycle
                let initial_device_info = integration_client.get_device_info().await
                    .expect("Initial device info should be accessible");
                let initial_platform = initial_device_info.platform.clone();

                // Perform various operations
                let _ = integration_client.send_message(11111, "Message 1").await;
                let _ = integration_client.receive_messages().await;
                let _ = integration_client.get_stats().await;

                let final_device_info = integration_client.get_device_info().await
                    .expect("Final device info should be accessible");
                let final_platform = final_device_info.platform.clone();

                assert_eq!(initial_platform, final_platform,
                    "Platform should remain consistent throughout client lifecycle");

                #[cfg(target_arch = "wasm32")]
                {
                    assert_eq!(final_platform, "WASM",
                        "Platform should remain WASM throughout lifecycle");
                }

                #[cfg(not(target_arch = "wasm32"))]
                {
                    assert_eq!(final_platform, "Native",
                        "Platform should remain Native throughout lifecycle");
                }

                integration_client.disconnect().await
                    .expect("Integration client disconnection should succeed");

                // Test 11: Multiple clients should all use platform-appropriate transport
                let mut clients = Vec::new();
                for i in 0..3 {
                    let mut client = PlatformMessagingClient::new().await
                        .expect("Multi-client creation should succeed");

                    let config = MessagingClientConfig {
                        server_url: format!("ws://localhost:{}", 8080 + i),
                        connection_timeout_ms: 30000,
                        heartbeat_interval_ms: 30000,
                        max_retry_attempts: 3,
                        retry_delay_ms: 5000,
                        debug_logging: false,
                        device_name: format!("Multi Device {}", i + 1),
                        user_agent: "Multi Agent".to_string(),
                        enable_auto_reconnect: true,
                        max_reconnect_attempts: 0,
                        initial_reconnect_delay_ms: 1000,
                        max_reconnect_delay_ms: 60000,
                        backoff_multiplier: 2.0,
                    };

                    client.initialize(config.clone()).await
                        .expect("Multi-client initialization should succeed");

                    let device_info = client.get_device_info().await
                        .expect("Multi-client device info should be accessible");

                    // All clients should report the same platform
                    assert_eq!(device_info.platform, initial_platform,
                        "All clients should use the same platform (client {})", i + 1);

                    clients.push(client);
                }

                // Verify all clients can operate independently with platform-appropriate transport
                for (i, client) in clients.iter_mut().enumerate() {
                    let connect_result = client.connect(&format!("ws://localhost:{}", 8080 + i)).await;
                    assert!(connect_result.is_ok(),
                        "Multi-client connection should succeed (client {})", i + 1);

                    let state = client.get_connection_state();
                    assert!(matches!(state, ConnectionState::Connected | ConnectionState::Connecting),
                        "Multi-client should be connected (client {})", i + 1);
                }

                // Cleanup all clients
                for (i, client) in clients.iter_mut().enumerate() {
                    let disconnect_result = client.disconnect().await;
                    assert!(disconnect_result.is_ok(),
                        "Multi-client disconnection should succeed (client {})", i + 1);
                }
            });
        }
    }
}
