//! HTTP observability middleware.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use actix_web::{
    body::MessageBody,
    dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform},
    Error,
};
use futures_util::future::{ok, LocalBoxFuture, Ready};

use crate::monitoring::SystemMetrics;

#[derive(Clone)]
pub struct HttpObservabilityMiddleware {
    metrics: Arc<SystemMetrics>,
}

impl HttpObservabilityMiddleware {
    pub fn new(metrics: Arc<SystemMetrics>) -> Self {
        Self { metrics }
    }
}

impl<S, B> Transform<S, ServiceRequest> for HttpObservabilityMiddleware
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: MessageBody + 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type InitError = ();
    type Transform = HttpObservabilityService<S>;
    type Future = Ready<Result<Self::Transform, Self::InitError>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ok(HttpObservabilityService {
            service: Rc::new(service),
            metrics: Arc::clone(&self.metrics),
        })
    }
}

pub struct HttpObservabilityService<S> {
    service: Rc<S>,
    metrics: Arc<SystemMetrics>,
}

impl<S, B> Service<ServiceRequest> for HttpObservabilityService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: MessageBody + 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        let service = Rc::clone(&self.service);
        let metrics = Arc::clone(&self.metrics);
        let method = req.method().as_str().to_string();
        let route = request_route(&req);
        let request_body_bytes =
            content_length(req.headers().get(actix_web::http::header::CONTENT_LENGTH));
        let started_at = Instant::now();

        metrics.http_request_started(&route);
        metrics.record_http_rate_limit_hit(&route);

        Box::pin(async move {
            let result = service.call(req).await;
            let duration_us = started_at.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;

            match result {
                Ok(response) => {
                    let status = response.status().as_u16();
                    let response_body_bytes = response
                        .headers()
                        .get(actix_web::http::header::CONTENT_LENGTH)
                        .and_then(|value| value.to_str().ok())
                        .and_then(|value| value.parse::<u64>().ok())
                        .unwrap_or(0);
                    metrics.http_request_finished(
                        &method,
                        &route,
                        status,
                        duration_us,
                        request_body_bytes,
                        response_body_bytes,
                    );
                    Ok(response)
                }
                Err(error) => {
                    metrics.http_request_finished(
                        &method,
                        &route,
                        500,
                        duration_us,
                        request_body_bytes,
                        0,
                    );
                    Err(error)
                }
            }
        })
    }
}

fn request_route(req: &ServiceRequest) -> String {
    req.match_pattern()
        .or_else(|| {
            req.match_name()
                .map(|name| format!("/named/{}", normalize_named_route(&name)))
        })
        .unwrap_or_else(|| normalize_unknown_path(req.path()))
}

fn normalize_unknown_path(path: &str) -> String {
    let mut route = String::new();
    for segment in path.split('/') {
        if segment.is_empty() {
            continue;
        }
        route.push('/');
        if looks_like_identifier(segment) {
            route.push_str("{id}");
        } else {
            route.push_str(segment);
        }
    }

    if route.is_empty() {
        "/".to_string()
    } else if route.len() > 128 {
        "/other".to_string()
    } else {
        route
    }
}

fn looks_like_identifier(segment: &str) -> bool {
    segment.len() >= 8
        && segment
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() || ch == '-')
}

fn normalize_named_route(name: &str) -> String {
    name.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

fn content_length(value: Option<&actix_web::http::header::HeaderValue>) -> u64 {
    value
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::{test, web, App, HttpResponse};

    #[actix_web::test]
    async fn http_observability_records_success_and_404_without_query_labels() {
        let metrics = Arc::new(SystemMetrics::default());
        let app = test::init_service(
            App::new()
                .wrap(HttpObservabilityMiddleware::new(Arc::clone(&metrics)))
                .route("/api/v1/users/{id}", web::get().to(HttpResponse::Ok)),
        )
        .await;

        let ok_request = test::TestRequest::get()
            .uri("/api/v1/users/12345678?token=secret")
            .to_request();
        let ok_response = test::call_service(&app, ok_request).await;
        assert!(ok_response.status().is_success());

        let missing_request = test::TestRequest::get()
            .uri("/api/v1/missing?token=secret")
            .to_request();
        let missing_response = test::call_service(&app, missing_request).await;
        assert_eq!(
            missing_response.status(),
            actix_web::http::StatusCode::NOT_FOUND
        );

        let mut output = String::new();
        metrics.http.append_prometheus_metrics(&mut output);

        assert!(output.contains(
            "backend_http_requests_total{method=\"GET\",route=\"/api/v1/users/{id}\",status=\"200\"} 1"
        ));
        assert!(output.contains(
            "backend_http_requests_total{method=\"GET\",route=\"/api/v1/missing\",status=\"404\"} 1"
        ));
        assert!(!output.contains("secret"));
        assert!(!output.contains("12345678"));
    }
}
