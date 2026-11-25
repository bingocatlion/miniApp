//! Exercises Redis startup and recovery through the real server's HTTP readiness endpoint.
#![cfg(all(feature = "diesel-backend", feature = "redis-cache"))]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{
    fs,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

#[path = "support/adapter_startup.rs"]
mod adapter_startup;

use adapter_startup::{serving_database, spawn_server};
use tokio::net::{TcpListener, TcpStream};

/// A real server stays ready when Redis starts offline, then sees a real Redis PING recover.
#[tokio::test]
async fn should_serve_degraded_and_recover_when_redis_becomes_reachable() {
    // given
    let database_url = serving_database("redis_startup_runtime");
    let fixture = std::env::var("MP_TEST_REDIS_URL")
        .or_else(|_| std::env::var("REDIS_URL"))
        .expect("isolated Redis fixture");
    let mode = std::env::var("MP_TEST_REDIS_MODE").unwrap_or_else(|_| "standalone".into());
    let mut redis_url = reqwest::Url::parse(&fixture).unwrap();
    let upstream = redis_url.socket_addrs(|| Some(6379)).unwrap()[0];
    assert!(upstream.ip().is_loopback());
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    redis_url.set_host(Some("127.0.0.1")).unwrap();
    redis_url
        .set_port(Some(listener.local_addr().unwrap().port()))
        .unwrap();
    let reachable = Arc::new(AtomicBool::new(false));
    let proxy = tokio::spawn({
        let reachable = reachable.clone();
        async move {
            while let Ok((mut client, _)) = listener.accept().await {
                if reachable.load(Ordering::Acquire) {
                    tokio::spawn(async move {
                        if let Ok(mut redis) = TcpStream::connect(upstream).await {
                            let _ = tokio::io::copy_bidirectional(&mut client, &mut redis).await;
                        }
                    });
                }
            }
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut server = spawn_server(
        dir.path(),
        &database_url,
        port,
        &[
            ("CACHE_BACKEND", "redis"),
            ("REDIS_URL", redis_url.as_str()),
            ("REDIS_MODE", &mode),
        ],
    );
    let endpoint = format!("http://127.0.0.1:{port}/api/v1/health/ready");
    let client = reqwest::Client::new();

    // when / then
    for (redis_online, expected) in [(false, "degraded"), (true, "ok")] {
        reachable.store(redis_online, Ordering::Release);
        let response = tokio::time::timeout(Duration::from_secs(10), async {
            let mut timer = tokio::time::interval(Duration::from_millis(50));
            loop {
                timer.tick().await;
                assert!(
                    server.try_wait().unwrap().is_none(),
                    "{}",
                    fs::read_to_string(dir.path().join("stderr.log")).unwrap()
                );
                if let Ok(response) = client.get(&endpoint).send().await {
                    break response;
                }
            }
        })
        .await
        .expect("the API should be reachable");
        let status = response.status();
        let body: serde_json::Value = response.json().await.unwrap();
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["checks"]["redis"]["status"], expected, "{body}");
        let overall = if redis_online { "ready" } else { "degraded" };
        assert_eq!(body["status"], overall, "{body}");
    }
    let startup_log = fs::read_to_string(dir.path().join("stdout.log")).unwrap();
    assert!(
        startup_log.lines().any(|line| {
            line.contains("configured platform Redis cache") && line.contains(&mode)
        }),
        "the process should select the requested Redis topology {mode}"
    );
    server.kill().await.unwrap();
    proxy.abort();
}
