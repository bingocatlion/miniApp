//! 消息队列模块测试

#[cfg(test)]
mod tests {
    use crate::mq::*;
    use std::time::Duration;

    #[test]
    fn test_config_creation() {
        let config = MqConfig::builder()
            .backend(MqBackend::Fluvio)
            .endpoint("localhost:9003")
            .default_topic("test-topic")
            .build();

        assert!(config.is_ok());
        let config = config.unwrap();
        assert_eq!(config.backend, MqBackend::Fluvio);
        assert_eq!(config.endpoint, "localhost:9003");
    }

    #[test]
    fn test_message_builder() {
        let msg = Message::builder()
            .payload(b"test payload")
            .key(b"key-1")
            .header("content-type", "application/json")
            .priority(MessagePriority::High)
            .build();

        assert_eq!(msg.payload, b"test payload");
        assert_eq!(msg.key.as_deref(), Some(b"key-1".as_slice()));
        assert_eq!(msg.priority, MessagePriority::High);
        assert_eq!(
            msg.headers.get("content-type"),
            Some(&"application/json".to_string())
        );
    }

    #[test]
    fn test_message_serialization() {
        let msg = Message::new(b"test");

        // JSON
        let json = msg.to_json().unwrap();
        let decoded = Message::from_json(&json).unwrap();
        assert_eq!(decoded.payload, msg.payload);

        // Bincode
        let bincode = msg.to_bincode().unwrap();
        let decoded = Message::from_bincode(&bincode).unwrap();
        assert_eq!(decoded.payload, msg.payload);
    }

    #[test]
    fn test_offset() {
        let offset = Offset::new(100);
        assert_eq!(offset.value(), 100);

        let next = offset.next();
        assert_eq!(next.value(), 101);
    }

    #[test]
    fn test_error_creation() {
        let err = MqError::connection("Connection failed");
        assert_eq!(err.kind(), ErrorKind::Connection);
        assert!(err.is_retryable());

        let err = MqError::authentication("Auth failed");
        assert_eq!(err.kind(), ErrorKind::Authentication);
        assert!(!err.is_retryable());
    }

    #[test]
    fn test_retry_strategy_exponential() {
        let strategy =
            ExponentialBackoff::new(Duration::from_millis(100), Duration::from_secs(10), 2.0, 3);

        assert_eq!(strategy.max_attempts(), 3);
        assert!(strategy.next_delay(1).is_some());
        assert!(strategy.next_delay(2).is_some());
        assert!(strategy.next_delay(3).is_some());
        assert!(strategy.next_delay(4).is_none());
    }

    #[test]
    fn test_retry_strategy_fixed() {
        let strategy = FixedDelay::new(Duration::from_secs(1), 5);

        assert_eq!(strategy.max_attempts(), 5);
        let delay = strategy.next_delay(1).unwrap();
        assert_eq!(delay.as_secs(), 1);
    }

    #[test]
    fn test_retry_strategy_no_retry() {
        let strategy = NoRetry;

        assert_eq!(strategy.max_attempts(), 1);
        assert!(strategy.next_delay(1).is_none());
    }

    #[tokio::test]
    async fn test_retry_executor() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Arc;

        let counter = Arc::new(AtomicU32::new(0));
        let counter_clone = counter.clone();

        let strategy = FixedDelay::new(Duration::from_millis(10), 3);
        let executor = RetryExecutor::new(strategy);

        let result = executor
            .execute(|| {
                let c = counter_clone.clone();
                async move {
                    let count = c.fetch_add(1, Ordering::Relaxed);
                    if count < 2 {
                        Err(MqError::connection("Temporary failure"))
                    } else {
                        Ok::<_, MqError>(42)
                    }
                }
            })
            .await;

        assert_eq!(result.unwrap(), 42);
        assert_eq!(counter.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn test_metrics_recording() {
        let metrics = MqMetrics::new();

        metrics.record_success(MqOperationType::Send, Duration::from_millis(10));
        metrics.record_success(MqOperationType::Send, Duration::from_millis(20));
        metrics.record_failure(MqOperationType::Send, Duration::from_millis(30));

        let snapshot = metrics.snapshot();
        let send_stats = snapshot.op_stats.get(&MqOperationType::Send).unwrap();

        assert_eq!(send_stats.success_count, 2);
        assert_eq!(send_stats.failure_count, 1);
    }

    #[test]
    fn test_metrics_bytes_tracking() {
        let metrics = MqMetrics::new();

        metrics.record_bytes_sent(1024);
        metrics.record_bytes_received(2048);

        let snapshot = metrics.snapshot();
        assert_eq!(snapshot.total_bytes_sent, 1024);
        assert_eq!(snapshot.total_bytes_received, 2048);
    }

    #[test]
    fn test_metrics_connections() {
        let metrics = MqMetrics::new();

        metrics.increment_active_connections();
        metrics.increment_active_connections();

        let snapshot = metrics.snapshot();
        assert_eq!(snapshot.active_connections, 2);
        assert_eq!(snapshot.total_connections, 2);

        metrics.decrement_active_connections();
        let snapshot = metrics.snapshot();
        assert_eq!(snapshot.active_connections, 1);
    }

    #[test]
    fn test_latency_histogram() {
        let histogram = LatencyHistogram::new();

        histogram.record(Duration::from_millis(5));
        histogram.record(Duration::from_millis(15));
        histogram.record(Duration::from_millis(50));
        histogram.record(Duration::from_millis(150));

        let snapshot = histogram.snapshot();
        assert!(snapshot.len() > 0);
    }

    #[test]
    fn test_health_status() {
        let healthy = HealthStatus::healthy();
        assert!(healthy.healthy);

        let unhealthy = HealthStatus::unhealthy("Connection failed");
        assert!(!unhealthy.healthy);
        assert_eq!(unhealthy.message, Some("Connection failed".to_string()));
    }

    #[test]
    fn test_backend_display() {
        assert_eq!(MqBackend::Fluvio.to_string(), "fluvio");
        assert_eq!(MqBackend::Iggy.to_string(), "iggy");
        assert_eq!(MqBackend::RobustMQ.to_string(), "robustmq");
    }

    #[test]
    fn test_delivery_guarantee() {
        let guarantee = DeliveryGuarantee::AtLeastOnce;
        assert_eq!(guarantee, DeliveryGuarantee::default());
    }

    #[test]
    fn test_message_priority() {
        assert!(MessagePriority::High > MessagePriority::Normal);
        assert!(MessagePriority::Normal > MessagePriority::Low);
    }

    #[test]
    fn test_message_headers() {
        let mut headers = MessageHeaders::new();
        headers.insert("key1", "value1");
        headers.insert("key2", "value2");

        assert_eq!(headers.len(), 2);
        assert_eq!(headers.get("key1"), Some(&"value1".to_string()));
        assert!(headers.contains_key("key2"));

        headers.remove("key1");
        assert_eq!(headers.len(), 1);
        assert!(!headers.contains_key("key1"));
    }

    #[test]
    fn test_message_expiration() {
        let msg = Message::builder().payload(b"test").ttl_ms(1).build();

        std::thread::sleep(Duration::from_millis(2));
        assert!(msg.is_expired());
    }

    #[test]
    fn test_config_validation() {
        // 空端点应该失败
        let config = MqConfig {
            endpoint: "".to_string(),
            ..Default::default()
        };
        assert!(config.validate().is_err());

        // 有效配置应该成功
        let config = MqConfig {
            endpoint: "localhost:9003".to_string(),
            ..Default::default()
        };
        assert!(config.validate().is_ok());
    }

    #[test]
    fn test_retry_config() {
        let config = RetryConfig::default();
        assert!(config.enabled);
        assert_eq!(config.max_attempts, 3);
        assert_eq!(config.initial_backoff().as_millis(), 100);
        assert_eq!(config.max_backoff().as_secs(), 30);
    }

    #[test]
    fn test_pool_config() {
        let config = PoolConfig::default();
        assert_eq!(config.min_connections, 1);
        assert_eq!(config.max_connections, 10);
        assert!(config.connection_timeout().as_secs() > 0);
    }
}
