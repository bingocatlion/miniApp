//! HTTP contract for standard rate-limit headers and the 1005 error envelope.

use actix_web::{test, web, App, HttpResponse};
use mp_server::middleware::{HttpRateLimitConfig, HttpRateLimiter};
use std::time::Duration;

#[actix_web::test]
async fn rate_limit_headers_test() {
    // given
    let app = test::init_service(
        App::new()
            .wrap(HttpRateLimiter::new(HttpRateLimitConfig {
                window: Duration::from_secs(60),
                max_requests: 1,
            }))
            .route(
                "/limited",
                web::get().to(|| async { HttpResponse::Ok().finish() }),
            ),
    )
    .await;

    // when: the first request is allowed and the second exceeds the quota
    let allowed =
        test::call_service(&app, test::TestRequest::get().uri("/limited").to_request()).await;
    let limited =
        test::call_service(&app, test::TestRequest::get().uri("/limited").to_request()).await;

    // then: both outcomes expose the standard fields; rejection uses code 1005.
    assert_eq!(
        allowed
            .headers()
            .get("RateLimit-Limit")
            .and_then(|value| value.to_str().ok()),
        Some("1")
    );
    assert_eq!(
        allowed
            .headers()
            .get("RateLimit-Remaining")
            .and_then(|value| value.to_str().ok()),
        Some("0")
    );
    assert!(allowed.headers().contains_key("RateLimit-Reset"));
    assert_eq!(
        limited.status(),
        actix_web::http::StatusCode::TOO_MANY_REQUESTS
    );
    assert!(limited.headers().contains_key("Retry-After"));
    assert_eq!(
        limited
            .headers()
            .get("RateLimit-Limit")
            .and_then(|value| value.to_str().ok()),
        Some("1")
    );
    assert_eq!(
        limited
            .headers()
            .get("RateLimit-Remaining")
            .and_then(|value| value.to_str().ok()),
        Some("0")
    );
    assert!(limited.headers().contains_key("RateLimit-Reset"));
    let body: serde_json::Value = test::read_body_json(limited).await;
    assert_eq!(body["code"], 1005);
}
