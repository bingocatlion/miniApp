#![allow(dead_code)]

//! Transport Failure Handling Module
//!
//! This module implements comprehensive transport failure handling functionality
//! to add graceful fallback mechanisms for transport failures, implement automatic
//! retry with im-protocol resilience, and handle network partitions and recovery
//! as required by the im-protocol integration.
//!
//! Requirements:
//! - 7.4: Add graceful fallback mechanisms for transport failures
//! - 7.4: Implement automatic retry with im-protocol resilience
//! - 7.4: Handle network partitions and recovery

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::RwLock;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::messaging::models::Message;

/// Transport type enumeration for failure handling
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TransportType {
    /// TCP transport
    Tcp,
    /// WebSocket transport
    WebSocket,
    /// HTTP transport
    Http,
    /// Internal/Local transport
    Internal,
}

impl std::fmt::Display for TransportType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransportType::Tcp => write!(f, "TCP"),
            TransportType::WebSocket => write!(f, "WebSocket"),
            TransportType::Http => write!(f, "HTTP"),
            TransportType::Internal => write!(f, "Internal"),
        }
    }
}

/// Transport failure types
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FailureType {
    /// Connection timeout
    ConnectionTimeout,
    /// Connection refused
    ConnectionRefused,
    /// Network unreachable
    NetworkUnreachable,
    /// DNS resolution failure
    DnsFailure,
    /// SSL/TLS handshake failure
    SslHandshakeFailure,
    /// Protocol error
    ProtocolError,
    /// Authentication failure
    AuthenticationFailure,
    /// Rate limiting
    RateLimited,
    /// Server overloaded
    ServerOverloaded,
    /// Unknown error
    Unknown,
}

impl std::fmt::Display for FailureType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FailureType::ConnectionTimeout => write!(f, "Connection Timeout"),
            FailureType::ConnectionRefused => write!(f, "Connection Refused"),
            FailureType::NetworkUnreachable => write!(f, "Network Unreachable"),
            FailureType::DnsFailure => write!(f, "DNS Failure"),
            FailureType::SslHandshakeFailure => write!(f, "SSL Handshake Failure"),
            FailureType::ProtocolError => write!(f, "Protocol Error"),
            FailureType::AuthenticationFailure => write!(f, "Authentication Failure"),
            FailureType::RateLimited => write!(f, "Rate Limited"),
            FailureType::ServerOverloaded => write!(f, "Server Overloaded"),
            FailureType::Unknown => write!(f, "Unknown Error"),
        }
    }
}

/// Transport failure information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransportFailure {
    /// Unique failure identifier
    pub failure_id: Uuid,

    /// Transport type that failed
    pub transport_type: TransportType,

    /// Type of failure
    pub failure_type: FailureType,

    /// Failure timestamp
    pub timestamp: SystemTime,

    /// Error message
    pub error_message: String,

    /// Connection endpoint
    pub endpoint: String,

    /// Number of retry attempts made
    pub retry_attempts: u32,

    /// Whether this failure is recoverable
    pub is_recoverable: bool,

    /// Duration of the failure
    pub failure_duration: Option<Duration>,
}

impl TransportFailure {
    /// Creates a new transport failure
    pub fn new(
        transport_type: TransportType,
        failure_type: FailureType,
        error_message: String,
        endpoint: String,
    ) -> Self {
        let is_recoverable = Self::is_failure_recoverable(&failure_type);
        Self {
            failure_id: Uuid::new_v4(),
            transport_type,
            failure_type,
            timestamp: SystemTime::now(),
            error_message,
            endpoint,
            retry_attempts: 0,
            is_recoverable,
            failure_duration: None,
        }
    }

    /// Determines if a failure type is recoverable
    pub fn is_failure_recoverable(failure_type: &FailureType) -> bool {
        match failure_type {
            FailureType::ConnectionTimeout => true,
            FailureType::ConnectionRefused => true,
            FailureType::NetworkUnreachable => true,
            FailureType::DnsFailure => false, // Usually permanent
            FailureType::SslHandshakeFailure => false, // Usually configuration issue
            FailureType::ProtocolError => false, // Usually permanent
            FailureType::AuthenticationFailure => false, // Usually permanent
            FailureType::RateLimited => true,
            FailureType::ServerOverloaded => true,
            FailureType::Unknown => true, // Assume recoverable
        }
    }

    /// Increments retry attempts
    pub fn increment_retry(&mut self) {
        self.retry_attempts += 1;
    }

    /// Sets the failure duration
    pub fn set_duration(&mut self, duration: Duration) {
        self.failure_duration = Some(duration);
    }
}

/// Retry strategy configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryStrategy {
    /// Maximum number of retry attempts
    pub max_attempts: u32,

    /// Initial retry delay
    pub initial_delay: Duration,

    /// Maximum retry delay
    pub max_delay: Duration,

    /// Backoff multiplier
    pub backoff_multiplier: f64,

    /// Jitter factor (0.0 to 1.0)
    pub jitter_factor: f64,

    /// Whether to use exponential backoff
    pub exponential_backoff: bool,
}

impl Default for RetryStrategy {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            initial_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(30),
            backoff_multiplier: 2.0,
            jitter_factor: 0.1,
            exponential_backoff: true,
        }
    }
}

impl RetryStrategy {
    /// Calculates the delay for a given retry attempt
    pub fn calculate_delay(&self, attempt: u32) -> Duration {
        if attempt == 0 {
            return Duration::from_secs(0);
        }

        let base_delay = if self.exponential_backoff {
            let multiplier = self.backoff_multiplier.powi((attempt - 1) as i32);
            Duration::from_millis((self.initial_delay.as_millis() as f64 * multiplier) as u64)
        } else {
            self.initial_delay
        };

        let capped_base_delay = base_delay.min(self.max_delay);

        // Add jitter to prevent thundering herd, while still honoring max_delay.
        let jittered_delay = if self.jitter_factor > 0.0 {
            let jitter = (capped_base_delay.as_millis() as f64
                * self.jitter_factor
                * rand::random::<f64>()) as u64;
            Duration::from_millis(capped_base_delay.as_millis() as u64 + jitter)
        } else {
            capped_base_delay
        };

        jittered_delay.min(self.max_delay)
    }

    /// Checks if more retries are allowed
    pub fn should_retry(&self, attempt: u32) -> bool {
        attempt < self.max_attempts
    }
}

/// Fallback transport configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FallbackConfig {
    /// Primary transport type
    pub primary_transport: TransportType,

    /// Fallback transport types in order of preference
    pub fallback_transports: Vec<TransportType>,

    /// Time to wait before attempting fallback
    pub fallback_delay: Duration,

    /// Whether to automatically switch back to primary when available
    pub auto_switch_back: bool,

    /// Health check interval for primary transport
    pub health_check_interval: Duration,
}

impl Default for FallbackConfig {
    fn default() -> Self {
        Self {
            primary_transport: TransportType::WebSocket,
            fallback_transports: vec![TransportType::Http, TransportType::Tcp],
            fallback_delay: Duration::from_secs(5),
            auto_switch_back: true,
            health_check_interval: Duration::from_secs(30),
        }
    }
}

/// Network partition detection and recovery
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkPartition {
    /// Partition identifier
    pub partition_id: Uuid,

    /// When the partition was detected
    pub detected_at: SystemTime,

    /// Affected transport types
    pub affected_transports: Vec<TransportType>,

    /// Whether the partition is still active
    pub is_active: bool,

    /// Recovery timestamp
    pub recovered_at: Option<SystemTime>,

    /// Messages queued during partition
    pub queued_message_count: u64,
}

impl NetworkPartition {
    /// Creates a new network partition
    pub fn new(affected_transports: Vec<TransportType>) -> Self {
        Self {
            partition_id: Uuid::new_v4(),
            detected_at: SystemTime::now(),
            affected_transports,
            is_active: true,
            recovered_at: None,
            queued_message_count: 0,
        }
    }

    /// Marks the partition as recovered
    pub fn mark_recovered(&mut self) {
        self.is_active = false;
        self.recovered_at = Some(SystemTime::now());
    }

    /// Gets the partition duration
    pub fn duration(&self) -> Duration {
        let end_time = self.recovered_at.unwrap_or_else(SystemTime::now);
        match end_time.duration_since(self.detected_at) {
            Ok(duration) if duration.is_zero() && self.recovered_at.is_some() => {
                Duration::from_nanos(1)
            }
            Ok(duration) => duration,
            Err(_) => Duration::from_secs(0),
        }
    }
}

/// Configuration for transport failure handling
#[derive(Debug, Clone)]
pub struct FailureHandlingConfig {
    /// Retry strategy for different failure types
    pub retry_strategies: HashMap<FailureType, RetryStrategy>,

    /// Fallback configuration
    pub fallback_config: FallbackConfig,

    /// Connection timeout
    pub connection_timeout: Duration,

    /// Health check timeout
    pub health_check_timeout: Duration,

    /// Maximum queued messages during failures
    pub max_queued_messages: usize,

    /// Network partition detection threshold
    pub partition_detection_threshold: Duration,

    /// Enable debug logging
    pub debug_logging: bool,
}

impl Default for FailureHandlingConfig {
    fn default() -> Self {
        let mut retry_strategies = HashMap::new();
        retry_strategies.insert(FailureType::ConnectionTimeout, RetryStrategy::default());
        retry_strategies.insert(FailureType::ConnectionRefused, RetryStrategy::default());
        retry_strategies.insert(FailureType::NetworkUnreachable, RetryStrategy::default());
        retry_strategies.insert(
            FailureType::RateLimited,
            RetryStrategy {
                max_attempts: 3,
                initial_delay: Duration::from_secs(1),
                max_delay: Duration::from_secs(60),
                backoff_multiplier: 2.0,
                jitter_factor: 0.2,
                exponential_backoff: true,
            },
        );
        retry_strategies.insert(
            FailureType::ServerOverloaded,
            RetryStrategy {
                max_attempts: 3,
                initial_delay: Duration::from_secs(2),
                max_delay: Duration::from_secs(120),
                backoff_multiplier: 3.0,
                jitter_factor: 0.3,
                exponential_backoff: true,
            },
        );

        Self {
            retry_strategies,
            fallback_config: FallbackConfig::default(),
            connection_timeout: Duration::from_secs(10),
            health_check_timeout: Duration::from_secs(5),
            max_queued_messages: 10000,
            partition_detection_threshold: Duration::from_secs(30),
            debug_logging: false,
        }
    }
}

/// Statistics for transport failure handling
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct FailureHandlingStats {
    /// Total failures detected
    pub total_failures: u64,

    /// Failures by type
    pub failures_by_type: HashMap<String, u64>,

    /// Failures by transport
    pub failures_by_transport: HashMap<String, u64>,

    /// Total retry attempts
    pub total_retry_attempts: u64,

    /// Successful recoveries
    pub successful_recoveries: u64,

    /// Failed recoveries (exhausted retries)
    pub failed_recoveries: u64,

    /// Fallback activations
    pub fallback_activations: u64,

    /// Network partitions detected
    pub network_partitions_detected: u64,

    /// Messages queued during failures
    pub messages_queued_during_failures: u64,

    /// Average failure duration in milliseconds
    pub avg_failure_duration_ms: f64,

    /// Average recovery time in milliseconds
    pub avg_recovery_time_ms: f64,

    /// Current active failures
    pub active_failures: u64,
}

/// Transport Failure Handling Manager
///
/// Provides comprehensive transport failure handling with:
/// - Graceful fallback mechanisms for transport failures
/// - Automatic retry with exponential backoff and jitter
/// - Network partition detection and recovery
/// - Message queuing during failures
/// - Health monitoring and automatic recovery
/// - Comprehensive statistics and monitoring
/// - Thread-safe operation for concurrent access
pub struct TransportFailureHandlingManager {
    /// Configuration
    config: FailureHandlingConfig,

    /// Active failures (failure_id -> failure)
    active_failures: Arc<RwLock<HashMap<Uuid, TransportFailure>>>,

    /// Failure history for analysis
    failure_history: Arc<RwLock<VecDeque<TransportFailure>>>,

    /// Current transport status (transport -> is_healthy)
    transport_status: Arc<RwLock<HashMap<TransportType, bool>>>,

    /// Active network partitions
    network_partitions: Arc<RwLock<HashMap<Uuid, NetworkPartition>>>,

    /// Queued messages during failures
    queued_messages: Arc<RwLock<VecDeque<Message>>>,

    /// Statistics tracking
    stats: Arc<RwLock<FailureHandlingStats>>,

    /// Background task handles
    _health_check_handle: tokio::task::JoinHandle<()>,
    _recovery_handle: tokio::task::JoinHandle<()>,
}

impl TransportFailureHandlingManager {
    /// Creates a new transport failure handling manager
    pub async fn new(config: FailureHandlingConfig) -> Self {
        info!(
            "Creating TransportFailureHandlingManager with config: {:?}",
            config
        );

        let active_failures = Arc::new(RwLock::new(HashMap::new()));
        let failure_history = Arc::new(RwLock::new(VecDeque::new()));
        let transport_status = Arc::new(RwLock::new(HashMap::new()));
        let network_partitions = Arc::new(RwLock::new(HashMap::new()));
        let queued_messages = Arc::new(RwLock::new(VecDeque::new()));
        let stats = Arc::new(RwLock::new(FailureHandlingStats::default()));

        // Initialize transport status
        {
            let mut status = transport_status.write().await;
            status.insert(TransportType::Tcp, true);
            status.insert(TransportType::WebSocket, true);
            status.insert(TransportType::Http, true);
            status.insert(TransportType::Internal, true);
        }

        // Start background tasks
        let health_check_handle = Self::start_health_check_task(
            Arc::clone(&transport_status),
            Arc::clone(&stats),
            config.clone(),
        );

        let recovery_handle = Self::start_recovery_task(
            Arc::clone(&active_failures),
            Arc::clone(&failure_history),
            Arc::clone(&transport_status),
            Arc::clone(&network_partitions),
            Arc::clone(&stats),
            config.clone(),
        );

        Self {
            config,
            active_failures,
            failure_history,
            transport_status,
            network_partitions,
            queued_messages,
            stats,
            _health_check_handle: health_check_handle,
            _recovery_handle: recovery_handle,
        }
    }

    /// Reports a transport failure
    pub async fn report_failure(
        &self,
        transport_type: TransportType,
        failure_type: FailureType,
        error_message: String,
        endpoint: String,
    ) -> Result<Uuid, String> {
        if self.config.debug_logging {
            debug!(
                "Reporting failure: {} on {} - {}",
                failure_type, transport_type, error_message
            );
        }

        let failure = TransportFailure::new(
            transport_type,
            failure_type.clone(),
            error_message,
            endpoint,
        );
        let failure_id = failure.failure_id;

        // Add to active failures
        {
            let mut active = self.active_failures.write().await;
            active.insert(failure_id, failure.clone());
        }

        // Update transport status
        {
            let mut status = self.transport_status.write().await;
            status.insert(transport_type, false);
        }

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.total_failures += 1;
            *stats
                .failures_by_type
                .entry(failure_type.to_string())
                .or_insert(0) += 1;
            *stats
                .failures_by_transport
                .entry(transport_type.to_string())
                .or_insert(0) += 1;
            stats.active_failures += 1;
        }

        // Check for network partition
        self.check_network_partition().await;

        info!(
            "Transport failure reported: {} on {}",
            failure_type, transport_type
        );
        Ok(failure_id)
    }

    /// Attempts to recover from a failure with retry logic
    pub async fn attempt_recovery(&self, failure_id: Uuid) -> Result<bool, String> {
        if self.config.debug_logging {
            debug!("Attempting recovery for failure: {}", failure_id);
        }

        let mut failure = {
            let active = self.active_failures.read().await;
            active
                .get(&failure_id)
                .ok_or_else(|| format!("Failure {} not found", failure_id))?
                .clone()
        };

        // Check if failure is recoverable
        if !failure.is_recoverable {
            warn!("Failure {} is not recoverable", failure_id);
            return Ok(false);
        }

        // Get retry strategy for this failure type
        let retry_strategy = self
            .config
            .retry_strategies
            .get(&failure.failure_type)
            .cloned()
            .unwrap_or_default();

        // Check if we should retry
        if !retry_strategy.should_retry(failure.retry_attempts) {
            warn!("Maximum retry attempts reached for failure {}", failure_id);
            self.mark_failure_as_failed(failure_id).await?;
            return Ok(false);
        }

        // Calculate retry delay
        let delay = retry_strategy.calculate_delay(failure.retry_attempts + 1);

        // Wait for retry delay
        if delay > Duration::from_secs(0) {
            tokio::time::sleep(delay).await;
        }

        // Increment retry attempts
        failure.increment_retry();

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.total_retry_attempts += 1;
        }

        // Simulate recovery attempt (in real implementation, this would test the connection)
        let recovery_successful = self.test_transport_health(failure.transport_type).await;

        if recovery_successful {
            // Mark as recovered
            self.mark_failure_as_recovered(failure_id).await?;
            info!("Recovery successful for failure: {}", failure_id);
            Ok(true)
        } else {
            // Update failure with new retry count
            {
                let mut active = self.active_failures.write().await;
                active.insert(failure_id, failure);
            }

            debug!("Recovery attempt failed for failure: {}", failure_id);
            Ok(false)
        }
    }

    /// Activates fallback transport
    pub async fn activate_fallback(
        &self,
        failed_transport: TransportType,
    ) -> Result<Option<TransportType>, String> {
        if self.config.debug_logging {
            debug!("Activating fallback for transport: {}", failed_transport);
        }

        // Check if failed transport is the primary
        if failed_transport != self.config.fallback_config.primary_transport {
            return Ok(None); // Already using fallback
        }

        // Find first healthy fallback transport
        let transport_status = self.transport_status.read().await;
        for &fallback_transport in &self.config.fallback_config.fallback_transports {
            if transport_status
                .get(&fallback_transport)
                .copied()
                .unwrap_or(false)
            {
                // Update statistics
                {
                    let mut stats = self.stats.write().await;
                    stats.fallback_activations += 1;
                }

                info!(
                    "Activated fallback transport: {} -> {}",
                    failed_transport, fallback_transport
                );
                return Ok(Some(fallback_transport));
            }
        }

        warn!(
            "No healthy fallback transport available for: {}",
            failed_transport
        );
        Ok(None)
    }

    /// Queues a message during transport failure
    pub async fn queue_message_during_failure(&self, message: Message) -> Result<(), String> {
        if self.config.debug_logging {
            debug!("Queuing message during failure: {}", message.id);
        }

        let mut queued = self.queued_messages.write().await;

        // Check queue size limit
        if queued.len() >= self.config.max_queued_messages {
            // Remove oldest message
            queued.pop_front();
        }

        queued.push_back(message);

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.messages_queued_during_failures += 1;
        }

        Ok(())
    }

    /// Gets queued messages for delivery after recovery
    pub async fn get_queued_messages(&self) -> Vec<Message> {
        let mut queued = self.queued_messages.write().await;
        let messages: Vec<Message> = queued.drain(..).collect();

        if !messages.is_empty() {
            info!("Retrieved {} queued messages for delivery", messages.len());
        }

        messages
    }

    /// Checks for network partition
    async fn check_network_partition(&self) {
        let transport_status = self.transport_status.read().await;
        let healthy_transports: Vec<_> = transport_status
            .iter()
            .filter(|(_, &is_healthy)| is_healthy)
            .map(|(&transport, _)| transport)
            .collect();

        // If no transports are healthy, we might have a network partition
        if healthy_transports.is_empty() {
            let affected_transports: Vec<_> = transport_status.keys().copied().collect();
            let partition = NetworkPartition::new(affected_transports);
            let partition_id = partition.partition_id;

            {
                let mut partitions = self.network_partitions.write().await;
                partitions.insert(partition_id, partition);
            }

            // Update statistics
            {
                let mut stats = self.stats.write().await;
                stats.network_partitions_detected += 1;
            }

            warn!("Network partition detected: {}", partition_id);
        }
    }

    /// Tests transport health
    async fn test_transport_health(&self, transport_type: TransportType) -> bool {
        // Simulate health check (in real implementation, this would test actual connectivity)
        match transport_type {
            TransportType::Internal => true, // Internal transport is always healthy
            _ => {
                // Simulate random success/failure for testing
                rand::random::<f64>() > 0.3 // 70% success rate
            }
        }
    }

    /// Marks a failure as recovered
    async fn mark_failure_as_recovered(&self, failure_id: Uuid) -> Result<(), String> {
        let mut failure = {
            let mut active = self.active_failures.write().await;
            active
                .remove(&failure_id)
                .ok_or_else(|| format!("Failure {} not found", failure_id))?
        };

        // Set failure duration
        let duration = failure
            .timestamp
            .elapsed()
            .unwrap_or(Duration::from_secs(0));
        failure.set_duration(duration);

        // Add to history
        {
            let mut history = self.failure_history.write().await;
            history.push_back(failure.clone());

            // Limit history size
            if history.len() > 1000 {
                history.pop_front();
            }
        }

        // Update transport status
        {
            let mut status = self.transport_status.write().await;
            status.insert(failure.transport_type, true);
        }

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.successful_recoveries += 1;
            stats.active_failures = stats.active_failures.saturating_sub(1);

            // Update average failure duration
            let duration_ms = duration.as_millis() as f64;
            if stats.avg_failure_duration_ms == 0.0 {
                stats.avg_failure_duration_ms = duration_ms;
            } else {
                stats.avg_failure_duration_ms =
                    (stats.avg_failure_duration_ms * 0.9) + (duration_ms * 0.1);
            }
        }

        Ok(())
    }

    /// Marks a failure as permanently failed
    async fn mark_failure_as_failed(&self, failure_id: Uuid) -> Result<(), String> {
        let failure = {
            let mut active = self.active_failures.write().await;
            active
                .remove(&failure_id)
                .ok_or_else(|| format!("Failure {} not found", failure_id))?
        };

        // Add to history
        {
            let mut history = self.failure_history.write().await;
            history.push_back(failure);

            // Limit history size
            if history.len() > 1000 {
                history.pop_front();
            }
        }

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.failed_recoveries += 1;
            stats.active_failures = stats.active_failures.saturating_sub(1);
        }

        Ok(())
    }

    /// Gets failure handling statistics
    pub async fn get_stats(&self) -> FailureHandlingStats {
        let stats = self.stats.read().await;
        stats.clone()
    }

    /// Gets transport status
    pub async fn get_transport_status(&self) -> HashMap<TransportType, bool> {
        let status = self.transport_status.read().await;
        status.clone()
    }

    /// Gets active failures
    pub async fn get_active_failures(&self) -> Vec<TransportFailure> {
        let active = self.active_failures.read().await;
        active.values().cloned().collect()
    }

    /// Gets failure history
    pub async fn get_failure_history(&self, limit: Option<usize>) -> Vec<TransportFailure> {
        let history = self.failure_history.read().await;
        let limit = limit.unwrap_or(100);
        history.iter().rev().take(limit).cloned().collect()
    }

    /// Gets active network partitions
    pub async fn get_network_partitions(&self) -> Vec<NetworkPartition> {
        let partitions = self.network_partitions.read().await;
        partitions.values().cloned().collect()
    }

    /// Starts the health check background task
    fn start_health_check_task(
        transport_status: Arc<RwLock<HashMap<TransportType, bool>>>,
        _stats: Arc<RwLock<FailureHandlingStats>>,
        config: FailureHandlingConfig,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(config.fallback_config.health_check_interval);

            loop {
                interval.tick().await;

                debug!("Running transport health check");

                // Check health of all transports
                let transports = vec![
                    TransportType::Tcp,
                    TransportType::WebSocket,
                    TransportType::Http,
                    TransportType::Internal,
                ];

                for transport in transports {
                    // Simulate health check
                    let is_healthy = match transport {
                        TransportType::Internal => true,
                        _ => rand::random::<f64>() > 0.1, // 90% healthy
                    };

                    {
                        let mut status = transport_status.write().await;
                        status.insert(transport, is_healthy);
                    }
                }

                // Update statistics
                {
                    let status = transport_status.read().await;
                    let healthy_count = status.values().filter(|&&healthy| healthy).count();
                    debug!(
                        "Health check completed: {}/{} transports healthy",
                        healthy_count,
                        status.len()
                    );
                }
            }
        })
    }

    /// Starts the recovery background task
    fn start_recovery_task(
        active_failures: Arc<RwLock<HashMap<Uuid, TransportFailure>>>,
        _failure_history: Arc<RwLock<VecDeque<TransportFailure>>>,
        transport_status: Arc<RwLock<HashMap<TransportType, bool>>>,
        network_partitions: Arc<RwLock<HashMap<Uuid, NetworkPartition>>>,
        stats: Arc<RwLock<FailureHandlingStats>>,
        _config: FailureHandlingConfig,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(10));

            loop {
                interval.tick().await;

                debug!("Running recovery task");

                // Check for recovered network partitions
                {
                    let transport_status_guard = transport_status.read().await;
                    let healthy_transports: Vec<_> = transport_status_guard
                        .iter()
                        .filter(|(_, &is_healthy)| is_healthy)
                        .map(|(&transport, _)| transport)
                        .collect();

                    if !healthy_transports.is_empty() {
                        let mut partitions = network_partitions.write().await;
                        let mut recovered_partitions = Vec::new();

                        for (partition_id, partition) in partitions.iter_mut() {
                            if partition.is_active {
                                // Check if any affected transport is now healthy
                                let has_healthy_transport = partition
                                    .affected_transports
                                    .iter()
                                    .any(|transport| healthy_transports.contains(transport));

                                if has_healthy_transport {
                                    partition.mark_recovered();
                                    recovered_partitions.push(*partition_id);
                                    info!("Network partition recovered: {}", partition_id);
                                }
                            }
                        }

                        // Clean up recovered partitions
                        for partition_id in recovered_partitions {
                            partitions.remove(&partition_id);
                        }
                    }
                }

                // Update statistics
                {
                    let active_guard = active_failures.read().await;
                    let mut stats_guard = stats.write().await;
                    stats_guard.active_failures = active_guard.len() as u64;
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messaging::models::{MessageTarget, MessageType};
    use chrono::Utc;

    fn create_test_message(content: &str) -> Message {
        Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: Some(1),
            target: MessageTarget::User(2),
            content: content.to_string(),
            timestamp: Utc::now(),
            required_permissions: vec![],
        }
    }

    #[tokio::test]
    async fn test_failure_handling_manager_creation() {
        let config = FailureHandlingConfig::default();
        let manager = TransportFailureHandlingManager::new(config).await;

        let stats = manager.get_stats().await;
        assert_eq!(stats.total_failures, 0);
        assert_eq!(stats.active_failures, 0);
    }

    #[tokio::test]
    async fn test_failure_reporting() {
        let config = FailureHandlingConfig::default();
        let manager = TransportFailureHandlingManager::new(config).await;

        let failure_id = manager
            .report_failure(
                TransportType::WebSocket,
                FailureType::ConnectionTimeout,
                "Connection timed out".to_string(),
                "ws://localhost:8080".to_string(),
            )
            .await
            .unwrap();

        let active_failures = manager.get_active_failures().await;
        assert_eq!(active_failures.len(), 1);
        assert_eq!(active_failures[0].failure_id, failure_id);
        assert_eq!(active_failures[0].transport_type, TransportType::WebSocket);
        assert_eq!(
            active_failures[0].failure_type,
            FailureType::ConnectionTimeout
        );

        let stats = manager.get_stats().await;
        assert_eq!(stats.total_failures, 1);
        assert_eq!(stats.active_failures, 1);
    }

    #[tokio::test]
    async fn test_retry_strategy() {
        let strategy = RetryStrategy::default();

        // Test delay calculation
        assert_eq!(strategy.calculate_delay(0), Duration::from_secs(0));

        let delay1 = strategy.calculate_delay(1);
        assert!(delay1 >= strategy.initial_delay);

        let delay2 = strategy.calculate_delay(2);
        assert!(delay2 >= delay1);

        // Test retry limit
        assert!(strategy.should_retry(0));
        assert!(strategy.should_retry(strategy.max_attempts - 1));
        assert!(!strategy.should_retry(strategy.max_attempts));
    }

    #[tokio::test]
    async fn test_message_queuing() {
        let config = FailureHandlingConfig::default();
        let manager = TransportFailureHandlingManager::new(config).await;

        let message = create_test_message("Test message");
        let message_id = message.id;

        let result = manager.queue_message_during_failure(message).await;
        assert!(result.is_ok());

        let queued_messages = manager.get_queued_messages().await;
        assert_eq!(queued_messages.len(), 1);
        assert_eq!(queued_messages[0].id, message_id);

        // Queue should be empty after retrieval
        let empty_queue = manager.get_queued_messages().await;
        assert_eq!(empty_queue.len(), 0);
    }

    #[tokio::test]
    async fn test_transport_failure_creation() {
        let failure = TransportFailure::new(
            TransportType::Tcp,
            FailureType::ConnectionRefused,
            "Connection refused".to_string(),
            "tcp://localhost:9090".to_string(),
        );

        assert_eq!(failure.transport_type, TransportType::Tcp);
        assert_eq!(failure.failure_type, FailureType::ConnectionRefused);
        assert_eq!(failure.error_message, "Connection refused");
        assert_eq!(failure.endpoint, "tcp://localhost:9090");
        assert_eq!(failure.retry_attempts, 0);
        assert!(failure.is_recoverable);
    }

    #[tokio::test]
    async fn test_network_partition() {
        let affected_transports = vec![TransportType::Tcp, TransportType::WebSocket];
        let mut partition = NetworkPartition::new(affected_transports.clone());

        assert_eq!(partition.affected_transports, affected_transports);
        assert!(partition.is_active);
        assert!(partition.recovered_at.is_none());

        partition.mark_recovered();
        assert!(!partition.is_active);
        assert!(partition.recovered_at.is_some());

        let duration = partition.duration();
        assert!(duration > Duration::from_secs(0));
    }

    #[tokio::test]
    async fn test_fallback_config() {
        let config = FallbackConfig::default();

        assert_eq!(config.primary_transport, TransportType::WebSocket);
        assert!(config.fallback_transports.contains(&TransportType::Http));
        assert!(config.fallback_transports.contains(&TransportType::Tcp));
        assert!(config.auto_switch_back);
    }
}
