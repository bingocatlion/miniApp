//! Exercise retry exhaustion when a real NATS connection drops.

#![cfg(feature = "mq-nats")]

#[path = "support/fixture_proxy.rs"]
mod fixture_proxy;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use actix_web::body::to_bytes;
use fixture_proxy::FixtureProxy;
use mp_server::monitoring::SystemMetrics;
use mp_server::mq::{ErrorKind, MqBackend, MqClient, MqConfig, NatsConfig, RetryConfig};

static RETRY_LOG: RetryLog = RetryLog(AtomicUsize::new(0));

struct RetryLog(AtomicUsize);

impl log::Log for RetryLog {
    /// Count retry decisions emitted by this test's actual client.
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.target() == "mp_server::mq::retry" && metadata.level() == log::Level::Warn
    }

    /// Record one decision to make an additional attempt.
    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// This collector has no buffered output.
    fn flush(&self) {}
}

/// Three configured retries mean four attempts and one exported final failure.
#[tokio::test]
async fn should_retry_three_times_and_count_one_final_nats_failure() {
    log::set_logger(&RETRY_LOG).unwrap();
    log::set_max_level(log::LevelFilter::Warn);

    let fixture = std::env::var("MP_TEST_NATS_URL").expect("isolated NATS fixture");
    let upstream = reqwest::Url::parse(&fixture)
        .unwrap()
        .socket_addrs(|| Some(4222))
        .unwrap()[0];
    assert!(upstream.ip().is_loopback());
    let proxy = FixtureProxy::start(upstream).await;
    let address = proxy.address;
    let config = MqConfig::builder()
        .backend(MqBackend::Nats)
        .endpoint(format!("nats://{address}"))
        .nats(NatsConfig {
            use_jetstream: false,
            ..NatsConfig::default()
        })
        .retry(RetryConfig {
            max_attempts: 3,
            initial_backoff_ms: 15,
            max_backoff_ms: 40,
            backoff_multiplier: 2.0,
            jitter: 0.0,
            ..RetryConfig::default()
        })
        .build()
        .unwrap();
    let client = MqClient::new(config).await.unwrap();
    assert!(client.health_check().await.unwrap().healthy);
    let topic = format!("retry.{}", uuid::Uuid::new_v4().simple());
    client.send(&topic, b"before outage").await.unwrap();
    assert_eq!(nats_send_failure_count().await, 0);

    proxy.stop().await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while client.health_check().await.unwrap().healthy {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("NATS client observes disconnection");

    let started = Instant::now();
    let error = tokio::time::timeout(Duration::from_secs(2), client.send(&topic, b"offline"))
        .await
        .expect("retry is bounded")
        .expect_err("an offline broker cannot accept the publication");
    assert_eq!(error.kind(), ErrorKind::Connection);
    assert_eq!(RETRY_LOG.0.load(Ordering::Relaxed), 3);
    assert!(started.elapsed() >= Duration::from_millis(15 + 30 + 40));
    assert_eq!(nats_send_failure_count().await, 1);

    let error = client
        .send_batch(&topic, &[b"first", b"second"])
        .await
        .expect_err("an offline broker cannot accept the batch");
    assert_eq!(error.kind(), ErrorKind::Connection);
    assert_eq!(RETRY_LOG.0.load(Ordering::Relaxed), 6);
    assert_eq!(nats_send_failure_count().await, 2);

    let _proxy = FixtureProxy::start_at(address, upstream).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !client.health_check().await.unwrap().healthy {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("NATS client reconnects");
    client.send(&topic, b"after outage").await.unwrap();
    assert_eq!(nats_send_failure_count().await, 2);
}

/// Read the process aggregate from the same Prometheus response used by HTTP clients.
async fn nats_send_failure_count() -> u64 {
    let response = SystemMetrics::default().metrics_endpoint().await;
    let body = to_bytes(response.into_body()).await.unwrap();
    let text = std::str::from_utf8(&body).unwrap();
    text.lines()
        .find_map(|line| line.strip_prefix(r#"mp_mq_send_failures_total{backend="nats"} "#))
        .expect("NATS send failure series")
        .parse()
        .unwrap()
}
