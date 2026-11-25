//! Observe the selected notification bus through the real server's readiness endpoint.
#![cfg(feature = "diesel-backend")]

#[path = "support/adapter_startup.rs"]
mod adapter_startup;
#[cfg(feature = "mq-nats")]
#[path = "support/fixture_proxy.rs"]
mod fixture_proxy;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{fs, path::Path, time::Duration};

use adapter_startup::{serving_database, spawn_server};
#[cfg(feature = "mq-nats")]
use fixture_proxy::FixtureProxy;
use reqwest::Client;
use serde_json::Value;
use tokio::process::Child;

/// Return an unused loopback address for a server or proxy owned by the test.
fn unused_address() -> std::net::SocketAddr {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
}

/// Wait for one stable process to report the expected status and capture its last response.
async fn expect_ready(server: &mut Child, directory: &Path, port: u16, status: &str) {
    let endpoint = format!("http://127.0.0.1:{port}/api/v1/health/ready");
    let client = Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let mut last = Value::Null;
    let result = tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            assert!(
                server.try_wait().unwrap().is_none(),
                "{}",
                fs::read_to_string(directory.join("stderr.log")).unwrap()
            );
            if let Ok(response) = client.get(&endpoint).send().await {
                assert_eq!(response.status(), 200);
                last = response.json().await.unwrap();
                if last["checks"]["mq"]["status"] == status {
                    assert_eq!(
                        last["status"],
                        if status == "ok" { "ready" } else { "degraded" }
                    );
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(75)).await;
        }
    })
    .await;
    assert!(result.is_ok(), "expected mq {status}, last response {last}");
}

/// Boot offline, recover, lose the existing connection and recover without restarting the API.
#[cfg(feature = "mq-nats")]
#[tokio::test]
async fn should_serve_degraded_and_recover_when_nats_disconnects() {
    let fixture = std::env::var("MP_TEST_NATS_URL").expect("isolated NATS fixture");
    let upstream = reqwest::Url::parse(&fixture)
        .unwrap()
        .socket_addrs(|| Some(4222))
        .unwrap()[0];
    assert!(upstream.ip().is_loopback());
    let database = serving_database("nats_runtime");
    let directory = tempfile::tempdir().unwrap();
    let port = unused_address().port();
    let proxy = FixtureProxy::start(upstream).await;
    let address = proxy.address;
    proxy.stop().await;
    let url = format!("nats://{address}");
    let mut server = spawn_server(
        directory.path(),
        &database,
        port,
        &[("MQ_BACKEND", "nats"), ("NATS_URL", &url)],
    );

    expect_ready(&mut server, directory.path(), port, "degraded").await;
    let proxy = FixtureProxy::start_at(address, upstream).await;
    expect_ready(&mut server, directory.path(), port, "ok").await;
    proxy.stop().await;
    expect_ready(&mut server, directory.path(), port, "degraded").await;
    let proxy = FixtureProxy::start_at(address, upstream).await;
    assert_eq!(proxy.address, address);
    expect_ready(&mut server, directory.path(), port, "ok").await;
    proxy.stop().await;
    server.kill().await.unwrap();
}

/// The default in-process adapter remains available without a NATS endpoint.
#[tokio::test]
async fn should_report_basu_ready_without_nats() {
    let database = serving_database("basu_runtime");
    let directory = tempfile::tempdir().unwrap();
    let port = unused_address().port();
    let invalid_nats_url = "not a NATS address";
    let mut server = spawn_server(
        directory.path(),
        &database,
        port,
        &[("NATS_URL", invalid_nats_url)],
    );
    expect_ready(&mut server, directory.path(), port, "ok").await;
    server.kill().await.unwrap();
}
