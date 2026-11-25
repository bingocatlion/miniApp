//! Exercise optional adapter startup and loss of established connections through the API.

#![cfg(all(
    feature = "diesel-backend",
    any(
        feature = "redis-cache",
        feature = "search-typesense",
        feature = "search-meilisearch",
        feature = "analytics-clickhouse"
    )
))]

#[path = "support/adapter_startup.rs"]
mod adapter_startup;
#[cfg(feature = "analytics-clickhouse")]
#[path = "support/analytics_clickhouse.rs"]
mod analytics_clickhouse;
#[path = "support/fixture_proxy.rs"]
mod fixture_proxy;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{net::SocketAddr, path::Path, time::Duration};

use adapter_startup::{serving_database, spawn_server};
use fixture_proxy::FixtureProxy;
use serde_json::Value;
use tokio::process::Child;

/// Resolve an explicitly provided, disposable loopback dependency.
fn fixture_endpoint(variable: &str) -> reqwest::Url {
    let input = std::env::var(variable).expect(variable);
    let url = reqwest::Url::parse(&input).expect("valid adapter fixture URL");
    assert_eq!(url.host_str(), Some("127.0.0.1"));
    url
}

/// Poll one unchanged API process until the selected probe reports the expected state.
async fn expect_ready(
    server: &mut Child,
    directory: &Path,
    port: u16,
    probe: &str,
    expected: &str,
) {
    let url = format!("http://127.0.0.1:{port}/api/v1/health/ready");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let mut last = Value::Null;
    let result = tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            assert!(
                server.try_wait().unwrap().is_none(),
                "{}",
                std::fs::read_to_string(directory.join("stderr.log")).unwrap()
            );
            if let Ok(response) = client.get(&url).send().await {
                let status = response.status();
                last = response.json().await.unwrap();
                assert_eq!(status, 200, "{last}");
                for required in ["db", "migrations", "storage"] {
                    assert_eq!(last["checks"][required]["status"], "ok", "{last}");
                }
                if last["checks"][probe]["status"] == expected {
                    let overall = if expected == "ok" {
                        "ready"
                    } else {
                        "degraded"
                    };
                    assert_eq!(last["status"], overall, "{last}");
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(75)).await;
        }
    })
    .await;
    assert!(result.is_ok(), "expected {probe}={expected}, last {last}");
}

/// Verify offline startup, recovery and a later transport outage on the same process.
async fn assert_recovery(
    probe: &str,
    mut endpoint: reqwest::Url,
    endpoint_variable: &str,
    settings: &[(&str, &str)],
) {
    let upstream: SocketAddr = endpoint.socket_addrs(|| None).unwrap()[0];
    let proxy = FixtureProxy::start(upstream).await;
    let address = proxy.address;
    proxy.stop().await;
    endpoint.set_port(Some(address.port())).unwrap();
    let mut settings = settings.to_vec();
    settings.push((endpoint_variable, endpoint.as_str()));

    let database = serving_database(probe);
    let directory = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut server = spawn_server(directory.path(), &database, port, &settings);
    expect_ready(&mut server, directory.path(), port, probe, "degraded").await;

    let proxy = FixtureProxy::start_at(address, upstream).await;
    expect_ready(&mut server, directory.path(), port, probe, "ok").await;
    proxy.stop().await;
    expect_ready(&mut server, directory.path(), port, probe, "degraded").await;
    let proxy = FixtureProxy::start_at(address, upstream).await;
    expect_ready(&mut server, directory.path(), port, probe, "ok").await;
    server.kill().await.unwrap();
    proxy.stop().await;
}

/// Check the production search selector, adapter credentials and probe on a disposable fixture.
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
async fn assert_search_recovery(backend: &str, prefix: &str) {
    let endpoint = fixture_endpoint(&format!("MP_TEST_{prefix}_URL"));
    let key = std::env::var(format!("MP_TEST_{prefix}_API_KEY")).expect("search fixture key");
    assert_recovery(
        "search",
        endpoint,
        "SEARCH_URL",
        &[("SEARCH_ENGINE", backend), ("SEARCH_API_KEY", &key)],
    )
    .await;
}

/// The live Redis pool detects a closed connection and recovers on the same API process.
#[cfg(feature = "redis-cache")]
#[tokio::test]
async fn should_stay_ready_and_recover_after_redis_outages() {
    assert_recovery(
        "redis",
        fixture_endpoint("MP_TEST_REDIS_URL"),
        "REDIS_URL",
        &[("CACHE_BACKEND", "redis"), ("REDIS_MODE", "standalone")],
    )
    .await;
}

/// An established Typesense client observes a broken transport and reconnects.
#[cfg(feature = "search-typesense")]
#[tokio::test]
async fn should_stay_ready_and_recover_after_typesense_outages() {
    assert_search_recovery("typesense", "TYPESENSE").await;
}

/// The same API and probe lifecycle applies to Meilisearch.
#[cfg(feature = "search-meilisearch")]
#[tokio::test]
async fn should_stay_ready_and_recover_after_meilisearch_outages() {
    assert_search_recovery("meilisearch", "MEILISEARCH").await;
}

/// A ClickHouse store initializes after recovery and remains retryable after losing its socket.
#[cfg(feature = "analytics-clickhouse")]
#[tokio::test]
async fn should_stay_ready_and_recover_after_clickhouse_outages() {
    let endpoint = fixture_endpoint("MP_TEST_CLICKHOUSE_URL");
    let (admin, _client, database) = analytics_clickhouse::fixture().await;
    let user = std::env::var("MP_TEST_CLICKHOUSE_USER").unwrap_or_else(|_| "default".into());
    let password = std::env::var("MP_TEST_CLICKHOUSE_PASSWORD").unwrap_or_default();
    assert_recovery(
        "analytics",
        endpoint,
        "CLICKHOUSE_URL",
        &[
            ("ANALYTICS_BACKEND", "clickhouse"),
            ("CLICKHOUSE_DATABASE", &database),
            ("CLICKHOUSE_USER", &user),
            ("CLICKHOUSE_PASSWORD", &password),
        ],
    )
    .await;
    analytics_clickhouse::cleanup(admin, &database).await;
}
