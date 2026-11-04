//! f2 task 12.2: the public and OAuth surfaces enforce the default per-IP quota.

use actix_web::{test, web, App, HttpResponse};
use mp_contract::Surface;
use mp_server::middleware::{HttpRateLimitConfig, HttpRateLimiter};
use mp_server::roles::Surface as RoleSurface;
use mp_server::surfaces::{self, SurfaceChains};
use std::collections::BTreeSet;

fn mount_probe(surface: Surface, _prefix: &str, cfg: &mut web::ServiceConfig) {
    if matches!(surface, Surface::Public | Surface::Oauth) {
        cfg.route(
            "/probe",
            web::get().to(|| async { HttpResponse::Ok().finish() }),
        );
    }
}

async fn assert_121st_request_is_limited(uri: &str, expect_oauth_fields: bool) {
    // given
    let served = BTreeSet::from([RoleSurface::Public, RoleSurface::OAuth]);
    let app = test::init_service(
        App::new()
            .configure(|cfg| {
                surfaces::configure(cfg, &served, &SurfaceChains::offline(), mount_probe)
            })
            .wrap(HttpRateLimiter::new(HttpRateLimitConfig::default())),
    )
    .await;

    // when: 120 requests from the same test client IP are followed by the 121st
    for request_number in 1..=120 {
        let response =
            test::call_service(&app, test::TestRequest::get().uri(uri).to_request()).await;
        assert_eq!(
            response.status(),
            actix_web::http::StatusCode::OK,
            "request {request_number} should remain within the 120 request quota"
        );
    }
    let response = test::call_service(&app, test::TestRequest::get().uri(uri).to_request()).await;

    // then
    assert_eq!(
        response.status(),
        actix_web::http::StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        response
            .headers()
            .get("RateLimit-Limit")
            .and_then(|value| value.to_str().ok()),
        Some("120")
    );
    assert_eq!(
        response
            .headers()
            .get("RateLimit-Remaining")
            .and_then(|value| value.to_str().ok()),
        Some("0")
    );
    assert!(response.headers().contains_key("Retry-After"));
    let body: serde_json::Value = test::read_body_json(response).await;
    assert_eq!(body["code"], 1005);
    if expect_oauth_fields {
        assert_eq!(body["error"], "slow_down");
        assert!(body["error_description"].is_string());
    }
}

#[actix_web::test]
async fn should_return_1005_on_121st_request_from_same_ip() {
    assert_121st_request_is_limited("/api/v1/public/probe", false).await;
}

#[actix_web::test]
async fn should_apply_ip_quota_to_oauth_center() {
    assert_121st_request_is_limited("/oauth2/probe", true).await;
}
