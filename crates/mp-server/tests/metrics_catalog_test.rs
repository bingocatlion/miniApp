//! The metrics endpoint exports the request, worker and outbox families registered for f2.

use actix_web::{test, web, App, ResponseError};
use mp_server::{
    errors::{ErrorCode, JsonApiError},
    middleware::HttpObservabilityMiddleware,
    monitoring::{self, SystemMetrics},
    worker::metrics,
};
use std::sync::Arc;

#[actix_web::test]
async fn metrics_catalog_reports_live_request_worker_and_outbox_samples() {
    let metrics = Arc::new(SystemMetrics::default());
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(metrics.clone()))
            .wrap(HttpObservabilityMiddleware::new(metrics))
            .configure(|cfg| monitoring::configure_with_path(cfg, "/metrics"))
            .route(
                "/v1/dist/apps/{id}",
                web::get().to(|| async {
                    JsonApiError::new(ErrorCode::ManifestTokenInvalid).error_response()
                }),
            ),
    )
    .await;
    metrics::set_lease_held("catalog_worker", true);
    metrics::inc_tick_errors("catalog_worker");
    metrics::set_outbox_pending("search", 3);

    let req = test::TestRequest::get()
        .uri("/v1/dist/apps/MP_SENTINEL_ROUTE?mt=MP_SENTINEL_REQUEST")
        .to_request();
    test::call_service(&app, req).await;
    let body =
        test::call_and_read_body(&app, test::TestRequest::get().uri("/metrics").to_request()).await;
    let output = std::str::from_utf8(&body).unwrap();
    for (family, kind) in [
        ("mp_http_requests_total", "counter"),
        ("mp_worker_lease_held", "gauge"),
        ("mp_worker_tick_errors_total", "counter"),
        ("mp_outbox_pending", "gauge"),
    ] {
        assert!(
            output.contains(&format!("# TYPE {family} {kind}")),
            "missing {family}"
        );
    }
    assert!(output
        .lines()
        .any(|line| line.starts_with("mp_http_requests_total{")
            && line.contains("surface=\"dist\"")
            && line.contains(&format!(
                "code=\"{}\"",
                ErrorCode::ManifestTokenInvalid.code()
            ))
            && line.contains("route=\"/v1/dist/apps/{id}\"")
            && line.ends_with(" 1")));
    for sample in [
        "mp_worker_lease_held{name=\"catalog_worker\"} 1",
        "mp_worker_tick_errors_total{name=\"catalog_worker\"} 1",
        "mp_outbox_pending{domain=\"search\"} 3",
    ] {
        assert!(
            output.lines().any(|line| line == sample),
            "missing {sample}"
        );
    }
    assert!(!output.contains("MP_SENTINEL_"));
}
