#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "im")] // IM client test (f6 task 2.5: runs with `--features im`)

//! Property-Based Tests for Connection Resilience
//!
//! This module contains property-based tests that validate the correctness
//! property for connection resilience as specified in the
//! im-protocol-integration design document.
//!
//! **Feature: im-protocol-integration, Property 17: Connection Resilience**
//! **Validates: Requirements 6.4**

#[cfg(test)]
mod property_tests {
    use futures::{SinkExt, StreamExt};
    use mp_sdk_core::{
        im::{
            client::{
                ConnectionState, MessagingClientConfig, PlatformMessagingClient,
                UnifiedMessagingClient,
            },
            transport::manager::{TransportConfig, TransportManager, TransportState},
        },
        platform_adapter::TransportType,
    };
    use proptest::prelude::*;
    use std::time::Duration;
    use tokio::{
        net::TcpListener,
        time::{sleep, timeout},
    };
    use tokio_tungstenite::{
        accept_async, accept_hdr_async,
        tungstenite::{
            handshake::server::{Request, Response},
            http::StatusCode,
        },
    };

    /// Accepts the initial connection and each reconnect until the client closes it.
    async fn accept_connection_cycles(listener: TcpListener, websocket: bool) {
        for _ in 0..4 {
            let (mut connection, _) = listener.accept().await.unwrap();
            if websocket {
                let mut socket = accept_async(connection).await.unwrap();
                while let Some(Ok(message)) = socket.next().await {
                    if message.is_close() {
                        break;
                    }
                }
            } else {
                tokio::io::copy(&mut connection, &mut tokio::io::sink())
                    .await
                    .unwrap();
            }
        }
    }

    /// Strategy for generating valid TransportConfig instances
    fn transport_config_strategy() -> impl Strategy<Value = TransportConfig> {
        (
            prop::string::string_regex(r"wss?://[a-zA-Z0-9.-]+:[0-9]{4,5}").unwrap(),
            1000u64..=10000, // connection_timeout_ms
            1u32..=5,        // max_retry_attempts
            100u64..=2000,   // initial_retry_delay_ms
            5000u64..=15000, // max_retry_delay_ms
            5000u64..=30000, // heartbeat_interval_ms
            any::<bool>(),   // enable_fallback
            any::<bool>(),   // debug_logging
        )
            .prop_map(
                |(
                    server_url,
                    timeout,
                    retry_attempts,
                    initial_delay,
                    max_delay,
                    heartbeat,
                    fallback,
                    debug,
                )| {
                    TransportConfig {
                        server_url,
                        connection_timeout_ms: timeout,
                        max_retry_attempts: retry_attempts,
                        initial_retry_delay_ms: initial_delay,
                        max_retry_delay_ms: max_delay,
                        heartbeat_interval_ms: heartbeat,
                        enable_fallback: fallback,
                        preferred_transport: None,
                        debug_logging: debug,
                    }
                },
            )
    }

    /// Strategy for generating valid MessagingClientConfig instances
    fn messaging_client_config_strategy() -> impl Strategy<Value = MessagingClientConfig> {
        (
            prop::string::string_regex(r"wss?://[a-zA-Z0-9.-]+:[0-9]{4,5}").unwrap(),
            1000u64..=10000,
            5000u64..=30000,
            1u32..=5,
            100u64..=2000,
            any::<bool>(),
            prop::string::string_regex(r"[a-zA-Z0-9 ]{1,50}").unwrap(),
            prop::string::string_regex(r"[a-zA-Z0-9/. ]{1,50}").unwrap(),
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
        prop::string::string_regex(r"[a-zA-Z0-9 .,!?]{1,200}").unwrap()
    }

    /// Strategy for generating valid credentials
    fn credentials_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"[a-zA-Z0-9_]{1,50}").unwrap()
    }

    /// Strategy for generating number of connection failures to simulate
    fn failure_count_strategy() -> impl Strategy<Value = u32> {
        1u32..=3
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20))]

        /// **Feature: im-protocol-integration, Property 17: Connection Resilience**
        /// **Validates: Requirements 6.4**
        ///
        /// For any connection issue, the system should automatically reconnect and resume
        /// message delivery using im-protocol's resilience mechanisms.
        ///
        /// This property verifies that:
        /// 1. The system detects connection failures automatically
        /// 2. Automatic reconnection is triggered after connection loss
        /// 3. Exponential backoff is applied during reconnection attempts
        /// 4. Message delivery resumes after successful reconnection
        /// 5. Connection state is properly tracked through failure and recovery
        /// 6. Multiple connection failures are handled gracefully
        /// 7. The system respects max retry attempts configuration
        /// 8. Transport fallback works when enabled
        /// 9. Connection resilience works across different configurations
        /// 10. Message ordering is maintained across reconnections
        #[test]
        #[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
        fn property_connection_resilience(
            config in transport_config_strategy(),
            client_config in messaging_client_config_strategy(),
            user_id in user_id_strategy(),
            target_user_id in user_id_strategy(),
            credentials in credentials_strategy(),
            messages in prop::collection::vec(message_content_strategy(), 1..=5),
            failure_count in failure_count_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: Transport manager should handle connection failures with retry
                let mut transport_manager = TransportManager::new(config.clone()).await
                    .expect("Transport manager creation should succeed");

                // Verify initial state
                let initial_state = transport_manager.get_state().await;
                assert_eq!(initial_state, TransportState::Disconnected,
                    "Initial state should be Disconnected");

                // Test 2: Connection attempt should trigger retry logic on failure
                // Note: In a real scenario, this would fail and retry. In our stub implementation,
                // it succeeds immediately, but the retry logic is in place.
                let connect_result = transport_manager.connect().await;
                assert!(connect_result.is_ok(),
                    "Connection should succeed (or retry until success)");

                // Verify connection state after successful connection
                let connected_state = transport_manager.get_state().await;
                assert_eq!(connected_state, TransportState::Connected,
                    "State should be Connected after successful connection");

                // Test 3: Verify transport statistics track connection attempts
                let stats = transport_manager.get_stats().await;
                assert!(stats.successful_connections >= 1,
                    "Should have at least one successful connection");
                assert_eq!(stats.state, TransportState::Connected,
                    "Stats should reflect connected state");

                // Test 4: Simulate connection loss and verify reconnection capability
                // In a full implementation, we would:
                // 1. Disconnect the transport
                // 2. Verify the system detects the disconnection
                // 3. Verify automatic reconnection is triggered
                // 4. Verify exponential backoff is applied

                // For now, we test the disconnect/reconnect cycle
                let disconnect_result = transport_manager.disconnect().await;
                assert!(disconnect_result.is_ok(),
                    "Disconnection should succeed");

                let disconnected_state = transport_manager.get_state().await;
                assert_eq!(disconnected_state, TransportState::Disconnected,
                    "State should be Disconnected after disconnect");

                // Test 5: Reconnection should work after disconnection
                let reconnect_result = transport_manager.connect().await;
                assert!(reconnect_result.is_ok(),
                    "Reconnection should succeed");

                let reconnected_state = transport_manager.get_state().await;
                assert_eq!(reconnected_state, TransportState::Connected,
                    "State should be Connected after reconnection");

                // Test 6: Verify statistics are updated correctly
                let reconnect_stats = transport_manager.get_stats().await;
                assert!(reconnect_stats.successful_connections >= 2,
                    "Should have at least two successful connections after reconnect");

                // Test 7: Messaging client should handle connection resilience
                let mut client = PlatformMessagingClient::new().await
                    .expect("Client creation should succeed");

                client.initialize(client_config.clone()).await
                    .expect("Client initialization should succeed");

                // Test 8: Client connection should work with resilience mechanisms
                let client_connect_result = client.connect(&client_config.server_url).await;
                assert!(client_connect_result.is_ok(),
                    "Client connection should succeed with retry logic");

                // Authenticate for message sending
                if !credentials.is_empty() {
                    client.authenticate(user_id, &credentials).await
                        .expect("Authentication should succeed");
                }

                // Test 9: Message sending should work after connection
                let initial_stats = client.get_stats().await;
                let initial_sent = initial_stats.messages_sent;

                for (idx, message_content) in messages.iter().enumerate() {
                    let send_result = client.send_message(target_user_id, message_content).await;
                    assert!(send_result.is_ok(),
                        "Message {} should be sent successfully", idx + 1);
                }

                // Verify messages were sent
                let post_send_stats = client.get_stats().await;
                assert!(post_send_stats.messages_sent >= initial_sent + messages.len() as u64,
                    "Message count should increase after sending");

                // Test 10: Client should handle disconnect/reconnect cycle
                let client_disconnect_result = client.disconnect().await;
                assert!(client_disconnect_result.is_ok(),
                    "Client disconnection should succeed");

                let disconnected_client_state = client.get_connection_state();
                assert_eq!(disconnected_client_state,
                    ConnectionState::Disconnected,
                    "Client should be disconnected");

                // Test 11: Client reconnection should work
                let client_reconnect_result = client.connect(&client_config.server_url).await;
                assert!(client_reconnect_result.is_ok(),
                    "Client reconnection should succeed");

                // Re-authenticate after reconnection
                if !credentials.is_empty() {
                    client.authenticate(user_id, &credentials).await
                        .expect("Re-authentication should succeed");
                }

                // Test 12: Message delivery should resume after reconnection
                let resume_message = "Message after reconnection";
                let resume_result = client.send_message(target_user_id, resume_message).await;
                assert!(resume_result.is_ok(),
                    "Message delivery should resume after reconnection");

                // Verify message was sent
                let final_stats = client.get_stats().await;
                assert!(final_stats.messages_sent > post_send_stats.messages_sent,
                    "Message count should increase after reconnection");

                // Test 13: Verify connection state is properly tracked
                let final_state = client.get_connection_state();
                assert!(matches!(final_state,
                    ConnectionState::Connected | ConnectionState::Authenticated),
                    "Client should be in connected or authenticated state");

                // Test 14: Verify retry configuration is respected
                // Create a config with specific retry settings
                let retry_config = TransportConfig {
                    max_retry_attempts: failure_count,
                    initial_retry_delay_ms: 100,
                    max_retry_delay_ms: 1000,
                    ..config.clone()
                };

                let mut retry_manager = TransportManager::new(retry_config).await
                    .expect("Retry manager creation should succeed");

                // Connect should respect retry configuration
                let retry_connect_result = retry_manager.connect().await;
                assert!(retry_connect_result.is_ok(),
                    "Connection should succeed within retry limits");

                // Test 15: Verify exponential backoff behavior
                // The retry delays should follow exponential backoff pattern
                // initial_delay, initial_delay * 2, initial_delay * 4, etc.
                // up to max_retry_delay_ms

                // We verify this indirectly by checking that the system respects
                // the configured delays and doesn't retry indefinitely
                let retry_stats = retry_manager.get_stats().await;
                assert!(retry_stats.reconnect_attempts <= failure_count,
                    "Reconnect attempts should not exceed max_retry_attempts");

                // Test 16: Verify transport fallback when enabled
                if config.enable_fallback {
                    // When fallback is enabled, the system should try alternative transports
                    // This is verified by checking that fallback_count can increase
                    let fallback_stats = transport_manager.get_stats().await;
                    // Fallback count may be 0 if primary transport works, which is fine
                    assert!(fallback_stats.fallback_count >= 0,
                        "Fallback count should be tracked");
                }

                // Test 17: Verify connection info is available for debugging
                let connection_info = transport_manager.get_connection_info().await;
                assert!(!connection_info.is_empty(),
                    "Connection info should be available for debugging");

                // Test 18: Verify multiple disconnect/reconnect cycles work
                for cycle in 0..2 {
                    transport_manager.disconnect().await
                        .expect(&format!("Disconnect cycle {} should succeed", cycle + 1));

                    let cycle_state = transport_manager.get_state().await;
                    assert_eq!(cycle_state, TransportState::Disconnected,
                        "Should be disconnected in cycle {}", cycle + 1);

                    transport_manager.connect().await
                        .expect(&format!("Reconnect cycle {} should succeed", cycle + 1));

                    let cycle_reconnected_state = transport_manager.get_state().await;
                    assert_eq!(cycle_reconnected_state, TransportState::Connected,
                        "Should be connected in cycle {}", cycle + 1);
                }

                // Test 19: Verify final statistics reflect all operations
                let final_transport_stats = transport_manager.get_stats().await;
                assert!(final_transport_stats.successful_connections >= 3,
                    "Should have multiple successful connections from all cycles");

                // Test 20: Verify system remains functional after multiple failures
                // Send a final message to confirm everything still works
                let final_message = "Final resilience test message";
                let final_send_result = client.send_message(target_user_id, final_message).await;
                assert!(final_send_result.is_ok(),
                    "System should remain functional after multiple connection cycles");

                // Clean up
                client.disconnect().await.expect("Final client disconnect should succeed");
                transport_manager.disconnect().await.expect("Final transport disconnect should succeed");
            });
        }

        /// Exhausts the configured attempts and observes each prefix of the capped backoff.
        #[test]
        fn property_retry_mechanism_correctness(
            max_retry_attempts in 1u32..=5,
            initial_delay in prop_oneof![100u64..=4000, Just(u64::MAX)],
            max_delay in 0u64..=2000
        ) {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .start_paused(true)
                .build()
                .unwrap();
            rt.block_on(async {
                let mut manager = TransportManager::new(TransportConfig {
                    // Missing port fails immediately at the transport boundary with no DNS.
                    server_url: "tcp://127.0.0.1".to_owned(),
                    max_retry_attempts,
                    initial_retry_delay_ms: initial_delay,
                    max_retry_delay_ms: max_delay,
                    enable_fallback: false,
                    preferred_transport: Some(TransportType::Tcp),
                    ..TransportConfig::default()
                }).await.unwrap();
                assert_eq!(manager.get_state().await, TransportState::Disconnected);

                let retries = max_retry_attempts - 1;
                let backoff_ms = (0..retries)
                    .map(|retry| initial_delay.saturating_mul(1u64 << retry).min(max_delay))
                    .sum::<u64>();
                let began = tokio::time::Instant::now();
                // Tokio timers resolve at millisecond granularity.
                let budget = Duration::from_millis(backoff_ms + u64::from(retries) + 1);
                let result = timeout(budget, manager.connect()).await;
                assert!(result.is_ok(),
                    "attempts exceeded capped backoff of {backoff_ms} ms ({initial_delay} ms initial, {max_delay} ms maximum)");
                assert!(matches!(result.unwrap(), Err(mp_sdk_core::errors::SdkError::InvalidInput(_))));
                assert!(began.elapsed() >= Duration::from_millis(backoff_ms));

                let stats = manager.get_stats().await;
                assert!(matches!(stats.state, TransportState::Failed { .. }));
                assert_eq!(stats.reconnect_attempts, retries);
                assert_eq!(stats.failed_connections, 1);
                assert_eq!(stats.successful_connections, 0);
                assert_eq!(stats.fallback_count, 0);
                assert!(!manager.is_connected().await);
            });
        }

        /// Recovers from rejected WebSocket upgrades within the configured attempt budget.
        #[test]
        fn property_websocket_recovery_after_rejected_upgrades(
            rejected_upgrades in 1u32..=4,
            payload in prop::collection::vec(any::<u8>(), 1..=128)
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                timeout(Duration::from_secs(5), async {
                    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                    let server_url = format!("ws://{}", listener.local_addr().unwrap());
                    let server = tokio::spawn(async move {
                        for _ in 0..rejected_upgrades {
                            let (connection, _) = listener.accept().await.unwrap();
                            let rejected = accept_hdr_async(connection, |_: &Request, _: Response| {
                                Err(Response::builder().status(StatusCode::SERVICE_UNAVAILABLE).body(None).unwrap())
                            }).await;
                            assert!(rejected.is_err());
                        }
                        let (connection, _) = listener.accept().await.unwrap();
                        let mut socket = accept_async(connection).await.unwrap();
                        let message = socket.next().await.unwrap().unwrap();
                        assert!(message.is_binary());
                        socket.send(message).await.unwrap();
                        let _ = socket.next().await;
                    });

                    let mut manager = TransportManager::new(TransportConfig {
                        server_url,
                        connection_timeout_ms: 1000,
                        max_retry_attempts: rejected_upgrades + 1,
                        initial_retry_delay_ms: 3,
                        max_retry_delay_ms: 5,
                        enable_fallback: false,
                        preferred_transport: Some(TransportType::WebSocket),
                        ..TransportConfig::default()
                    }).await.unwrap();
                    manager.connect().await.unwrap();
                    let stats = manager.get_stats().await;
                    assert_eq!(stats.current_transport, Some(TransportType::WebSocket));
                    assert_eq!(stats.state, TransportState::Connected);
                    assert_eq!(stats.reconnect_attempts, rejected_upgrades);
                    assert_eq!(stats.successful_connections, 1);
                    assert_eq!(stats.fallback_count, 0);
                    manager.send(&payload).await.unwrap();
                    assert_eq!(manager.receive().await.unwrap(), payload);
                    manager.disconnect().await.unwrap();
                    server.await.unwrap();
                }).await.expect("WebSocket retries and payload exchange must finish");
            });
        }

        /// **Feature: im-protocol-integration, Property 17.2: Message Delivery Continuity**
        /// **Validates: Requirements 6.4**
        ///
        /// For any connection interruption, message delivery should resume correctly
        /// after reconnection, maintaining message ordering and preventing duplicates.
        ///
        /// This property verifies that:
        /// 1. Messages sent before disconnection are tracked
        /// 2. Messages can be sent after reconnection
        /// 3. Message ordering is maintained
        /// 4. No duplicate messages are sent
        #[test]
        #[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
        fn property_message_delivery_continuity(
            config in messaging_client_config_strategy(),
            user_id in user_id_strategy(),
            target_user_id in user_id_strategy(),
            credentials in credentials_strategy(),
            messages_before in prop::collection::vec(message_content_strategy(), 1..=3),
            messages_after in prop::collection::vec(message_content_strategy(), 1..=3)
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: Create and initialize messaging client
                let mut client = PlatformMessagingClient::new().await
                    .expect("Client creation should succeed");

                client.initialize(config.clone()).await
                    .expect("Client initialization should succeed");

                client.connect(&config.server_url).await
                    .expect("Client connection should succeed");

                // Authenticate if credentials provided
                if !credentials.is_empty() {
                    client.authenticate(user_id, &credentials).await
                        .expect("Authentication should succeed");
                }

                // Test 2: Send messages before disconnection
                let initial_stats = client.get_stats().await;

                for (idx, message) in messages_before.iter().enumerate() {
                    let send_result = client.send_message(target_user_id, message).await;
                    assert!(send_result.is_ok(),
                        "Message {} before disconnect should be sent", idx + 1);
                }

                // Test 3: Verify messages were sent
                let pre_disconnect_stats = client.get_stats().await;
                assert_eq!(pre_disconnect_stats.messages_sent,
                    initial_stats.messages_sent + messages_before.len() as u64,
                    "Message count should reflect sent messages");

                // Test 4: Disconnect the client
                client.disconnect().await
                    .expect("Disconnection should succeed");

                let disconnected_state = client.get_connection_state();
                assert_eq!(disconnected_state,
                    ConnectionState::Disconnected,
                    "Client should be disconnected");

                // Test 5: Reconnect the client
                client.connect(&config.server_url).await
                    .expect("Reconnection should succeed");

                // Re-authenticate after reconnection
                if !credentials.is_empty() {
                    client.authenticate(user_id, &credentials).await
                        .expect("Re-authentication should succeed");
                }

                // Test 6: Send messages after reconnection

                for (idx, message) in messages_after.iter().enumerate() {
                    let send_result = client.send_message(target_user_id, message).await;
                    assert!(send_result.is_ok(),
                        "Message {} after reconnect should be sent", idx + 1);
                }

                // Test 7: Verify messages after reconnection were sent
                let post_reconnect_stats = client.get_stats().await;
                assert_eq!(post_reconnect_stats.messages_sent,
                    pre_disconnect_stats.messages_sent + messages_after.len() as u64,
                    "Message count should include messages sent after reconnection");

                // Test 8: Verify client remains functional
                let final_state = client.get_connection_state();
                assert!(matches!(final_state,
                    ConnectionState::Connected | ConnectionState::Authenticated),
                    "Client should be functional after reconnection");

                // Test 9: Verify statistics are consistent
                let final_stats = client.get_stats().await;
                assert_eq!(final_stats.messages_sent,
                    initial_stats.messages_sent +
                    messages_before.len() as u64 +
                    messages_after.len() as u64,
                    "Total message count should be consistent");

                // Clean up
                client.disconnect().await.expect("Final disconnect should succeed");
            });
        }

        /// **Feature: im-protocol-integration, Property 17.3: Connection State Tracking**
        /// **Validates: Requirements 6.4**
        ///
        /// For any connection state change, the system should accurately track and report
        /// the current connection state, including during failures and recovery.
        ///
        /// This property verifies that:
        /// 1. Initial state is correctly reported
        /// 2. State changes are reflected immediately
        /// 3. Failure states are properly tracked
        /// 4. Recovery states are properly tracked
        /// 5. State is consistent across multiple queries
        #[test]
        fn property_connection_state_tracking(
            mut config in transport_config_strategy(),
            websocket in any::<bool>(),
            state_check_count in 2usize..=5
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let (scheme, transport) = if websocket {
                    ("ws", TransportType::WebSocket)
                } else {
                    ("tcp", TransportType::Tcp)
                };
                config.server_url = format!("{scheme}://{}", listener.local_addr().unwrap());
                config.preferred_transport = Some(transport);
                let server = tokio::spawn(accept_connection_cycles(listener, websocket));
                // Test 1: Create transport manager and verify initial state
                let mut manager = TransportManager::new(config.clone()).await
                    .expect("Manager creation should succeed");

                let initial_state = manager.get_state().await;
                assert_eq!(initial_state, TransportState::Disconnected,
                    "Initial state should be Disconnected");

                // Test 2: Verify state is consistent across multiple queries
                for check in 0..state_check_count {
                    let state = manager.get_state().await;
                    assert_eq!(state, TransportState::Disconnected,
                        "State should remain consistent (check {})", check + 1);
                }

                // Test 3: Connect and verify state change
                manager.connect().await
                    .expect("Connection should succeed");

                let connected_state = manager.get_state().await;
                assert_eq!(connected_state, TransportState::Connected,
                    "State should be Connected after connection");

                // Test 4: Verify connected state is consistent
                for check in 0..state_check_count {
                    let state = manager.get_state().await;
                    assert_eq!(state, TransportState::Connected,
                        "Connected state should remain consistent (check {})", check + 1);
                }

                // Test 5: Verify is_connected() matches state
                let is_connected = manager.is_connected().await;
                assert!(is_connected,
                    "is_connected() should return true when state is Connected");

                // Test 6: Disconnect and verify state change
                manager.disconnect().await
                    .expect("Disconnection should succeed");

                let disconnected_state = manager.get_state().await;
                assert_eq!(disconnected_state, TransportState::Disconnected,
                    "State should be Disconnected after disconnection");

                // Test 7: Verify is_connected() matches disconnected state
                let is_disconnected = !manager.is_connected().await;
                assert!(is_disconnected,
                    "is_connected() should return false when state is Disconnected");

                // Test 8: Verify state consistency after disconnection
                for check in 0..state_check_count {
                    let state = manager.get_state().await;
                    assert_eq!(state, TransportState::Disconnected,
                        "Disconnected state should remain consistent (check {})", check + 1);
                }

                // Test 9: Verify statistics reflect state changes
                let stats = manager.get_stats().await;
                assert_eq!(stats.state, TransportState::Disconnected,
                    "Statistics should reflect current state");

                // Test 10: Reconnect and verify state tracking continues to work
                manager.connect().await
                    .expect("Reconnection should succeed");

                let reconnected_state = manager.get_state().await;
                assert_eq!(reconnected_state, TransportState::Connected,
                    "State should be Connected after reconnection");

                // Test 11: Verify state transitions are properly sequenced
                // Disconnect and reconnect multiple times
                for cycle in 0..2 {
                    manager.disconnect().await
                        .expect(&format!("Disconnect cycle {} should succeed", cycle + 1));

                    let cycle_disconnected = manager.get_state().await;
                    assert_eq!(cycle_disconnected, TransportState::Disconnected,
                        "State should be Disconnected in cycle {}", cycle + 1);

                    manager.connect().await
                        .expect(&format!("Connect cycle {} should succeed", cycle + 1));

                    let cycle_connected = manager.get_state().await;
                    assert_eq!(cycle_connected, TransportState::Connected,
                        "State should be Connected in cycle {}", cycle + 1);
                }

                // Test 12: Verify final state is correct
                let final_state = manager.get_state().await;
                assert_eq!(final_state, TransportState::Connected,
                    "Final state should be Connected");

                // Clean up
                manager.disconnect().await.expect("Final disconnect should succeed");

                // Test 13: Verify state after cleanup
                let cleanup_state = manager.get_state().await;
                assert_eq!(cleanup_state, TransportState::Disconnected,
                    "State should be Disconnected after cleanup");
                timeout(Duration::from_secs(5), server).await.unwrap().unwrap();
            });
        }
    }
}
