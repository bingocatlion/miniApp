//! 安全头与按面 CORS（`api-conventions.md` §9，`http-surface` spec「安全头与 CORS」）。
//!
//! - [`SecurityHeaders`]：所有响应 `Cache-Control: no-store`，`/.well-known/*` 为 `max-age=300`。
//!   HSTS、`nosniff`、CSP 由前端 Nginx 加。
//! - [`SurfaceCors`]：只对控制台三面、公开面（及仍挂在 `/api/v1/*` 的上游旧路由）按
//!   `CORS_ALLOWED_ORIGINS` 白名单放行；分发、开放 API、授权中心与健康端点不返回任何 CORS 头，
//!   也不因 `Origin`（包括宿主 WebView 的 `Origin: null`）拒绝请求。白名单之外的来源同样不报错，
//!   只是拿不到 `Access-Control-Allow-Origin`，由浏览器拦截。

use actix_web::{
    body::EitherBody,
    dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform},
    http::{
        header::{self, HeaderMap, HeaderValue},
        Method,
    },
    Error, HttpResponse,
};
use futures_util::future::LocalBoxFuture;
use std::future::{ready, Ready};
use std::rc::Rc;
use std::sync::Arc;

/// `/.well-known/*` 的缓存策略。
pub const WELL_KNOWN_CACHE: &str = "max-age=300";

/// 其余响应的缓存策略。
pub const NO_STORE: &str = "no-store";

/// 路径对应的 `Cache-Control`。
pub fn cache_control_for(path: &str) -> &'static str {
    if path.starts_with("/.well-known/") {
        WELL_KNOWN_CACHE
    } else {
        NO_STORE
    }
}

/// 写 `Cache-Control` 的中间件（覆盖 handler 自己写的值，规范要求所有响应一致）。
#[derive(Debug, Clone, Copy, Default)]
pub struct SecurityHeaders;

impl<S, B> Transform<S, ServiceRequest> for SecurityHeaders
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type Transform = SecurityHeadersService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, ()>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(SecurityHeadersService { service }))
    }
}

pub struct SecurityHeadersService<S> {
    service: S,
}

impl<S, B> Service<ServiceRequest> for SecurityHeadersService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        let policy = cache_control_for(req.path());
        let fut = self.service.call(req);
        Box::pin(async move {
            match fut.await {
                Ok(mut res) => {
                    set_cache_control(res.headers_mut(), policy);
                    Ok(res)
                }
                Err(e) => {
                    let mut resp = e.error_response();
                    set_cache_control(resp.headers_mut(), policy);
                    Err(actix_web::error::InternalError::from_response(e.to_string(), resp).into())
                }
            }
        })
    }
}

fn set_cache_control(headers: &mut HeaderMap, policy: &'static str) {
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(policy));
}

/// CORS 配置（`CORS_*` 环境变量，[搬: main.rs]）。
#[derive(Debug, Clone)]
pub struct CorsConfig {
    /// 精确匹配的来源；含 `*` 时放行任意来源（不再回写凭据头）。
    pub allowed_origins: Vec<String>,
    pub allowed_methods: String,
    pub allowed_headers: String,
    pub supports_credentials: bool,
    pub max_age_secs: usize,
}

impl CorsConfig {
    /// 从 `CORS_ALLOWED_ORIGINS`、`CORS_ALLOWED_METHODS`、`CORS_ALLOWED_HEADERS`、
    /// `CORS_SUPPORTS_CREDENTIALS`、`CORS_MAX_AGE` 读取，缺省值同上游。
    pub fn from_env() -> Self {
        let var = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
        Self {
            allowed_origins: var(
                "CORS_ALLOWED_ORIGINS",
                "http://localhost:5555,http://127.0.0.1:5555",
            )
            .split(',')
            .map(|o| o.trim().to_string())
            .filter(|o| !o.is_empty())
            .collect(),
            allowed_methods: var("CORS_ALLOWED_METHODS", "GET,POST,PUT,PATCH,DELETE,OPTIONS"),
            allowed_headers: var(
                "CORS_ALLOWED_HEADERS",
                "authorization,accept,content-type,x-requested-with,x-request-id,x-tenant-id",
            ),
            supports_credentials: var("CORS_SUPPORTS_CREDENTIALS", "true")
                .parse()
                .unwrap_or(true),
            max_age_secs: var("CORS_MAX_AGE", "3600").parse().unwrap_or(3600),
        }
    }

    fn any_origin(&self) -> bool {
        self.allowed_origins.iter().any(|o| o == "*")
    }

    /// 来源是否在白名单内。
    pub fn allows(&self, origin: &str) -> bool {
        self.any_origin() || self.allowed_origins.iter().any(|o| o == origin)
    }
}

/// 路径是否属于启用 CORS 的面（控制台、公开面与 `/api/v1/*` 上游旧路由；不含健康与版本）。
pub fn cors_applies(path: &str) -> bool {
    path.starts_with("/api/v1/") && !path.starts_with("/api/v1/health") && path != "/api/v1/version"
}

/// 按面生效的 CORS 中间件。
#[derive(Debug, Clone)]
pub struct SurfaceCors {
    config: Arc<CorsConfig>,
}

impl SurfaceCors {
    pub fn new(config: CorsConfig) -> Self {
        Self {
            config: Arc::new(config),
        }
    }
}

impl<S, B> Transform<S, ServiceRequest> for SurfaceCors
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Transform = SurfaceCorsService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, ()>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(SurfaceCorsService {
            service: Rc::new(service),
            config: self.config.clone(),
        }))
    }
}

pub struct SurfaceCorsService<S> {
    service: Rc<S>,
    config: Arc<CorsConfig>,
}

/// 给允许的来源回写 CORS 头。
fn allow_origin(headers: &mut HeaderMap, config: &CorsConfig, origin: &str, signed_transfer: bool) {
    if let Ok(v) = HeaderValue::from_str(origin) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
    }
    if config.supports_credentials {
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
            HeaderValue::from_static("true"),
        );
    }
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        if signed_transfer {
            HeaderValue::from_static("x-request-id, content-language, retry-after, etag")
        } else {
            HeaderValue::from_static("x-request-id, content-language, retry-after")
        },
    );
    headers.append(header::VARY, HeaderValue::from_static("Origin"));
}

impl<S, B> Service<ServiceRequest> for SurfaceCorsService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        let origin = req
            .headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let applies = cors_applies(req.path());
        let signed_transfer = req.path() == crate::storage::TRANSFER_PATH;
        let config = self.config.clone();
        let allowed = applies && origin.as_deref().is_some_and(|o| config.allows(o));
        let preflight = applies
            && req.method() == Method::OPTIONS
            && req
                .headers()
                .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);

        if preflight {
            tracing::debug!(origin = ?origin, allowed, path = %req.path(), "cors preflight");
            let mut resp = HttpResponse::NoContent().finish();
            if let (true, Some(o)) = (allowed, origin.as_deref()) {
                let h = resp.headers_mut();
                allow_origin(h, &config, o, signed_transfer);
                if let Ok(v) = HeaderValue::from_str(&config.allowed_methods) {
                    h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, v);
                }
                if let Ok(v) = HeaderValue::from_str(&config.allowed_headers) {
                    h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, v);
                }
                if let Ok(v) = HeaderValue::from_str(&config.max_age_secs.to_string()) {
                    h.insert(header::ACCESS_CONTROL_MAX_AGE, v);
                }
            }
            return Box::pin(ready(Ok(req.into_response(resp).map_into_right_body())));
        }

        let service = self.service.clone();
        Box::pin(async move {
            let mut res = service.call(req).await?.map_into_left_body();
            if let (true, Some(o)) = (allowed, origin.as_deref()) {
                allow_origin(res.headers_mut(), &config, o, signed_transfer);
            }
            Ok(res)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_policy_by_path() {
        assert_eq!(
            cache_control_for("/.well-known/jwks.json"),
            WELL_KNOWN_CACHE
        );
        assert_eq!(cache_control_for("/.well-known"), NO_STORE);
        assert_eq!(cache_control_for("/api/v1/dev/orgs"), NO_STORE);
    }

    #[test]
    fn cors_scope_by_path() {
        assert!(cors_applies("/api/v1/dev/orgs"));
        assert!(cors_applies("/api/v1/public/locales"));
        assert!(cors_applies("/api/v1/files"));
        assert!(!cors_applies("/api/v1/health/live"));
        assert!(!cors_applies("/api/v1/version"));
        assert!(!cors_applies("/v1/dist/search"));
        assert!(!cors_applies("/v1/open/files"));
        assert!(!cors_applies("/oauth2/token"));
    }

    #[test]
    fn wildcard_origin_allows_any() {
        let mut c = CorsConfig::from_env();
        c.allowed_origins = vec!["*".into()];
        assert!(c.allows("https://x.example"));
        c.allowed_origins = vec!["https://a.example".into()];
        assert!(!c.allows("https://x.example"));
        assert!(!c.allows("null"));
    }
}
