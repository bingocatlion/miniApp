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

use crate::config::DistConfig;

#[cfg(feature = "miniapp-distribution")]
#[path = "dist_rate_limit.rs"]
pub mod dist_rate_limit;

#[cfg(feature = "redis-cache")]
use mp_infra::cache::{CacheOperationError, RedisSlidingWindow, SlidingWindowDecision};
#[cfg(feature = "redis-cache")]
use std::time::SystemTime;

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
        CredentialRateLimitRule::ManifestToken => (
            KeyStrategy::Credential(CredentialKind::ManifestToken),
            DistConfig::MANIFEST_TOKEN_RPM,
        ),
        CredentialRateLimitRule::ManifestIp => (KeyStrategy::Ip, DistConfig::MANIFEST_IP_RPM),
        CredentialRateLimitRule::Host => (
            KeyStrategy::Credential(CredentialKind::Host),
            DistConfig::MANIFEST_HOST_RPM,
        ),
        CredentialRateLimitRule::SearchHost => {
            (KeyStrategy::Credential(CredentialKind::Host), 3_000)
        }
        CredentialRateLimitRule::LaunchCheckDevice => (
            KeyStrategy::Credential(CredentialKind::Device),
            DistConfig::LAUNCH_CHECK_DEVICE_RPM.get(),
        ),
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

/// Result returned by a quota backend. `Unavailable` asks the fallback wrapper to retry locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateLimitBackendResult {
    /// Request is allowed with this many requests remaining under this limit.
    Allowed { remaining: u32, limit: u32 },
    /// Request is blocked until this duration elapses under this limit.
    Limited { retry_after: Duration, limit: u32 },
    /// Shared backend could not be reached.
    Unavailable,
}

/// Decision returned by `HttpRateLimiter` with the effective limit for response headers.
#[derive(Debug, Clone, Copy)]
struct RateLimitDecision {
    /// Whether the request is allowed or should be retried later.
    pub result: Result<u32, Duration>,
    /// Effective request limit, including per-instance fallback scaling.
    pub limit: u32,
}

/// HTTP 限流后端 trait。
pub trait HttpRateLimitBackend: Send + Sync {
    /// 检查请求是否被限流。
    fn check(&self, key: &str, config: &HttpRateLimitConfig) -> RateLimitBackendResult;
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
    fn check(&self, key: &str, config: &HttpRateLimitConfig) -> RateLimitBackendResult {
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
            RateLimitBackendResult::Limited {
                retry_after,
                limit: config.max_requests,
            }
        } else {
            entry.timestamps.push(now);
            let remaining = config.max_requests - entry.timestamps.len() as u32;
            RateLimitBackendResult::Allowed {
                remaining,
                limit: config.max_requests,
            }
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

struct FixedWindowEntry {
    started_at: Instant,
    requests: u32,
}

/// Process-local fixed-window counter used only while a shared backend is unavailable.
struct InMemoryFixedWindowHttpRateLimitBackend {
    windows: DashMap<String, FixedWindowEntry>,
}

impl InMemoryFixedWindowHttpRateLimitBackend {
    /// Creates an empty fixed-window backend.
    pub fn new() -> Self {
        Self {
            windows: DashMap::new(),
        }
    }
}

impl Default for InMemoryFixedWindowHttpRateLimitBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpRateLimitBackend for InMemoryFixedWindowHttpRateLimitBackend {
    fn check(&self, key: &str, config: &HttpRateLimitConfig) -> RateLimitBackendResult {
        self.check_at(key, config, Instant::now())
    }

    fn cleanup_expired(&self, window: Duration) {
        let now = Instant::now();
        self.windows
            .retain(|_, entry| now.duration_since(entry.started_at) < window);
    }

    fn active_window_count(&self) -> usize {
        self.windows.len()
    }
}

impl InMemoryFixedWindowHttpRateLimitBackend {
    /// Checks a request at a supplied instant so window boundaries can be tested without sleeping.
    fn check_at(
        &self,
        key: &str,
        config: &HttpRateLimitConfig,
        now: Instant,
    ) -> RateLimitBackendResult {
        let mut entry = self
            .windows
            .entry(key.to_owned())
            .or_insert(FixedWindowEntry {
                started_at: now,
                requests: 0,
            });
        if now.duration_since(entry.started_at) >= config.window {
            entry.started_at = now;
            entry.requests = 0;
        }
        if entry.requests >= config.max_requests {
            let retry_after = config
                .window
                .saturating_sub(now.duration_since(entry.started_at));
            RateLimitBackendResult::Limited {
                retry_after,
                limit: config.max_requests,
            }
        } else {
            entry.requests += 1;
            RateLimitBackendResult::Allowed {
                remaining: config.max_requests - entry.requests,
                limit: config.max_requests,
            }
        }
    }
}

/// Retries failed shared-backend checks against a process-local window with divided quotas.
struct InMemoryFallbackHttpRateLimitBackend {
    primary: Arc<dyn HttpRateLimitBackend>,
    fallback: Arc<InMemoryFixedWindowHttpRateLimitBackend>,
    instance_count: u32,
}

impl InMemoryFallbackHttpRateLimitBackend {
    /// Creates a fallback backend; instance count is clamped to at least one.
    fn new(primary: Arc<dyn HttpRateLimitBackend>, instance_count: u32) -> Self {
        Self {
            primary,
            fallback: Arc::new(InMemoryFixedWindowHttpRateLimitBackend::new()),
            instance_count: instance_count.max(1),
        }
    }

    fn local_config(&self, config: &HttpRateLimitConfig) -> HttpRateLimitConfig {
        HttpRateLimitConfig {
            window: config.window,
            max_requests: config.max_requests / self.instance_count,
        }
    }
}

impl HttpRateLimitBackend for InMemoryFallbackHttpRateLimitBackend {
    fn check(&self, key: &str, config: &HttpRateLimitConfig) -> RateLimitBackendResult {
        match self.primary.check(key, config) {
            RateLimitBackendResult::Unavailable => {
                self.fallback.check(key, &self.local_config(config))
            }
            result => result,
        }
    }

    fn cleanup_expired(&self, window: Duration) {
        self.primary.cleanup_expired(window);
        self.fallback.cleanup_expired(window);
    }

    fn active_window_count(&self) -> usize {
        self.fallback.active_window_count()
    }
}

struct UnavailableHttpRateLimitBackend;

impl HttpRateLimitBackend for UnavailableHttpRateLimitBackend {
    fn check(&self, _key: &str, _config: &HttpRateLimitConfig) -> RateLimitBackendResult {
        RateLimitBackendResult::Unavailable
    }

    fn cleanup_expired(&self, _window: Duration) {}

    fn active_window_count(&self) -> usize {
        0
    }
}

// ─── Redis Backend ──────────────────────────────────────────────────────────

/// Redis 分布式限流后端（滑动窗口，Sorted Set）。
#[cfg(feature = "redis-cache")]
pub struct RedisHttpRateLimitBackend {
    window: RedisSlidingWindow,
    key_prefix: String,
}

#[cfg(feature = "redis-cache")]
impl RedisHttpRateLimitBackend {
    /// 从环境变量创建：HTTP_RATE_LIMIT_REDIS_URL / REDIS_URL。
    pub fn from_env() -> Option<Self> {
        let redis_url = std::env::var("HTTP_RATE_LIMIT_REDIS_URL")
            .or_else(|_| std::env::var("REDIS_URL"))
            .unwrap_or_else(|_| "redis://127.0.0.1:6379".to_string());

        let prefix = std::env::var("HTTP_RATE_LIMIT_REDIS_PREFIX")
            .unwrap_or_else(|_| "mp:http:ratelimit".to_string());

        let window = crate::config::redis_cache_keyspace()
            .map_err(CacheOperationError::from)
            .and_then(|keys| RedisSlidingWindow::connect(&redis_url, keys));
        match window {
            Ok(window) => Some(Self {
                window,
                key_prefix: format!("mp:{}", prefix.strip_prefix("mp:").unwrap_or(&prefix)),
            }),
            Err(_) => {
                tracing::warn!("Redis HTTP rate limiter connection unavailable");
                None
            }
        }
    }
}

#[cfg(feature = "redis-cache")]
impl HttpRateLimitBackend for RedisHttpRateLimitBackend {
    fn check(&self, key: &str, config: &HttpRateLimitConfig) -> RateLimitBackendResult {
        let redis_key = format!("{}:{}", self.key_prefix, key);
        match self.window.check(
            &redis_key,
            SystemTime::now(),
            config.window,
            config.max_requests,
        ) {
            Ok(SlidingWindowDecision::Allowed { remaining }) => RateLimitBackendResult::Allowed {
                remaining,
                limit: config.max_requests,
            },
            Ok(SlidingWindowDecision::Limited { retry_after }) => RateLimitBackendResult::Limited {
                retry_after,
                limit: config.max_requests,
            },
            Err(e) => {
                tracing::warn!("Redis HTTP rate limiter failed: {}", e);
                RateLimitBackendResult::Unavailable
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
        Self::with_backend_and_instance_count(config, backend, configured_instance_count())
    }

    /// Uses a supplied backend and instance count, with a local fixed-window fallback.
    pub fn with_backend_and_instance_count(
        config: HttpRateLimitConfig,
        backend: Arc<dyn HttpRateLimitBackend>,
        instance_count: u32,
    ) -> Self {
        Self {
            config,
            key_strategy: KeyStrategy::Ip,
            backend: Arc::new(InMemoryFallbackHttpRateLimitBackend::new(
                backend,
                instance_count,
            )),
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
    fn check(&self, key: &str) -> RateLimitDecision {
        match self.backend.check(key, &self.config) {
            RateLimitBackendResult::Allowed { remaining, limit } => RateLimitDecision {
                result: Ok(remaining),
                limit,
            },
            RateLimitBackendResult::Limited { retry_after, limit } => RateLimitDecision {
                result: Err(retry_after),
                limit,
            },
            RateLimitBackendResult::Unavailable => {
                tracing::error!("HTTP rate limit backend unavailable without a fallback");
                RateLimitDecision {
                    result: Ok(self.config.max_requests),
                    limit: self.config.max_requests,
                }
            }
        }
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

#[cfg(test)]
mod fixed_window_tests {
    use super::*;

    #[test]
    fn fixed_window_resets_at_its_original_boundary() {
        // given
        let backend = InMemoryFixedWindowHttpRateLimitBackend::new();
        let config = HttpRateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: 1,
        };
        let start = Instant::now();

        // when
        let first = backend.check_at("ip:127.0.0.1", &config, start);
        let blocked = backend.check_at("ip:127.0.0.1", &config, start + Duration::from_secs(59));
        let reset = backend.check_at("ip:127.0.0.1", &config, start + Duration::from_secs(60));

        // then
        assert!(matches!(
            first,
            RateLimitBackendResult::Allowed { remaining: 0, .. }
        ));
        assert!(matches!(blocked, RateLimitBackendResult::Limited { .. }));
        assert!(matches!(
            reset,
            RateLimitBackendResult::Allowed { remaining: 0, .. }
        ));
    }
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
    let instance_count = configured_instance_count();
    #[cfg(feature = "redis-cache")]
    {
        match crate::startup::optional_dependency(
            "redis rate limiter",
            RedisHttpRateLimitBackend::from_env(),
        ) {
            Some(redis_backend) => Arc::new(InMemoryFallbackHttpRateLimitBackend::new(
                Arc::new(redis_backend),
                instance_count,
            )),
            None => {
                tracing::warn!(
                    "HTTP_RATE_LIMIT_BACKEND=redis but connection failed, fallback to inmemory"
                );
                Arc::new(InMemoryFallbackHttpRateLimitBackend::new(
                    Arc::new(UnavailableHttpRateLimitBackend),
                    instance_count,
                ))
            }
        }
    }
    #[cfg(not(feature = "redis-cache"))]
    {
        crate::startup::optional_dependency::<()>("redis rate limiter", None);
        Arc::new(InMemoryFallbackHttpRateLimitBackend::new(
            Arc::new(UnavailableHttpRateLimitBackend),
            instance_count,
        ))
    }
}

/// Reads the configured count of replicas sharing one global rate-limit policy.
fn configured_instance_count() -> u32 {
    crate::config::get_config().runtime.instance_count.max(1)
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
            RateLimitBackendResult::Allowed { remaining, limit } => {
                let future = self.service.call(req);
                Box::pin(async move {
                    let mut response = future.await?;
                    add_rate_limit_headers(
                        response.headers_mut(),
                        limit,
                        remaining,
                        config.window.as_secs(),
                    );
                    Ok(response.map_into_left_body())
                })
            }
            RateLimitBackendResult::Limited { retry_after, limit } => {
                let retry_secs = retry_after.as_secs().max(1);
                let response = rate_limit_error_response(
                    req.path(),
                    limit,
                    config.window.as_secs(),
                    retry_secs,
                );
                Box::pin(async move { Ok(req.into_response(response).map_into_right_body()) })
            }
            RateLimitBackendResult::Unavailable => {
                tracing::error!("tenant rate limit backend unavailable without a fallback");
                let future = self.service.call(req);
                Box::pin(async move { Ok(future.await?.map_into_left_body()) })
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
        #[cfg(feature = "miniapp-distribution")]
        if dist_rate_limit::has_manifest_quota(req.request()) {
            let fut = self.service.call(req);
            return Box::pin(async move {
                let mut response = fut.await?;
                dist_rate_limit::apply_dist_headers(&mut response);
                Ok(response.map_into_left_body())
            });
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

        match check_result.result {
            Ok(remaining) => {
                let fut = self.service.call(req);
                let max = check_result.limit;
                let window = self.limiter.config.window.as_secs();
                Box::pin(async move {
                    let mut res = fut.await?;
                    #[cfg(feature = "miniapp-distribution")]
                    if dist_rate_limit::apply_dist_headers(&mut res) {
                        return Ok(res.map_into_left_body());
                    }
                    if res.request().path() == "/oauth2/token"
                        && res.status() == actix_web::http::StatusCode::TOO_MANY_REQUESTS
                        && res.headers().contains_key(header::RETRY_AFTER)
                    {
                        return Ok(res.map_into_left_body());
                    }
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
                    check_result.limit,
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
        let mut response = HttpResponse::TooManyRequests().json(body);
        response
            .extensions_mut()
            .insert(crate::errors::ResponseCode(error.code));
        response
    } else {
        error.to_response(actix_web::http::StatusCode::TOO_MANY_REQUESTS)
    };
    add_retry_after_header(response.headers_mut(), retry_secs);
    add_rate_limit_headers(response.headers_mut(), limit, 0, reset);
    response
}

/// Write the shared Retry-After format.
fn add_retry_after_header(headers: &mut header::HeaderMap, retry_secs: u64) {
    headers.insert(
        header::RETRY_AFTER,
        header::HeaderValue::from_str(&retry_secs.to_string())
            .unwrap_or_else(|_| header::HeaderValue::from_static("1")),
    );
}

/// Failure of a client quota check performed after verifying OAuth authority.
#[cfg(feature = "miniapp-sdk-oauth")]
#[derive(Debug, thiserror::Error)]
pub(crate) enum OAuthTokenQuotaError {
    #[error("OAuth client quota exceeded")]
    Limited {
        limit: u32,
        window: Duration,
        retry: Duration,
    },
    #[error("OAuth client quota backend unavailable")]
    Unavailable,
}

#[cfg(feature = "miniapp-sdk-oauth")]
impl OAuthTokenQuotaError {
    /// Preserves the OAuth error body and throttle headers across the scope middleware.
    pub(crate) fn error_response(&self) -> HttpResponse {
        match self {
            Self::Limited {
                limit,
                window,
                retry,
            } => rate_limit_error_response(
                "/oauth2/token",
                *limit,
                window.as_secs(),
                (retry.as_secs() + u64::from(retry.subsec_nanos() > 0)).max(1),
            ),
            Self::Unavailable => actix_web::ResponseError::error_response(
                &crate::errors::JsonApiError::new(crate::errors::ErrorCode::ServiceUnavailable),
            ),
        }
    }
}

/// Checks the configured client window after device and app verification on a blocking worker.
#[cfg(feature = "miniapp-sdk-oauth")]
pub(crate) fn check_oauth_token_client(
    tenant: uuid::Uuid,
    client: &str,
) -> Result<(), OAuthTokenQuotaError> {
    static BACKEND: std::sync::OnceLock<Arc<dyn HttpRateLimitBackend>> = std::sync::OnceLock::new();
    static CLEANUP: std::sync::OnceLock<parking_lot::Mutex<Instant>> = std::sync::OnceLock::new();
    let policy = credential_rate_limit_policy(CredentialRateLimitRule::OAuthTokenClient);
    let backend = BACKEND.get_or_init(http_rate_limit_backend_from_env);
    let cleanup = CLEANUP.get_or_init(|| parking_lot::Mutex::new(Instant::now()));
    if let Some(mut previous) = cleanup.try_lock() {
        let now = Instant::now();
        if now.duration_since(*previous) >= policy.window {
            *previous = now;
            drop(previous);
            backend.cleanup_expired(policy.window);
        }
    }
    let key = format!("oauth:token:client:{tenant}:{client}");
    let config = HttpRateLimitConfig {
        window: policy.window,
        max_requests: policy.max_requests,
    };
    match backend.check(&key, &config) {
        RateLimitBackendResult::Allowed { .. } => Ok(()),
        RateLimitBackendResult::Limited { limit, retry_after } => {
            Err(OAuthTokenQuotaError::Limited {
                limit,
                window: config.window,
                retry: retry_after,
            })
        }
        RateLimitBackendResult::Unavailable => Err(OAuthTokenQuotaError::Unavailable),
    }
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

        assert!(limiter.check("test_key").result.is_ok());
        assert!(limiter.check("test_key").result.is_ok());
        assert!(limiter.check("test_key").result.is_ok());
    }

    #[test]
    fn blocks_requests_over_limit() {
        let limiter = HttpRateLimiter::new(HttpRateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: 2,
        });

        assert!(limiter.check("test_key").result.is_ok());
        assert!(limiter.check("test_key").result.is_ok());
        assert!(limiter.check("test_key").result.is_err());
    }

    #[test]
    fn returns_remaining_count() {
        let limiter = HttpRateLimiter::new(HttpRateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: 5,
        });

        assert_eq!(limiter.check("key").result.unwrap(), 4);
        assert_eq!(limiter.check("key").result.unwrap(), 3);
        assert_eq!(limiter.check("key").result.unwrap(), 2);
    }

    #[test]
    fn isolates_keys() {
        let limiter = HttpRateLimiter::new(HttpRateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: 1,
        });

        assert!(limiter.check("key_a").result.is_ok());
        assert!(limiter.check("key_b").result.is_ok());
        assert!(limiter.check("key_a").result.is_err());
        assert!(limiter.check("key_b").result.is_err());
    }

    #[test]
    fn retry_after_is_positive() {
        let limiter = HttpRateLimiter::new(HttpRateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: 1,
        });

        let _ = limiter.check("key");
        let err = limiter.check("key").result.unwrap_err();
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

    /// A healthy primary provides the configured budget, independent of local fallback sizing.
    #[test]
    fn healthy_primary_keeps_the_full_quota() {
        let local = Arc::new(InMemoryHttpRateLimitBackend::new());
        let config = HttpRateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: 2,
        };
        let limiter = HttpRateLimiter::with_backend(config, local);
        assert_eq!(limiter.check("client").result.unwrap(), 1);
        assert_eq!(limiter.check("client").result.unwrap(), 0);
        assert!(limiter.check("client").result.is_err());
        assert_eq!(limiter.active_window_count(), 0, "no fallback bucket");
    }

    /// Cleanup expires fallback windows without requiring another request.
    #[test]
    fn fallback_expired_entries_are_removed() {
        let empty = InMemoryFixedWindowHttpRateLimitBackend::default();
        assert_eq!(empty.active_window_count(), 0);
        let backend =
            InMemoryFallbackHttpRateLimitBackend::new(Arc::new(UnavailableHttpRateLimitBackend), 3);
        let config = HttpRateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: 120,
        };
        assert!(matches!(
            backend.check("dist-ip", &config),
            RateLimitBackendResult::Allowed {
                remaining: 39,
                limit: 40
            }
        ));
        assert_eq!(backend.active_window_count(), 1);
        backend.cleanup_expired(Duration::ZERO);
        assert_eq!(backend.active_window_count(), 0);
        assert_eq!(UnavailableHttpRateLimitBackend.active_window_count(), 0);
    }

    /// A tenant key is selected only after trusted tenant context exists.
    #[test]
    fn tenant_strategy_uses_verified_tenant_and_falls_back_without_context() {
        let limiter = HttpRateLimiter::new(HttpRateLimitConfig::default())
            .with_key_strategy(KeyStrategy::Tenant);
        let request = actix_web::test::TestRequest::default()
            .peer_addr("127.0.0.7:4321".parse().unwrap())
            .to_srv_request();
        assert_eq!(limiter.extract_key(&request), "ip:127.0.0.7");

        let tenant_id = uuid::Uuid::now_v7();
        request
            .extensions_mut()
            .insert(crate::middleware::tenant::TenantContext {
                tenant_id,
                tenant_domain: "test".into(),
                tenant_status: "active".into(),
                is_system_admin: false,
            });
        assert_eq!(limiter.extract_key(&request), format!("tenant:{tenant_id}"));
    }

    /// Routes with no tenant quota remain accessible through the tenant middleware.
    #[actix_web::test]
    async fn tenant_limiter_passes_through_requests_without_a_quota() {
        use actix_web::{test, web, App};
        let app = test::init_service(
            App::new()
                .wrap(TenantRateLimiter::default())
                .route("/probe", web::get().to(HttpResponse::Ok)),
        )
        .await;
        let response =
            test::call_service(&app, test::TestRequest::get().uri("/probe").to_request()).await;
        assert_eq!(response.status(), 200);
        assert!(!response.headers().contains_key("ratelimit-limit"));
    }
}
