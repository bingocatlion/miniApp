//! f2 task 12.5: Redis unavailability scales local rate limits by instance count.

use actix_web::{test, web, App, HttpResponse};
use mp_server::middleware::{
    HttpRateLimitBackend, HttpRateLimitConfig, HttpRateLimiter, RateLimitBackendResult,
};
use std::sync::Arc;
use std::time::Duration;

#[actix_web::test]
async fn should_fallback_to_in_process_window_when_redis_down() {
    // given: Redis is selected but unavailable, and the service runs three instances.
    std::env::set_var("HTTP_RATE_LIMIT_BACKEND", "redis");
    std::env::set_var("MP_INSTANCE_COUNT", "3");
    std::env::set_var("HTTP_RATE_LIMIT_REDIS_URL", "redis://127.0.0.1:1");
    let limiter = HttpRateLimiter::from_env(HttpRateLimitConfig {
        window: Duration::from_secs(60),
        max_requests: 120,
    });
    let app = test::init_service(
        App::new()
            .wrap(limiter)
            .route("/", web::get().to(|| async { HttpResponse::Ok().finish() })),
    )
    .await;

    // when: one key consumes its per-instance share and sends one more request.
    for _ in 0..40 {
        let response =
            test::call_service(&app, test::TestRequest::get().uri("/").to_request()).await;
        assert_eq!(response.status(), actix_web::http::StatusCode::OK);
    }
    let limited = test::call_service(&app, test::TestRequest::get().uri("/").to_request()).await;

    // then: 120 global requests are divided across three instances.
    assert_eq!(
        limited.status(),
        actix_web::http::StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(limited.headers().get("RateLimit-Limit").unwrap(), "40");
    let body: serde_json::Value = test::read_body_json(limited).await;
    assert_eq!(body["code"], 1005);
}

struct UnavailableSharedBackend;

impl HttpRateLimitBackend for UnavailableSharedBackend {
    fn check(&self, _key: &str, _config: &HttpRateLimitConfig) -> RateLimitBackendResult {
        RateLimitBackendResult::Unavailable
    }

    fn cleanup_expired(&self, _window: Duration) {}

    fn active_window_count(&self) -> usize {
        0
    }
}

#[actix_web::test]
async fn should_fallback_after_shared_backend_fails_at_request_time() {
    // given: the shared backend starts in service but reports a runtime outage.
    let app = test::init_service(
        App::new()
            .wrap(HttpRateLimiter::with_backend_and_instance_count(
                HttpRateLimitConfig {
                    window: Duration::from_secs(60),
                    max_requests: 120,
                },
                Arc::new(UnavailableSharedBackend),
                3,
            ))
            .route("/", web::get().to(|| async { HttpResponse::Ok().finish() })),
    )
    .await;

    // when: one bucket sends 41 requests during the same window.
    for _ in 0..40 {
        let response =
            test::call_service(&app, test::TestRequest::get().uri("/").to_request()).await;
        assert_eq!(response.status(), actix_web::http::StatusCode::OK);
    }
    let limited = test::call_service(&app, test::TestRequest::get().uri("/").to_request()).await;

    // then: only the local share of the 120 request global limit is allowed.
    assert_eq!(
        limited.status(),
        actix_web::http::StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(limited.headers().get("RateLimit-Limit").unwrap(), "40");
    let body: serde_json::Value = test::read_body_json(limited).await;
    assert_eq!(body["code"], 1005);
}
