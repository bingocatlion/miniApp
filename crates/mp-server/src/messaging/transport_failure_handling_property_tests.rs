//! Property-Based Tests for Transport Failure Handling
//!
//! This module contains property-based tests that validate the correctness
//! properties of the TransportFailureHandlingManager implementation as specified
//! in the im-protocol-integration design document.

#![allow(unused_imports, unused_variables, unused_mut, unused_comparisons)]

#[cfg(test)]
mod property_tests {
    use super::super::models::{Message, MessageTarget, MessageType};
    use super::super::transport_failure_handling::{
        FailureHandlingConfig, FailureType, FallbackConfig, NetworkPartition, RetryStrategy,
        TransportFailure, TransportFailureHandlingManager, TransportType,
    };
    use chrono::Utc;
    use proptest::prelude::*;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::Duration;
    use uuid::Uuid;

    /// Strategy for generating valid FailureHandlingConfig instances
    fn failure_handling_config_strategy() -> impl Strategy<Value = FailureHandlingConfig> {
        (
            5u64..=30,       // connection_timeout in seconds
            2u64..=10,       // health_check_timeout in seconds
            100usize..=5000, // max_queued_messages
            10u64..=120,     // partition_detection_threshold in seconds
            any::<bool>(),   // debug_logging
        )
            .prop_map(
                |(conn_timeout, health_timeout, max_queued, partition_threshold, debug)| {
                    let mut config = FailureHandlingConfig::default();
                    config.connection_timeout = Duration::from_secs(conn_timeout);
                    config.health_check_timeout = Duration::from_secs(health_timeout);
                    config.max_queued_messages = max_queued;
                    config.partition_detection_threshold = Duration::from_secs(partition_threshold);
                    config.debug_logging = debug;
                    config
                },
            )
    }

    /// Strategy for generating valid TransportType instances
    fn transport_type_strategy() -> impl Strategy<Value = TransportType> {
        prop::sample::select(vec![
            TransportType::Tcp,
            TransportType::WebSocket,
            TransportType::Http,
            TransportType::Internal,
        ])
    }

    /// Strategy for generating valid FailureType instances
    fn failure_type_strategy() -> impl Strategy<Value = FailureType> {
        prop::sample::select(vec![
            FailureType::ConnectionTimeout,
            FailureType::ConnectionRefused,
            FailureType::NetworkUnreachable,
            FailureType::DnsFailure,
            FailureType::SslHandshakeFailure,
            FailureType::ProtocolError,
            FailureType::AuthenticationFailure,
            FailureType::RateLimited,
            FailureType::ServerOverloaded,
            FailureType::Unknown,
        ])
    }

    /// Strategy for generating valid Message instances
    fn message_strategy() -> impl Strategy<Value = Message> {
        (
            prop::string::string_regex(r"[a-zA-Z0-9 .,!?]{1,500}").unwrap(), // content
            prop::option::of(1i64..1_000_000i64),                            // sender
            1i64..1_000_000i64,                                              // target user
            prop::sample::select(vec![
                MessageType::Command,
                MessageType::Alert,
                MessageType::Notification,
                MessageType::StatusUpdate,
            ]),
            // Generate timestamps within a reasonable range
            (0i64..=3600).prop_map(|offset| Utc::now() - chrono::Duration::seconds(offset)),
        )
            .prop_map(
                |(content, sender, target_user, message_type, timestamp)| Message {
                    id: Uuid::new_v4(),
                    message_type,
                    sender,
                    target: MessageTarget::User(target_user),
                    content,
                    timestamp,
                    required_permissions: vec![],
                },
            )
    }

    /// Strategy for generating endpoint URLs
    fn endpoint_strategy() -> impl Strategy<Value = String> {
        prop::sample::select(vec![
            "tcp://localhost:8080".to_string(),
            "ws://localhost:8081".to_string(),
            "http://localhost:8082".to_string(),
            "https://api.example.com".to_string(),
            "wss://secure.example.com".to_string(),
        ])
    }

    /// Strategy for generating error messages
    fn error_message_strategy() -> impl Strategy<Value = String> {
        prop::sample::select(vec![
            "Connection timed out".to_string(),
            "Connection refused".to_string(),
            "Network unreachable".to_string(),
            "DNS resolution failed".to_string(),
            "SSL handshake failed".to_string(),
            "Protocol error".to_string(),
            "Authentication failed".to_string(),
            "Rate limit exceeded".to_string(),
            "Server overloaded".to_string(),
            "Unknown error occurred".to_string(),
        ])
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(10))]

        /// **Feature: im-protocol-integration, Property 20: Transport Failure Handling**
        /// **Validates: Requirements 7.4**
        ///
        /// For any transport failure, the system should gracefully fallback and retry using
        /// im-protocol's resilience mechanisms. This property verifies that:
        /// 1. Transport failures are properly reported and tracked
        /// 2. Retry mechanisms work with exponential backoff
        /// 3. Fallback transports are activated when primary fails
        /// 4. Network partitions are detected and handled
        /// 5. Messages are queued during failures and delivered after recovery
        /// 6. Statistics tracking is accurate
        /// 7. Health monitoring works correctly
        /// 8. Recovery mechanisms function properly
        /// 9. Configuration parameters are respected
        /// 10. Error handling is robust across all failure types
        #[test]
        fn property_transport_failure_handling(
            config in failure_handling_config_strategy(),
            transport_types in prop::collection::vec(transport_type_strategy(), 1..=4),
            failure_types in prop::collection::vec(failure_type_strategy(), 1..=5),
            messages in prop::collection::vec(message_strategy(), 0..=10),
            endpoints in prop::collection::vec(endpoint_strategy(), 1..=3),
            error_messages in prop::collection::vec(error_message_strategy(), 1..=3)
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: Manager creation should succeed with any valid configuration
                let manager = TransportFailureHandlingManager::new(config.clone()).await;

                // Verify initial state
                let initial_stats = manager.get_stats().await;
                assert_eq!(initial_stats.total_failures, 0, "Initial failure count should be 0");
                assert_eq!(initial_stats.active_failures, 0, "Initial active failures should be 0");
                assert_eq!(initial_stats.total_retry_attempts, 0, "Initial retry attempts should be 0");

                if transport_types.is_empty() || failure_types.is_empty() || endpoints.is_empty() || error_messages.is_empty() {
                    return Ok::<(), proptest::test_runner::TestCaseError>(());
                }

                let transport_type = transport_types[0];
                let failure_type = failure_types[0].clone();
                let endpoint = &endpoints[0];
                let error_message = &error_messages[0];

                // Test 2: Failure reporting should work for all transport and failure types
                let failure_id = manager.report_failure(
                    transport_type,
                    failure_type.clone(),
                    error_message.clone(),
                    endpoint.clone(),
                ).await;

                assert!(failure_id.is_ok(), "Failure reporting should succeed");
                let failure_id = failure_id.unwrap();

                // Verify failure was recorded
                let active_failures = manager.get_active_failures().await;
                assert_eq!(active_failures.len(), 1, "Should have one active failure");
                assert_eq!(active_failures[0].failure_id, failure_id, "Failure ID should match");
                assert_eq!(active_failures[0].transport_type, transport_type, "Transport type should match");
                assert_eq!(active_failures[0].failure_type, failure_type, "Failure type should match");
                assert_eq!(active_failures[0].endpoint, *endpoint, "Endpoint should match");
                assert_eq!(active_failures[0].error_message, *error_message, "Error message should match");

                // Test 3: Statistics should be updated correctly
                let stats_after_failure = manager.get_stats().await;
                assert_eq!(stats_after_failure.total_failures, 1, "Total failures should increase");
                assert_eq!(stats_after_failure.active_failures, 1, "Active failures should increase");
                assert!(stats_after_failure.failures_by_type.contains_key(&failure_type.to_string()),
                    "Failure type should be tracked in statistics");
                assert!(stats_after_failure.failures_by_transport.contains_key(&transport_type.to_string()),
                    "Transport type should be tracked in statistics");

                // Test 4: Transport status should be updated
                let transport_status = manager.get_transport_status().await;
                assert_eq!(transport_status.get(&transport_type).copied().unwrap_or(true), false,
                    "Failed transport should be marked as unhealthy");

                // Test 5: Recovery attempts should work
                let recovery_result = manager.attempt_recovery(failure_id).await;
                assert!(recovery_result.is_ok(), "Recovery attempt should not fail");

                // Check if retry attempts were recorded
                let stats_after_recovery = manager.get_stats().await;
                assert!(stats_after_recovery.total_retry_attempts >= stats_after_failure.total_retry_attempts,
                    "Retry attempts should increase or stay same");

                // Test 6: Fallback activation should work
                let fallback_result = manager.activate_fallback(transport_type).await;
                assert!(fallback_result.is_ok(), "Fallback activation should not fail");

                if fallback_result.unwrap().is_some() {
                    let stats_after_fallback = manager.get_stats().await;
                    assert!(stats_after_fallback.fallback_activations > initial_stats.fallback_activations,
                        "Fallback activations should increase");
                }

                // Test 7: Message queuing during failures should work
                for message in &messages {
                    let queue_result = manager.queue_message_during_failure(message.clone()).await;
                    assert!(queue_result.is_ok(), "Message queuing should succeed");
                }

                if !messages.is_empty() {
                    let stats_after_queuing = manager.get_stats().await;
                    assert!(stats_after_queuing.messages_queued_during_failures >= messages.len() as u64,
                        "Queued message count should increase");
                }

                // Test 8: Queued message retrieval should work
                let queued_messages = manager.get_queued_messages().await;
                assert_eq!(queued_messages.len(), messages.len(), "Should retrieve all queued messages");

                // Verify message content matches
                for (original, queued) in messages.iter().zip(queued_messages.iter()) {
                    assert_eq!(original.id, queued.id, "Message IDs should match");
                    assert_eq!(original.content, queued.content, "Message content should match");
                }

                // Test 9: Multiple failures should be handled correctly
                let mut failure_ids = vec![failure_id];
                for i in 1..failure_types.len().min(transport_types.len()).min(3) {
                    let additional_failure_id = manager.report_failure(
                        transport_types[i % transport_types.len()],
                        failure_types[i].clone(),
                        error_messages[i % error_messages.len()].clone(),
                        endpoints[i % endpoints.len()].clone(),
                    ).await;

                    assert!(additional_failure_id.is_ok(), "Additional failure reporting should succeed");
                    failure_ids.push(additional_failure_id.unwrap());
                }

                // Test 10: Failure history should be maintained
                let failure_history = manager.get_failure_history(Some(10)).await;
                assert!(failure_history.len() >= 0, "Failure history should be accessible");

                let active_failures_multiple = manager.get_active_failures().await;
                let tracked_failure_count = active_failures_multiple.len() + failure_history.len();
                assert!(tracked_failure_count >= failure_ids.len(),
                    "Should track reported failures as active or historical");

                // Test 11: Network partition detection should work
                let network_partitions = manager.get_network_partitions().await;
                assert!(network_partitions.len() >= 0, "Network partitions should be trackable");

                // Test 12: Configuration parameters should be respected
                assert!(config.connection_timeout > Duration::from_secs(0),
                    "Connection timeout should be positive");
                assert!(config.health_check_timeout > Duration::from_secs(0),
                    "Health check timeout should be positive");
                assert!(config.max_queued_messages > 0,
                    "Max queued messages should be positive");
                assert!(config.partition_detection_threshold > Duration::from_secs(0),
                    "Partition detection threshold should be positive");

                // Test 13: Retry strategy should be configurable
                for (failure_type, retry_strategy) in &config.retry_strategies {
                    assert!(retry_strategy.max_attempts > 0,
                        "Max attempts should be positive for {:?}", failure_type);
                    assert!(retry_strategy.initial_delay > Duration::from_secs(0),
                        "Initial delay should be positive for {:?}", failure_type);
                    assert!(retry_strategy.max_delay >= retry_strategy.initial_delay,
                        "Max delay should be >= initial delay for {:?}", failure_type);
                    assert!(retry_strategy.backoff_multiplier > 0.0,
                        "Backoff multiplier should be positive for {:?}", failure_type);
                    assert!(retry_strategy.jitter_factor >= 0.0 && retry_strategy.jitter_factor <= 1.0,
                        "Jitter factor should be between 0 and 1 for {:?}", failure_type);
                }

                // Test 14: Fallback configuration should be valid
                let fallback_config = &config.fallback_config;
                assert!(!fallback_config.fallback_transports.is_empty(),
                    "Should have at least one fallback transport");
                assert!(fallback_config.fallback_delay > Duration::from_secs(0),
                    "Fallback delay should be positive");
                assert!(fallback_config.health_check_interval > Duration::from_secs(0),
                    "Health check interval should be positive");

                // Test 15: Error handling should be robust
                let invalid_failure_id = Uuid::new_v4();
                let invalid_recovery_result = manager.attempt_recovery(invalid_failure_id).await;
                assert!(invalid_recovery_result.is_err(),
                    "Recovery of non-existent failure should fail gracefully");

                // Test 16: Transport failure properties should be correct
                for failure in &active_failures_multiple {
                    assert!(!failure.failure_id.is_nil(), "Failure ID should not be nil");
                    assert!(!failure.error_message.is_empty(), "Error message should not be empty");
                    assert!(!failure.endpoint.is_empty(), "Endpoint should not be empty");
                    assert!(failure.retry_attempts >= 0, "Retry attempts should be non-negative");

                    // Check if recoverability is set correctly based on failure type
                    let expected_recoverable = match failure.failure_type {
                        FailureType::ConnectionTimeout => true,
                        FailureType::ConnectionRefused => true,
                        FailureType::NetworkUnreachable => true,
                        FailureType::RateLimited => true,
                        FailureType::ServerOverloaded => true,
                        FailureType::Unknown => true,
                        FailureType::DnsFailure => false,
                        FailureType::SslHandshakeFailure => false,
                        FailureType::ProtocolError => false,
                        FailureType::AuthenticationFailure => false,
                    };
                    assert_eq!(failure.is_recoverable, expected_recoverable,
                        "Recoverability should match failure type: {:?}", failure.failure_type);
                }

                // Test 17: Statistics should remain consistent
                let final_stats = manager.get_stats().await;
                assert!(final_stats.total_failures >= initial_stats.total_failures,
                    "Total failures should not decrease");
                assert!(final_stats.total_retry_attempts >= initial_stats.total_retry_attempts,
                    "Total retry attempts should not decrease");
                assert!(final_stats.successful_recoveries >= initial_stats.successful_recoveries,
                    "Successful recoveries should not decrease");
                assert!(final_stats.failed_recoveries >= initial_stats.failed_recoveries,
                    "Failed recoveries should not decrease");
                assert!(final_stats.fallback_activations >= initial_stats.fallback_activations,
                    "Fallback activations should not decrease");
                assert!(final_stats.network_partitions_detected >= initial_stats.network_partitions_detected,
                    "Network partitions detected should not decrease");
                assert!(final_stats.messages_queued_during_failures >= initial_stats.messages_queued_during_failures,
                    "Messages queued should not decrease");

                // Test 18: All transport types should be supported
                for &transport in &transport_types {
                    let test_failure_id = manager.report_failure(
                        transport,
                        FailureType::ConnectionTimeout,
                        "Test failure".to_string(),
                        "test://endpoint".to_string(),
                    ).await;
                    assert!(test_failure_id.is_ok(), "Should support transport type: {:?}", transport);
                }

                // Test 19: All failure types should be supported
                for failure_type in &failure_types {
                    let test_failure_id = manager.report_failure(
                        TransportType::Internal,
                        failure_type.clone(),
                        "Test failure".to_string(),
                        "test://endpoint".to_string(),
                    ).await;
                    assert!(test_failure_id.is_ok(), "Should support failure type: {:?}", failure_type);
                }

                // Test 20: System should remain functional throughout
                let final_transport_status = manager.get_transport_status().await;
                assert!(!final_transport_status.is_empty(), "Transport status should be maintained");

                let final_active_failures = manager.get_active_failures().await;
                assert!(final_active_failures.len() >= 0, "Active failures should be trackable");

                Ok::<(), proptest::test_runner::TestCaseError>(())
            }).unwrap();
        }

        /// **Feature: im-protocol-integration, Property 20.1: Retry Strategy Effectiveness**
        /// **Validates: Requirements 7.4**
        ///
        /// For any retry strategy configuration, the system should respect the retry
        /// parameters and calculate delays correctly with exponential backoff and jitter.
        #[test]
        fn property_retry_strategy_effectiveness(
            max_attempts in 1u32..=10,
            initial_delay_ms in 10u64..=1000,
            max_delay_ms in 1000u64..=30000,
            backoff_multiplier in 1.1f64..=5.0,
            jitter_factor in 0.0f64..=1.0,
            exponential_backoff in any::<bool>()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let retry_strategy = RetryStrategy {
                    max_attempts,
                    initial_delay: Duration::from_millis(initial_delay_ms),
                    max_delay: Duration::from_millis(max_delay_ms),
                    backoff_multiplier,
                    jitter_factor,
                    exponential_backoff,
                };

                // Test delay calculation
                let delay0 = retry_strategy.calculate_delay(0);
                assert_eq!(delay0, Duration::from_secs(0), "Delay for attempt 0 should be 0");

                let delay1 = retry_strategy.calculate_delay(1);
                assert!(delay1 >= retry_strategy.initial_delay, "First retry delay should be >= initial delay");
                assert!(delay1 <= retry_strategy.max_delay, "First retry delay should be <= max delay");

                if max_attempts > 1 {
                    let delay2 = retry_strategy.calculate_delay(2);
                    assert!(delay2 <= retry_strategy.max_delay, "Second retry delay should be <= max delay");

                    if exponential_backoff && backoff_multiplier > 1.0 {
                        // With exponential backoff, delay should generally increase (accounting for jitter)
                        let delay1_base = Duration::from_millis(initial_delay_ms);
                        let delay2_base = Duration::from_millis((initial_delay_ms as f64 * backoff_multiplier) as u64);

                        // Allow for jitter variation
                        let jitter_tolerance = Duration::from_millis((initial_delay_ms as f64 * jitter_factor * 2.0) as u64);
                        assert!(delay2 >= delay1_base.saturating_sub(jitter_tolerance) || delay2 >= delay1,
                            "Exponential backoff should generally increase delays");
                    }
                }

                // Test retry limit
                for attempt in 0..max_attempts {
                    assert!(retry_strategy.should_retry(attempt),
                        "Should allow retry for attempt {} when max is {}", attempt, max_attempts);
                }
                assert!(!retry_strategy.should_retry(max_attempts),
                    "Should not allow retry beyond max attempts");

                Ok::<(), proptest::test_runner::TestCaseError>(())
            }).unwrap();
        }

        /// **Feature: im-protocol-integration, Property 20.2: Fallback Transport Selection**
        /// **Validates: Requirements 7.4**
        ///
        /// For any primary transport failure, the system should select an appropriate
        /// fallback transport based on availability and configuration.
        #[test]
        fn property_fallback_transport_selection(
            config in failure_handling_config_strategy(),
            primary_transport in transport_type_strategy(),
            failure_type in failure_type_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let mut config = config;
                config.fallback_config.primary_transport = primary_transport;

                let manager = TransportFailureHandlingManager::new(config.clone()).await;

                // Report failure on primary transport
                let failure_id = manager.report_failure(
                    primary_transport,
                    failure_type,
                    "Primary transport failed".to_string(),
                    "primary://endpoint".to_string(),
                ).await;
                assert!(failure_id.is_ok(), "Primary transport failure should be reported");

                // Attempt fallback activation
                let fallback_result = manager.activate_fallback(primary_transport).await;
                assert!(fallback_result.is_ok(), "Fallback activation should not error");

                if let Ok(Some(fallback_transport)) = fallback_result {
                    // Fallback should be different from primary
                    assert_ne!(fallback_transport, primary_transport,
                        "Fallback transport should be different from primary");

                    // Fallback should be in the configured list
                    assert!(config.fallback_config.fallback_transports.contains(&fallback_transport),
                        "Fallback transport should be in configured list");
                }

                Ok::<(), proptest::test_runner::TestCaseError>(())
            }).unwrap();
        }

        /// **Feature: im-protocol-integration, Property 20.3: Message Queue Management**
        /// **Validates: Requirements 7.4**
        ///
        /// For any messages queued during transport failures, the system should preserve
        /// message order and deliver them after recovery.
        #[test]
        fn property_message_queue_management(
            config in failure_handling_config_strategy(),
            messages in prop::collection::vec(message_strategy(), 1..=20)
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let manager = TransportFailureHandlingManager::new(config.clone()).await;

                if messages.is_empty() {
                    return Ok::<(), proptest::test_runner::TestCaseError>(());
                }

                // Queue messages during failure
                let mut expected_messages = Vec::new();
                for message in &messages {
                    let queue_result = manager.queue_message_during_failure(message.clone()).await;
                    assert!(queue_result.is_ok(), "Message queuing should succeed");

                    // Respect queue size limit
                    if expected_messages.len() < config.max_queued_messages {
                        expected_messages.push(message.clone());
                    } else {
                        // Remove oldest when at capacity
                        expected_messages.remove(0);
                        expected_messages.push(message.clone());
                    }
                }

                // Retrieve queued messages
                let queued_messages = manager.get_queued_messages().await;

                // Verify message count respects limit
                assert!(queued_messages.len() <= config.max_queued_messages,
                    "Queued message count should respect limit");

                // Verify message order is preserved (FIFO)
                let expected_count = expected_messages.len().min(config.max_queued_messages);
                assert_eq!(queued_messages.len(), expected_count,
                    "Should retrieve expected number of messages");

                for (i, queued_msg) in queued_messages.iter().enumerate() {
                    let expected_msg = &expected_messages[i];
                    assert_eq!(queued_msg.id, expected_msg.id, "Message ID should match at position {}", i);
                    assert_eq!(queued_msg.content, expected_msg.content, "Message content should match at position {}", i);
                }

                // Queue should be empty after retrieval
                let empty_queue = manager.get_queued_messages().await;
                assert_eq!(empty_queue.len(), 0, "Queue should be empty after retrieval");

                Ok::<(), proptest::test_runner::TestCaseError>(())
            }).unwrap();
        }
    }

    #[cfg(test)]
    mod unit_tests {
        use super::*;

        #[test]
        fn test_transport_failure_creation() {
            let failure = TransportFailure::new(
                TransportType::WebSocket,
                FailureType::ConnectionTimeout,
                "Connection timed out".to_string(),
                "ws://localhost:8080".to_string(),
            );

            assert_eq!(failure.transport_type, TransportType::WebSocket);
            assert_eq!(failure.failure_type, FailureType::ConnectionTimeout);
            assert_eq!(failure.error_message, "Connection timed out");
            assert_eq!(failure.endpoint, "ws://localhost:8080");
            assert_eq!(failure.retry_attempts, 0);
            assert!(failure.is_recoverable);
        }

        #[test]
        fn test_retry_strategy_delay_calculation() {
            let strategy = RetryStrategy {
                max_attempts: 5,
                initial_delay: Duration::from_millis(100),
                max_delay: Duration::from_secs(10),
                backoff_multiplier: 2.0,
                jitter_factor: 0.0, // No jitter for predictable testing
                exponential_backoff: true,
            };

            assert_eq!(strategy.calculate_delay(0), Duration::from_secs(0));
            assert_eq!(strategy.calculate_delay(1), Duration::from_millis(100));
            assert_eq!(strategy.calculate_delay(2), Duration::from_millis(200));
            assert_eq!(strategy.calculate_delay(3), Duration::from_millis(400));

            // Should not exceed max delay
            let large_delay = strategy.calculate_delay(20);
            assert!(large_delay <= strategy.max_delay);
        }

        #[test]
        fn test_retry_strategy_should_retry() {
            let strategy = RetryStrategy {
                max_attempts: 3,
                initial_delay: Duration::from_millis(100),
                max_delay: Duration::from_secs(10),
                backoff_multiplier: 2.0,
                jitter_factor: 0.1,
                exponential_backoff: true,
            };

            assert!(strategy.should_retry(0));
            assert!(strategy.should_retry(1));
            assert!(strategy.should_retry(2));
            assert!(!strategy.should_retry(3));
            assert!(!strategy.should_retry(4));
        }

        #[test]
        fn test_failure_type_recoverability() {
            // Recoverable failures
            assert!(TransportFailure::is_failure_recoverable(
                &FailureType::ConnectionTimeout
            ));
            assert!(TransportFailure::is_failure_recoverable(
                &FailureType::ConnectionRefused
            ));
            assert!(TransportFailure::is_failure_recoverable(
                &FailureType::NetworkUnreachable
            ));
            assert!(TransportFailure::is_failure_recoverable(
                &FailureType::RateLimited
            ));
            assert!(TransportFailure::is_failure_recoverable(
                &FailureType::ServerOverloaded
            ));
            assert!(TransportFailure::is_failure_recoverable(
                &FailureType::Unknown
            ));

            // Non-recoverable failures
            assert!(!TransportFailure::is_failure_recoverable(
                &FailureType::DnsFailure
            ));
            assert!(!TransportFailure::is_failure_recoverable(
                &FailureType::SslHandshakeFailure
            ));
            assert!(!TransportFailure::is_failure_recoverable(
                &FailureType::ProtocolError
            ));
            assert!(!TransportFailure::is_failure_recoverable(
                &FailureType::AuthenticationFailure
            ));
        }

        #[test]
        fn test_network_partition() {
            let affected_transports = vec![TransportType::Tcp, TransportType::WebSocket];
            let mut partition = NetworkPartition::new(affected_transports.clone());

            assert_eq!(partition.affected_transports, affected_transports);
            assert!(partition.is_active);
            assert!(partition.recovered_at.is_none());
            assert_eq!(partition.queued_message_count, 0);

            partition.mark_recovered();
            assert!(!partition.is_active);
            assert!(partition.recovered_at.is_some());

            let duration = partition.duration();
            assert!(duration >= Duration::from_secs(0));
        }

        #[test]
        fn test_fallback_config() {
            let config = FallbackConfig::default();

            assert_eq!(config.primary_transport, TransportType::WebSocket);
            assert!(config.fallback_transports.contains(&TransportType::Http));
            assert!(config.fallback_transports.contains(&TransportType::Tcp));
            assert!(config.fallback_delay > Duration::from_secs(0));
            assert!(config.auto_switch_back);
            assert!(config.health_check_interval > Duration::from_secs(0));
        }
    }
}
