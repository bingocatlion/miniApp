//! HTTP observability middleware.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use actix_web::{
    body::MessageBody,
    dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform},
    Error, HttpMessage, HttpRequest,
};
use futures_util::future::{ok, LocalBoxFuture, Ready};

use super::{auth::AuthenticatedUser, tenant::TenantContext};
use crate::errors::{ErrorCode, ResponseCode};
use crate::monitoring::SystemMetrics;
use crate::surfaces::{
    self,
    console::ConsolePrincipal,
    credentials::{Credential, CredentialKind},
};
use mp_contract::server::MountedMethod;
use tracing::Instrument;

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

        let access = RequestAccess::new(req.request());
        let span = tracing::info_span!("http_request", request_id = %access.request_id);
        mp_observability::propagation::set_remote_parent(&span, &access.trace_headers);

        Box::pin(
            async move {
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
                        let code = response
                            .response()
                            .extensions()
                            .get::<ResponseCode>()
                            .map_or_else(|| fallback_code(status), |c| c.0);
                        let route_pattern = response.request().match_pattern();
                        metrics.http.record_platform_request(
                            access.surface,
                            route_pattern.as_deref().unwrap_or("/other"),
                            &method,
                            status,
                            code,
                            duration_us,
                        );
                        access.log(Some(response.request()), status, code, duration_us);
                        Ok(response)
                    }
                    Err(error) => {
                        let status = error.as_response_error().status_code().as_u16();
                        metrics.http_request_finished(
                            &method,
                            &route,
                            status,
                            duration_us,
                            request_body_bytes,
                            0,
                        );
                        let code = fallback_code(status);
                        metrics.http.record_platform_request(
                            access.surface,
                            "/other",
                            &method,
                            status,
                            code,
                            duration_us,
                        );
                        access.log(None, status, code, duration_us);
                        Err(error)
                    }
                }
            }
            .instrument(span),
        )
    }
}

/// Bounded metadata captured before routing and enriched with verified identity after dispatch.
struct RequestAccess {
    op: &'static str,
    surface: &'static str,
    role: String,
    request_id: String,
    trace_id: String,
    span_id: String,
    trace_headers: std::collections::HashMap<String, String>,
}

impl RequestAccess {
    /// Uses contract metadata and validated ids only. The raw URI and credentials are never logged.
    fn new(req: &HttpRequest) -> Self {
        let path = req.path();
        let surface = surfaces::SURFACE_PREFIXES
            .iter()
            .find_map(|(surface, prefix)| {
                (path == *prefix
                    || path
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with('/')))
                .then_some(*surface)
            });
        let op = surface
            .and_then(|surface| catalog_operation(req, surface))
            .unwrap_or_else(|| match path {
                "/api/v1/health/ready" => "health.ready",
                "/api/v1/health/live" => "health.live",
                "/api/v1/version" => "platform.version",
                "/metrics" => "platform.metrics",
                _ => "http.unmatched",
            });
        let mut trace_headers = std::collections::HashMap::new();
        let trace_id = req
            .headers()
            .get("traceparent")
            .and_then(|h| h.to_str().ok())
            .and_then(|h| {
                let (trace, _, _) = mp_observability::propagation::parse_traceparent(h)?;
                trace_headers.insert("traceparent".to_string(), h.to_string());
                Some(trace)
            })
            .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
        Self {
            op,
            surface: surface.map(surfaces::surface_name).unwrap_or("internal"),
            role: req
                .app_data::<actix_web::web::Data<crate::config::AppConfig>>()
                .map(|cfg| cfg.runtime.role.clone())
                .unwrap_or_else(|| "api".into()),
            request_id: req
                .extensions()
                .get::<super::request_id::RequestId>()
                .map(|id| id.0.clone())
                .unwrap_or_else(|| uuid::Uuid::now_v7().to_string()),
            trace_id,
            span_id: uuid::Uuid::new_v4().simple().to_string()[..16].to_string(),
            trace_headers,
        }
    }

    /// Emits one event for the response. The shared sink hashes the identity references.
    fn log(&self, req: Option<&HttpRequest>, status: u16, code: i32, duration_us: u64) {
        let extensions = req.map(HttpMessage::extensions);
        let op = extensions
            .as_ref()
            .and_then(|e| e.get::<MountedMethod>())
            .map_or(self.op, |mounted| mounted.0);
        let (tenant, principal_kind, principal_ref) = extensions
            .as_ref()
            .map(|e| request_identity(e, self.surface))
            .unwrap_or_else(|| ("anonymous".into(), "anonymous", "anonymous".into()));
        let app_id = req
            .and_then(|r| {
                let params = r.match_info();
                params.get("appId").or_else(|| params.get("app_id"))
            })
            .filter(|id| {
                id.len() <= 64
                    && id.strip_prefix("mp_app_").is_some_and(|suffix| {
                        !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
                    })
            })
            .unwrap_or("none");
        let outcome = match status {
            409 => "conflict",
            400..=499 => "denied",
            500..=599 => "error",
            _ => "ok",
        };
        tracing::info!(
            target: "mp_http_access",
            role = self.role.as_str(),
            module = format_args!("mp-{}", op.split('.').next().unwrap_or("http")),
            http_trace_id = self.trace_id.as_str(),
            http_span_id = self.span_id.as_str(),
            request_id = self.request_id.as_str(),
            surface = self.surface,
            tenant_ref = tenant.as_str(),
            principal_kind,
            principal_ref = principal_ref.as_str(),
            app_id,
            op,
            outcome,
            http_code = code,
            latency_ms = duration_us as f64 / 1000.0,
            "HTTP request completed"
        );
    }
}

/// Finds a catalog method when middleware responds before the mounted handler can set its id.
fn catalog_operation(req: &HttpRequest, surface: mp_contract::Surface) -> Option<&'static str> {
    use mp_contract::HttpMethod;
    let method = match req.method().as_str() {
        "GET" => HttpMethod::Get,
        "POST" => HttpMethod::Post,
        "PUT" => HttpMethod::Put,
        "PATCH" => HttpMethod::Patch,
        "DELETE" => HttpMethod::Delete,
        _ => return None,
    };
    // OIDC discovery has its own absolute path.
    let path = req
        .path()
        .strip_prefix(surface.prefix())
        .filter(|path| path.is_empty() || path.starts_with('/'))
        .unwrap_or(req.path());
    mp_contract::ROUTED_METHODS
        .iter()
        .filter(|m| m.method == method && m.surface == surface)
        .find(|m| m.path == path)
        .or_else(|| {
            mp_contract::ROUTED_METHODS
                .iter()
                .filter(|m| m.method == method && m.surface == surface && m.path.contains('{'))
                .find(|m| path_matches(m.path, path))
        })
        .map(|m| m.id)
}

/// Matches a catalog template where a parameter consumes one nonempty path segment.
fn path_matches(template: &str, path: &str) -> bool {
    let mut segments = path.split('/');
    template.split('/').all(|part| {
        segments.next().is_some_and(|segment| {
            part == segment || (!segment.is_empty() && part.starts_with('{') && part.ends_with('}'))
        })
    }) && segments.next().is_none()
}

/// Reads only identity values produced by credential and tenancy middleware.
fn request_identity(
    extensions: &actix_web::dev::Extensions,
    surface: &str,
) -> (String, &'static str, String) {
    let credential = extensions.get::<Credential>();
    let console = extensions.get::<ConsolePrincipal>();
    let user = extensions.get::<AuthenticatedUser>();
    let tenant = extensions
        .get::<TenantContext>()
        .map(|c| c.tenant_id)
        .or_else(|| console.map(|p| p.tenant_id))
        .or_else(|| credential.and_then(|c| c.tenant_id))
        .or_else(|| user.map(|u| u.tenant_id))
        .map_or_else(
            || "anonymous".into(),
            |id| {
                if id.is_nil() {
                    "system".into()
                } else {
                    id.to_string()
                }
            },
        );
    let (kind, subject) = if let Some(c) = credential {
        let kind = match c.kind {
            CredentialKind::HostSignature | CredentialKind::ManifestToken => "host_app",
            CredentialKind::DeviceSession => "end_user",
            CredentialKind::OAuthBearer if c.subject.starts_with("u:") => "end_user",
            CredentialKind::OAuthClientAuth | CredentialKind::OAuthBearer => "client",
        };
        (kind, c.subject.clone())
    } else if let Some(user) = user {
        let kind = match surface {
            "admin" => "operator",
            "tenant" => "tenant_staff",
            "dev" => "developer",
            _ => "end_user",
        };
        (kind, user.user_id.to_string())
    } else {
        ("anonymous", "anonymous".into())
    };
    (tenant, kind, subject)
}

/// Maps framework responses without a business envelope to the nearest platform code.
fn fallback_code(status: u16) -> i32 {
    match status {
        200..=399 => 0,
        401 => ErrorCode::TokenInvalid.code(),
        403 => ErrorCode::PermissionDenied.code(),
        404 => ErrorCode::ResourceNotFound.code(),
        429 => ErrorCode::RateLimited.code(),
        503 => ErrorCode::ServiceUnavailable.code(),
        400..=499 => ErrorCode::InvalidParams.code(),
        _ => ErrorCode::General.code(),
    }
}

fn request_route(req: &ServiceRequest) -> String {
    req.match_pattern()
        .or_else(|| {
            req.match_name()
                .map(|name| format!("/named/{}", normalize_named_route(name)))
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
    use actix_web::{test as atest, web, App, HttpResponse};

    #[actix_web::test]
    async fn http_observability_records_success_and_404_without_query_labels() {
        let metrics = Arc::new(SystemMetrics::default());
        let app = atest::init_service(
            App::new()
                .wrap(HttpObservabilityMiddleware::new(Arc::clone(&metrics)))
                .route("/api/v1/users/{id}", web::get().to(HttpResponse::Ok)),
        )
        .await;

        let ok_request = atest::TestRequest::get()
            .uri("/api/v1/users/12345678?token=secret")
            .to_request();
        let ok_response = atest::call_service(&app, ok_request).await;
        assert!(ok_response.status().is_success());

        let missing_request = atest::TestRequest::get()
            .uri("/api/v1/missing?token=secret")
            .to_request();
        let missing_response = atest::call_service(&app, missing_request).await;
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

    /// The access log classifies verified user and credential identities by surface.
    #[test]
    fn selects_verified_identity_and_preserves_system_tenant_label() {
        let mut extensions = actix_web::dev::Extensions::new();
        extensions.insert(AuthenticatedUser {
            user_id: 19,
            tenant_id: uuid::Uuid::nil(),
        });
        for (surface, kind) in [
            ("admin", "operator"),
            ("tenant", "tenant_staff"),
            ("dev", "developer"),
            ("internal", "end_user"),
        ] {
            assert_eq!(
                request_identity(&extensions, surface),
                ("system".into(), kind, "19".into())
            );
        }

        let tenant_id = uuid::Uuid::now_v7();
        extensions.insert(TenantContext {
            tenant_id,
            tenant_domain: "demo".into(),
            tenant_status: "active".into(),
            is_system_admin: false,
        });
        for (kind, stable_ref, want) in [
            (CredentialKind::HostSignature, "host-demo", "host_app"),
            (CredentialKind::DeviceSession, "session-demo", "end_user"),
            (CredentialKind::OAuthBearer, "u:19", "end_user"),
            (CredentialKind::OAuthBearer, "client-demo", "client"),
            (CredentialKind::OAuthClientAuth, "client-demo", "client"),
        ] {
            extensions.insert(Credential {
                kind,
                tenant_id: None,
                subject: stable_ref.into(),
                scopes: Default::default(),
            });
            assert_eq!(
                request_identity(&extensions, "oauth"),
                (tenant_id.to_string(), want, stable_ref.into())
            );
        }
    }

    /// Unsupported routes and HTTP responses get bounded fallback operation and error values.
    #[test]
    fn access_log_uses_fallback_codes_and_operations() {
        for (status, code) in [
            (204, 0),
            (401, 1102),
            (403, 1103),
            (404, 1002),
            (422, 1001),
            (429, 1005),
            (500, 1000),
            (503, 1003),
        ] {
            assert_eq!(fallback_code(status), code);
        }
        let route =
            |path| RequestAccess::new(&atest::TestRequest::get().uri(path).to_http_request()).op;
        assert_eq!(route("/api/v1/health/live"), "health.live");
        assert_eq!(route("/api/v1/health/ready"), "health.ready");
        assert_eq!(route("/api/v1/version"), "platform.version");
        assert_eq!(route("/does/not/exist"), "http.unmatched");
        assert_eq!(
            route("/v1/dist/apps/mp_app_A/manifest"),
            "dist.manifest.get"
        );
    }
}
