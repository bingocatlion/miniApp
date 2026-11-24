//! f2 task 5.14: readiness — blocking probes decide 503, degraded ones keep 200.

use actix_web::{test as atest, web, App};
use futures_util::future::LocalBoxFuture;
use mp_server::health::{self, FnProbe, HealthProbes, ProbeState, ReadinessProbe};
use mp_server::middleware::{HttpRateLimitConfig, HttpRateLimiter};
use std::sync::Arc;
use std::time::Duration;

fn fixed(name: &'static str, state: ProbeState) -> Arc<dyn ReadinessProbe> {
    Arc::new(FnProbe::new(
        name,
        move || -> LocalBoxFuture<'static, ProbeState> {
            let s = state.clone();
            Box::pin(async move { s })
        },
    ))
}

fn healthy_except(name: &'static str, down: Arc<dyn ReadinessProbe>) -> HealthProbes {
    let mut probes: Vec<Arc<dyn ReadinessProbe>> = [
        "db",
        "migrations",
        "audit",
        "storage",
        "redis",
        "search",
        "analytics",
        "im",
    ]
    .into_iter()
    .filter(|n| *n != name)
    .map(|n| fixed(n, ProbeState::Ok))
    .collect();
    probes.push(down);
    HealthProbes(probes)
}

async fn get_ready(probes: HealthProbes) -> (u16, serde_json::Value) {
    let app = atest::init_service(
        App::new()
            .app_data(web::Data::new(probes))
            .configure(health::configure),
    )
    .await;
    let req = atest::TestRequest::get()
        .uri("/api/v1/health/ready")
        .to_request();
    let res = atest::call_service(&app, req).await;
    let status = res.status().as_u16();
    (status, atest::read_body_json(res).await)
}

#[actix_web::test]
async fn should_stay_ready_when_redis_down() {
    let (status, body) = get_ready(healthy_except(
        "redis",
        fixed("redis", ProbeState::Down("connection refused".into())),
    ))
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "degraded");
    assert_eq!(body["checks"]["redis"]["status"], "degraded");
    for key in [
        "db",
        "migrations",
        "audit",
        "storage",
        "search",
        "analytics",
        "im",
    ] {
        assert_eq!(body["checks"][key]["status"], "ok", "{key}");
    }
}

/// Real adapter health failures mark search degraded while readiness stays HTTP 200.
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
#[actix_web::test]
async fn should_stay_ready_when_the_selected_search_engine_is_down() {
    use mp_server::config::AppConfig;
    use mp_server::search::config::SearchBackend;
    use mp_server::startup::search_readiness_probe;

    let directory = tempfile::tempdir().unwrap();
    let settings = include_str!("../config/default.toml")
        .replace("http://localhost:8108", "http://127.0.0.1:1")
        .replace("http://localhost:7700", "http://127.0.0.1:1");
    std::fs::write(directory.path().join("default.toml"), settings).unwrap();
    let config = AppConfig::load_from(directory.path(), &Default::default()).unwrap();
    for (engine, name) in [
        #[cfg(feature = "search-typesense")]
        (SearchBackend::Typesense, "typesense"),
        #[cfg(feature = "search-meilisearch")]
        (SearchBackend::Meilisearch, "meilisearch"),
    ] {
        let client = config
            .search
            .client(engine)
            .await
            .expect("client creation does not require the engine");
        assert_eq!(client.backend_name(), name);
        let (status, body) = get_ready(healthy_except(
            "search",
            search_readiness_probe(Some(Arc::new(client))),
        ))
        .await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["status"], "degraded");
        assert_eq!(body["checks"]["search"]["status"], "degraded");
        assert_eq!(
            body["checks"]["search"]["error"],
            "search backend unavailable"
        );
    }
}

/// The none selection uses a disabled probe with no adapter client.
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
#[actix_web::test]
async fn should_report_disabled_without_a_search_client() {
    let (status, body) = get_ready(healthy_except(
        "search",
        mp_server::startup::search_readiness_probe(None),
    ))
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "ready");
    assert_eq!(body["checks"]["search"]["status"], "disabled");
}

#[actix_web::test]
async fn should_return_503_when_db_down() {
    // A real db probe against a pool whose server refuses connections (port 1, loopback).
    let manager = diesel::r2d2::ConnectionManager::<diesel::PgConnection>::new(
        "postgres://mp:x@127.0.0.1:1/mp_platform?sslmode=disable&connect_timeout=1",
    );
    let pool = diesel::r2d2::Pool::builder()
        .connection_timeout(Duration::from_millis(500))
        .build_unchecked(manager);
    let (status, body) = get_ready(healthy_except("db", health::db_probe(pool))).await;
    assert_eq!(status, 503, "{body}");
    assert_eq!(body["status"], "not_ready");
    assert_eq!(body["checks"]["db"]["status"], "down");
    let error = body["checks"]["db"]["error"].as_str().unwrap();
    assert!(
        !error.contains("mp:x@"),
        "no credentials in the error: {error}"
    );
}

#[actix_web::test]
async fn every_blocking_probe_fails_readiness() {
    for name in health::BLOCKING_PROBES {
        let (status, _) = get_ready(healthy_except(
            name,
            fixed(name, ProbeState::Down("x".into())),
        ))
        .await;
        assert_eq!(status, 503, "{name}");
    }
}

#[actix_web::test]
async fn live_is_200_and_health_skips_rate_limit() {
    let app = atest::init_service(
        App::new()
            .app_data(web::Data::new(HealthProbes::default()))
            .configure(health::configure)
            .wrap(HttpRateLimiter::new(HttpRateLimitConfig {
                window: Duration::from_secs(60),
                max_requests: 1,
            })),
    )
    .await;
    for _ in 0..5 {
        let req = atest::TestRequest::get()
            .uri("/api/v1/health/live")
            .to_request();
        let res = atest::call_service(&app, req).await;
        assert_eq!(res.status().as_u16(), 200);
    }
}
