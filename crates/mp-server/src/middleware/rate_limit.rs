//! HTTP 通用限流中间件（滑动窗口算法）。
//!
//! 支持 InMemory（默认）和 Redis（feature = "redis-cache"）两种后端。
//! 通过环境变量 `HTTP_RATE_LIMIT_BACKEND=redis` 启用 Redis 分布式限流。

use std::sync::Arc;
use std::time::{Duration, Instant};

use actix_web::{
    body::EitherBody,
    dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform},
    http::header,
    web, Error, HttpMessage, HttpResponse,
};
use dashmap::DashMap;
use futures_util::future::{ok, LocalBoxFuture, Ready};

#[cfg(feature = "redis-cache")]
use parking_lot::Mutex;
#[cfg(feature = "redis-cache")]
use std::time::{SystemTime, UNIX_EPOCH};

/// HTTP 限流配置。
#[derive(Debug, Clone)]
pub struct HttpRateLimitConfig {
    /// 滑动窗口时间。
    pub window: Duration,
    /// 窗口内最大请求数。
    pub max_requests: u32,
}

impl Default for HttpRateLimitConfig {
    fn default() -> Self {
        Self {
            window: Duration::from_secs(60),
            max_requests: 120,
        }
    }
}

/// 限流键提取策略。
#[derive(Debug, Clone, Copy)]
pub enum KeyStrategy {
    /// 按客户端 IP 限流。
    Ip,
    /// 按已解析租户限流；租户上下文缺失时回退到 IP。
    Tenant,
    /// 按凭据类别和身份提供的非敏感、不透明标识限流。
    Credential(CredentialKind),
}

/// 凭据限流的类别，用于隔离不同认证凭据的命名空间。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialKind {
    /// 发布到客户端的小程序清单令牌。
    ManifestToken,
    /// 宿主身份。
    Host,
    /// 设备身份。
    Device,
    /// OAuth 客户端身份。
    OAuthClient,
}

impl CredentialKind {
    /// Stable namespace used in backend keys.
    fn as_str(self) -> &'static str {
        match self {
            Self::ManifestToken => "manifest_token",
            Self::Host => "host",
            Self::Device => "device",
            Self::OAuthClient => "oauth_client",
        }
    }
}

/// Named route policy whose default limit is applied by the surface selected in f3 / MVP3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialRateLimitRule {
    /// Each manifest token may issue 60 requests per minute.
    ManifestToken,
    /// Manifest requests may also be bounded by source IP.
    ManifestIp,
    /// General host credential quota.
    Host,
    /// Host credential quota for search.
    SearchHost,
    /// Per-device quota for `launch.check`.
    LaunchCheckDevice,
    /// OAuth client quota for the token endpoint.
    OAuthTokenClient,
}

/// Default request limit and key strategy for one credential-related route rule.
#[derive(Debug, Clone, Copy)]
pub struct CredentialRateLimitPolicy {
    /// Strategy that identifies a bucket for this rule.
    pub key_strategy: KeyStrategy,
    /// Maximum requests per window.
    pub max_requests: u32,
    /// Window length for the rule.
    pub window: Duration,
}

/// Returns the configured default for a named credential-related route rule.
pub fn credential_rate_limit_policy(rule: CredentialRateLimitRule) -> CredentialRateLimitPolicy {
    let (key_strategy, max_requests) = match rule {
        CredentialRateLimitRule::ManifestToken => {
            (KeyStrategy::Credential(CredentialKind::ManifestToken), 60)
        }
        CredentialRateLimitRule::ManifestIp => (KeyStrategy::Ip, 1_200),
        CredentialRateLimitRule::Host => (KeyStrategy::Credential(CredentialKind::Host), 20_000),
        CredentialRateLimitRule::SearchHost => {
            (KeyStrategy::Credential(CredentialKind::Host), 3_000)
        }
        CredentialRateLimitRule::LaunchCheckDevice => {
            (KeyStrategy::Credential(CredentialKind::Device), 30)
        }
        CredentialRateLimitRule::OAuthTokenClient => {
            (KeyStrategy::Credential(CredentialKind::OAuthClient), 300)
        }
    };
    CredentialRateLimitPolicy {
        key_strategy,
        max_requests,
        window: Duration::from_secs(60),
    }
}

/// Opaque credential identity inserted by the authentication adapter before rate limiting.
///
/// identifier must be a stable non-secret ID, never a bearer token or signing secret.
#[derive(Debug, Clone)]
pub struct RateLimitCredential {
    /// Credential class used by the configured KeyStrategy.
    pub kind: CredentialKind,
    /// Stable, non-secret identifier for that credential.
    pub identifier: String,
}

/// 限流后端判定结果：Ok(remaining) 或 Err(retry_after)。
pub type RateLimitCheckResult = Result<u32, Duration>;

/// HTTP 限流后端 trait。
pub trait HttpRateLimitBackend: Send + Sync {
    /// 检查请求是否被限流。
    fn check(&self, key: &str, config: &HttpRateLimitConfig) -> RateLimitCheckResult;
    /// 清理过期窗口条目。
    fn cleanup_expired(&self, window: Duration);
    /// 当前活跃窗口数（监控用）。
    fn active_window_count(&self) -> usize;
}

// ─── InMemory Backend ───────────────────────────────────────────────────────

/// 滑动窗口条目。
struct WindowEntry {
    timestamps: Vec<Instant>,
}

/// 内存限流后端（单节点）。
pub struct InMemoryHttpRateLimitBackend {
    windows: Arc<DashMap<String, WindowEntry>>,
}

impl Default for InMemoryHttpRateLimitBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryHttpRateLimitBackend {
    pub fn new() -> Self {
        Self {
            windows: Arc::new(DashMap::new()),
        }
    }
}

impl HttpRateLimitBackend for InMemoryHttpRateLimitBackend {
    fn check(&self, key: &str, config: &HttpRateLimitConfig) -> RateLimitCheckResult {
        let now = Instant::now();
        let cutoff = now - config.window;

        let mut entry = self
            .windows
            .entry(key.to_string())
            .or_insert_with(|| WindowEntry {
                timestamps: Vec::new(),
            });

        entry.timestamps.retain(|ts| *ts > cutoff);

        if entry.timestamps.len() as u32 >= config.max_requests {
            let oldest = entry.timestamps.first().copied().unwrap_or(now);
            let retry_after = config.window - now.duration_since(oldest);
            Err(retry_after)
        } else {
            entry.timestamps.push(now);
            let remaining = config.max_requests - entry.timestamps.len() as u32;
            Ok(remaining)
        }
    }

    fn cleanup_expired(&self, window: Duration) {
        let now = Instant::now();
        let cutoff = now - window;

        self.windows.retain(|_, entry| {
            entry.timestamps.retain(|ts| *ts > cutoff);
            !entry.timestamps.is_empty()
        });
    }

    fn active_window_count(&self) -> usize {
        self.windows.len()
    }
}

// ─── Redis Backend ──────────────────────────────────────────────────────────

/// Redis 分布式限流后端（滑动窗口，Sorted Set）。
#[cfg(feature = "redis-cache")]
pub struct RedisHttpRateLimitBackend {
    conn: Arc<Mutex<redis::Connection>>,
    key_prefix: String,
}

#[cfg(feature = "redis-cache")]
impl RedisHttpRateLimitBackend {
    /// 从 Redis 连接创建后端。
    pub fn new(conn: redis::Connection, key_prefix: String) -> Self {
        Self {
            conn: Arc::new(Mutex::new(conn)),
            key_prefix,
        }
    }

    /// 从环境变量创建：HTTP_RATE_LIMIT_REDIS_URL / REDIS_URL。
    pub fn from_env() -> Option<Self> {
        let redis_url = std::env::var("HTTP_RATE_LIMIT_REDIS_URL")
            .or_else(|_| std::env::var("REDIS_URL"))
            .unwrap_or_else(|_| "redis://127.0.0.1:6379".to_string());

        let prefix = std::env::var("HTTP_RATE_LIMIT_REDIS_PREFIX")
            .unwrap_or_else(|_| "mp:http:ratelimit".to_string());

        match redis::Client::open(redis_url).and_then(|c| c.get_connection()) {
            Ok(conn) => Some(Self::new(conn, prefix)),
            Err(e) => {
                tracing::warn!("Failed to init Redis HTTP rate limiter: {}", e);
                None
            }
        }
    }
}

#[cfg(feature = "redis-cache")]
impl HttpRateLimitBackend for RedisHttpRateLimitBackend {
    fn check(&self, key: &str, config: &HttpRateLimitConfig) -> RateLimitCheckResult {
        let window_ms = (config.window.as_millis() as i64).max(1);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let redis_key = format!("{}:{}", self.key_prefix, key);

        let lua_script = r#"
            local key = KEYS[1]
            local now_ms = tonumber(ARGV[1])
            local window_ms = tonumber(ARGV[2])
            local max_req = tonumber(ARGV[3])
            local ttl_s = tonumber(ARGV[4])

            local cutoff = now_ms - window_ms
            redis.call('ZREMRANGEBYSCORE', key, '-inf', cutoff)

            local current = redis.call('ZCARD', key)
            if current >= max_req then
                local oldest = redis.call('ZRANGEBYSCORE', key, '-inf', '+inf', 'LIMIT', 0, 1)
                local retry_ms = 0
                if #oldest > 0 then
                    retry_ms = tonumber(oldest[1]) + window_ms - now_ms
                    if retry_ms < 0 then retry_ms = 0 end
                end
                return {1, retry_ms}
            end

            redis.call('ZADD', key, now_ms, now_ms .. ':' .. math.random(100000))
            redis.call('EXPIRE', key, ttl_s)
            return {0, max_req - current - 1}
        "#;

        let ttl_secs = (config.window.as_secs() + 1).max(1) as i64;
        let mut conn = self.conn.lock();

        let result: Result<(i64, i64), _> = redis::Script::new(lua_script)
            .key(&redis_key)
            .arg(now_ms)
            .arg(window_ms)
            .arg(config.max_requests as i64)
            .arg(ttl_secs)
            .invoke(&mut *conn);

        match result {
            Ok((0, remaining)) => Ok(remaining.max(0) as u32),
            Ok((_, retry_ms)) => Err(Duration::from_millis(retry_ms.max(1) as u64)),
            Err(e) => {
                tracing::warn!("Redis HTTP rate limiter failed: {}", e);
                // On Redis failure, allow the request (fail-open)
                Ok(config.max_requests)
            }
        }
    }

    fn cleanup_expired(&self, _window: Duration) {
        // Redis handles expiration via EXPIRE + ZREMRANGEBYSCORE in check()
    }

    fn active_window_count(&self) -> usize {
        // Not easily trackable in Redis without SCAN; return 0 for monitoring
        0
    }
}

/// HTTP 限流中间件状态（跨请求共享）。
#[derive(Clone)]
pub struct HttpRateLimiter {
    config: HttpRateLimitConfig,
    key_strategy: KeyStrategy,
    backend: Arc<dyn HttpRateLimitBackend>,
}

impl HttpRateLimiter {
    /// 使用 InMemory 后端创建限流器。
    pub fn new(config: HttpRateLimitConfig) -> Self {
        Self {
            config,
            key_strategy: KeyStrategy::Ip,
            backend: Arc::new(InMemoryHttpRateLimitBackend::new()),
        }
    }

    /// 使用指定后端创建限流器。
    pub fn with_backend(
        config: HttpRateLimitConfig,
        backend: Arc<dyn HttpRateLimitBackend>,
    ) -> Self {
        Self {
            config,
            key_strategy: KeyStrategy::Ip,
            backend,
        }
    }

    /// 从环境变量创建（HTTP_RATE_LIMIT_BACKEND=redis 启用 Redis 后端）。
    pub fn from_env(config: HttpRateLimitConfig) -> Self {
        Self {
            config,
            key_strategy: KeyStrategy::Ip,
            backend: http_rate_limit_backend_from_env(),
        }
    }

    /// 设置限流键策略。
    pub fn with_key_strategy(mut self, strategy: KeyStrategy) -> Self {
        self.key_strategy = strategy;
        self
    }

    /// 检查请求是否被限流，返回 `Ok(remaining)` 或 `Err(retry_after)`。
    fn check(&self, key: &str) -> Result<u32, Duration> {
        self.backend.check(key, &self.config)
    }

    /// 清理过期窗口条目（应由后台任务定期调用）。
    pub fn cleanup_expired(&self) {
        self.backend.cleanup_expired(self.config.window);
    }

    /// 当前活跃窗口数。
    pub fn active_window_count(&self) -> usize {
        self.backend.active_window_count()
    }

    /// 从请求中提取限流键。
    fn extract_key(&self, req: &ServiceRequest) -> String {
        match self.key_strategy {
            KeyStrategy::Ip => format!("ip:{}", extract_client_ip(req)),
            KeyStrategy::Tenant => req
                .extensions()
                .get::<crate::middleware::tenant::TenantContext>()
                .map(|tenant| format!("tenant:{}", tenant.tenant_id))
                .unwrap_or_else(|| format!("ip:{}", extract_client_ip(req))),
            KeyStrategy::Credential(kind) => req
                .extensions()
                .get::<RateLimitCredential>()
                .filter(|credential| credential.kind == kind)
                .map(|credential| format!("credential:{}:{}", kind.as_str(), credential.identifier))
                .unwrap_or_else(|| format!("ip:{}", extract_client_ip(req))),
        }
    }
}

/// 从请求中提取客户端 IP（支持 X-Forwarded-For / X-Real-IP）。
pub fn extract_client_ip(req: &ServiceRequest) -> String {
    // 优先 X-Forwarded-For 第一个 IP
    if let Some(forwarded) = req.headers().get("x-forwarded-for") {
        if let Ok(value) = forwarded.to_str() {
            if let Some(first_ip) = value.split(',').next() {
                let ip = first_ip.trim();
                if !ip.is_empty() {
                    return ip.to_string();
                }
            }
        }
    }
    // 然后 X-Real-IP
    if let Some(real_ip) = req.headers().get("x-real-ip") {
        if let Ok(value) = real_ip.to_str() {
            let ip = value.trim();
            if !ip.is_empty() {
                return ip.to_string();
            }
        }
    }
    // 回退到连接地址
    req.peer_addr()
        .map(|addr| addr.ip().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

impl<S, B> Transform<S, ServiceRequest> for HttpRateLimiter
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error>,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Transform = HttpRateLimiterService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, Self::InitError>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ok(HttpRateLimiterService {
            service,
            limiter: self.clone(),
        })
    }
}

pub struct HttpRateLimiterService<S> {
    service: S,
    limiter: HttpRateLimiter,
}

/// Authenticated tenant quota attached by the tenant-resolution middleware.
#[derive(Debug, Clone, Copy)]
pub struct TenantRateLimitQuota {
    /// Tenant identity resolved from the authenticated principal.
    pub tenant_id: uuid::Uuid,
    /// Requests allowed in the rolling minute for the tenant's current plan.
    pub requests_per_minute: u32,
}

/// Enforces each resolved tenant's `tenant_plan.rate_limit_rpm` quota.
#[derive(Clone)]
pub struct TenantRateLimiter {
    backend: Arc<dyn HttpRateLimitBackend>,
}

impl TenantRateLimiter {
    /// Creates a tenant limiter backed by a process-local sliding window.
    pub fn new() -> Self {
        Self {
            backend: Arc::new(InMemoryHttpRateLimitBackend::new()),
        }
    }

    /// Creates a tenant limiter using the configured shared HTTP quota backend.
    pub fn from_env() -> Self {
        static BACKEND: std::sync::OnceLock<Arc<dyn HttpRateLimitBackend>> =
            std::sync::OnceLock::new();
        Self {
            backend: Arc::clone(BACKEND.get_or_init(http_rate_limit_backend_from_env)),
        }
    }
}

impl Default for TenantRateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

/// Selects the configured HTTP quota backend, falling back to in-process storage if Redis cannot start.
fn http_rate_limit_backend_from_env() -> Arc<dyn HttpRateLimitBackend> {
    let backend_type = std::env::var("HTTP_RATE_LIMIT_BACKEND")
        .unwrap_or_else(|_| "inmemory".to_string())
        .to_lowercase();
    if backend_type != "redis" {
        return Arc::new(InMemoryHttpRateLimitBackend::new());
    }
    #[cfg(feature = "redis-cache")]
    {
        match RedisHttpRateLimitBackend::from_env() {
            Some(redis_backend) => Arc::new(redis_backend),
            None => {
                tracing::warn!(
                    "HTTP_RATE_LIMIT_BACKEND=redis but connection failed, fallback to inmemory"
                );
                Arc::new(InMemoryHttpRateLimitBackend::new())
            }
        }
    }
    #[cfg(not(feature = "redis-cache"))]
    {
        tracing::warn!("HTTP_RATE_LIMIT_BACKEND=redis ignored: redis-cache feature not enabled");
        Arc::new(InMemoryHttpRateLimitBackend::new())
    }
}

impl<S, B> Transform<S, ServiceRequest> for TenantRateLimiter
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error>,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Transform = TenantRateLimiterService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, Self::InitError>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ok(TenantRateLimiterService {
            service,
            backend: self.backend.clone(),
        })
    }
}

pub struct TenantRateLimiterService<S> {
    service: S,
    backend: Arc<dyn HttpRateLimitBackend>,
}

impl<S, B> Service<ServiceRequest> for TenantRateLimiterService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error>,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        let quota = req.extensions().get::<TenantRateLimitQuota>().copied();
        let Some(quota) = quota else {
            let future = self.service.call(req);
            return Box::pin(async move { Ok(future.await?.map_into_left_body()) });
        };
        let config = HttpRateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: quota.requests_per_minute.max(1),
        };
        match self
            .backend
            .check(&format!("tenant:{}", quota.tenant_id), &config)
        {
            Ok(remaining) => {
                let future = self.service.call(req);
                Box::pin(async move {
                    let mut response = future.await?;
                    add_rate_limit_headers(
                        response.headers_mut(),
                        config.max_requests,
                        remaining,
                        config.window.as_secs(),
                    );
                    Ok(response.map_into_left_body())
                })
            }
            Err(retry_after) => {
                let retry_secs = retry_after.as_secs().max(1);
                let response = rate_limit_error_response(
                    req.path(),
                    config.max_requests,
                    config.window.as_secs(),
                    retry_secs,
                );
                Box::pin(async move { Ok(req.into_response(response).map_into_right_body()) })
            }
        }
    }
}

impl<S, B> Service<ServiceRequest> for HttpRateLimiterService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error>,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        // Health routes skip quotas; console routes use the later authenticated tenant quota.
        if crate::health::is_health_path(req.path()) || is_console_path(req.path()) {
            let fut = self.service.call(req);
            return Box::pin(async move { Ok(fut.await?.map_into_left_body()) });
        }
        let key = self.limiter.extract_key(&req);
        let system_metrics = req
            .app_data::<web::Data<Arc<crate::monitoring::SystemMetrics>>>()
            .map(|d| Arc::clone(d.get_ref()));

        if let Some(metrics) = &system_metrics {
            metrics.record_rate_limit_hit();
        }

        let check_start = std::time::Instant::now();
        let check_result = self.limiter.check(&key);
        if let Some(metrics) = &system_metrics {
            metrics.record_rate_limit_check_duration_us(check_start.elapsed().as_micros() as u64);
        }

        match check_result {
            Ok(remaining) => {
                let fut = self.service.call(req);
                let max = self.limiter.config.max_requests;
                let window = self.limiter.config.window.as_secs();
                Box::pin(async move {
                    let mut res = fut.await?;
                    add_rate_limit_headers(res.headers_mut(), max, remaining, window);
                    Ok(res.map_into_left_body())
                })
            }
            Err(retry_after) => {
                if let Some(metrics) = &system_metrics {
                    metrics.record_rate_limit_blocked();
                }
                let retry_secs = retry_after.as_secs().max(1);
                let response = rate_limit_error_response(
                    req.path(),
                    self.limiter.config.max_requests,
                    self.limiter.config.window.as_secs(),
                    retry_secs,
                );
                Box::pin(async move { Ok(req.into_response(response).map_into_right_body()) })
            }
        }
    }
}

/// Console requests use the authenticated tenant quota instead of an earlier IP quota.
fn is_console_path(path: &str) -> bool {
    ["/api/v1/dev", "/api/v1/tenant", "/api/v1/admin"]
        .iter()
        .any(|prefix| path == *prefix || path.starts_with(&format!("{prefix}/")))
}

/// Builds a rate-limit envelope and adds OAuth error fields for authorization-center paths.
fn rate_limit_error_response(path: &str, limit: u32, reset: u64, retry_secs: u64) -> HttpResponse {
    let error = crate::errors::ErrorResponse::new(
        crate::errors::ErrorCode::RateLimited,
        crate::errors::localized_message(crate::errors::ErrorCode::RateLimited),
    );
    let mut response = if is_oauth_path(path) {
        let mut body =
            serde_json::to_value(&error).expect("rate-limit error envelope is serializable");
        let description = error.message.clone();
        let oauth_error = crate::surfaces::oauth::oauth_error(
            i64::from(crate::errors::ErrorCode::RateLimited.code()),
            actix_web::http::StatusCode::TOO_MANY_REQUESTS.as_u16(),
        );
        let object = body
            .as_object_mut()
            .expect("serialized rate-limit error envelope is an object");
        object.insert("error".to_string(), oauth_error.into());
        object.insert("error_description".to_string(), description.into());
        HttpResponse::TooManyRequests().json(body)
    } else {
        error.to_response(actix_web::http::StatusCode::TOO_MANY_REQUESTS)
    };
    response.headers_mut().insert(
        header::RETRY_AFTER,
        header::HeaderValue::from_str(&retry_secs.to_string())
            .unwrap_or_else(|_| header::HeaderValue::from_static("1")),
    );
    add_rate_limit_headers(response.headers_mut(), limit, 0, reset);
    response
}

/// Returns whether a path belongs to an OAuth authorization-center scope.
fn is_oauth_path(path: &str) -> bool {
    path == "/oauth2"
        || path.starts_with("/oauth2/")
        || path == "/.well-known"
        || path.starts_with("/.well-known/")
}

/// Adds the standard rate-limit quota fields to a response.
fn add_rate_limit_headers(
    headers: &mut actix_web::http::header::HeaderMap,
    limit: u32,
    remaining: u32,
    reset: u64,
) {
    headers.insert(
        header::HeaderName::from_static("ratelimit-limit"),
        header::HeaderValue::from_str(&limit.to_string())
            .unwrap_or_else(|_| header::HeaderValue::from_static("0")),
    );
    headers.insert(
        header::HeaderName::from_static("ratelimit-remaining"),
        header::HeaderValue::from_str(&remaining.to_string())
            .unwrap_or_else(|_| header::HeaderValue::from_static("0")),
    );
    headers.insert(
        header::HeaderName::from_static("ratelimit-reset"),
        header::HeaderValue::from_str(&reset.to_string())
            .unwrap_or_else(|_| header::HeaderValue::from_static("0")),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_requests_within_limit() {
        let limiter = HttpRateLimiter::new(HttpRateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: 3,
        });

        assert!(limiter.check("test_key").is_ok());
        assert!(limiter.check("test_key").is_ok());
        assert!(limiter.check("test_key").is_ok());
    }

    #[test]
    fn blocks_requests_over_limit() {
        let limiter = HttpRateLimiter::new(HttpRateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: 2,
        });

        assert!(limiter.check("test_key").is_ok());
        assert!(limiter.check("test_key").is_ok());
        assert!(limiter.check("test_key").is_err());
    }

    #[test]
    fn returns_remaining_count() {
        let limiter = HttpRateLimiter::new(HttpRateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: 5,
        });

        assert_eq!(limiter.check("key").unwrap(), 4);
        assert_eq!(limiter.check("key").unwrap(), 3);
        assert_eq!(limiter.check("key").unwrap(), 2);
    }

    #[test]
    fn isolates_keys() {
        let limiter = HttpRateLimiter::new(HttpRateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: 1,
        });

        assert!(limiter.check("key_a").is_ok());
        assert!(limiter.check("key_b").is_ok());
        assert!(limiter.check("key_a").is_err());
        assert!(limiter.check("key_b").is_err());
    }

    #[test]
    fn retry_after_is_positive() {
        let limiter = HttpRateLimiter::new(HttpRateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: 1,
        });

        let _ = limiter.check("key");
        let err = limiter.check("key").unwrap_err();
        assert!(err.as_secs() > 0);
    }

    #[test]
    fn cleanup_removes_expired_entries() {
        let limiter = HttpRateLimiter::new(HttpRateLimitConfig {
            window: Duration::from_secs(0), // 立即过期
            max_requests: 10,
        });

        let _ = limiter.check("key1");
        let _ = limiter.check("key2");
        assert_eq!(limiter.active_window_count(), 2);

        limiter.cleanup_expired();
        assert_eq!(limiter.active_window_count(), 0);
    }

    #[test]
    fn default_config_is_reasonable() {
        let config = HttpRateLimitConfig::default();
        assert_eq!(config.window, Duration::from_secs(60));
        assert_eq!(config.max_requests, 120);
    }
}
