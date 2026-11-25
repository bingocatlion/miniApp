use actix_web::{test, web, App};
use mp_server::monitoring::SystemMetrics;

#[cfg(feature = "redis-cache")]
fn redis_url_from_env() -> Option<String> {
    std::env::var("MP_TEST_REDIS_URL")
        .or_else(|_| std::env::var("UPDATES_REDIS_URL"))
        .or_else(|_| std::env::var("REDIS_URL"))
        .ok()
}

async fn scrape_metrics(metrics: SystemMetrics) -> String {
    scrape_metrics_arc(std::sync::Arc::new(metrics)).await
}

async fn scrape_metrics_arc(metrics: std::sync::Arc<SystemMetrics>) -> String {
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(metrics))
            .configure(mp_server::monitoring::configure),
    )
    .await;
    let request = test::TestRequest::get().uri("/metrics").to_request();
    let response = test::call_service(&app, request).await;
    assert!(response.status().is_success());
    let body = test::read_body(response).await;
    std::str::from_utf8(&body)
        .expect("metrics response should be utf8")
        .to_string()
}

#[actix_web::test]
async fn redis_manual_backend_metrics_export_expected_series() {
    let metrics = SystemMetrics::default();
    metrics.record_redis_connection_attempt("ok", "standalone");
    metrics.record_redis_operation("set", "ok", "standalone", 1_200);
    metrics.record_redis_operation("get", "ok", "standalone", 900);
    metrics.record_redis_connection_attempt("timeout", "standalone");
    metrics.set_redis_circuit_open("standalone", true);

    let text = scrape_metrics(metrics).await;

    assert!(text.contains(
        "backend_redis_connection_attempts_total{status=\"ok\",redis_mode=\"standalone\"} 1"
    ));
    assert!(text.contains(
        "backend_redis_connection_attempts_total{status=\"timeout\",redis_mode=\"standalone\"} 1"
    ));
    assert!(text.contains(
        "backend_redis_operations_total{operation=\"set\",status=\"ok\",redis_mode=\"standalone\"} 1"
    ));
    assert!(text.contains(
        "backend_redis_operations_total{operation=\"get\",status=\"ok\",redis_mode=\"standalone\"} 1"
    ));
    assert!(text.contains("backend_redis_circuit_open{redis_mode=\"standalone\"} 1"));
}

/// Drives the shared client through a real connection failure and recovery in the server's metrics registry.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_export_circuit_recovery_after_the_redis_connection_resumes() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    use mp_server::cache::{RedisConfig, RetryConfig, UnifiedRedisClient};
    use tokio::net::{TcpListener, TcpStream};

    let fixture = redis_url_from_env().expect("isolated Redis fixture");
    let mut redis_url = reqwest::Url::parse(&fixture).unwrap();
    let upstream = redis_url.socket_addrs(|| Some(6379)).unwrap()[0];
    assert!(upstream.ip().is_loopback());
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    redis_url.set_host(Some("127.0.0.1")).unwrap();
    redis_url
        .set_port(Some(listener.local_addr().unwrap().port()))
        .unwrap();
    let connected = Arc::new(AtomicBool::new(false));
    let proxy = tokio::spawn({
        let connected = connected.clone();
        async move {
            while let Ok((mut client, _)) = listener.accept().await {
                if connected.load(Ordering::Acquire) {
                    tokio::spawn(async move {
                        if let Ok(mut redis) = TcpStream::connect(upstream).await {
                            let _ = tokio::io::copy_bidirectional(&mut client, &mut redis).await;
                        }
                    });
                }
            }
        }
    });
    let mut config = RedisConfig::standalone(redis_url.to_string());
    config.circuit_probe_interval_ms = 0;
    config.retry = RetryConfig {
        max_retries: 0,
        ..RetryConfig::default()
    };
    let client = UnifiedRedisClient::new_lazy(config).unwrap();
    let metrics = Arc::new(SystemMetrics::default());
    for _ in 0..5 {
        assert!(client
            .get_connection_with_system_metrics(Arc::clone(&metrics))
            .await
            .is_err());
    }
    let down = scrape_metrics_arc(Arc::clone(&metrics)).await;
    assert!(down.contains("backend_redis_circuit_open{redis_mode=\"standalone\"} 1"));
    assert!(down.contains(
        "backend_redis_connection_attempts_total{status=\"error\",redis_mode=\"standalone\"} 5"
    ));

    connected.store(true, Ordering::Release);
    let mut connection = client
        .get_connection_with_system_metrics(Arc::clone(&metrics))
        .await
        .unwrap();
    assert!(connection.ping().await.unwrap());
    let recovered = scrape_metrics_arc(metrics).await;
    assert!(recovered.contains("backend_redis_circuit_open{redis_mode=\"standalone\"} 0"));
    assert!(recovered.contains(
        "backend_redis_connection_attempts_total{status=\"ok\",redis_mode=\"standalone\"} 1"
    ));
    proxy.abort();
}

#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn redis_set_get_runtime_auto_populates_backend_metrics() {
    use std::sync::Arc;

    use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

    let Some(redis_url) = redis_url_from_env() else {
        eprintln!(
            "skip real Redis observability runtime test: set MP_TEST_REDIS_URL, UPDATES_REDIS_URL, or REDIS_URL"
        );
        return;
    };

    let client = match UnifiedRedisClient::new(RedisConfig::standalone(redis_url)).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("skip real Redis observability runtime test: Redis unavailable: {error:?}");
            return;
        }
    };

    let metrics = Arc::new(SystemMetrics::default());
    let mut conn = client
        .get_connection_with_system_metrics(Arc::clone(&metrics))
        .await
        .expect("Redis connection should be available after client creation");
    let key = format!("mp:observability:set-get:{}", uuid::Uuid::new_v4().simple());
    let value = "redis-observability-runtime";

    let set_cmd = CommandBuilder::set(&key, value).ex(60).build();
    conn.execute(&set_cmd)
        .await
        .expect("runtime Redis SET should succeed");
    let get_cmd = CommandBuilder::get(&key).build();
    let loaded: String = conn
        .execute_typed(&get_cmd)
        .await
        .expect("runtime Redis GET should succeed");
    assert_eq!(loaded, value);
    let del_cmd = CommandBuilder::del(&[key.as_str()]).build();
    let _ = conn.execute(&del_cmd).await;
    drop(conn);

    let text = scrape_metrics_arc(metrics).await;

    assert!(
        text.contains(
            "backend_redis_connection_attempts_total{status=\"ok\",redis_mode=\"standalone\"} 1"
        ),
        "Redis connection should automatically record backend_redis_connection_attempts_total, metrics:\n{text}"
    );
    assert!(
        text.contains(
            "backend_redis_operations_total{operation=\"set\",status=\"ok\",redis_mode=\"standalone\"} 1"
        ),
        "Redis SET should automatically record backend_redis_operations_total, metrics:\n{text}"
    );
    assert!(
        text.contains(
            "backend_redis_operations_total{operation=\"get\",status=\"ok\",redis_mode=\"standalone\"} 1"
        ),
        "Redis GET should automatically record backend_redis_operations_total, metrics:\n{text}"
    );
    assert!(
        text.contains(
            "backend_redis_operation_duration_seconds{operation=\"set\",status=\"ok\",redis_mode=\"standalone\"}"
        ),
        "Redis SET should automatically record backend_redis_operation_duration_seconds, metrics:\n{text}"
    );
    assert!(
        text.contains(
            "backend_redis_operation_duration_seconds{operation=\"get\",status=\"ok\",redis_mode=\"standalone\"}"
        ),
        "Redis GET should automatically record backend_redis_operation_duration_seconds, metrics:\n{text}"
    );
}

#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn redis_connection_pool_with_system_metrics_auto_populates_backend_metrics() {
    use std::sync::Arc;

    use mp_server::cache::{CommandBuilder, ConnectionPool, RedisConfig};

    let Some(redis_url) = redis_url_from_env() else {
        eprintln!(
            "skip real Redis pool observability runtime test: set MP_TEST_REDIS_URL, UPDATES_REDIS_URL, or REDIS_URL"
        );
        return;
    };

    let mut config = RedisConfig::standalone(redis_url);
    config.pool.min_idle = 0;
    config.pool.max_size = 2;
    let metrics = Arc::new(SystemMetrics::default());
    let pool =
        match ConnectionPool::from_config_with_system_metrics(config, Arc::clone(&metrics)).await {
            Ok(pool) => pool,
            Err(error) => {
                eprintln!(
                    "skip real Redis pool observability runtime test: Redis unavailable: {error:?}"
                );
                return;
            }
        };

    let key = format!("mp:observability:pool:{}", uuid::Uuid::new_v4().simple());
    let value = "redis-observability-pool-runtime";
    {
        let mut conn = pool
            .get()
            .await
            .expect("runtime Redis pool connection should succeed");
        conn.execute(&CommandBuilder::set(&key, value).ex(60).build())
            .await
            .expect("runtime Redis pool SET should succeed");
        let loaded: String = conn
            .execute_typed(&CommandBuilder::get(&key).build())
            .await
            .expect("runtime Redis pool GET should succeed");
        assert_eq!(loaded, value);
        let _ = conn
            .execute(&CommandBuilder::del(&[key.as_str()]).build())
            .await;
    }
    pool.close().await;

    let text = scrape_metrics_arc(metrics).await;
    assert!(
        text.contains(
            "backend_redis_connection_attempts_total{status=\"ok\",redis_mode=\"standalone\"} 1"
        ),
        "Redis pool should automatically record backend_redis_connection_attempts_total, metrics:\n{text}"
    );
    assert!(
        text.contains(
            "backend_redis_operations_total{operation=\"set\",status=\"ok\",redis_mode=\"standalone\"} 1"
        ),
        "Redis pool SET should automatically record backend_redis_operations_total, metrics:\n{text}"
    );
    assert!(
        text.contains(
            "backend_redis_operations_total{operation=\"get\",status=\"ok\",redis_mode=\"standalone\"} 1"
        ),
        "Redis pool GET should automatically record backend_redis_operations_total, metrics:\n{text}"
    );
}

#[cfg(feature = "redis-cache")]
fn redis_container_from_env() -> Option<String> {
    std::env::var("MP_TEST_REDIS_CONTAINER").ok()
}

#[cfg(feature = "redis-cache")]
fn run_docker_container_command(action: &str, container: &str) {
    let output = std::process::Command::new("docker")
        .arg(action)
        .arg(container)
        .output()
        .unwrap_or_else(|error| panic!("docker {action} {container} should run: {error}"));
    assert!(
        output.status.success(),
        "docker {action} {container} failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn redis_container_stop_start_recovers_circuit_metric() {
    use std::sync::Arc;
    use std::time::Duration;

    use mp_server::cache::{CommandBuilder, RedisConfig, RetryConfig, UnifiedRedisClient};

    let Some(redis_url) = redis_url_from_env() else {
        eprintln!(
            "skip Redis stop/start recovery test: set MP_TEST_REDIS_URL, UPDATES_REDIS_URL, or REDIS_URL"
        );
        return;
    };
    let Some(container) = redis_container_from_env() else {
        eprintln!("skip Redis stop/start recovery test: set MP_TEST_REDIS_CONTAINER");
        return;
    };

    let mut config = RedisConfig::standalone(redis_url);
    config.connection_timeout_secs = 1;
    config.circuit_probe_interval_ms = 0;
    config.retry = RetryConfig {
        max_retries: 0,
        initial_delay_ms: 1,
        max_delay_ms: 1,
        multiplier: 1.0,
    };
    let client = UnifiedRedisClient::new(config)
        .await
        .expect("Redis should be reachable before stop/start recovery test");
    let metrics = Arc::new(SystemMetrics::default());

    let mut conn = client
        .get_connection_with_system_metrics(Arc::clone(&metrics))
        .await
        .expect("initial Redis connection should succeed");
    let key = format!(
        "mp:observability:recovery:{}",
        uuid::Uuid::new_v4().simple()
    );
    conn.execute(&CommandBuilder::set(&key, "before-stop").ex(60).build())
        .await
        .expect("initial Redis SET should succeed");
    drop(conn);

    run_docker_container_command("stop", &container);
    let mut stopped_failures = 0usize;
    for _ in 0..5 {
        let result = client
            .get_connection_with_system_metrics(Arc::clone(&metrics))
            .await;
        if result.is_err() {
            stopped_failures += 1;
        }
    }
    let stopped_text = scrape_metrics_arc(Arc::clone(&metrics)).await;
    run_docker_container_command("start", &container);

    assert_eq!(
        stopped_failures, 5,
        "Redis connection should fail while the container is stopped"
    );
    assert!(
        stopped_text.contains("backend_redis_circuit_open{redis_mode=\"standalone\"} 1"),
        "stopped Redis container should open circuit metric:\n{stopped_text}"
    );

    let mut recovered = None;
    for _ in 0..30 {
        match client
            .get_connection_with_system_metrics(Arc::clone(&metrics))
            .await
        {
            Ok(conn) => {
                recovered = Some(conn);
                break;
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    }
    let mut conn = recovered.expect("Redis circuit should recover after container restart");
    conn.execute(&CommandBuilder::set(&key, "after-start").ex(60).build())
        .await
        .expect("Redis SET should succeed after container restart");
    let _ = conn
        .execute(&CommandBuilder::del(&[key.as_str()]).build())
        .await;

    let text = scrape_metrics_arc(metrics).await;
    assert!(
        text.contains("backend_redis_circuit_open{redis_mode=\"standalone\"} 0"),
        "restarted Redis container should close circuit metric:\n{text}"
    );
}
