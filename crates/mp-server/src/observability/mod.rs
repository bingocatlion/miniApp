//! Backend observability primitives.

pub mod config;
pub mod labels;
pub mod metrics;
pub mod noop;
pub mod scrubber;
pub mod tracing;

#[cfg(test)]
mod tests {
    use super::config::ObservabilityConfig;
    use super::labels::{is_allowed_metric_label, normalize_chat_type, DatabaseBackendLabel};
    use super::metrics::{escape_label_value, HistogramBuckets};
    use super::scrubber::scrub_sensitive;

    #[test]
    fn observability_config_reads_log_otel_env_names() {
        std::env::set_var("LOG_OTEL_ENABLED", "true");
        std::env::set_var("LOG_OTEL_SERVICE_NAME", "mp-server");
        std::env::set_var("OTEL_EXPORTER_OTLP_ENDPOINT", "http://collector:4317");
        std::env::set_var(
            "OTEL_RESOURCE_ATTRIBUTES",
            "deployment.environment=test,service.namespace=mp-platform",
        );
        std::env::set_var("OBSERVABILITY_SLOW_REQUEST_MS", "750");
        std::env::set_var("OBSERVABILITY_TRACE_SAMPLE_RATIO", "0.25");

        let config = ObservabilityConfig::from_env();

        assert!(config.otel_enabled);
        assert_eq!(config.service_name, "mp-server");
        assert_eq!(config.otlp_endpoint, "http://collector:4317");
        assert_eq!(config.slow_request_ms, 750);
        assert_eq!(config.trace_sample_ratio, 0.25);
        assert_eq!(
            config.resource_attributes.get("deployment.environment"),
            Some(&"test".to_string())
        );
        assert_eq!(
            config.resource_attributes.get("service.namespace"),
            Some(&"mp-platform".to_string())
        );

        std::env::remove_var("LOG_OTEL_ENABLED");
        std::env::remove_var("LOG_OTEL_SERVICE_NAME");
        std::env::remove_var("OTEL_EXPORTER_OTLP_ENDPOINT");
        std::env::remove_var("OTEL_RESOURCE_ATTRIBUTES");
        std::env::remove_var("OBSERVABILITY_SLOW_REQUEST_MS");
        std::env::remove_var("OBSERVABILITY_TRACE_SAMPLE_RATIO");
    }

    #[test]
    fn metric_label_policy_rejects_sensitive_or_high_cardinality_fields() {
        assert!(is_allowed_metric_label("rpc_method"));
        assert!(is_allowed_metric_label("db_backend"));
        assert!(is_allowed_metric_label("repository"));
        assert!(!is_allowed_metric_label("user_id"));
        assert!(!is_allowed_metric_label("device_id"));
        assert!(!is_allowed_metric_label("message_id"));
        assert!(!is_allowed_metric_label("file_id"));
        assert!(!is_allowed_metric_label("filename"));
        assert!(!is_allowed_metric_label("app_id"));
        assert!(!is_allowed_metric_label("tenant_id"));
    }

    #[test]
    fn database_backend_labels_cover_supported_backends() {
        assert_eq!(
            DatabaseBackendLabel::from_config_value("postgresql"),
            Some(DatabaseBackendLabel::Postgres)
        );
        assert_eq!(
            DatabaseBackendLabel::from_config_value("diesel"),
            Some(DatabaseBackendLabel::Postgres)
        );
        assert_eq!(
            DatabaseBackendLabel::from_config_value("mariadb"),
            Some(DatabaseBackendLabel::Mysql)
        );
        assert_eq!(
            DatabaseBackendLabel::from_config_value("sqlite3"),
            Some(DatabaseBackendLabel::Sqlite)
        );
        assert_eq!(
            DatabaseBackendLabel::from_config_value("mongo"),
            Some(DatabaseBackendLabel::Mongodb)
        );
        assert_eq!(
            DatabaseBackendLabel::from_config_value("scylla"),
            Some(DatabaseBackendLabel::Scylladb)
        );
        assert_eq!(
            DatabaseBackendLabel::from_config_value("fdb"),
            Some(DatabaseBackendLabel::Foundationdb)
        );
        assert_eq!(DatabaseBackendLabel::from_config_value("unknown"), None);
        assert_eq!(DatabaseBackendLabel::Postgres.as_str(), "postgres");
        assert_eq!(DatabaseBackendLabel::Mysql.as_str(), "mysql");
        assert_eq!(DatabaseBackendLabel::Sqlite.as_str(), "sqlite");
        assert_eq!(DatabaseBackendLabel::Mongodb.as_str(), "mongodb");
        assert_eq!(DatabaseBackendLabel::Scylladb.as_str(), "scylladb");
        assert_eq!(DatabaseBackendLabel::Foundationdb.as_str(), "foundationdb");
    }

    #[test]
    fn chat_type_normalization_uses_bounded_enum() {
        assert_eq!(normalize_chat_type("group"), "group");
        assert_eq!(normalize_chat_type("channel"), "channel");
        assert_eq!(normalize_chat_type("secret"), "secret");
        assert_eq!(normalize_chat_type("unknown-room-type"), "other");
    }

    #[test]
    fn scrubber_removes_sensitive_values() {
        let input = "Authorization: Bearer abc token=secret password=123456 phone=13800138000 email=a@example.com encryption_key=abcdef";
        let output = scrub_sensitive(input);

        assert!(!output.contains("abc"));
        assert!(!output.contains("secret"));
        assert!(!output.contains("123456"));
        assert!(!output.contains("13800138000"));
        assert!(!output.contains("a@example.com"));
        assert!(!output.contains("abcdef"));
        assert!(output.contains("Authorization: <redacted>"));
    }

    #[test]
    fn prometheus_label_values_are_escaped() {
        assert_eq!(
            escape_label_value("quote\"slash\\newline\n"),
            "quote\\\"slash\\\\newline\\n"
        );
    }

    #[test]
    fn histogram_buckets_are_monotonic() {
        let buckets = HistogramBuckets::rpc_latency_seconds();
        assert!(buckets.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(buckets.contains(&0.5));
    }
}
