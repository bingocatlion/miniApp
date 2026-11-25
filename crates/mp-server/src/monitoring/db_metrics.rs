use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;

use crate::observability::labels::{is_allowed_metric_label, DatabaseBackendLabel};
use crate::observability::metrics::escape_label_value;

const DEFAULT_SLOW_QUERY_MS: u64 = 500;
const DB_SLOW_QUERY_THRESHOLD_ENV: &str = "BACKEND_DB_SLOW_QUERY_THRESHOLD_MS";
const POOL_WAIT_BUCKETS_MS: [u64; 10] = [1, 5, 10, 25, 50, 100, 250, 500, 1000, 5000];
const RLS_DOMAINS: [&str; 15] = [
    "platform",
    "saas",
    "identity",
    "developer",
    "miniapp",
    "review",
    "release",
    "dist",
    "auth",
    "search",
    "analytics",
    "audit",
    "notify",
    "file",
    "im",
];

pub struct DbMetrics {
    operations: RwLock<BTreeMap<OperationKey, OperationStats>>,
    errors: RwLock<BTreeMap<ErrorKey, u64>>,
    pool_connections: RwLock<BTreeMap<PoolKey, u64>>,
    pool_wait: RwLock<PoolWait>,
    rls_unset_rejections: [AtomicU64; RLS_DOMAINS.len()],
    slow_query_threshold_ms: Option<u64>,
}

impl Default for DbMetrics {
    fn default() -> Self {
        Self {
            operations: RwLock::default(),
            errors: RwLock::default(),
            pool_connections: RwLock::default(),
            pool_wait: RwLock::default(),
            rls_unset_rejections: Default::default(),
            slow_query_threshold_ms: db_slow_query_threshold_from_env(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct OperationKey {
    db_backend: String,
    repository: String,
    operation: String,
    status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DurationKey {
    db_backend: String,
    repository: String,
    operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ErrorKey {
    db_backend: String,
    error_class: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PoolKey {
    db_backend: String,
    state: String,
}

#[derive(Debug, Default, Clone)]
struct OperationStats {
    count: u64,
    duration_total_ms: u64,
    slow_queries: u64,
}

/// Checkout wait histogram for the shared platform database pool.
#[derive(Default)]
struct PoolWait {
    buckets: [u64; POOL_WAIT_BUCKETS_MS.len()],
    count: u64,
    sum_seconds: f64,
}

impl DbMetrics {
    pub fn with_slow_query_threshold_ms(slow_query_threshold_ms: Option<u64>) -> Self {
        Self {
            operations: RwLock::default(),
            errors: RwLock::default(),
            pool_connections: RwLock::default(),
            pool_wait: RwLock::default(),
            rls_unset_rejections: Default::default(),
            slow_query_threshold_ms,
        }
    }

    pub fn slow_query_threshold_ms(&self) -> Option<u64> {
        self.slow_query_threshold_ms
    }

    pub fn record_operation(
        &self,
        db_backend: &str,
        repository: &str,
        operation: &str,
        status: &str,
        duration_ms: u64,
    ) {
        let key = OperationKey {
            db_backend: normalize_db_backend(db_backend),
            repository: normalize_repository(repository),
            operation: normalize_operation(operation),
            status: normalize_status(status),
        };

        let mut operations = self.operations.write().expect("db metrics lock poisoned");
        let stats = operations.entry(key).or_default();
        stats.count += 1;
        stats.duration_total_ms = stats.duration_total_ms.saturating_add(duration_ms);
        if self
            .slow_query_threshold_ms
            .map(|threshold| duration_ms >= threshold)
            .unwrap_or(false)
        {
            stats.slow_queries += 1;
        }
        drop(operations);

        if status != "ok" {
            self.record_error(db_backend, "repository_error");
        }
    }

    pub fn record_error(&self, db_backend: &str, error_class: &str) {
        let key = ErrorKey {
            db_backend: normalize_db_backend(db_backend),
            error_class: normalize_error_class(error_class),
        };
        let mut errors = self.errors.write().expect("db metrics lock poisoned");
        *errors.entry(key).or_default() += 1;
    }

    pub fn set_pool_connections(&self, db_backend: &str, state: &str, value: u64) {
        let key = PoolKey {
            db_backend: normalize_db_backend(db_backend),
            state: normalize_pool_state(state),
        };
        let mut pool_connections = self
            .pool_connections
            .write()
            .expect("db metrics lock poisoned");
        pool_connections.insert(key, value);
    }

    /// Publish the three counts under one write lock so scrapes see a complete lifecycle snapshot.
    #[cfg(feature = "diesel-backend")]
    pub(crate) fn set_pool_lifecycle(&self, db_backend: &str, open: u64, idle: u64, active: u64) {
        let db_backend = normalize_db_backend(db_backend);
        let mut connections = self
            .pool_connections
            .write()
            .expect("db metrics lock poisoned");
        for (state, value) in [("open", open), ("idle", idle), ("active", active)] {
            connections.insert(
                PoolKey {
                    db_backend: db_backend.clone(),
                    state: state.to_owned(),
                },
                value,
            );
        }
    }

    /// Records a measured wait for a checkout from the platform PostgreSQL pool.
    #[cfg(feature = "diesel-backend")]
    pub(crate) fn record_pool_wait(&self, duration: std::time::Duration) {
        let mut wait = self.pool_wait.write().expect("db metrics lock poisoned");
        wait.count = wait.count.saturating_add(1);
        wait.sum_seconds += duration.as_secs_f64();
        for (bound_ms, count) in POOL_WAIT_BUCKETS_MS.iter().zip(wait.buckets.iter_mut()) {
            if duration <= std::time::Duration::from_millis(*bound_ms) {
                *count = count.saturating_add(1);
            }
        }
    }

    /// Renders the histogram consumed by the pool wait alert.
    fn append_pool_wait(&self, output: &mut String) {
        let name = "mp_db_pool_wait_seconds";
        let _ = writeln!(
            output,
            "# HELP {name} Time waiting for a platform PostgreSQL pool checkout"
        );
        let _ = writeln!(output, "# TYPE {name} histogram");
        let wait = self.pool_wait.read().expect("db metrics lock poisoned");
        if wait.count == 0 {
            return;
        }
        for (bound_ms, count) in POOL_WAIT_BUCKETS_MS.iter().zip(wait.buckets.iter()) {
            let le = *bound_ms as f64 / 1_000.0;
            let _ = writeln!(
                output,
                r#"{name}_bucket{{domain="platform",le="{le}"}} {count}"#
            );
        }
        let _ = writeln!(
            output,
            r#"{name}_bucket{{domain="platform",le="+Inf"}} {}"#,
            wait.count
        );
        let _ = writeln!(
            output,
            r#"{name}_count{{domain="platform"}} {}"#,
            wait.count
        );
        let _ = writeln!(
            output,
            r#"{name}_sum{{domain="platform"}} {:.9}"#,
            wait.sum_seconds
        );
    }

    /// Counts a structured policy denial under a bounded domain label.
    #[cfg(feature = "diesel-backend")]
    pub(crate) fn record_rls_unset_rejection(&self, schema: &str) {
        let domain = match schema {
            "public" => "platform",
            "ab_im" => "im",
            schema => schema.strip_prefix("mp_").unwrap_or_default(),
        };
        if let Some(index) = RLS_DOMAINS.iter().position(|&known| known == domain) {
            self.rls_unset_rejections[index].fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Exports zero samples so the first denial is visible to increase().
    fn append_rls_unset_rejections(&self, output: &mut String) {
        let name = "mp_db_rls_unset_rejections_total";
        write_help_type(
            output,
            name,
            "Writes denied by RLS for missing tenant context",
            "counter",
        );
        for (domain, count) in RLS_DOMAINS.iter().zip(&self.rls_unset_rejections) {
            let count = count.load(Ordering::Relaxed);
            let _ = writeln!(output, r#"{name}{{domain="{domain}"}} {count}"#);
        }
    }

    pub fn append_prometheus_metrics(&self, output: &mut String) {
        self.append_pool_wait(output);
        self.append_rls_unset_rejections(output);
        let operations = self.operations.read().expect("db metrics lock poisoned");
        let errors = self.errors.read().expect("db metrics lock poisoned");
        let pool_connections = self
            .pool_connections
            .read()
            .expect("db metrics lock poisoned");

        write_help_type(
            output,
            "backend_db_operations_total",
            "Total backend database operations by backend, repository, operation and status",
            "counter",
        );
        for (key, stats) in operations.iter() {
            let _ = writeln!(
                output,
                "backend_db_operations_total{{db_backend=\"{}\",repository=\"{}\",operation=\"{}\",status=\"{}\"}} {}",
                escape_label_value(&key.db_backend),
                escape_label_value(&key.repository),
                escape_label_value(&key.operation),
                escape_label_value(&key.status),
                stats.count
            );
        }

        write_help_type(
            output,
            "backend_db_operation_duration_seconds",
            "Backend database operation latency histogram summary",
            "histogram",
        );
        let mut durations = BTreeMap::<DurationKey, OperationStats>::new();
        for (key, stats) in operations.iter() {
            let duration_key = DurationKey {
                db_backend: key.db_backend.clone(),
                repository: key.repository.clone(),
                operation: key.operation.clone(),
            };
            let aggregate = durations.entry(duration_key).or_default();
            aggregate.count = aggregate.count.saturating_add(stats.count);
            aggregate.duration_total_ms = aggregate
                .duration_total_ms
                .saturating_add(stats.duration_total_ms);
            aggregate.slow_queries = aggregate.slow_queries.saturating_add(stats.slow_queries);
        }
        for (key, stats) in durations.iter() {
            let labels = format!(
                "db_backend=\"{}\",repository=\"{}\",operation=\"{}\"",
                escape_label_value(&key.db_backend),
                escape_label_value(&key.repository),
                escape_label_value(&key.operation)
            );
            let _ = writeln!(
                output,
                "backend_db_operation_duration_seconds_count{{{}}} {}",
                labels, stats.count
            );
            let _ = writeln!(
                output,
                "backend_db_operation_duration_seconds_sum{{{}}} {:.6}",
                labels,
                stats.duration_total_ms as f64 / 1000.0
            );
        }

        write_help_type(
            output,
            "backend_db_slow_queries_total",
            "Total backend database operations slower than the configured threshold",
            "counter",
        );
        for (key, stats) in durations.iter() {
            let _ = writeln!(
                output,
                "backend_db_slow_queries_total{{db_backend=\"{}\",repository=\"{}\",operation=\"{}\"}} {}",
                escape_label_value(&key.db_backend),
                escape_label_value(&key.repository),
                escape_label_value(&key.operation),
                stats.slow_queries
            );
        }

        write_help_type(
            output,
            "backend_db_errors_total",
            "Total backend database errors by backend and normalized error class",
            "counter",
        );
        for (key, count) in errors.iter() {
            let _ = writeln!(
                output,
                "backend_db_errors_total{{db_backend=\"{}\",error_class=\"{}\"}} {}",
                escape_label_value(&key.db_backend),
                escape_label_value(&key.error_class),
                count
            );
        }

        write_help_type(
            output,
            "backend_db_pool_connections",
            "Current backend database pool connections by backend and state",
            "gauge",
        );
        for (key, value) in pool_connections.iter() {
            let _ = writeln!(
                output,
                "backend_db_pool_connections{{db_backend=\"{}\",state=\"{}\"}} {}",
                escape_label_value(&key.db_backend),
                escape_label_value(&key.state),
                value
            );
        }
    }
}

fn db_slow_query_threshold_from_env() -> Option<u64> {
    db_slow_query_threshold_from_env_value(
        std::env::var(DB_SLOW_QUERY_THRESHOLD_ENV).ok().as_deref(),
    )
}

fn db_slow_query_threshold_from_env_value(value: Option<&str>) -> Option<u64> {
    match value.and_then(|value| value.trim().parse::<u64>().ok()) {
        Some(0) => None,
        Some(value) => Some(value),
        None => Some(DEFAULT_SLOW_QUERY_MS),
    }
}

fn write_help_type(output: &mut String, name: &str, help: &str, metric_type: &str) {
    let _ = writeln!(output, "# HELP {} {}", name, help);
    let _ = writeln!(output, "# TYPE {} {}", name, metric_type);
}

fn normalize_db_backend(value: &str) -> String {
    DatabaseBackendLabel::from_config_value(value)
        .map(|backend| backend.as_str().to_string())
        .unwrap_or_else(|| "other".to_string())
}

fn normalize_repository(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "message"
        | "dialog"
        | "file"
        | "chat"
        | "chat_participant"
        | "user"
        | "tenant"
        | "tenant_app_mapping"
        | "menu"
        | "document"
        | "matchmaking"
        | "matchmaking_template"
        | "report"
        | "moderation_keyword"
        | "admin_log"
        | "channel"
        | "channel_participant"
        | "contact"
        | "casbin"
        | "auth"
        | "updates"
        | "admin_bot"
        | "join_request"
        | "forum_topic"
        | "feed_interaction"
        | "auth_refresh_session"
        | "admin_bot_account" => value.trim().to_ascii_lowercase(),
        label if is_allowed_metric_label(label) => label.to_string(),
        _ => "other".to_string(),
    }
}

fn normalize_operation(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "read" | "write" | "delete" | "update" | "insert" | "select" | "transaction"
        | "connect" | "migrate" => value.trim().to_ascii_lowercase(),
        _ => "other".to_string(),
    }
}

fn normalize_status(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "ok" | "success" => "ok".to_string(),
        "error" | "failed" | "timeout" => "error".to_string(),
        _ => "other".to_string(),
    }
}

fn normalize_error_class(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "connection" | "timeout" | "pool" | "serialization" | "migration" | "repository_error" => {
            value.trim().to_ascii_lowercase()
        }
        _ => "other".to_string(),
    }
}

fn normalize_pool_state(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "active" | "idle" | "max" | "open" | "pending" => value.trim().to_ascii_lowercase(),
        _ => "other".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_metrics_prometheus_output_contains_multi_backend_series() {
        let metrics = DbMetrics::default();

        metrics.record_operation("postgres", "message", "write", "ok", 12);
        metrics.record_operation("mysql", "dialog", "read", "error", 25);
        metrics.record_operation("sqlite", "file", "write", "ok", 600);
        metrics.record_operation("mongodb", "user", "read", "ok", 8);
        metrics.record_operation("scylladb", "chat", "write", "ok", 18);
        metrics.record_operation("postgres", "chat_participant", "write", "ok", 9);
        metrics.record_operation("mysql", "channel_participant", "read", "error", 11);
        metrics.record_operation("sqlite", "join_request", "write", "ok", 7);
        metrics.record_operation("mongodb", "forum_topic", "write", "ok", 13);
        metrics.record_operation("scylladb", "feed_interaction", "update", "ok", 15);
        metrics.record_operation("postgres", "auth_refresh_session", "write", "ok", 6);
        metrics.record_operation("mysql", "admin_bot_account", "write", "ok", 10);
        metrics.record_operation("foundationdb", "casbin", "read", "error", 32);
        metrics.record_operation("scylladb", "tenant_app_mapping", "read", "ok", 14);
        metrics.record_operation("mongodb", "menu", "write", "ok", 16);
        metrics.record_operation("postgres", "document", "write", "ok", 17);
        metrics.record_operation("mysql", "matchmaking", "read", "ok", 19);
        metrics.record_operation("sqlite", "matchmaking_template", "write", "ok", 21);
        metrics.record_operation("foundationdb", "report", "update", "ok", 23);
        metrics.record_operation("scylladb", "moderation_keyword", "write", "ok", 24);
        metrics.record_operation("mongodb", "admin_log", "read", "ok", 26);
        metrics.set_pool_connections("postgres", "active", 3);

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains("# HELP backend_db_operations_total"));
        assert!(output.contains("# TYPE backend_db_operations_total counter"));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"message\",operation=\"write\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"foundationdb\",repository=\"casbin\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"chat_participant\",operation=\"write\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"channel_participant\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"sqlite\",repository=\"join_request\",operation=\"write\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mongodb\",repository=\"forum_topic\",operation=\"write\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"scylladb\",repository=\"feed_interaction\",operation=\"update\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"auth_refresh_session\",operation=\"write\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"admin_bot_account\",operation=\"write\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"scylladb\",repository=\"tenant_app_mapping\",operation=\"read\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mongodb\",repository=\"menu\",operation=\"write\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"document\",operation=\"write\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"matchmaking\",operation=\"read\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"sqlite\",repository=\"matchmaking_template\",operation=\"write\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"foundationdb\",repository=\"report\",operation=\"update\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"scylladb\",repository=\"moderation_keyword\",operation=\"write\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mongodb\",repository=\"admin_log\",operation=\"read\",status=\"ok\"} 1"
        ));
        assert!(output.contains("# TYPE backend_db_operation_duration_seconds histogram"));
        assert!(output.contains(
            "backend_db_operation_duration_seconds_count{db_backend=\"sqlite\",repository=\"file\",operation=\"write\"} 1"
        ));
        assert!(output.contains(
            "backend_db_slow_queries_total{db_backend=\"sqlite\",repository=\"file\",operation=\"write\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mysql\",error_class=\"repository_error\"} 2"
        ));
        assert!(output
            .contains("backend_db_pool_connections{db_backend=\"postgres\",state=\"active\"} 3"));
    }

    #[test]
    fn db_metrics_normalizes_unbounded_labels() {
        let metrics = DbMetrics::default();

        metrics.record_operation("postgresql", "message_id", "SELECT * FROM users", "ok", 1);

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains("db_backend=\"postgres\""));
        assert!(output.contains("repository=\"other\""));
        assert!(output.contains("operation=\"other\""));
        assert!(!output.contains("message_id"));
        assert!(!output.contains("SELECT"));
    }

    #[test]
    fn db_slow_query_threshold_defaults_can_be_overridden_and_disabled() {
        assert_eq!(db_slow_query_threshold_from_env_value(None), Some(500));
        assert_eq!(
            db_slow_query_threshold_from_env_value(Some("250")),
            Some(250)
        );
        assert_eq!(db_slow_query_threshold_from_env_value(Some("0")), None);
        assert_eq!(
            db_slow_query_threshold_from_env_value(Some("not-a-number")),
            Some(500)
        );
    }

    #[test]
    fn db_metrics_uses_configured_slow_query_threshold() {
        let metrics = DbMetrics::with_slow_query_threshold_ms(Some(250));
        assert_eq!(metrics.slow_query_threshold_ms(), Some(250));

        metrics.record_operation("sqlite", "file", "read", "ok", 249);
        metrics.record_operation("sqlite", "file", "read", "ok", 250);

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_slow_queries_total{db_backend=\"sqlite\",repository=\"file\",operation=\"read\"} 1"
        ));
    }

    #[test]
    fn db_metrics_can_disable_slow_query_counting() {
        let metrics = DbMetrics::with_slow_query_threshold_ms(None);
        assert_eq!(metrics.slow_query_threshold_ms(), None);

        metrics.record_operation("sqlite", "file", "read", "ok", 60_000);

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_slow_queries_total{db_backend=\"sqlite\",repository=\"file\",operation=\"read\"} 0"
        ));
    }
}
