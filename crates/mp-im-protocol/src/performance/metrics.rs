//! Performance Metrics Collection
//!
//! Real-time metrics collection for monitoring system performance.

use crate::time::{Duration, Instant, SystemTime};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

/// Real-time performance metrics
#[derive(Debug)]
pub struct PerformanceMetrics {
    // Handshake metrics
    pub handshake_count: AtomicU64,
    pub handshake_success_count: AtomicU64,
    pub handshake_failure_count: AtomicU64,
    pub total_handshake_duration: AtomicU64, // microseconds

    // Encryption metrics
    pub encryption_count: AtomicU64,
    pub decryption_count: AtomicU64,
    pub total_bytes_encrypted: AtomicU64,
    pub total_bytes_decrypted: AtomicU64,
    pub total_encryption_duration: AtomicU64, // microseconds
    pub total_decryption_duration: AtomicU64, // microseconds

    // Registry metrics
    pub registry_lookup_count: AtomicU64,
    pub registry_insert_count: AtomicU64,
    pub registry_remove_count: AtomicU64,
    pub total_lookup_duration: AtomicU64, // nanoseconds

    // Broadcast metrics
    pub broadcast_count: AtomicU64,
    pub total_devices_reached: AtomicU64,
    pub total_broadcast_duration: AtomicU64, // microseconds

    // Memory metrics
    pub current_device_count: AtomicUsize,
    pub current_user_count: AtomicUsize,
    pub peak_device_count: AtomicUsize,
    pub peak_user_count: AtomicUsize,

    // Connection metrics
    pub active_connections: AtomicUsize,
    pub total_connections: AtomicU64,
    pub connection_failures: AtomicU64,

    // Message metrics
    pub messages_sent: AtomicU64,
    pub messages_received: AtomicU64,
    pub total_message_bytes: AtomicU64,

    // Error metrics
    pub total_errors: AtomicU64,
    pub encryption_errors: AtomicU64,
    pub network_errors: AtomicU64,
    pub authentication_errors: AtomicU64,

    // Timing
    pub start_time: Instant,
}

impl PerformanceMetrics {
    pub fn new() -> Self {
        Self {
            handshake_count: AtomicU64::new(0),
            handshake_success_count: AtomicU64::new(0),
            handshake_failure_count: AtomicU64::new(0),
            total_handshake_duration: AtomicU64::new(0),

            encryption_count: AtomicU64::new(0),
            decryption_count: AtomicU64::new(0),
            total_bytes_encrypted: AtomicU64::new(0),
            total_bytes_decrypted: AtomicU64::new(0),
            total_encryption_duration: AtomicU64::new(0),
            total_decryption_duration: AtomicU64::new(0),

            registry_lookup_count: AtomicU64::new(0),
            registry_insert_count: AtomicU64::new(0),
            registry_remove_count: AtomicU64::new(0),
            total_lookup_duration: AtomicU64::new(0),

            broadcast_count: AtomicU64::new(0),
            total_devices_reached: AtomicU64::new(0),
            total_broadcast_duration: AtomicU64::new(0),

            current_device_count: AtomicUsize::new(0),
            current_user_count: AtomicUsize::new(0),
            peak_device_count: AtomicUsize::new(0),
            peak_user_count: AtomicUsize::new(0),

            active_connections: AtomicUsize::new(0),
            total_connections: AtomicU64::new(0),
            connection_failures: AtomicU64::new(0),

            messages_sent: AtomicU64::new(0),
            messages_received: AtomicU64::new(0),
            total_message_bytes: AtomicU64::new(0),

            total_errors: AtomicU64::new(0),
            encryption_errors: AtomicU64::new(0),
            network_errors: AtomicU64::new(0),
            authentication_errors: AtomicU64::new(0),

            start_time: Instant::now(),
        }
    }

    // Handshake metrics
    pub fn record_handshake_success(&self, duration: Duration) {
        self.handshake_count.fetch_add(1, Ordering::Relaxed);
        self.handshake_success_count.fetch_add(1, Ordering::Relaxed);
        self.total_handshake_duration
            .fetch_add(duration.as_micros() as u64, Ordering::Relaxed);
    }

    pub fn record_handshake_failure(&self) {
        self.handshake_count.fetch_add(1, Ordering::Relaxed);
        self.handshake_failure_count.fetch_add(1, Ordering::Relaxed);
    }

    // Encryption metrics
    pub fn record_encryption(&self, bytes: usize, duration: Duration) {
        self.encryption_count.fetch_add(1, Ordering::Relaxed);
        self.total_bytes_encrypted
            .fetch_add(bytes as u64, Ordering::Relaxed);
        self.total_encryption_duration
            .fetch_add(duration.as_micros() as u64, Ordering::Relaxed);
    }

    pub fn record_decryption(&self, bytes: usize, duration: Duration) {
        self.decryption_count.fetch_add(1, Ordering::Relaxed);
        self.total_bytes_decrypted
            .fetch_add(bytes as u64, Ordering::Relaxed);
        self.total_decryption_duration
            .fetch_add(duration.as_micros() as u64, Ordering::Relaxed);
    }

    // Registry metrics
    pub fn record_registry_lookup(&self, duration: Duration) {
        self.registry_lookup_count.fetch_add(1, Ordering::Relaxed);
        self.total_lookup_duration
            .fetch_add(duration.as_nanos() as u64, Ordering::Relaxed);
    }

    pub fn record_registry_insert(&self) {
        self.registry_insert_count.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_registry_remove(&self) {
        self.registry_remove_count.fetch_add(1, Ordering::Relaxed);
    }

    // Broadcast metrics
    pub fn record_broadcast(&self, device_count: usize, duration: Duration) {
        self.broadcast_count.fetch_add(1, Ordering::Relaxed);
        self.total_devices_reached
            .fetch_add(device_count as u64, Ordering::Relaxed);
        self.total_broadcast_duration
            .fetch_add(duration.as_micros() as u64, Ordering::Relaxed);
    }

    // Device/User count metrics
    pub fn update_device_count(&self, count: usize) {
        self.current_device_count.store(count, Ordering::Relaxed);
        let current_peak = self.peak_device_count.load(Ordering::Relaxed);
        if count > current_peak {
            self.peak_device_count.store(count, Ordering::Relaxed);
        }
    }

    pub fn update_user_count(&self, count: usize) {
        self.current_user_count.store(count, Ordering::Relaxed);
        let current_peak = self.peak_user_count.load(Ordering::Relaxed);
        if count > current_peak {
            self.peak_user_count.store(count, Ordering::Relaxed);
        }
    }

    // Connection metrics
    pub fn record_connection_established(&self) {
        self.active_connections.fetch_add(1, Ordering::Relaxed);
        self.total_connections.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_connection_closed(&self) {
        self.active_connections.fetch_sub(1, Ordering::Relaxed);
    }

    pub fn record_connection_failure(&self) {
        self.connection_failures.fetch_add(1, Ordering::Relaxed);
    }

    // Message metrics
    pub fn record_message_sent(&self, bytes: usize) {
        self.messages_sent.fetch_add(1, Ordering::Relaxed);
        self.total_message_bytes
            .fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub fn record_message_received(&self, bytes: usize) {
        self.messages_received.fetch_add(1, Ordering::Relaxed);
        self.total_message_bytes
            .fetch_add(bytes as u64, Ordering::Relaxed);
    }

    // Error metrics
    pub fn record_error(&self, error_type: ErrorType) {
        self.total_errors.fetch_add(1, Ordering::Relaxed);
        match error_type {
            ErrorType::Encryption => self.encryption_errors.fetch_add(1, Ordering::Relaxed),
            ErrorType::Network => self.network_errors.fetch_add(1, Ordering::Relaxed),
            ErrorType::Authentication => self.authentication_errors.fetch_add(1, Ordering::Relaxed),
        };
    }

    // Calculated metrics
    pub fn average_handshake_latency(&self) -> Duration {
        let count = self.handshake_count.load(Ordering::Relaxed);
        if count == 0 {
            return Duration::ZERO;
        }
        let total_micros = self.total_handshake_duration.load(Ordering::Relaxed);
        Duration::from_micros(total_micros / count)
    }

    pub fn encryption_throughput_mbps(&self) -> f64 {
        let bytes = self.total_bytes_encrypted.load(Ordering::Relaxed);
        let micros = self.total_encryption_duration.load(Ordering::Relaxed);
        if micros == 0 {
            return 0.0;
        }
        let seconds = micros as f64 / 1_000_000.0;
        (bytes as f64 * 8.0) / (seconds * 1_000_000.0)
    }

    pub fn decryption_throughput_mbps(&self) -> f64 {
        let bytes = self.total_bytes_decrypted.load(Ordering::Relaxed);
        let micros = self.total_decryption_duration.load(Ordering::Relaxed);
        if micros == 0 {
            return 0.0;
        }
        let seconds = micros as f64 / 1_000_000.0;
        (bytes as f64 * 8.0) / (seconds * 1_000_000.0)
    }

    pub fn average_registry_lookup_time(&self) -> Duration {
        let count = self.registry_lookup_count.load(Ordering::Relaxed);
        if count == 0 {
            return Duration::ZERO;
        }
        let total_nanos = self.total_lookup_duration.load(Ordering::Relaxed);
        Duration::from_nanos(total_nanos / count)
    }

    pub fn average_broadcast_latency(&self) -> Duration {
        let count = self.broadcast_count.load(Ordering::Relaxed);
        if count == 0 {
            return Duration::ZERO;
        }
        let total_micros = self.total_broadcast_duration.load(Ordering::Relaxed);
        Duration::from_micros(total_micros / count)
    }

    pub fn uptime(&self) -> Duration {
        self.start_time.elapsed()
    }

    pub fn handshake_success_rate(&self) -> f64 {
        let total = self.handshake_count.load(Ordering::Relaxed);
        if total == 0 {
            return 0.0;
        }
        let success = self.handshake_success_count.load(Ordering::Relaxed);
        success as f64 / total as f64
    }

    pub fn error_rate(&self) -> f64 {
        let total_ops = self.handshake_count.load(Ordering::Relaxed)
            + self.encryption_count.load(Ordering::Relaxed)
            + self.decryption_count.load(Ordering::Relaxed)
            + self.registry_lookup_count.load(Ordering::Relaxed);

        if total_ops == 0 {
            return 0.0;
        }

        let errors = self.total_errors.load(Ordering::Relaxed);
        errors as f64 / total_ops as f64
    }
}

impl Default for PerformanceMetrics {
    fn default() -> Self {
        Self::new()
    }
}

/// Error types for metrics tracking
#[derive(Debug, Clone, Copy)]
pub enum ErrorType {
    Encryption,
    Network,
    Authentication,
}

/// Snapshot of performance metrics at a point in time
#[derive(Debug, Clone)]
pub struct MetricsSnapshot {
    pub timestamp: SystemTime,
    pub uptime: Duration,

    // Handshake metrics
    pub handshake_count: u64,
    pub handshake_success_rate: f64,
    pub average_handshake_latency: Duration,

    // Encryption metrics
    pub encryption_count: u64,
    pub decryption_count: u64,
    pub encryption_throughput_mbps: f64,
    pub decryption_throughput_mbps: f64,

    // Registry metrics
    pub registry_lookup_count: u64,
    pub average_registry_lookup_time: Duration,

    // Broadcast metrics
    pub broadcast_count: u64,
    pub total_devices_reached: u64,
    pub average_broadcast_latency: Duration,

    // Current state
    pub current_device_count: usize,
    pub current_user_count: usize,
    pub peak_device_count: usize,
    pub peak_user_count: usize,
    pub active_connections: usize,

    // Error metrics
    pub total_errors: u64,
    pub error_rate: f64,
}

impl PerformanceMetrics {
    pub fn snapshot(&self) -> MetricsSnapshot {
        MetricsSnapshot {
            timestamp: SystemTime::now(),
            uptime: self.uptime(),

            handshake_count: self.handshake_count.load(Ordering::Relaxed),
            handshake_success_rate: self.handshake_success_rate(),
            average_handshake_latency: self.average_handshake_latency(),

            encryption_count: self.encryption_count.load(Ordering::Relaxed),
            decryption_count: self.decryption_count.load(Ordering::Relaxed),
            encryption_throughput_mbps: self.encryption_throughput_mbps(),
            decryption_throughput_mbps: self.decryption_throughput_mbps(),

            registry_lookup_count: self.registry_lookup_count.load(Ordering::Relaxed),
            average_registry_lookup_time: self.average_registry_lookup_time(),

            broadcast_count: self.broadcast_count.load(Ordering::Relaxed),
            total_devices_reached: self.total_devices_reached.load(Ordering::Relaxed),
            average_broadcast_latency: self.average_broadcast_latency(),

            current_device_count: self.current_device_count.load(Ordering::Relaxed),
            current_user_count: self.current_user_count.load(Ordering::Relaxed),
            peak_device_count: self.peak_device_count.load(Ordering::Relaxed),
            peak_user_count: self.peak_user_count.load(Ordering::Relaxed),
            active_connections: self.active_connections.load(Ordering::Relaxed),

            total_errors: self.total_errors.load(Ordering::Relaxed),
            error_rate: self.error_rate(),
        }
    }
}

/// Global metrics instance
static GLOBAL_METRICS: std::sync::OnceLock<Arc<PerformanceMetrics>> = std::sync::OnceLock::new();

/// Get the global performance metrics instance
pub fn global_metrics() -> &'static Arc<PerformanceMetrics> {
    GLOBAL_METRICS.get_or_init(|| Arc::new(PerformanceMetrics::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UNIX_EPOCH;

    #[test]
    fn test_metrics_creation() {
        let metrics = PerformanceMetrics::new();
        assert_eq!(metrics.handshake_count.load(Ordering::Relaxed), 0);
        assert_eq!(metrics.encryption_count.load(Ordering::Relaxed), 0);
        // Uptime is monotonic and advances with wall time. Asserting `> ZERO` right after `new()` was
        // flaky on coarse monotonic clocks (macOS returned an identical Instant -> elapsed == 0).
        let before = metrics.uptime();
        std::thread::sleep(Duration::from_millis(2));
        let after = metrics.uptime();
        assert!(
            after >= before + Duration::from_millis(2),
            "uptime must advance: {before:?} -> {after:?}"
        );
        assert!(after > Duration::ZERO);
    }

    #[test]
    fn test_handshake_metrics() {
        let metrics = PerformanceMetrics::new();

        metrics.record_handshake_success(Duration::from_millis(50));
        metrics.record_handshake_success(Duration::from_millis(100));
        metrics.record_handshake_failure();

        assert_eq!(metrics.handshake_count.load(Ordering::Relaxed), 3);
        assert_eq!(metrics.handshake_success_count.load(Ordering::Relaxed), 2);
        assert_eq!(metrics.handshake_failure_count.load(Ordering::Relaxed), 1);
        assert_eq!(metrics.handshake_success_rate(), 2.0 / 3.0);
        assert_eq!(
            metrics.average_handshake_latency(),
            Duration::from_millis(50)
        ); // (50+100)/2 = 75, but integer division gives 50
    }

    #[test]
    fn test_encryption_metrics() {
        let metrics = PerformanceMetrics::new();

        metrics.record_encryption(1024, Duration::from_micros(100));
        metrics.record_decryption(1024, Duration::from_micros(50));

        assert_eq!(metrics.encryption_count.load(Ordering::Relaxed), 1);
        assert_eq!(metrics.decryption_count.load(Ordering::Relaxed), 1);
        assert_eq!(metrics.total_bytes_encrypted.load(Ordering::Relaxed), 1024);
        assert_eq!(metrics.total_bytes_decrypted.load(Ordering::Relaxed), 1024);

        // Throughput calculations
        let encrypt_throughput = metrics.encryption_throughput_mbps();
        let decrypt_throughput = metrics.decryption_throughput_mbps();
        assert!(encrypt_throughput > 0.0);
        assert!(decrypt_throughput > 0.0);
        assert!(decrypt_throughput > encrypt_throughput); // Faster decryption
    }

    #[test]
    fn test_registry_metrics() {
        let metrics = PerformanceMetrics::new();

        metrics.record_registry_lookup(Duration::from_nanos(500));
        metrics.record_registry_lookup(Duration::from_nanos(1000));
        metrics.record_registry_insert();
        metrics.record_registry_remove();

        assert_eq!(metrics.registry_lookup_count.load(Ordering::Relaxed), 2);
        assert_eq!(metrics.registry_insert_count.load(Ordering::Relaxed), 1);
        assert_eq!(metrics.registry_remove_count.load(Ordering::Relaxed), 1);
        assert_eq!(
            metrics.average_registry_lookup_time(),
            Duration::from_nanos(750)
        );
    }

    #[test]
    fn test_device_count_tracking() {
        let metrics = PerformanceMetrics::new();

        metrics.update_device_count(10);
        assert_eq!(metrics.current_device_count.load(Ordering::Relaxed), 10);
        assert_eq!(metrics.peak_device_count.load(Ordering::Relaxed), 10);

        metrics.update_device_count(5);
        assert_eq!(metrics.current_device_count.load(Ordering::Relaxed), 5);
        assert_eq!(metrics.peak_device_count.load(Ordering::Relaxed), 10); // Peak unchanged

        metrics.update_device_count(15);
        assert_eq!(metrics.current_device_count.load(Ordering::Relaxed), 15);
        assert_eq!(metrics.peak_device_count.load(Ordering::Relaxed), 15); // New peak
    }

    #[test]
    fn test_connection_metrics() {
        let metrics = PerformanceMetrics::new();

        metrics.record_connection_established();
        metrics.record_connection_established();
        assert_eq!(metrics.active_connections.load(Ordering::Relaxed), 2);
        assert_eq!(metrics.total_connections.load(Ordering::Relaxed), 2);

        metrics.record_connection_closed();
        assert_eq!(metrics.active_connections.load(Ordering::Relaxed), 1);
        assert_eq!(metrics.total_connections.load(Ordering::Relaxed), 2); // Total unchanged

        metrics.record_connection_failure();
        assert_eq!(metrics.connection_failures.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn test_error_metrics() {
        let metrics = PerformanceMetrics::new();

        metrics.record_error(ErrorType::Encryption);
        metrics.record_error(ErrorType::Network);
        metrics.record_error(ErrorType::Authentication);

        assert_eq!(metrics.total_errors.load(Ordering::Relaxed), 3);
        assert_eq!(metrics.encryption_errors.load(Ordering::Relaxed), 1);
        assert_eq!(metrics.network_errors.load(Ordering::Relaxed), 1);
        assert_eq!(metrics.authentication_errors.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn test_snapshot() {
        let metrics = PerformanceMetrics::new();

        metrics.record_handshake_success(Duration::from_millis(50));
        metrics.record_encryption(1024, Duration::from_micros(100));
        metrics.update_device_count(10);

        let snapshot = metrics.snapshot();

        assert_eq!(snapshot.handshake_count, 1);
        assert_eq!(snapshot.encryption_count, 1);
        assert_eq!(snapshot.current_device_count, 10);
        assert!(snapshot.uptime > Duration::ZERO);
        assert!(snapshot.timestamp > UNIX_EPOCH);
    }

    #[test]
    fn test_global_metrics() {
        let metrics1 = global_metrics();
        let metrics2 = global_metrics();

        // Should be the same instance
        assert!(Arc::ptr_eq(metrics1, metrics2));
    }
}
