use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;

use crate::observability::metrics::escape_label_value;

#[derive(Default)]
pub struct RedisMetrics {
    operations: RwLock<BTreeMap<OperationKey, OperationStats>>,
    connection_attempts: RwLock<BTreeMap<ConnectionAttemptKey, u64>>,
    pool_connections: RwLock<BTreeMap<PoolConnectionKey, u64>>,
    circuit_open: RwLock<BTreeMap<CircuitKey, u64>>,
    cache_hits: RwLock<BTreeMap<CacheKey, u64>>,
    cache_misses: RwLock<BTreeMap<CacheKey, u64>>,
    cache_errors: [AtomicU64; CacheOperation::ALL.len()],
}

/// Bounded operation labels for platform cache failures.
#[derive(Clone, Copy)]
pub(crate) enum CacheOperation {
    Get,
    Set,
    Delete,
    Publish,
}

impl CacheOperation {
    const ALL: [Self; 4] = [Self::Get, Self::Set, Self::Delete, Self::Publish];

    /// Name exposed in the `op` metric label.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Get => "get",
            Self::Set => "set",
            Self::Delete => "delete",
            Self::Publish => "publish",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct OperationKey {
    operation: String,
    status: String,
    redis_mode: String,
}

#[derive(Debug, Default, Clone)]
struct OperationStats {
    count: u64,
    duration_us: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ConnectionAttemptKey {
    status: String,
    redis_mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PoolConnectionKey {
    state: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CircuitKey {
    redis_mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CacheKey {
    cache_name: String,
}

impl RedisMetrics {
    /// Count a cache operation that could not supply or store a usable value.
    pub(crate) fn record_cache_error(&self, operation: CacheOperation) {
        self.cache_errors[operation as usize].fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_operation(
        &self,
        operation: &str,
        status: &str,
        redis_mode: &str,
        duration_us: u64,
    ) {
        let key = OperationKey {
            operation: normalize_operation(operation),
            status: normalize_status(status),
            redis_mode: normalize_redis_mode(redis_mode),
        };
        let mut operations = self
            .operations
            .write()
            .expect("redis metrics lock poisoned");
        let stats = operations.entry(key).or_default();
        stats.count = stats.count.saturating_add(1);
        stats.duration_us = stats.duration_us.saturating_add(duration_us);
    }

    pub fn record_connection_attempt(&self, status: &str, redis_mode: &str) {
        let key = ConnectionAttemptKey {
            status: normalize_status(status),
            redis_mode: normalize_redis_mode(redis_mode),
        };
        let mut attempts = self
            .connection_attempts
            .write()
            .expect("redis metrics lock poisoned");
        *attempts.entry(key).or_default() += 1;
    }

    pub fn set_pool_connections(&self, state: &str, value: u64) {
        let key = PoolConnectionKey {
            state: normalize_pool_state(state),
        };
        let mut pool = self
            .pool_connections
            .write()
            .expect("redis metrics lock poisoned");
        pool.insert(key, value);
    }

    pub fn set_circuit_open(&self, redis_mode: &str, open: bool) {
        let key = CircuitKey {
            redis_mode: normalize_redis_mode(redis_mode),
        };
        let mut circuit = self
            .circuit_open
            .write()
            .expect("redis metrics lock poisoned");
        circuit.insert(key, u64::from(open));
    }

    pub fn record_cache_hit(&self, cache_name: &str) {
        let key = CacheKey {
            cache_name: normalize_cache_name(cache_name),
        };
        let mut hits = self
            .cache_hits
            .write()
            .expect("redis metrics lock poisoned");
        *hits.entry(key).or_default() += 1;
    }

    pub fn record_cache_miss(&self, cache_name: &str) {
        let key = CacheKey {
            cache_name: normalize_cache_name(cache_name),
        };
        let mut misses = self
            .cache_misses
            .write()
            .expect("redis metrics lock poisoned");
        *misses.entry(key).or_default() += 1;
    }

    pub fn append_prometheus_metrics(&self, output: &mut String) {
        write_help_type(
            output,
            "mp_cache_errors_total",
            "Platform cache failures by operation",
            "counter",
        );
        for operation in CacheOperation::ALL {
            let count = self.cache_errors[operation as usize].load(Ordering::Relaxed);
            let _ = writeln!(
                output,
                "mp_cache_errors_total{{op=\"{}\"}} {count}",
                operation.label()
            );
        }

        let operations = self.operations.read().expect("redis metrics lock poisoned");
        let attempts = self
            .connection_attempts
            .read()
            .expect("redis metrics lock poisoned");
        let pool = self
            .pool_connections
            .read()
            .expect("redis metrics lock poisoned");
        let circuit = self
            .circuit_open
            .read()
            .expect("redis metrics lock poisoned");
        let hits = self.cache_hits.read().expect("redis metrics lock poisoned");
        let misses = self
            .cache_misses
            .read()
            .expect("redis metrics lock poisoned");

        write_help_type(
            output,
            "backend_redis_operations_total",
            "Total backend Redis operations by operation, status, and mode",
            "counter",
        );
        for (key, stats) in operations.iter() {
            let _ = writeln!(
                output,
                "backend_redis_operations_total{{operation=\"{}\",status=\"{}\",redis_mode=\"{}\"}} {}",
                escape_label_value(&key.operation),
                escape_label_value(&key.status),
                escape_label_value(&key.redis_mode),
                stats.count
            );
        }

        write_help_type(
            output,
            "backend_redis_operation_duration_seconds",
            "Total backend Redis operation duration by operation, status, and mode",
            "counter",
        );
        for (key, stats) in operations.iter() {
            let _ = writeln!(
                output,
                "backend_redis_operation_duration_seconds{{operation=\"{}\",status=\"{}\",redis_mode=\"{}\"}} {:.6}",
                escape_label_value(&key.operation),
                escape_label_value(&key.status),
                escape_label_value(&key.redis_mode),
                stats.duration_us as f64 / 1_000_000.0
            );
        }

        write_help_type(
            output,
            "backend_redis_connection_attempts_total",
            "Total backend Redis connection attempts by status and mode",
            "counter",
        );
        for (key, value) in attempts.iter() {
            let _ = writeln!(
                output,
                "backend_redis_connection_attempts_total{{status=\"{}\",redis_mode=\"{}\"}} {}",
                escape_label_value(&key.status),
                escape_label_value(&key.redis_mode),
                value
            );
        }

        write_help_type(
            output,
            "backend_redis_pool_connections",
            "Current backend Redis pool connections by state",
            "gauge",
        );
        for (key, value) in pool.iter() {
            let _ = writeln!(
                output,
                "backend_redis_pool_connections{{state=\"{}\"}} {}",
                escape_label_value(&key.state),
                value
            );
        }

        write_help_type(
            output,
            "backend_redis_circuit_open",
            "Whether backend Redis circuit breaker is open by mode",
            "gauge",
        );
        for (key, value) in circuit.iter() {
            let _ = writeln!(
                output,
                "backend_redis_circuit_open{{redis_mode=\"{}\"}} {}",
                escape_label_value(&key.redis_mode),
                value
            );
        }

        write_help_type(
            output,
            "backend_redis_cache_hits_total",
            "Total backend Redis cache hits by cache name",
            "counter",
        );
        for (key, value) in hits.iter() {
            let _ = writeln!(
                output,
                "backend_redis_cache_hits_total{{cache_name=\"{}\"}} {}",
                escape_label_value(&key.cache_name),
                value
            );
        }

        write_help_type(
            output,
            "backend_redis_cache_misses_total",
            "Total backend Redis cache misses by cache name",
            "counter",
        );
        for (key, value) in misses.iter() {
            let _ = writeln!(
                output,
                "backend_redis_cache_misses_total{{cache_name=\"{}\"}} {}",
                escape_label_value(&key.cache_name),
                value
            );
        }
    }
}

fn write_help_type(output: &mut String, name: &str, help: &str, metric_type: &str) {
    let _ = writeln!(output, "# HELP {} {}", name, help);
    let _ = writeln!(output, "# TYPE {} {}", name, metric_type);
}

fn normalize_operation(value: &str) -> String {
    match value {
        "get" | "set" | "del" | "exists" | "expire" | "incr" | "decr" | "ping" => value.to_string(),
        _ => "other".to_string(),
    }
}

fn normalize_status(value: &str) -> String {
    match value {
        "ok" | "error" | "timeout" => value.to_string(),
        _ => "error".to_string(),
    }
}

fn normalize_redis_mode(value: &str) -> String {
    match value {
        "standalone" | "sentinel" | "cluster" => value.to_string(),
        _ => "standalone".to_string(),
    }
}

fn normalize_pool_state(value: &str) -> String {
    match value {
        "active" | "idle" | "waiting" | "max" => value.to_string(),
        _ => "other".to_string(),
    }
}

fn normalize_cache_name(value: &str) -> String {
    match value {
        "default" | "rate_limit" | "session" | "updates" | "counter" => value.to_string(),
        _ => "other".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redis_metrics_export_required_backend_redis_series() {
        let metrics = RedisMetrics::default();

        metrics.record_operation("get", "ok", "standalone", 12_000);
        metrics.record_connection_attempt("ok", "standalone");
        metrics.set_pool_connections("active", 3);
        metrics.set_circuit_open("standalone", true);
        metrics.record_cache_hit("session");
        metrics.record_cache_miss("session");

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains(
            "backend_redis_operations_total{operation=\"get\",status=\"ok\",redis_mode=\"standalone\"} 1"
        ));
        assert!(output.contains(
            "backend_redis_operation_duration_seconds{operation=\"get\",status=\"ok\",redis_mode=\"standalone\"} 0.012000"
        ));
        assert!(output.contains(
            "backend_redis_connection_attempts_total{status=\"ok\",redis_mode=\"standalone\"} 1"
        ));
        assert!(output.contains("backend_redis_pool_connections{state=\"active\"} 3"));
        assert!(output.contains("backend_redis_circuit_open{redis_mode=\"standalone\"} 1"));
        assert!(output.contains("backend_redis_cache_hits_total{cache_name=\"session\"} 1"));
        assert!(output.contains("backend_redis_cache_misses_total{cache_name=\"session\"} 1"));
    }

    #[test]
    fn redis_metrics_normalize_unbounded_labels() {
        let metrics = RedisMetrics::default();

        metrics.record_operation("raw-user-key-123", "weird-status", "redis://secret", 1);
        metrics.set_pool_connections("tenant-123", 9);
        metrics.record_cache_hit("user:12345");

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains(
            "backend_redis_operations_total{operation=\"other\",status=\"error\",redis_mode=\"standalone\"} 1"
        ));
        assert!(output.contains("backend_redis_pool_connections{state=\"other\"} 9"));
        assert!(output.contains("backend_redis_cache_hits_total{cache_name=\"other\"} 1"));
        assert!(!output.contains("raw-user-key-123"));
        assert!(!output.contains("redis://secret"));
        assert!(!output.contains("user:12345"));
    }
}
