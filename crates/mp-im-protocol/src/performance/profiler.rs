//! Performance Profiler
//!
//! Real-time performance monitoring and profiling tools.

use crate::lock::RwLock;
use crate::time::{Duration, Instant};
use std::collections::HashMap;
use std::sync::Arc;

/// Performance metrics for a specific operation
#[derive(Debug, Clone)]
pub struct OperationMetrics {
    pub name: String,
    pub call_count: u64,
    pub total_duration: Duration,
    pub min_duration: Duration,
    pub max_duration: Duration,
    pub average_duration: Duration,
    pub last_duration: Duration,
}

impl OperationMetrics {
    pub fn new(name: String) -> Self {
        Self {
            name,
            call_count: 0,
            total_duration: Duration::ZERO,
            min_duration: Duration::MAX,
            max_duration: Duration::ZERO,
            average_duration: Duration::ZERO,
            last_duration: Duration::ZERO,
        }
    }

    pub fn record_duration(&mut self, duration: Duration) {
        self.call_count += 1;
        self.total_duration += duration;
        self.last_duration = duration;

        if duration < self.min_duration {
            self.min_duration = duration;
        }
        if duration > self.max_duration {
            self.max_duration = duration;
        }

        self.average_duration = self.total_duration / self.call_count as u32;
    }
}

/// Performance profiler for tracking operation metrics
pub struct PerformanceProfiler {
    metrics: Arc<RwLock<HashMap<String, OperationMetrics>>>,
    enabled: Arc<RwLock<bool>>,
}

impl PerformanceProfiler {
    pub fn new() -> Self {
        Self {
            metrics: Arc::new(RwLock::new(HashMap::new())),
            enabled: Arc::new(RwLock::new(true)),
        }
    }

    pub fn enable(&self) {
        *self.enabled.write() = true;
    }

    pub fn disable(&self) {
        *self.enabled.write() = false;
    }

    pub fn is_enabled(&self) -> bool {
        *self.enabled.read()
    }

    /// Start timing an operation
    pub fn start_timing(&self, operation: &str) -> Option<ProfilerTimer> {
        if !self.is_enabled() {
            return None;
        }

        Some(ProfilerTimer {
            operation: operation.to_string(),
            start_time: Instant::now(),
            profiler: self.clone(),
            finished: false,
        })
    }

    /// Record a duration for an operation
    pub fn record_duration(&self, operation: &str, duration: Duration) {
        if !self.is_enabled() {
            return;
        }

        let mut metrics = self.metrics.write();
        let entry = metrics
            .entry(operation.to_string())
            .or_insert_with(|| OperationMetrics::new(operation.to_string()));
        entry.record_duration(duration);
    }

    /// Get metrics for a specific operation
    pub fn get_metrics(&self, operation: &str) -> Option<OperationMetrics> {
        self.metrics.read().get(operation).cloned()
    }

    /// Get all metrics
    pub fn get_all_metrics(&self) -> HashMap<String, OperationMetrics> {
        self.metrics.read().clone()
    }

    /// Clear all metrics
    pub fn clear_metrics(&self) {
        self.metrics.write().clear();
    }

    /// Generate a performance report
    pub fn generate_report(&self) -> String {
        let metrics = self.get_all_metrics();
        let mut report = String::new();

        report.push_str("Performance Profiler Report\n");
        report.push_str("===========================\n\n");

        if metrics.is_empty() {
            report.push_str("No metrics recorded.\n");
            return report;
        }

        // Sort by total duration (descending)
        let mut sorted_metrics: Vec<_> = metrics.values().collect();
        sorted_metrics.sort_by(|a, b| b.total_duration.cmp(&a.total_duration));

        for metric in sorted_metrics {
            report.push_str(&format!("Operation: {}\n", metric.name));
            report.push_str(&format!("  Call Count: {}\n", metric.call_count));
            report.push_str(&format!("  Total Duration: {:?}\n", metric.total_duration));
            report.push_str(&format!(
                "  Average Duration: {:?}\n",
                metric.average_duration
            ));
            report.push_str(&format!("  Min Duration: {:?}\n", metric.min_duration));
            report.push_str(&format!("  Max Duration: {:?}\n", metric.max_duration));
            report.push_str(&format!("  Last Duration: {:?}\n", metric.last_duration));
            report.push_str("\n");
        }

        report
    }

    /// Get performance summary for key operations
    pub fn get_performance_summary(&self) -> PerformanceSummary {
        let metrics = self.get_all_metrics();

        let handshake_metrics = metrics.get("handshake").cloned();
        let encryption_metrics = metrics.get("encryption").cloned();
        let decryption_metrics = metrics.get("decryption").cloned();
        let registry_lookup_metrics = metrics.get("registry_lookup").cloned();
        let broadcast_metrics = metrics.get("broadcast").cloned();

        PerformanceSummary {
            handshake_metrics,
            encryption_metrics,
            decryption_metrics,
            registry_lookup_metrics,
            broadcast_metrics,
        }
    }
}

impl Clone for PerformanceProfiler {
    fn clone(&self) -> Self {
        Self {
            metrics: Arc::clone(&self.metrics),
            enabled: Arc::clone(&self.enabled),
        }
    }
}

impl Default for PerformanceProfiler {
    fn default() -> Self {
        Self::new()
    }
}

/// Timer for measuring operation duration
pub struct ProfilerTimer {
    operation: String,
    start_time: Instant,
    profiler: PerformanceProfiler,
    finished: bool,
}

impl ProfilerTimer {
    /// Finish timing and record the duration
    pub fn finish(mut self) {
        if self.finished {
            return;
        }

        let duration = self.start_time.elapsed();
        self.profiler.record_duration(&self.operation, duration);
        self.finished = true;
    }
}

impl Drop for ProfilerTimer {
    fn drop(&mut self) {
        if self.finished {
            return;
        }

        let duration = self.start_time.elapsed();
        self.profiler.record_duration(&self.operation, duration);
        self.finished = true;
    }
}

/// Summary of key performance metrics
#[derive(Debug, Clone)]
pub struct PerformanceSummary {
    pub handshake_metrics: Option<OperationMetrics>,
    pub encryption_metrics: Option<OperationMetrics>,
    pub decryption_metrics: Option<OperationMetrics>,
    pub registry_lookup_metrics: Option<OperationMetrics>,
    pub broadcast_metrics: Option<OperationMetrics>,
}

impl PerformanceSummary {
    /// Check if performance targets are met
    pub fn check_targets(&self) -> PerformanceTargetResults {
        let handshake_target_met = self
            .handshake_metrics
            .as_ref()
            .map(|m| m.average_duration < Duration::from_millis(100))
            .unwrap_or(false);

        let encryption_target_met = self
            .encryption_metrics
            .as_ref()
            .map(|m| {
                // Target: > 10,000 messages/second (assuming 1KB messages)
                // This means < 100μs per message
                m.average_duration < Duration::from_micros(100)
            })
            .unwrap_or(false);

        let registry_target_met = self
            .registry_lookup_metrics
            .as_ref()
            .map(|m| m.average_duration < Duration::from_micros(1))
            .unwrap_or(false);

        let broadcast_target_met = self
            .broadcast_metrics
            .as_ref()
            .map(|m| {
                // Target: < 10ms for 100 devices
                // This means < 100μs per device
                m.average_duration < Duration::from_micros(100)
            })
            .unwrap_or(false);

        PerformanceTargetResults {
            handshake_target_met,
            encryption_target_met,
            registry_target_met,
            broadcast_target_met,
        }
    }
}

/// Results of performance target checks
#[derive(Debug, Clone)]
pub struct PerformanceTargetResults {
    pub handshake_target_met: bool,
    pub encryption_target_met: bool,
    pub registry_target_met: bool,
    pub broadcast_target_met: bool,
}

impl PerformanceTargetResults {
    pub fn all_targets_met(&self) -> bool {
        self.handshake_target_met
            && self.encryption_target_met
            && self.registry_target_met
            && self.broadcast_target_met
    }

    pub fn targets_met_count(&self) -> usize {
        [
            self.handshake_target_met,
            self.encryption_target_met,
            self.registry_target_met,
            self.broadcast_target_met,
        ]
        .iter()
        .filter(|&&met| met)
        .count()
    }
}

/// Global performance profiler instance
static GLOBAL_PROFILER: std::sync::OnceLock<PerformanceProfiler> = std::sync::OnceLock::new();

/// Get the global performance profiler
pub fn global_profiler() -> &'static PerformanceProfiler {
    GLOBAL_PROFILER.get_or_init(PerformanceProfiler::new)
}

/// Macro for easy profiling of code blocks
#[macro_export]
macro_rules! profile {
    ($operation:expr, $code:block) => {{
        let _timer = $crate::performance::global_profiler().start_timing($operation);
        $code
    }};
}

/// Macro for profiling async code blocks
#[macro_export]
macro_rules! profile_async {
    ($operation:expr, $code:block) => {{
        let timer = $crate::performance::global_profiler().start_timing($operation);
        let result = $code;
        if let Some(t) = timer {
            t.finish();
        }
        result
    }};
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn test_profiler_creation() {
        let profiler = PerformanceProfiler::new();
        assert!(profiler.is_enabled());
        assert!(profiler.get_all_metrics().is_empty());
    }

    #[test]
    fn test_profiler_enable_disable() {
        let profiler = PerformanceProfiler::new();

        assert!(profiler.is_enabled());

        profiler.disable();
        assert!(!profiler.is_enabled());

        profiler.enable();
        assert!(profiler.is_enabled());
    }

    #[test]
    fn test_record_duration() {
        let profiler = PerformanceProfiler::new();
        let duration = Duration::from_millis(100);

        profiler.record_duration("test_op", duration);

        let metrics = profiler.get_metrics("test_op").unwrap();
        assert_eq!(metrics.name, "test_op");
        assert_eq!(metrics.call_count, 1);
        assert_eq!(metrics.total_duration, duration);
        assert_eq!(metrics.average_duration, duration);
        assert_eq!(metrics.min_duration, duration);
        assert_eq!(metrics.max_duration, duration);
        assert_eq!(metrics.last_duration, duration);
    }

    #[test]
    fn test_multiple_recordings() {
        let profiler = PerformanceProfiler::new();

        profiler.record_duration("test_op", Duration::from_millis(100));
        profiler.record_duration("test_op", Duration::from_millis(200));
        profiler.record_duration("test_op", Duration::from_millis(50));

        let metrics = profiler.get_metrics("test_op").unwrap();
        assert_eq!(metrics.call_count, 3);
        assert_eq!(metrics.total_duration, Duration::from_millis(350));
        assert_eq!(
            metrics.average_duration,
            Duration::from_nanos(350_000_000 / 3)
        );
        assert_eq!(metrics.min_duration, Duration::from_millis(50));
        assert_eq!(metrics.max_duration, Duration::from_millis(200));
        assert_eq!(metrics.last_duration, Duration::from_millis(50));
    }

    #[test]
    fn test_timer() {
        let profiler = PerformanceProfiler::new();

        {
            let _timer = profiler.start_timing("timer_test");
            thread::sleep(Duration::from_millis(10));
        } // Timer drops here and records duration

        let metrics = profiler.get_metrics("timer_test").unwrap();
        assert_eq!(metrics.call_count, 1);
        assert!(metrics.total_duration >= Duration::from_millis(10));
    }

    #[test]
    fn test_timer_finish() {
        let profiler = PerformanceProfiler::new();

        let timer = profiler.start_timing("timer_finish_test").unwrap();
        thread::sleep(Duration::from_millis(10));
        timer.finish();

        let metrics = profiler.get_metrics("timer_finish_test").unwrap();
        assert_eq!(metrics.call_count, 1);
        assert!(metrics.total_duration >= Duration::from_millis(10));
    }

    #[test]
    fn test_disabled_profiler() {
        let profiler = PerformanceProfiler::new();
        profiler.disable();

        // Should return None when disabled
        let timer = profiler.start_timing("disabled_test");
        assert!(timer.is_none());

        // Should not record when disabled
        profiler.record_duration("disabled_test", Duration::from_millis(100));
        assert!(profiler.get_metrics("disabled_test").is_none());
    }

    #[test]
    fn test_clear_metrics() {
        let profiler = PerformanceProfiler::new();

        profiler.record_duration("test1", Duration::from_millis(100));
        profiler.record_duration("test2", Duration::from_millis(200));

        assert_eq!(profiler.get_all_metrics().len(), 2);

        profiler.clear_metrics();
        assert!(profiler.get_all_metrics().is_empty());
    }

    #[test]
    fn test_generate_report() {
        let profiler = PerformanceProfiler::new();

        profiler.record_duration("operation1", Duration::from_millis(100));
        profiler.record_duration("operation2", Duration::from_millis(200));

        let report = profiler.generate_report();
        assert!(report.contains("Performance Profiler Report"));
        assert!(report.contains("operation1"));
        assert!(report.contains("operation2"));
    }

    #[test]
    fn test_performance_summary() {
        let profiler = PerformanceProfiler::new();

        profiler.record_duration("handshake", Duration::from_millis(50));
        profiler.record_duration("encryption", Duration::from_micros(50));
        profiler.record_duration("registry_lookup", Duration::from_nanos(500));

        let summary = profiler.get_performance_summary();
        assert!(summary.handshake_metrics.is_some());
        assert!(summary.encryption_metrics.is_some());
        assert!(summary.registry_lookup_metrics.is_some());
        assert!(summary.decryption_metrics.is_none());
        assert!(summary.broadcast_metrics.is_none());
    }

    #[test]
    fn test_performance_targets() {
        let profiler = PerformanceProfiler::new();

        // Record metrics that meet targets
        profiler.record_duration("handshake", Duration::from_millis(50)); // < 100ms ✓
        profiler.record_duration("encryption", Duration::from_micros(50)); // < 100μs ✓
        profiler.record_duration("registry_lookup", Duration::from_nanos(500)); // < 1μs ✓
        profiler.record_duration("broadcast", Duration::from_micros(50)); // < 100μs ✓

        let summary = profiler.get_performance_summary();
        let targets = summary.check_targets();

        assert!(targets.handshake_target_met);
        assert!(targets.encryption_target_met);
        assert!(targets.registry_target_met);
        assert!(targets.broadcast_target_met);
        assert!(targets.all_targets_met());
        assert_eq!(targets.targets_met_count(), 4);
    }

    #[test]
    fn test_global_profiler() {
        let profiler1 = global_profiler();
        let profiler2 = global_profiler();

        // Should be the same instance
        assert!(std::ptr::eq(profiler1, profiler2));
    }
}
