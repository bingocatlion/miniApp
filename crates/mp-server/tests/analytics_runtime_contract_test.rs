//! Runtime analytics wiring tests against the configured adapter and real readiness evaluator.

/// With analytics disabled, readiness reports a disabled capability.
#[tokio::test]
async fn disabled_runtime_preserves_ready_service_status() {
    use mp_server::analytics::{AnalyticsBackend, AnalyticsRuntime};
    use mp_server::health::{evaluate, HealthProbes};
    let analytics = std::sync::Arc::new(
        AnalyticsRuntime::new(AnalyticsBackend::None, &Default::default()).unwrap(),
    );
    let status = evaluate(&HealthProbes(vec![analytics.readiness_probe()])).await;
    assert!(status.ready);
    assert_eq!(status.body["checks"]["analytics"]["status"], "disabled");
}

/// The configured runtime inputs are loaded through the existing alias precedence.
#[test]
fn reads_backend_connection_options_without_exposing_the_password() {
    use mp_server::config::AppConfig;
    use std::collections::HashMap;
    let directory = tempfile::tempdir().unwrap();
    let options = HashMap::from([
        ("ANALYTICS_DUCKDB_DIR".into(), "fixture/analytics".into()),
        ("CLICKHOUSE_DATABASE".into(), "analytics_fixture".into()),
        ("CLICKHOUSE_USER".into(), "test_reader".into()),
        (
            "CLICKHOUSE_PASSWORD".into(),
            "MP_SENTINEL_CH_TEST_ONLY".into(),
        ),
        ("CLICKHOUSE_CLUSTER".into(), "fixture-cluster".into()),
        ("CLICKHOUSE_URL".into(), "http://127.0.0.1:28123".into()),
    ]);
    let config = AppConfig::load_from(directory.path(), &options).unwrap();
    assert_eq!(config.analytics.duckdb.directory, "fixture/analytics");
    let clickhouse = config.analytics.clickhouse;
    assert_eq!(clickhouse.url, "http://127.0.0.1:28123");
    assert_eq!(clickhouse.database, "analytics_fixture");
    assert_eq!(clickhouse.user, "test_reader");
    assert_eq!(clickhouse.cluster.as_deref(), Some("fixture-cluster"));
    assert_eq!(clickhouse.password.expose(), "MP_SENTINEL_CH_TEST_ONLY");
    assert!(!format!("{clickhouse:?}").contains("MP_SENTINEL"));
}

#[cfg(feature = "analytics-clickhouse")]
#[tokio::test]
async fn unavailable_clickhouse_degrades_readiness_without_blocking_startup() {
    use mp_server::analytics::{AnalyticsBackend, AnalyticsRuntime};
    use mp_server::config::{AnalyticsConfig, ClickHouseConfig};
    use mp_server::health::{evaluate, HealthProbes};
    use std::sync::Arc;

    let config = AnalyticsConfig {
        clickhouse: ClickHouseConfig {
            url: "http://127.0.0.1:1".into(),
            ..ClickHouseConfig::default()
        },
        ..AnalyticsConfig::default()
    };
    let analytics = Arc::new(AnalyticsRuntime::new(AnalyticsBackend::ClickHouse, &config).unwrap());
    let status = evaluate(&HealthProbes(vec![analytics.readiness_probe()])).await;
    assert!(status.ready);
    assert_eq!(status.body["status"], "degraded");
    assert_eq!(status.body["checks"]["analytics"]["status"], "degraded");
}
