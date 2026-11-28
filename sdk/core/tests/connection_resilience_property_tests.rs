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

#[path = "support/wire2_delivery.rs"]
mod wire2_delivery;
#[path = "support/wire2_fixture.rs"]
mod wire2_fixture;

#[cfg(test)]
mod property_tests {
    use futures::{SinkExt, StreamExt};
    use mp_sdk_core::{
        im::transport::manager::{TransportConfig, TransportManager, TransportState},
        platform_adapter::TransportType,
    };
    use proptest::prelude::*;
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::timeout,
    };
    use tokio_tungstenite::accept_async;

    use super::wire2_delivery::{reject_upgrades, verify_delivery};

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

    /// Collects the TCP or WebSocket echo, then observes the remote close.
    async fn exchange_until_remote_close(manager: &mut TransportManager, payload: &[u8]) {
        manager.send(payload).await.unwrap();
        let mut echoed = Vec::new();
        while echoed.len() < payload.len() {
            echoed.extend(manager.receive().await.unwrap());
        }
        assert_eq!(echoed, payload);
        assert!(manager.receive().await.is_err());
        assert!(matches!(
            manager.get_state().await,
            TransportState::Failed { .. }
        ));
        assert!(!manager.is_connected().await);
    }

    /// Exercises transport fallback policy and reconnection after actual peer closures.
    async fn verify_transport_recovery(
        fallback: bool,
        attempts: u32,
        reconnects: u32,
        payload: &[u8],
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_url = format!("ws://{}", listener.local_addr().unwrap());
        let expected_payload = payload.to_vec();
        let server = tokio::spawn(async move {
            reject_upgrades(&listener, attempts).await;
            if fallback {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut data = vec![0; expected_payload.len()];
                stream.read_exact(&mut data).await.unwrap();
                assert_eq!(data, expected_payload);
                stream.write_all(&data).await.unwrap();
                stream.shutdown().await.unwrap();
            }
            for _ in 0..reconnects {
                let (connection, _) = listener.accept().await.unwrap();
                let mut socket = accept_async(connection).await.unwrap();
                let message = socket.next().await.unwrap().unwrap();
                assert!(message.is_binary());
                assert_eq!(message.clone().into_data(), expected_payload);
                socket.send(message).await.unwrap();
                socket.close(None).await.unwrap();
            }
        });

        let mut manager = TransportManager::new(TransportConfig {
            server_url,
            connection_timeout_ms: 1000,
            max_retry_attempts: attempts,
            initial_retry_delay_ms: 3,
            max_retry_delay_ms: 5,
            enable_fallback: fallback,
            preferred_transport: Some(TransportType::WebSocket),
            ..TransportConfig::default()
        })
        .await
        .unwrap();
        assert_eq!(manager.get_state().await, TransportState::Disconnected);
        let first_attempt = manager.connect().await;
        if fallback {
            first_attempt.unwrap();
            assert_eq!(manager.get_state().await, TransportState::Connected);
            assert_eq!(
                manager.get_current_transport().await,
                Some(TransportType::Tcp)
            );
            exchange_until_remote_close(&mut manager, payload).await;
        } else {
            assert!(first_attempt.is_err());
            assert!(matches!(
                manager.get_state().await,
                TransportState::Failed { .. }
            ));
            assert_eq!(manager.get_current_transport().await, None);
        }
        manager.disconnect().await.unwrap();
        assert_eq!(manager.get_state().await, TransportState::Disconnected);
        assert_eq!(manager.get_current_transport().await, None);

        for _ in 0..reconnects {
            manager.connect().await.unwrap();
            assert_eq!(manager.get_state().await, TransportState::Connected);
            assert_eq!(
                manager.get_current_transport().await,
                Some(TransportType::WebSocket)
            );
            assert!(manager
                .get_connection_info()
                .await
                .starts_with("WebSocket connection to "));
            exchange_until_remote_close(&mut manager, payload).await;
            manager.disconnect().await.unwrap();
            assert_eq!(manager.get_state().await, TransportState::Disconnected);
        }
        server.await.unwrap();
        let stats = manager.get_stats().await;
        assert_eq!(stats.reconnect_attempts, attempts - 1);
        assert_eq!(stats.failed_connections, 1);
        assert_eq!(stats.fallback_count, u32::from(fallback));
        assert_eq!(
            stats.successful_connections,
            reconnects + u32::from(fallback)
        );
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

    /// Strategy for generating valid message content
    fn message_content_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"[a-zA-Z0-9 .,!?]{1,200}")
            .unwrap()
            .prop_filter("nonblank message text", |text| !text.trim().is_empty())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20))]

        /// Recovers on the same manager after failed upgrades and peer-initiated disconnects.
        #[test]
        fn property_connection_resilience(
            attempts in 1u32..=3,
            reconnects in 1u32..=3,
            payload in prop::collection::vec(any::<u8>(), 1..=128)
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                timeout(Duration::from_secs(8), async {
                    for fallback in [false, true] {
                        verify_transport_recovery(fallback, attempts, reconnects, &payload).await;
                    }
                    let text = hex::encode(&payload);
                    let before = [format!("before reconnect {text}")];
                    let after = [format!("queued after disconnect {text}")];
                    verify_delivery(&before, &after, attempts).await;
                }).await.expect("the local transports and Wire2 outbox must recover");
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
                        reject_upgrades(&listener, rejected_upgrades).await;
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

        /// Preserves FIFO delivery across a lost receipt and authenticated reconnect.
        #[test]
        fn property_message_delivery_continuity(
            messages_before in prop::collection::vec(message_content_strategy(), 1..=3),
            messages_after in prop::collection::vec(message_content_strategy(), 1..=3)
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                timeout(Duration::from_secs(8), verify_delivery(&messages_before, &messages_after, 0)).await.expect("the Wire2 sender and recipient must finish the reconnect exchange");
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
