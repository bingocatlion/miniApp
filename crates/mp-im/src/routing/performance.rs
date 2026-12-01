//! Connection pooling, latency statistics, and the legacy delivery simulation.

use super::models::{Message, MessageTarget};
use crate::PeriodicTask;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{RwLock, Semaphore};
use tokio::time::timeout;
use tracing::{debug, info, warn};
use uuid::Uuid;

/// Performance metrics for message delivery
#[derive(Debug, Clone, serde::Serialize)]
pub struct DeliveryMetrics {
    /// Total messages processed
    pub total_messages: u64,
    /// Messages delivered successfully
    pub successful_deliveries: u64,
    /// Messages that failed delivery
    pub failed_deliveries: u64,
    /// Average delivery time in milliseconds
    pub avg_delivery_time_ms: f64,
    /// 95th percentile delivery time in milliseconds
    pub p95_delivery_time_ms: f64,
    /// 99th percentile delivery time in milliseconds
    pub p99_delivery_time_ms: f64,
    /// Messages delivered within 100ms target
    pub sub_100ms_deliveries: u64,
    /// Current active connections
    pub active_connections: u32,
    /// Connection pool utilization percentage
    pub pool_utilization: f64,
}

impl Default for DeliveryMetrics {
    fn default() -> Self {
        Self {
            total_messages: 0,
            successful_deliveries: 0,
            failed_deliveries: 0,
            avg_delivery_time_ms: 0.0,
            p95_delivery_time_ms: 0.0,
            p99_delivery_time_ms: 0.0,
            sub_100ms_deliveries: 0,
            active_connections: 0,
            pool_utilization: 0.0,
        }
    }
}

/// Connection pool entry
#[derive(Debug, Clone)]
pub struct PooledConnection {
    /// Unique connection identifier
    pub id: Uuid,
    /// User ID this connection belongs to
    pub user_id: i64,
    /// Device ID for this connection
    pub device_id: Option<String>,
    /// Connection creation time
    pub created_at: Instant,
    /// Last activity timestamp
    pub last_activity: Instant,
    /// Whether connection is currently active
    pub is_active: bool,
    /// Connection priority (higher = more priority)
    pub priority: u8,
}

impl PooledConnection {
    /// Creates a connection entry with the initial priority and timestamps.
    pub fn new(user_id: i64, device_id: Option<String>) -> Self {
        let now = Instant::now();
        Self {
            id: Uuid::new_v4(),
            user_id,
            device_id,
            created_at: now,
            last_activity: now,
            is_active: true,
            priority: 1,
        }
    }

    /// Updates the timestamp used for idle expiry and selection.
    pub fn update_activity(&mut self) {
        self.last_activity = Instant::now();
    }

    /// Checks whether the connection has exceeded the idle limit.
    pub fn is_stale(&self, max_idle_duration: Duration) -> bool {
        self.last_activity.elapsed() > max_idle_duration
    }
}

/// Load balancer for distributing messages across connections
#[derive(Debug)]
pub struct LoadBalancer {
    /// Connection pools by user ID
    connection_pools: Arc<RwLock<HashMap<i64, Vec<PooledConnection>>>>,
    /// Semaphore for limiting concurrent deliveries
    delivery_semaphore: Arc<Semaphore>,
    /// Maximum connections per user
    max_connections_per_user: usize,
    /// Maximum idle time before connection cleanup
    max_idle_duration: Duration,
}

impl LoadBalancer {
    /// Creates a pool with per-user connection and concurrent delivery limits.
    pub fn new(max_concurrent_deliveries: usize, max_connections_per_user: usize) -> Self {
        Self {
            connection_pools: Arc::new(RwLock::new(HashMap::new())),
            delivery_semaphore: Arc::new(Semaphore::new(max_concurrent_deliveries)),
            max_connections_per_user,
            max_idle_duration: Duration::from_secs(300), // 5 minutes
        }
    }

    /// Add a connection to the pool
    pub async fn add_connection(&self, user_id: i64, device_id: Option<String>) -> Uuid {
        let mut pools = self.connection_pools.write().await;
        let user_pool = pools.entry(user_id).or_insert_with(Vec::new);

        // Remove stale connections
        user_pool.retain(|conn| !conn.is_stale(self.max_idle_duration));

        // Limit connections per user
        if user_pool.len() >= self.max_connections_per_user {
            // Remove oldest connection
            if let Some(oldest_idx) = user_pool
                .iter()
                .enumerate()
                .min_by_key(|(_, conn)| conn.created_at)
                .map(|(idx, _)| idx)
            {
                user_pool.remove(oldest_idx);
            }
        }

        let connection = PooledConnection::new(user_id, device_id);
        let connection_id = connection.id;
        user_pool.push(connection);

        debug!("Added connection {} for user {}", connection_id, user_id);
        connection_id
    }

    /// Remove a connection from the pool
    pub async fn remove_connection(&self, connection_id: Uuid) -> bool {
        let mut pools = self.connection_pools.write().await;

        for user_pool in pools.values_mut() {
            if let Some(pos) = user_pool.iter().position(|conn| conn.id == connection_id) {
                user_pool.remove(pos);
                debug!("Removed connection {}", connection_id);
                return true;
            }
        }

        false
    }

    /// Get the best connection for a user (load balancing)
    pub async fn get_best_connection(&self, user_id: i64) -> Option<Uuid> {
        let mut pools = self.connection_pools.write().await;

        if let Some(user_pool) = pools.get_mut(&user_id) {
            // Remove stale connections
            user_pool.retain(|conn| !conn.is_stale(self.max_idle_duration));

            // Find the best connection (highest priority, most recent activity)
            if let Some(best_conn) = user_pool
                .iter_mut()
                .filter(|conn| conn.is_active)
                .max_by_key(|conn| (conn.priority, conn.last_activity))
            {
                best_conn.update_activity();
                return Some(best_conn.id);
            }
        }

        None
    }

    /// Get connection statistics
    pub async fn get_connection_stats(&self) -> (u32, f64) {
        let pools = self.connection_pools.read().await;
        let total_connections: usize = pools.values().map(|pool| pool.len()).sum();
        let max_possible = pools.len() * self.max_connections_per_user;
        let utilization = if max_possible > 0 {
            (total_connections as f64 / max_possible as f64) * 100.0
        } else {
            0.0
        };

        (total_connections as u32, utilization)
    }

    /// Cleanup stale connections
    pub async fn cleanup_stale_connections(&self) -> usize {
        let mut pools = self.connection_pools.write().await;
        let mut removed_count = 0;

        for user_pool in pools.values_mut() {
            let initial_len = user_pool.len();
            user_pool.retain(|conn| !conn.is_stale(self.max_idle_duration));
            removed_count += initial_len - user_pool.len();
        }

        // Remove empty pools
        pools.retain(|_, pool| !pool.is_empty());

        if removed_count > 0 {
            debug!("Cleaned up {} stale connections", removed_count);
        }

        removed_count
    }
}

/// Performance monitor for tracking delivery metrics
#[derive(Debug)]
pub struct PerformanceMonitor {
    /// Delivery time samples (last 1000 samples)
    delivery_times: Arc<RwLock<Vec<Duration>>>,
    /// Current metrics
    metrics: Arc<RwLock<DeliveryMetrics>>,
    /// Maximum samples to keep
    max_samples: usize,
}

impl Default for PerformanceMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl PerformanceMonitor {
    /// Initializes empty delivery counters and a rolling latency window.
    pub fn new() -> Self {
        Self {
            delivery_times: Arc::new(RwLock::new(Vec::new())),
            metrics: Arc::new(RwLock::new(DeliveryMetrics::default())),
            max_samples: 1000,
        }
    }

    /// Record a message delivery
    pub async fn record_delivery(&self, delivery_time: Duration, success: bool) {
        let mut times = self.delivery_times.write().await;
        let mut metrics = self.metrics.write().await;

        // Add delivery time sample
        times.push(delivery_time);
        if times.len() > self.max_samples {
            times.remove(0);
        }

        // Update metrics
        metrics.total_messages += 1;
        if success {
            metrics.successful_deliveries += 1;
            if delivery_time.as_millis() <= 100 {
                metrics.sub_100ms_deliveries += 1;
            }
        } else {
            metrics.failed_deliveries += 1;
        }

        // Recalculate percentiles
        if !times.is_empty() {
            let mut sorted_times = times.clone();
            sorted_times.sort();

            let avg_ms = sorted_times
                .iter()
                .map(|d| d.as_millis() as f64)
                .sum::<f64>()
                / sorted_times.len() as f64;
            metrics.avg_delivery_time_ms = avg_ms;

            let p95_idx = (sorted_times.len() as f64 * 0.95) as usize;
            let p99_idx = (sorted_times.len() as f64 * 0.99) as usize;

            if p95_idx < sorted_times.len() {
                metrics.p95_delivery_time_ms = sorted_times[p95_idx].as_millis() as f64;
            }
            if p99_idx < sorted_times.len() {
                metrics.p99_delivery_time_ms = sorted_times[p99_idx].as_millis() as f64;
            }
        }
    }

    /// Update connection statistics
    pub async fn update_connection_stats(&self, active_connections: u32, pool_utilization: f64) {
        let mut metrics = self.metrics.write().await;
        metrics.active_connections = active_connections;
        metrics.pool_utilization = pool_utilization;
    }

    /// Get current metrics
    pub async fn get_metrics(&self) -> DeliveryMetrics {
        self.metrics.read().await.clone()
    }

    /// Check if performance targets are being met
    pub async fn check_performance_targets(&self) -> PerformanceStatus {
        let metrics = self.metrics.read().await;

        let sub_100ms_rate = if metrics.total_messages > 0 {
            (metrics.sub_100ms_deliveries as f64 / metrics.total_messages as f64) * 100.0
        } else {
            100.0
        };

        let success_rate = if metrics.total_messages > 0 {
            (metrics.successful_deliveries as f64 / metrics.total_messages as f64) * 100.0
        } else {
            100.0
        };

        PerformanceStatus {
            meets_latency_target: sub_100ms_rate >= 95.0, // 95% of messages under 100ms
            meets_success_target: success_rate >= 99.0,   // 99% success rate
            avg_delivery_time_ms: metrics.avg_delivery_time_ms,
            p95_delivery_time_ms: metrics.p95_delivery_time_ms,
            sub_100ms_rate,
            success_rate,
        }
    }
}

/// Performance status report
#[derive(Debug, Clone)]
pub struct PerformanceStatus {
    pub meets_latency_target: bool,
    pub meets_success_target: bool,
    pub avg_delivery_time_ms: f64,
    pub p95_delivery_time_ms: f64,
    pub sub_100ms_rate: f64,
    pub success_rate: f64,
}

/// Compatibility optimizer for exercising timed deliveries against an in-process pool.
#[derive(Debug)]
pub struct MessageDeliveryOptimizer {
    /// Load balancer for connection management
    load_balancer: Arc<LoadBalancer>,
    /// Performance monitor
    performance_monitor: Arc<PerformanceMonitor>,
    /// Configuration
    config: OptimizationConfig,
    /// Keeps the monitoring worker alive for the lifetime of the optimizer.
    _monitoring_task: Option<PeriodicTask>,
}

/// Configuration for performance optimization
#[derive(Debug, Clone)]
pub struct OptimizationConfig {
    /// Maximum concurrent deliveries
    pub max_concurrent_deliveries: usize,
    /// Maximum connections per user
    pub max_connections_per_user: usize,
    /// Delivery timeout in milliseconds
    pub delivery_timeout_ms: u64,
    /// Enable performance monitoring
    pub enable_monitoring: bool,
    /// Cleanup interval for stale connections
    pub cleanup_interval_seconds: u64,
}

impl Default for OptimizationConfig {
    fn default() -> Self {
        Self {
            max_concurrent_deliveries: 1000,
            max_connections_per_user: 5,
            delivery_timeout_ms: 100, // 100ms target
            enable_monitoring: true,
            cleanup_interval_seconds: 60,
        }
    }
}

impl MessageDeliveryOptimizer {
    /// Creates the compatibility optimizer and starts monitoring when configured.
    pub fn new(config: OptimizationConfig) -> Self {
        let load_balancer = Arc::new(LoadBalancer::new(
            config.max_concurrent_deliveries,
            config.max_connections_per_user,
        ));
        let performance_monitor = Arc::new(PerformanceMonitor::new());

        let monitoring_task = config.enable_monitoring.then(|| {
            Self::start_monitoring(
                Arc::clone(&load_balancer),
                Arc::clone(&performance_monitor),
                Duration::from_secs(config.cleanup_interval_seconds),
            )
        });
        info!(
            "Message delivery optimizer initialized with config: {:?}",
            config
        );
        Self {
            load_balancer,
            performance_monitor,
            config,
            _monitoring_task: monitoring_task,
        }
    }

    /// Add a connection to the optimizer
    pub async fn add_connection(&self, user_id: i64, device_id: Option<String>) -> Uuid {
        self.load_balancer.add_connection(user_id, device_id).await
    }

    /// Remove a connection from the optimizer
    pub async fn remove_connection(&self, connection_id: Uuid) -> bool {
        self.load_balancer.remove_connection(connection_id).await
    }

    /// Runs the legacy delivery simulation against a registered connection.
    pub async fn deliver_message_optimized(
        &self,
        message: &Message,
        target: &MessageTarget,
    ) -> Result<DeliveryResult, DeliveryError> {
        let start_time = Instant::now();

        // Acquire delivery semaphore to limit concurrency
        let _permit = self
            .load_balancer
            .delivery_semaphore
            .acquire()
            .await
            .map_err(|_| DeliveryError::ResourceExhausted)?;

        // Get the best connection for the target user
        let target_user_id = match target {
            MessageTarget::User(user_id) => *user_id,
            MessageTarget::Role(_) | MessageTarget::Group(_) | MessageTarget::Broadcast => {
                // For role/group/broadcast messages, we'd need to expand to all members
                // For now, return an error
                return Err(DeliveryError::UnsupportedTarget);
            }
        };

        let connection_id = self
            .load_balancer
            .get_best_connection(target_user_id)
            .await
            .ok_or(DeliveryError::NoConnectionAvailable)?;

        // Bound the simulated send by the configured timeout.
        let delivery_result = timeout(
            Duration::from_millis(self.config.delivery_timeout_ms),
            self.perform_delivery(message, connection_id),
        )
        .await;

        let delivery_time = start_time.elapsed();
        let success = delivery_result.is_ok();

        // Record performance metrics
        if self.config.enable_monitoring {
            self.performance_monitor
                .record_delivery(delivery_time, success)
                .await;
        }

        match delivery_result {
            Ok(Ok(result)) => {
                debug!("Message delivered successfully in {:?}", delivery_time);
                Ok(result)
            }
            Ok(Err(e)) => {
                warn!("Message delivery failed: {:?}", e);
                Err(e)
            }
            Err(_) => {
                warn!("Message delivery timed out after {:?}", delivery_time);
                Err(DeliveryError::Timeout)
            }
        }
    }

    /// Returns the compatibility acknowledgement after the simulated send delay.
    async fn perform_delivery(
        &self,
        message: &Message,
        connection_id: Uuid,
    ) -> Result<DeliveryResult, DeliveryError> {
        tokio::time::sleep(Duration::from_millis(10)).await;

        Ok(DeliveryResult {
            message_id: message.id,
            connection_id,
            delivery_time: Duration::from_millis(10),
            acknowledged: true,
        })
    }

    /// Get current performance metrics
    pub async fn get_performance_metrics(&self) -> DeliveryMetrics {
        self.performance_monitor.get_metrics().await
    }

    /// Get performance status
    pub async fn get_performance_status(&self) -> PerformanceStatus {
        self.performance_monitor.check_performance_targets().await
    }

    /// Starts the owned periodic task for connection cleanup and metrics.
    fn start_monitoring(
        load_balancer: Arc<LoadBalancer>,
        performance_monitor: Arc<PerformanceMonitor>,
        interval: Duration,
    ) -> PeriodicTask {
        PeriodicTask::spawn("delivery performance monitoring", interval, move || {
            let load_balancer = Arc::clone(&load_balancer);
            let performance_monitor = Arc::clone(&performance_monitor);
            async move {
                let removed_count = load_balancer.cleanup_stale_connections().await;
                if removed_count > 0 {
                    debug!("Cleaned up {} stale connections", removed_count);
                }

                // Update connection statistics
                let (active_connections, pool_utilization) =
                    load_balancer.get_connection_stats().await;
                performance_monitor
                    .update_connection_stats(active_connections, pool_utilization)
                    .await;

                // Log performance status
                let status = performance_monitor.check_performance_targets().await;
                if !status.meets_latency_target || !status.meets_success_target {
                    warn!("Performance targets not met: {:?}", status);
                } else {
                    debug!(
                        "Performance targets met: avg={:.2}ms, p95={:.2}ms, sub-100ms={:.1}%",
                        status.avg_delivery_time_ms,
                        status.p95_delivery_time_ms,
                        status.sub_100ms_rate
                    );
                }
            }
        })
    }
}

/// Result of a message delivery
#[derive(Debug, Clone)]
pub struct DeliveryResult {
    pub message_id: Uuid,
    pub connection_id: Uuid,
    pub delivery_time: Duration,
    pub acknowledged: bool,
}

/// Errors that can occur during message delivery
#[derive(Debug, thiserror::Error)]
pub enum DeliveryError {
    #[error("No connection available for target")]
    NoConnectionAvailable,

    #[error("Delivery timed out")]
    Timeout,

    #[error("Resource exhausted (too many concurrent deliveries)")]
    ResourceExhausted,

    #[error("Unsupported target type")]
    UnsupportedTarget,

    #[error("Connection error: {message}")]
    ConnectionError { message: String },

    #[error("Serialization error: {message}")]
    SerializationError { message: String },
}

#[cfg(test)]
#[allow(
    unused_imports,
    unused_variables,
    unused_mut,
    unused_assignments,
    unused_doc_comments
)]
mod property_tests {
    //! Property-based tests for message delivery performance optimization
    //!
    //! This module implements Property 15: Message Delivery Performance validation
    //! for Requirements 6.1 using proptest for comprehensive testing.

    use super::{
        DeliveryMetrics, LoadBalancer, MessageDeliveryOptimizer, OptimizationConfig,
        PerformanceMonitor, PerformanceStatus,
    };
    use crate::routing::models::{Message, MessageTarget, MessageType};
    use chrono::Utc;
    use proptest::prelude::*;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::runtime::Runtime;
    use uuid::Uuid;

    /// Test data generator for user IDs
    fn user_id_strategy() -> impl Strategy<Value = i64> {
        1i64..1_000_000i64
    }

    /// Test data generator for device IDs
    fn device_id_strategy() -> impl Strategy<Value = Option<String>> {
        prop::option::of("[a-zA-Z0-9]{1,20}")
    }

    /// Test data generator for delivery times (0-200ms)
    fn delivery_time_strategy() -> impl Strategy<Value = Duration> {
        (0u64..200).prop_map(Duration::from_millis)
    }

    /// Test data generator for success rates
    fn success_strategy() -> impl Strategy<Value = bool> {
        any::<bool>()
    }

    /// Test data generator for messages
    fn message_strategy() -> impl Strategy<Value = Message> {
        (
            user_id_strategy(),
            user_id_strategy(),
            "[a-zA-Z0-9 ]{1,100}",
        )
            .prop_map(|(sender, target_user, content)| Message {
                id: Uuid::new_v4(),
                message_type: MessageType::Notification,
                sender: Some(sender),
                target: MessageTarget::User(target_user),
                content,
                timestamp: Utc::now(),
                required_permissions: vec![],
            })
    }

    /// Property test for load balancer connection management
    proptest! {
        #[test]
        fn prop_load_balancer_connection_management(
            user_ids in prop::collection::btree_set(user_id_strategy(), 1..10),
            device_ids in prop::collection::vec(device_id_strategy(), 1..10),
            max_connections in 1usize..5,
        ) {
            let rt = Runtime::new().unwrap();
            rt.block_on(async {
                let balancer = LoadBalancer::new(100, max_connections);
                let mut connection_ids = Vec::new();

                // Add connections for each user
                for (user_id, device_id) in user_ids.iter().zip(device_ids.iter()) {
                    let conn_id = balancer.add_connection(*user_id, device_id.clone()).await;
                    connection_ids.push(conn_id);
                }

                // Verify that each registered user has a selectable connection.
                for (user_id, _) in user_ids.iter().zip(&device_ids) {
                    let best_conn = balancer.get_best_connection(*user_id).await;
                    prop_assert!(best_conn.is_some(), "Should find connection for user");
                }

                // Remove all connections
                for conn_id in connection_ids {
                    let removed = balancer.remove_connection(conn_id).await;
                    prop_assert!(removed, "Should successfully remove connection");
                }

                // Verify connections are gone
                for (user_id, _) in user_ids.iter().zip(&device_ids) {
                    let best_conn = balancer.get_best_connection(*user_id).await;
                    prop_assert!(best_conn.is_none(), "Should not find connection after removal");
                }

                Ok(())
            })?;
        }
    }

    /// Property test for performance monitoring accuracy
    proptest! {
        #[test]
        fn prop_performance_monitoring_accuracy(
            samples in prop::collection::vec((delivery_time_strategy(), success_strategy()), 1..100),
        ) {
            let rt = Runtime::new().unwrap();
            rt.block_on(async {
                let monitor = PerformanceMonitor::new();
                let mut expected_total = 0u64;
                let mut expected_successful = 0u64;
                let mut expected_failed = 0u64;
                let mut expected_sub_100ms = 0u64;

                // Record deliveries
                for (delivery_time, success) in &samples {
                    monitor.record_delivery(*delivery_time, *success).await;
                    expected_total += 1;

                    if *success {
                        expected_successful += 1;
                        if delivery_time.as_millis() <= 100 {
                            expected_sub_100ms += 1;
                        }
                    } else {
                        expected_failed += 1;
                    }
                }

                // Verify metrics accuracy
                let metrics = monitor.get_metrics().await;
                prop_assert_eq!(metrics.total_messages, expected_total);
                prop_assert_eq!(metrics.successful_deliveries, expected_successful);
                prop_assert_eq!(metrics.failed_deliveries, expected_failed);
                prop_assert_eq!(metrics.sub_100ms_deliveries, expected_sub_100ms);

                // Verify average calculation
                let expected_avg = samples.iter()
                    .map(|(duration, _)| duration.as_millis() as f64)
                    .sum::<f64>() / samples.len() as f64;
                prop_assert!((metrics.avg_delivery_time_ms - expected_avg).abs() < 0.1,
                    "Average delivery time should be accurate");

                Ok(())
            })?;
        }
    }

    /// Property test for sub-100ms delivery target achievement
    proptest! {
        #[test]
        fn prop_sub_100ms_delivery_target(
            fast_deliveries in 90usize..100, // 90-99 fast deliveries
            slow_deliveries in 1usize..10,   // 1-9 slow deliveries
        ) {
            let rt = Runtime::new().unwrap();
            rt.block_on(async {
                let monitor = PerformanceMonitor::new();

                // Record fast deliveries (under 100ms)
                for _ in 0..fast_deliveries {
                    monitor.record_delivery(Duration::from_millis(50), true).await;
                }

                // Record slow deliveries (over 100ms)
                for _ in 0..slow_deliveries {
                    monitor.record_delivery(Duration::from_millis(150), true).await;
                }

                let metrics = monitor.get_metrics().await;
                let total_deliveries = fast_deliveries + slow_deliveries;
                let status = monitor.check_performance_targets().await;
                prop_assert_eq!(status.meets_latency_target, fast_deliveries * 100 >= total_deliveries * 95);

                prop_assert_eq!(metrics.sub_100ms_deliveries, fast_deliveries as u64,
                    "Sub-100ms count should match fast deliveries");

                Ok(())
            })?;
        }
    }

    /// Property test for message delivery optimizer functionality
    proptest! {
        #[test]
        fn prop_message_delivery_optimizer(
            messages in prop::collection::vec(message_strategy(), 1..20),
            max_concurrent in 10usize..100,
            max_connections_per_user in 1usize..5,
        ) {
            let rt = Runtime::new().unwrap();
            rt.block_on(async {
                let config = OptimizationConfig {
                    max_concurrent_deliveries: max_concurrent,
                    max_connections_per_user,
                    delivery_timeout_ms: 100,
                    enable_monitoring: true,
                    cleanup_interval_seconds: 60,
                };
                let optimizer = MessageDeliveryOptimizer::new(config);

                // Add connections for message targets
                let mut user_connections = std::collections::HashMap::new();
                for message in &messages {
                    if let MessageTarget::User(user_id) = &message.target {
                        if !user_connections.contains_key(user_id) {
                            let conn_id = optimizer.add_connection(*user_id, Some("test_device".to_string())).await;
                            user_connections.insert(*user_id, conn_id);
                        }
                    }
                }

                // Attempt to deliver all messages
                let mut successful_deliveries = 0;
                for message in &messages {
                    match optimizer.deliver_message_optimized(message, &message.target).await {
                        Ok(_) => successful_deliveries += 1,
                        Err(_) => {
                            // Some failures are expected for unsupported targets
                        }
                    }
                }

                // Verify performance metrics are being tracked
                let metrics = optimizer.get_performance_metrics().await;
                prop_assert_eq!(metrics.total_messages, messages.len() as u64);
                prop_assert_eq!(metrics.successful_deliveries, successful_deliveries);

                // Verify performance status
                let status = optimizer.get_performance_status().await;
                prop_assert!(status.avg_delivery_time_ms >= 0.0, "Average delivery time should be non-negative");
                prop_assert!(status.success_rate >= 0.0 && status.success_rate <= 100.0,
                    "Success rate should be between 0% and 100%");

                Ok(())
            })?;
        }
    }

    /// Property test for concurrent delivery handling
    proptest! {
        #[test]
        fn prop_concurrent_delivery_handling(
            user_count in 5usize..20,
            messages_per_user in 1usize..10,
        ) {
            let rt = Runtime::new().unwrap();
            rt.block_on(async {
                let config = OptimizationConfig {
                    max_concurrent_deliveries: 50,
                    max_connections_per_user: 3,
                    delivery_timeout_ms: 100,
                    enable_monitoring: true,
                    cleanup_interval_seconds: 60,
                };
                let optimizer = MessageDeliveryOptimizer::new(config);

                // Create users and connections
                let mut users = Vec::new();
                for _ in 0..user_count {
                    let user_id = rand::random::<u32>() as i64 + 1;
                    optimizer.add_connection(user_id, Some("test_device".to_string())).await;
                    users.push(user_id);
                }

                // Create messages for each user
                let mut messages = Vec::new();
                for user_id in &users {
                    for i in 0..messages_per_user {
                        let message = Message {
                            id: Uuid::new_v4(),
                            message_type: MessageType::Notification,
                            sender: Some(1),
                            target: MessageTarget::User(*user_id),
                            content: format!("Test message {}", i),
                            timestamp: Utc::now(),
                            required_permissions: vec![],
                        };
                        messages.push(message);
                    }
                }

                // Deliver all messages concurrently
                let optimizer_arc = std::sync::Arc::new(optimizer);
                let mut handles = Vec::new();
                for message in messages {
                    let optimizer_clone = Arc::clone(&optimizer_arc);
                    let handle = tokio::spawn(async move {
                        optimizer_clone.deliver_message_optimized(&message, &message.target).await
                    });
                    handles.push(handle);
                }

                // Wait for all deliveries to complete
                let mut successful_count = 0;
                for handle in handles {
                    // Some failures are expected
                    if let Ok(Ok(_)) = handle.await {
                        successful_count += 1
                    }
                }

                // Verify that concurrent deliveries were handled
                let metrics = optimizer_arc.get_performance_metrics().await;
                prop_assert!(metrics.total_messages > 0, "Should handle concurrent deliveries");
                prop_assert!(successful_count > 0, "Should have some successful deliveries");

                // Verify performance targets
                let status = optimizer_arc.get_performance_status().await;
                if metrics.total_messages > 0 {
                    prop_assert!(status.success_rate > 0.0, "Should have positive success rate");
                }

                Ok(())
            })?;
        }
    }

    /// Property test for connection pool utilization
    proptest! {
        #[test]
        fn prop_connection_pool_utilization(
            user_count in 1usize..10,
            connections_per_user in 1usize..5,
            max_connections_per_user in 1usize..5,
        ) {
            let rt = Runtime::new().unwrap();
            rt.block_on(async {
                let balancer = LoadBalancer::new(100, max_connections_per_user);

                // Add connections for users
                for user_idx in 0..user_count {
                    let user_id = user_idx as i64 + 1;

                    for conn_idx in 0..connections_per_user {
                        let device_id = Some(format!("device_{}_{}", user_idx, conn_idx));
                        balancer.add_connection(user_id, device_id).await;
                    }
                }

                // Check connection statistics
                let (active_connections, pool_utilization) = balancer.get_connection_stats().await;

                prop_assert!(active_connections > 0, "Should have active connections");
                prop_assert!((0.0..=100.0).contains(&pool_utilization),
                    "Pool utilization should be between 0% and 100%");

                // Verify connection limits are respected
                let expected_max_connections = user_count * max_connections_per_user.min(connections_per_user);
                prop_assert!(active_connections <= expected_max_connections as u32,
                    "Should not exceed maximum connections per user");

                Ok(())
            })?;
        }
    }
}

#[cfg(test)]
#[allow(unused_imports)]
mod tests {
    use super::*;
    use crate::routing::models::MessageType;
    use tokio::time::sleep;

    /// Releasing the optimizer also releases the state held by its periodic worker.
    #[tokio::test]
    async fn should_release_monitoring_state_after_drop() {
        let optimizer = MessageDeliveryOptimizer::new(OptimizationConfig::default());
        optimizer.add_connection(42, None).await;
        timeout(Duration::from_secs(1), async {
            while optimizer.get_performance_metrics().await.active_connections != 1 {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("monitoring should publish connection stats while the optimizer is alive");

        let connections = Arc::downgrade(&optimizer.load_balancer);
        let metrics = Arc::downgrade(&optimizer.performance_monitor);
        drop(optimizer);
        timeout(Duration::from_secs(1), async {
            while connections.strong_count() != 0 || metrics.strong_count() != 0 {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("dropping the optimizer should release both monitored resources");
    }

    #[tokio::test]
    async fn test_load_balancer_add_remove_connection() {
        let balancer = LoadBalancer::new(100, 5);

        let user_id = 20001i64;
        let conn_id = balancer
            .add_connection(user_id, Some("device1".to_string()))
            .await;
        assert!(balancer.remove_connection(conn_id).await);
        assert!(!balancer.remove_connection(conn_id).await); // Already removed
    }

    #[tokio::test]
    async fn test_load_balancer_get_best_connection() {
        let balancer = LoadBalancer::new(100, 5);

        let user_id = 20002i64;
        let conn_id = balancer
            .add_connection(user_id, Some("device1".to_string()))
            .await;
        let best_conn = balancer.get_best_connection(user_id).await;

        assert_eq!(best_conn, Some(conn_id));
        assert_eq!(balancer.get_best_connection(29999).await, None); // Non-existent user
    }

    #[tokio::test]
    async fn test_performance_monitor_record_delivery() {
        let monitor = PerformanceMonitor::new();

        monitor
            .record_delivery(Duration::from_millis(50), true)
            .await;
        monitor
            .record_delivery(Duration::from_millis(150), true)
            .await;
        monitor
            .record_delivery(Duration::from_millis(75), false)
            .await;

        let metrics = monitor.get_metrics().await;
        assert_eq!(metrics.total_messages, 3);
        assert_eq!(metrics.successful_deliveries, 2);
        assert_eq!(metrics.failed_deliveries, 1);
        assert_eq!(metrics.sub_100ms_deliveries, 1); // Only successful deliveries under 100ms count
    }

    #[tokio::test]
    async fn test_performance_status_targets() {
        let monitor = PerformanceMonitor::new();

        // Record mostly fast deliveries
        for _ in 0..95 {
            monitor
                .record_delivery(Duration::from_millis(50), true)
                .await;
        }
        for _ in 0..5 {
            monitor
                .record_delivery(Duration::from_millis(150), true)
                .await;
        }

        let status = monitor.check_performance_targets().await;
        assert!(status.meets_latency_target); // 95% under 100ms
        assert!(status.meets_success_target); // 100% success
    }

    #[tokio::test]
    async fn test_message_delivery_optimizer() {
        let config = OptimizationConfig {
            enable_monitoring: false, // Disable for test
            ..Default::default()
        };
        let optimizer = MessageDeliveryOptimizer::new(config);

        // Add a connection
        let user_id = 20003i64;
        let conn_id = optimizer
            .add_connection(user_id, Some("device1".to_string()))
            .await;

        // Create a test message
        let message = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: Some(1),
            target: MessageTarget::User(user_id),
            content: "test message".to_string(),
            timestamp: chrono::Utc::now(),
            required_permissions: vec![],
        };

        let target = MessageTarget::User(user_id);

        // Deliver the message
        let result = optimizer.deliver_message_optimized(&message, &target).await;
        assert!(result.is_ok());

        let delivery_result = result.unwrap();
        assert_eq!(delivery_result.message_id, message.id);
        assert_eq!(delivery_result.connection_id, conn_id);
        assert!(delivery_result.acknowledged);
    }

    #[tokio::test]
    async fn test_connection_cleanup() {
        let balancer = LoadBalancer::new(100, 5);

        // Add connections
        let user1 = 20004i64;
        let user2 = 20005i64;
        let _conn1 = balancer
            .add_connection(user1, Some("device1".to_string()))
            .await;
        let _conn2 = balancer
            .add_connection(user2, Some("device2".to_string()))
            .await;

        let (initial_count, _) = balancer.get_connection_stats().await;
        assert_eq!(initial_count, 2);

        // Wait for connections to become stale (in a real test, we'd mock time)
        // For now, just test the cleanup mechanism
        let removed = balancer.cleanup_stale_connections().await;
        // Connections won't be stale immediately, so removed should be 0
        assert_eq!(removed, 0);
    }
}
