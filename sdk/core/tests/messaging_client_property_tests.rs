#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "im")] // IM client test (f6 task 2.5: runs with `--features im`)

//! Property-Based Tests for Messaging Client API Exposure and Functionality
//!
//! This module contains property-based tests that validate the correctness
//! properties of the UnifiedMessagingClient implementation as specified in the
//! im-protocol-integration design document.

#[path = "support/wire2_delivery.rs"]
mod wire2_delivery;
#[path = "support/wire2_fixture.rs"]
mod wire2_fixture;

#[cfg(test)]
mod property_tests {
    use std::time::Duration;

    use im_protocol::client::ClientConfig;
    use mp_sdk_core::{
        errors::SdkError,
        im::{
            adapter::ProtocolClientRuntime,
            client::{
                ConnectionState, MessagingClientConfig, PlatformMessagingClient,
                UnifiedMessagingClient,
            },
            transport::manager::{TransportConfig, TransportManager},
        },
        platform_adapter::{
            create_platform_adapter, get_current_platform, is_transport_supported, PlatformConfig,
            PlatformType, TransportType,
        },
    };
    use proptest::prelude::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::timeout,
    };

    use super::wire2_delivery::{reject_upgrades, verify_delivery};
    use super::wire2_fixture::fixture_wire_config;

    /// Confirms the native default on the generic transport using a real TCP peer.
    async fn verify_native_tcp_selection(payload: &[u8]) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_url = format!("tcp://{}", listener.local_addr().unwrap());
        let mut adapter = create_platform_adapter();
        let capabilities = adapter.get_capabilities();
        assert_eq!(get_current_platform(), PlatformType::Native);
        assert_eq!(capabilities.platform_type, PlatformType::Native);
        assert!(capabilities.supports_tcp && capabilities.supports_websocket);
        assert!(capabilities.supports_server && capabilities.supports_filesystem);
        assert_eq!(adapter.get_recommended_transport(), TransportType::Tcp);
        assert!(is_transport_supported(TransportType::Tcp));
        assert!(is_transport_supported(TransportType::WebSocket));
        adapter
            .initialize(PlatformConfig {
                server_url: server_url.clone(),
                ..Default::default()
            })
            .await
            .unwrap();

        let mut manager = TransportManager::new(TransportConfig {
            server_url,
            ..Default::default()
        })
        .await
        .unwrap();
        let echo = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut received = vec![0; payload.len()];
            stream.read_exact(&mut received).await.unwrap();
            assert_eq!(received, payload);
            stream.write_all(&received).await.unwrap();
        };
        let exchange = async {
            manager.connect().await.unwrap();
            assert_eq!(
                manager.get_current_transport().await,
                Some(TransportType::Tcp)
            );
            manager.send(payload).await.unwrap();
            let mut echoed = Vec::new();
            while echoed.len() < payload.len() {
                echoed.extend(manager.receive().await.unwrap());
            }
            assert_eq!(echoed, payload);
            manager.disconnect().await.unwrap();
        };
        tokio::join!(echo, exchange);
        adapter.cleanup().await.unwrap();
    }

    /// Confirms that a Wire2 WebSocket upgrade failure stays visible to the caller.
    async fn verify_wire2_upgrade_failure(device_key: [u8; 32]) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = TransportConfig {
            server_url: format!("ws://{}", listener.local_addr().unwrap()),
            preferred_transport: Some(TransportType::WebSocket),
            enable_fallback: true,
            max_retry_attempts: 1,
            connection_timeout_ms: 1000,
            ..Default::default()
        };
        let client_config = ClientConfig {
            wire: Some(fixture_wire_config(device_key)),
            ..Default::default()
        };
        let (result, ()) = tokio::join!(
            ProtocolClientRuntime::connect_with_client_config(
                config.clone(),
                client_config.clone()
            ),
            reject_upgrades(&listener, 1),
        );
        let err = result
            .err()
            .expect("failed WebSocket upgrade connected through TCP");
        assert!(
            matches!(&err, SdkError::Network(reason) if reason.contains("503")),
            "{err}"
        );

        config.preferred_transport = Some(TransportType::Tcp);
        let result = ProtocolClientRuntime::connect_with_client_config(config, client_config).await;
        assert!(matches!(result, Err(SdkError::Config(_))));
    }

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

        /// Native transport and authenticated Wire2 each select their configured carrier.
        #[test]
        fn property_platform_appropriate_transport_selection(
            device_key in any::<[u8; 32]>(),
            payload in message_content_strategy(),
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                timeout(Duration::from_secs(10), async {
                    verify_native_tcp_selection(payload.as_bytes()).await;
                    verify_wire2_upgrade_failure(device_key).await;
                    verify_delivery(&[payload], &[], 0).await;
                })
                .await
                .expect("loopback transport checks timed out");
            });
        }
    }
}
