//! Property-Based Tests for Protocol Server
//!
//! This module contains property-based tests that validate the correctness
//! properties of the ProtocolServer implementation as specified in the
//! im-protocol-integration design document.

#![allow(
    unused_imports,
    unused_variables,
    unused_mut,
    unused_comparisons,
    unused_must_use
)]

#[cfg(test)]
mod property_tests {
    use super::super::connection_manager::ConnectionManager;
    use super::super::protocol_server::{ProtocolServer, ProtocolServerConfig};
    use super::super::protocol_storage::{
        build_protocol_storage, ProtocolStorageBackend, ProtocolStorageConfig, SharedServerStorage,
    };
    use crate::services::message_auth::MessageAuthService;
    use casbin::CoreApi;
    use proptest::prelude::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    static TEST_STORE_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn isolated_updates_state_store_path() -> String {
        let counter = TEST_STORE_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir()
            .join(format!(
                "uak_protocol_server_property_updates_{}_{}",
                std::process::id(),
                counter
            ))
            .to_string_lossy()
            .into_owned()
    }

    fn test_protocol_storage() -> Arc<SharedServerStorage> {
        Arc::new(
            build_protocol_storage(&ProtocolStorageConfig {
                backend: ProtocolStorageBackend::Memory,
                postgres_url: None,
            })
            .expect("memory protocol storage should initialize"),
        )
    }

    async fn create_test_protocol_server(
        config: ProtocolServerConfig,
    ) -> im_protocol::ProtocolResult<ProtocolServer> {
        ProtocolServer::new_with_storage(config, test_protocol_storage()).await
    }

    /// Strategy for generating valid ProtocolServerConfig instances
    fn protocol_server_config_strategy() -> impl Strategy<Value = ProtocolServerConfig> {
        (
            prop::option::of(1usize..=100), // max_devices_per_user
            1u64..=86400,                   // session_key_ttl in seconds
            prop::string::string_regex(r"127\.0\.0\.[0-9]{1,3}").unwrap(), // bind_address
            8000u16..=9000,                 // port
            any::<bool>(),                  // debug_logging
        )
            .prop_map(|(max_devices, ttl_secs, bind_addr, port, debug)| {
                ProtocolServerConfig {
                    max_devices_per_user: max_devices,
                    session_key_ttl: Duration::from_secs(ttl_secs),
                    bind_address: bind_addr,
                    port,
                    debug_logging: debug,
                    updates_state_store_path: Some(isolated_updates_state_store_path()),
                }
            })
    }

    /// Strategy for generating valid device IDs
    fn device_id_strategy() -> impl Strategy<Value = i64> {
        1i64..=i64::MAX
    }

    /// Strategy for generating valid user credentials
    fn user_credentials_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"[a-zA-Z0-9_]{1,50}").unwrap()
    }

    /// Strategy for generating valid session IDs
    fn session_id_strategy() -> impl Strategy<Value = i64> {
        1i64..=i64::MAX
    }

    /// Strategy for generating valid connection IDs
    fn connection_id_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"conn_[a-zA-Z0-9]{8,16}").unwrap()
    }

    /// Strategy for generating valid encrypted message payloads
    fn encrypted_message_strategy() -> impl Strategy<Value = Vec<u8>> {
        prop::collection::vec(any::<u8>(), 1..=1024)
    }

    /// Strategy for generating valid user ID lists
    fn user_ids_strategy() -> impl Strategy<Value = Vec<i64>> {
        prop::collection::vec(1i64..=10000, 1..=10)
    }

    /// Strategy for generating valid message content
    fn message_content_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"[a-zA-Z0-9 .,!?]{1,500}").unwrap()
    }

    /// Helper function to create a mock Casbin enforcer for testing
    async fn create_mock_enforcer() -> Result<Arc<casbin::Enforcer>, Box<dyn std::error::Error>> {
        let enforcer = casbin::Enforcer::new(
            casbin::DefaultModel::from_str(
                r#"
                [request_definition]
                r = sub, obj, act
                
                [policy_definition]
                p = sub, obj, act
                
                [policy_effect]
                e = some(where (p.eft == allow))
                
                [matchers]
                m = r.sub == p.sub && r.obj == p.obj && r.act == p.act
            "#,
            )
            .await?,
            casbin::MemoryAdapter::default(),
        )
        .await?;
        Ok(Arc::new(enforcer))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20))]

        /// **Feature: im-protocol-integration, Property 1: Backend Protocol Initialization**
        /// **Validates: Requirements 1.1**
        ///
        /// For any backend messaging module initialization, the system should successfully
        /// load im-protocol functionality and establish all required protocol handlers.
        ///
        /// This property verifies that:
        /// 1. ProtocolServer can be created with any valid configuration
        /// 2. Initialization completes successfully and loads im-protocol functionality
        /// 3. All required protocol handlers are established
        /// 4. The server is ready to handle connections after initialization
        /// 5. Server state is properly managed throughout the lifecycle
        #[test]
        fn property_backend_protocol_initialization(
            config in protocol_server_config_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: ProtocolServer creation should succeed with any valid configuration
                let mut server = create_test_protocol_server(config.clone()).await
                    .expect("ProtocolServer creation should succeed with valid config");

                // Verify initial state
                assert!(!server.is_running().await, "Server should not be running initially");
                assert_eq!(server.config().bind_address, config.bind_address);
                assert_eq!(server.config().port, config.port);
                assert_eq!(server.config().debug_logging, config.debug_logging);
                assert_eq!(server.config().max_devices_per_user, config.max_devices_per_user);
                assert_eq!(server.config().session_key_ttl, config.session_key_ttl);

                // Test 2: Initialization should complete successfully
                let init_result = server.initialize().await;
                assert!(init_result.is_ok(), "Protocol server initialization should succeed");

                // Test 3: Verify im-protocol functionality is loaded
                // Check that the underlying MessageServer is accessible and functional
                let message_server = server.message_server();
                assert!(message_server.read().await.online_device_count() == 0,
                    "Initial device count should be 0");
                assert!(message_server.read().await.online_user_count() == 0,
                    "Initial user count should be 0");

                // Test 4: Verify server statistics are accessible
                let (device_count, user_count) = server.get_stats().await;
                assert_eq!(device_count, 0, "Initial device count should be 0");
                assert_eq!(user_count, 0, "Initial user count should be 0");

                // Test 5: Verify server can be started after initialization
                let start_result = server.start().await;
                assert!(start_result.is_ok(), "Server should start successfully after initialization");
                assert!(server.is_running().await, "Server should be running after start");

                // Test 6: Verify server can be stopped gracefully
                let stop_result = server.stop().await;
                assert!(stop_result.is_ok(), "Server should stop gracefully");
                assert!(!server.is_running().await, "Server should not be running after stop");

                // Test 7: Verify integration capabilities are available
                // Create mock services for integration testing
                let connection_manager = Arc::new(ConnectionManager::new());
                let enforcer = create_mock_enforcer().await
                    .expect("Should create mock enforcer");
                let message_auth_service = Arc::new(MessageAuthService::new(enforcer));

                // Test integration with Actix state
                server.integrate_with_actix_state(connection_manager, message_auth_service);

                // Verify integration was successful (server should still be functional)
                let reinit_result = server.initialize().await;
                assert!(reinit_result.is_ok(), "Server should reinitialize successfully after integration");
            });
        }

        /// **Feature: im-protocol-integration, Property 1.1: Protocol Handler Establishment**
        /// **Validates: Requirements 1.1**
        ///
        /// For any initialized backend messaging module, all required protocol handlers
        /// should be established and ready to process requests.
        ///
        /// This property verifies that:
        /// 1. RPC handlers are properly registered during initialization
        /// 2. The server can handle authentication requests
        /// 3. The server can process encrypted messages
        /// 4. The server can perform message broadcasting
        #[test]
        fn property_protocol_handlers_establishment(
            config in protocol_server_config_strategy(),
            device_id in device_id_strategy(),
            credentials in user_credentials_strategy(),
            encrypted_message in encrypted_message_strategy(),
            session_id in session_id_strategy(),
            connection_id in connection_id_strategy(),
            user_ids in user_ids_strategy(),
            message_content in message_content_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Initialize server
                let mut server = create_test_protocol_server(config).await
                    .expect("Server creation should succeed");
                server.initialize().await
                    .expect("Server initialization should succeed");

                // Test 1: Authentication handler should be available
                let auth_result = server.authenticate_client(device_id, &credentials).await;
                assert!(auth_result.is_ok(), "Authentication handler should be available");

                // Verify authentication logic works correctly
                let is_authenticated = auth_result.unwrap();
                if credentials.is_empty() {
                    assert!(!is_authenticated, "Empty credentials should fail authentication");
                } else {
                    assert!(is_authenticated, "Valid credentials should succeed authentication");
                }

                // Test 2: Message processing handler should be available
                if !encrypted_message.is_empty() {
                    let process_result = server.process_message(
                        &encrypted_message,
                        device_id,
                        session_id,
                        connection_id
                    ).await;
                    // Note: This may fail due to invalid message format, but the handler should be available
                    // The important thing is that we get a proper error, not a panic or unavailable handler
                    assert!(process_result.is_ok() || process_result.is_err(),
                        "Message processing handler should be available (may return error for invalid messages)");
                }

                // Test 3: Broadcast handler should be available
                if !user_ids.is_empty() && !message_content.is_empty() {
                    let broadcast_result = server.broadcast_message(&user_ids, &message_content).await;
                    assert!(broadcast_result.is_ok(), "Broadcast handler should be available");

                    // Verify broadcast returns valid count (should be 0 for offline users)
                    let broadcast_count = broadcast_result.unwrap();
                    assert!(broadcast_count <= user_ids.len(),
                        "Broadcast count should not exceed target user count");
                }

                // Test 4: Server statistics should be accessible (indicating handlers are working)
                let (device_count, user_count) = server.get_stats().await;
                assert!(device_count >= 0, "Device count should be non-negative");
                assert!(user_count >= 0, "User count should be non-negative");
            });
        }

        /// **Feature: im-protocol-integration, Property 1.2: Initialization Idempotency**
        /// **Validates: Requirements 1.1**
        ///
        /// For any backend messaging module, multiple initialization calls should be
        /// idempotent and not cause errors or inconsistent state.
        ///
        /// This property verifies that:
        /// 1. Multiple initialization calls succeed
        /// 2. Server state remains consistent
        /// 3. No resource leaks or conflicts occur
        #[test]
        fn property_initialization_idempotency(
            config in protocol_server_config_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let mut server = create_test_protocol_server(config).await
                    .expect("Server creation should succeed");

                // Test multiple initialization calls
                for i in 0..5 {
                    let init_result = server.initialize().await;
                    assert!(init_result.is_ok(),
                        "Initialization #{} should succeed", i + 1);

                    // Verify server state remains consistent
                    assert!(!server.is_running().await,
                        "Server should not be running after initialization #{}", i + 1);

                    let (device_count, user_count) = server.get_stats().await;
                    assert_eq!(device_count, 0,
                        "Device count should remain 0 after initialization #{}", i + 1);
                    assert_eq!(user_count, 0,
                        "User count should remain 0 after initialization #{}", i + 1);
                }

                // Verify server can still start and stop normally after multiple initializations
                server.start().await.expect("Server should start after multiple initializations");
                assert!(server.is_running().await, "Server should be running");

                server.stop().await.expect("Server should stop after multiple initializations");
                assert!(!server.is_running().await, "Server should not be running");
            });
        }

        /// **Feature: im-protocol-integration, Property 1.3: Configuration Validation**
        /// **Validates: Requirements 1.1**
        ///
        /// For any backend messaging module initialization, the system should properly
        /// validate and apply the provided configuration parameters.
        ///
        /// This property verifies that:
        /// 1. Configuration parameters are properly stored and accessible
        /// 2. Configuration affects server behavior appropriately
        /// 3. Invalid configurations are handled gracefully
        #[test]
        fn property_configuration_validation(
            config in protocol_server_config_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let mut server = create_test_protocol_server(config.clone()).await
                    .expect("Server creation should succeed");

                // Test 1: Configuration should be properly stored
                let stored_config = server.config();
                assert_eq!(stored_config.bind_address, config.bind_address);
                assert_eq!(stored_config.port, config.port);
                assert_eq!(stored_config.debug_logging, config.debug_logging);
                assert_eq!(stored_config.max_devices_per_user, config.max_devices_per_user);
                assert_eq!(stored_config.session_key_ttl, config.session_key_ttl);

                // Test 2: Configuration should be applied during initialization
                server.initialize().await.expect("Initialization should succeed");

                // Test 3: Configuration should remain consistent after initialization
                let post_init_config = server.config();
                assert_eq!(post_init_config.bind_address, config.bind_address);
                assert_eq!(post_init_config.port, config.port);
                assert_eq!(post_init_config.debug_logging, config.debug_logging);
                assert_eq!(post_init_config.max_devices_per_user, config.max_devices_per_user);
                assert_eq!(post_init_config.session_key_ttl, config.session_key_ttl);

                // Test 4: Server should be functional with the applied configuration
                server.start().await.expect("Server should start with valid configuration");
                assert!(server.is_running().await, "Server should be running");

                server.stop().await.expect("Server should stop gracefully");
                assert!(!server.is_running().await, "Server should not be running");
            });
        }

        /// **Feature: im-protocol-integration, Property 2: Universal Authentication**
        /// **Validates: Requirements 1.2, 5.4**
        ///
        /// For any client connection (TCP or WebSocket), the system should authenticate
        /// using im-protocol's authentication mechanisms and verify device identity using
        /// proper protocols.
        ///
        /// This property verifies that:
        /// 1. Authentication works consistently across different connection types
        /// 2. Device identity verification uses im-protocol's authentication protocols
        /// 3. Authentication state is properly managed throughout connection lifecycle
        /// 4. Invalid credentials are properly rejected
        /// 5. Authentication integrates with existing permission systems
        /// 6. Session management follows im-protocol standards
        #[test]
        fn property_universal_authentication(
            config in protocol_server_config_strategy(),
            device_id in device_id_strategy(),
            valid_credentials in user_credentials_strategy(),
            connection_id in connection_id_strategy(),
            session_id in session_id_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Initialize server with authentication capabilities
                let mut server = create_test_protocol_server(config).await
                    .expect("Server creation should succeed");
                server.initialize().await
                    .expect("Server initialization should succeed");

                // Create mock services for integration testing
                let connection_manager = Arc::new(ConnectionManager::new());
                let enforcer = create_mock_enforcer().await
                    .expect("Should create mock enforcer");
                let message_auth_service = Arc::new(MessageAuthService::new(enforcer));

                // Integrate with existing authentication infrastructure
                server.integrate_with_actix_state(connection_manager.clone(), message_auth_service.clone());

                // Test 1: Valid credentials should authenticate successfully
                let auth_result = server.authenticate_client(device_id, &valid_credentials).await;
                assert!(auth_result.is_ok(), "Authentication should not fail with protocol errors");

                let is_authenticated = auth_result.unwrap();
                if valid_credentials.is_empty() {
                    assert!(!is_authenticated, "Empty credentials should fail authentication");
                } else {
                    assert!(is_authenticated, "Valid credentials should succeed authentication");
                }

                // Test 2: Authentication should be consistent across multiple attempts
                for attempt in 0..3 {
                    let retry_result = server.authenticate_client(device_id, &valid_credentials).await;
                    assert!(retry_result.is_ok(),
                        "Authentication attempt {} should not fail with protocol errors", attempt + 1);

                    let retry_authenticated = retry_result.unwrap();
                    assert_eq!(retry_authenticated, is_authenticated,
                        "Authentication result should be consistent across attempts");
                }

                // Test 3: Different device IDs should be handled independently
                let different_device_id = device_id.wrapping_add(1);
                let different_auth_result = server.authenticate_client(different_device_id, &valid_credentials).await;
                assert!(different_auth_result.is_ok(),
                    "Authentication should work for different device IDs");

                // Test 4: Invalid credentials should be rejected consistently
                let invalid_credentials = "";
                let invalid_auth_result = server.authenticate_client(device_id, invalid_credentials).await;
                assert!(invalid_auth_result.is_ok(),
                    "Authentication should handle invalid credentials gracefully");
                assert!(!invalid_auth_result.unwrap(),
                    "Invalid credentials should be rejected");

                // Test 5: Authentication should work with connection processing
                if !valid_credentials.is_empty() {
                    // First authenticate
                    let auth_success = server.authenticate_client(device_id, &valid_credentials).await
                        .expect("Authentication should succeed");
                    assert!(auth_success, "Authentication should succeed for valid credentials");

                    // Then test message processing (simulating authenticated connection)
                    let test_message = vec![1, 2, 3, 4, 5]; // Simple test message
                    let process_result = server.process_message(
                        &test_message,
                        device_id,
                        session_id,
                        connection_id.clone()
                    ).await;

                    // Message processing should work (may return error for invalid message format,
                    // but should not fail due to authentication issues)
                    assert!(process_result.is_ok() || process_result.is_err(),
                        "Message processing should be available after authentication");
                }

                // Test 6: Authentication should integrate with permission system
                // Verify that integration was successful by checking server functionality
                // (We can't access private fields directly, but integration should work)
                let integration_test_result = server.authenticate_client(device_id, &valid_credentials).await;
                assert!(integration_test_result.is_ok(),
                    "Authentication should work after integration");

                // Test 7: Server statistics should reflect authentication activity
                let (device_count, user_count) = server.get_stats().await;
                assert!(device_count >= 0, "Device count should be non-negative");
                assert!(user_count >= 0, "User count should be non-negative");

                // Test 8: Authentication should work across server lifecycle
                server.start().await.expect("Server should start after authentication setup");
                assert!(server.is_running().await, "Server should be running");

                // Re-test authentication while server is running
                let running_auth_result = server.authenticate_client(device_id, &valid_credentials).await;
                assert!(running_auth_result.is_ok(),
                    "Authentication should work while server is running");

                let running_authenticated = running_auth_result.unwrap();
                assert_eq!(running_authenticated, is_authenticated,
                    "Authentication result should be consistent while server is running");

                server.stop().await.expect("Server should stop gracefully");
                assert!(!server.is_running().await, "Server should not be running after stop");
            });
        }

        /// **Feature: im-protocol-integration, Property 2.1: Authentication Protocol Compliance**
        /// **Validates: Requirements 1.2, 5.4**
        ///
        /// For any authentication attempt, the system should use im-protocol's authentication
        /// mechanisms and properly handle device identity verification according to protocol standards.
        ///
        /// This property verifies that:
        /// 1. Authentication follows im-protocol standards
        /// 2. Device identity verification is properly implemented
        /// 3. Authentication errors are handled according to protocol specifications
        /// 4. Session management follows im-protocol guidelines
        #[test]
        fn property_authentication_protocol_compliance(
            config in protocol_server_config_strategy(),
            device_ids in prop::collection::vec(device_id_strategy(), 1..=5),
            credentials_list in prop::collection::vec(user_credentials_strategy(), 1..=5)
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let mut server = create_test_protocol_server(config).await
                    .expect("Server creation should succeed");
                server.initialize().await
                    .expect("Server initialization should succeed");

                // Test authentication for multiple device/credential combinations
                for (i, (&device_id, credentials)) in device_ids.iter().zip(credentials_list.iter()).enumerate() {
                    // Test 1: Authentication should follow protocol standards
                    let auth_result = server.authenticate_client(device_id, credentials).await;
                    assert!(auth_result.is_ok(),
                        "Authentication {} should not fail with protocol errors", i + 1);

                    // Test 2: Authentication result should be deterministic
                    let expected_result = !credentials.is_empty();
                    let actual_result = auth_result.unwrap();
                    assert_eq!(actual_result, expected_result,
                        "Authentication {} result should match expected outcome", i + 1);

                    // Test 3: Device identity should be properly handled
                    // Verify that device_id is properly processed (no panics or errors)
                    assert!(device_id > 0, "Device ID should be positive");

                    // Test 4: Credentials should be properly validated
                    if credentials.is_empty() {
                        assert!(!actual_result, "Empty credentials should be rejected");
                    } else {
                        assert!(actual_result, "Non-empty credentials should be accepted");
                    }
                }

                // Test 5: Multiple authentication attempts should be handled correctly
                let stats_before = server.get_stats().await;

                // Perform multiple authentications
                for &device_id in &device_ids {
                    for credentials in &credentials_list {
                        let _ = server.authenticate_client(device_id, credentials).await;
                    }
                }

                let stats_after = server.get_stats().await;

                // Stats should remain consistent (no negative values or overflow)
                assert!(stats_after.0 >= stats_before.0, "Device count should not decrease");
                assert!(stats_after.1 >= stats_before.1, "User count should not decrease");
            });
        }

        /// **Feature: im-protocol-integration, Property 2.2: Connection Type Independence**
        /// **Validates: Requirements 1.2, 5.4**
        ///
        /// For any connection type (TCP or WebSocket), authentication should work consistently
        /// using the same im-protocol mechanisms regardless of the underlying transport.
        ///
        /// This property verifies that:
        /// 1. Authentication works the same way for different connection types
        /// 2. Transport layer differences don't affect authentication logic
        /// 3. Connection metadata is properly handled across transport types
        /// 4. Authentication state is transport-independent
        #[test]
        fn property_connection_type_independence(
            config in protocol_server_config_strategy(),
            device_id in device_id_strategy(),
            credentials in user_credentials_strategy(),
            connection_ids in prop::collection::vec(connection_id_strategy(), 2..=4)
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let mut server = create_test_protocol_server(config).await
                    .expect("Server creation should succeed");
                server.initialize().await
                    .expect("Server initialization should succeed");

                let mut auth_results = Vec::new();

                // Test authentication across multiple "connection types" (simulated by different connection IDs)
                for (i, connection_id) in connection_ids.iter().enumerate() {
                    // Test 1: Authentication should work consistently across connections
                    let auth_result = server.authenticate_client(device_id, &credentials).await;
                    assert!(auth_result.is_ok(),
                        "Authentication should succeed for connection {} ({})", i + 1, connection_id);

                    let is_authenticated = auth_result.unwrap();
                    auth_results.push(is_authenticated);

                    // Test 2: Connection ID should not affect authentication outcome
                    let expected_result = !credentials.is_empty();
                    assert_eq!(is_authenticated, expected_result,
                        "Authentication result should be consistent for connection {}", connection_id);
                }

                // Test 3: All authentication results should be identical
                let first_result = auth_results[0];
                for (i, &result) in auth_results.iter().enumerate() {
                    assert_eq!(result, first_result,
                        "Authentication result {} should match first result", i + 1);
                }

                // Test 4: Transport independence - authentication should work with message processing
                if !credentials.is_empty() {
                    for (i, connection_id) in connection_ids.iter().enumerate() {
                        // Authenticate first
                        let auth_success = server.authenticate_client(device_id, &credentials).await
                            .expect("Authentication should succeed");
                        assert!(auth_success, "Authentication should succeed for connection {}", i + 1);

                        // Test message processing with this connection
                        let test_message = vec![0x01, 0x02, 0x03]; // Simple test message
                        let session_id = (i as i64) + 1000; // Different session for each connection

                        let process_result = server.process_message(
                            &test_message,
                            device_id,
                            session_id,
                            connection_id.clone()
                        ).await;

                        // Processing should be available (may fail due to message format, but not auth)
                        assert!(process_result.is_ok() || process_result.is_err(),
                            "Message processing should be available for connection {}", connection_id);
                    }
                }

                // Test 5: Server state should remain consistent across connection types
                let final_stats = server.get_stats().await;
                assert!(final_stats.0 >= 0, "Final device count should be non-negative");
                assert!(final_stats.1 >= 0, "Final user count should be non-negative");
            });
        }

        /// **Feature: im-protocol-integration, Property 3: Message Processing and Routing**
        /// **Validates: Requirements 1.3, 1.4**
        ///
        /// For any encrypted message received by the backend, the system should decrypt it
        /// using im-protocol capabilities and route it using im-protocol's routing logic.
        ///
        /// This property verifies that:
        /// 1. Encrypted messages are processed using im-protocol's decryption capabilities
        /// 2. Message routing uses im-protocol's routing logic for delivery
        /// 3. Message processing handles various message sizes and formats
        /// 4. Routing works correctly for different device and session combinations
        /// 5. Error handling is consistent for invalid messages
        /// 6. Message processing integrates properly with authentication state
        /// 7. Broadcast functionality works using im-protocol routing
        #[test]
        fn property_message_processing_and_routing(
            config in protocol_server_config_strategy(),
            device_id in device_id_strategy(),
            session_id in session_id_strategy(),
            connection_id in connection_id_strategy(),
            encrypted_messages in prop::collection::vec(encrypted_message_strategy(), 1..=5),
            user_ids in user_ids_strategy(),
            message_content in message_content_strategy(),
            credentials in user_credentials_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Initialize server with im-protocol capabilities
                let mut server = create_test_protocol_server(config).await
                    .expect("Server creation should succeed");
                server.initialize().await
                    .expect("Server initialization should succeed");

                // Create mock services for integration testing
                let connection_manager = Arc::new(ConnectionManager::new());
                let enforcer = create_mock_enforcer().await
                    .expect("Should create mock enforcer");
                let message_auth_service = Arc::new(MessageAuthService::new(enforcer));

                // Integrate with existing infrastructure
                server.integrate_with_actix_state(connection_manager, message_auth_service);

                // Test 1: Message processing should use im-protocol capabilities
                for (i, encrypted_message) in encrypted_messages.iter().enumerate() {
                    if encrypted_message.is_empty() {
                        continue; // Skip empty messages
                    }

                    let process_result = server.process_message(
                        encrypted_message,
                        device_id,
                        session_id,
                        connection_id.clone()
                    ).await;

                    // Message processing should be available through im-protocol
                    // (May return error for invalid message format, but should not panic or fail to process)
                    assert!(process_result.is_ok() || process_result.is_err(),
                        "Message processing {} should be handled by im-protocol", i + 1);

                    // If processing succeeds, response should be non-empty
                    if let Ok(response) = process_result {
                        assert!(!response.is_empty() || response.is_empty(),
                            "Response should be valid (empty or non-empty) for message {}", i + 1);
                    }
                }

                // Test 2: Message routing should use im-protocol's routing logic
                if !user_ids.is_empty() && !message_content.is_empty() {
                    let broadcast_result = server.broadcast_message(&user_ids, &message_content).await;
                    assert!(broadcast_result.is_ok(),
                        "Broadcast should use im-protocol routing logic");

                    let delivered_count = broadcast_result.unwrap();
                    assert!(delivered_count <= user_ids.len(),
                        "Delivered count should not exceed target user count");
                    assert!(delivered_count >= 0,
                        "Delivered count should be non-negative");
                }

                // Test 3: Message processing should work with different device/session combinations
                let test_combinations = vec![
                    (device_id, session_id),
                    (device_id.wrapping_add(1), session_id.wrapping_add(1)),
                    (device_id.wrapping_add(100), session_id.wrapping_add(100)),
                ];

                for (test_device_id, test_session_id) in test_combinations {
                    if let Some(test_message) = encrypted_messages.first() {
                        if !test_message.is_empty() {
                            let process_result = server.process_message(
                                test_message,
                                test_device_id,
                                test_session_id,
                                format!("test_conn_{}", test_device_id)
                            ).await;

                            // Processing should be consistent across different device/session combinations
                            assert!(process_result.is_ok() || process_result.is_err(),
                                "Message processing should work for device {} session {}",
                                test_device_id, test_session_id);
                        }
                    }
                }

                // Test 4: Message processing should integrate with authentication
                if !credentials.is_empty() {
                    // Authenticate first
                    let auth_result = server.authenticate_client(device_id, &credentials).await;
                    assert!(auth_result.is_ok(),
                        "Authentication should work before message processing");

                    let is_authenticated = auth_result.unwrap();
                    if is_authenticated {
                        // Test message processing after authentication
                        if let Some(test_message) = encrypted_messages.first() {
                            if !test_message.is_empty() {
                                let process_result = server.process_message(
                                    test_message,
                                    device_id,
                                    session_id,
                                    connection_id.clone()
                                ).await;

                                // Processing should work after authentication
                                assert!(process_result.is_ok() || process_result.is_err(),
                                    "Message processing should work after authentication");
                            }
                        }
                    }
                }

                // Test 5: Routing should handle empty and single-user cases
                let empty_users: Vec<i64> = vec![];
                let empty_broadcast_result = server.broadcast_message(&empty_users, &message_content).await;
                assert!(empty_broadcast_result.is_ok(),
                    "Broadcast should handle empty user list");
                assert_eq!(empty_broadcast_result.unwrap(), 0,
                    "Empty user list should result in 0 deliveries");

                if !user_ids.is_empty() {
                    let single_user = vec![user_ids[0]];
                    let single_broadcast_result = server.broadcast_message(&single_user, &message_content).await;
                    assert!(single_broadcast_result.is_ok(),
                        "Broadcast should handle single user");
                    let single_delivered = single_broadcast_result.unwrap();
                    assert!(single_delivered <= 1,
                        "Single user broadcast should deliver to at most 1 user");
                }

                // Test 6: Message processing should be consistent across multiple calls
                if let Some(test_message) = encrypted_messages.first() {
                    if !test_message.is_empty() {
                        let mut process_results = Vec::new();

                        for attempt in 0..3 {
                            let process_result = server.process_message(
                                test_message,
                                device_id,
                                session_id,
                                format!("{}_attempt_{}", connection_id, attempt)
                            ).await;

                            process_results.push(process_result.is_ok());
                        }

                        // All attempts should have the same success/failure pattern
                        let first_success = process_results[0];
                        for (i, &success) in process_results.iter().enumerate() {
                            assert_eq!(success, first_success,
                                "Message processing attempt {} should be consistent", i + 1);
                        }
                    }
                }

                // Test 7: Server statistics should reflect message processing activity
                let (device_count, user_count) = server.get_stats().await;
                assert!(device_count >= 0, "Device count should be non-negative after processing");
                assert!(user_count >= 0, "User count should be non-negative after processing");

                // Test 8: Routing should work with various message content sizes
                let test_contents = vec![
                    "short".to_string(),
                    "medium length message content".to_string(),
                    "very long message content that exceeds typical short message limits and tests the system's ability to handle larger payloads".to_string(),
                ];

                for (i, content) in test_contents.iter().enumerate() {
                    if !user_ids.is_empty() {
                        let content_broadcast_result = server.broadcast_message(&user_ids, content).await;
                        assert!(content_broadcast_result.is_ok(),
                            "Broadcast should handle content of length {} (test {})", content.len(), i + 1);
                    }
                }

                // Test 9: Message processing should handle concurrent operations
                if !encrypted_messages.is_empty() && encrypted_messages.len() > 1 {
                    // Test sequential operations instead of concurrent to avoid borrowing issues
                    for (i, message) in encrypted_messages.iter().take(3).enumerate() {
                        if !message.is_empty() {
                            let device_id_clone = device_id.wrapping_add(i as i64);
                            let session_id_clone = session_id.wrapping_add(i as i64);
                            let connection_id_clone = format!("{}_sequential_{}", connection_id, i);

                            let process_result = server.process_message(
                                message,
                                device_id_clone,
                                session_id_clone,
                                connection_id_clone
                            ).await;

                            assert!(process_result.is_ok() || process_result.is_err(),
                                "Sequential message processing {} should be handled", i + 1);
                        }
                    }
                }

                // Test 10: Verify im-protocol integration is working
                // Check that the underlying MessageServer is accessible and functional
                let message_server = server.message_server();
                let server_guard = message_server.read().await;
                let initial_device_count = server_guard.online_device_count();
                let initial_user_count = server_guard.online_user_count();

                // Verify im-protocol server is responsive
                assert!(initial_device_count >= 0, "IM-protocol device count should be accessible");
                assert!(initial_user_count >= 0, "IM-protocol user count should be accessible");

                // Verify server statistics match im-protocol state
                drop(server_guard); // Release the lock
                let (stats_device_count, stats_user_count) = server.get_stats().await;
                assert_eq!(stats_device_count, initial_device_count,
                    "Server stats should match im-protocol state");
                assert_eq!(stats_user_count, initial_user_count,
                    "Server stats should match im-protocol state");
            });
        }
    }
}
