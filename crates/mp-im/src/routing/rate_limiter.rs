//! 频控（Rate Limiter）
//!
//! 按 user_id + method_id 维度的滑动窗口限流器。
//! 设计文档 §14：按用户+Chat/Channel 维度的速率限制；机器人命令单独限流。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(feature = "redis-cache")]
use mp_infra::cache::{
    CacheKeyspace, CacheOperationError, CachePolicyError, RedisSlidingWindow, SlidingWindowDecision,
};
#[cfg(feature = "redis-cache")]
use std::time::SystemTime;

use log::warn;
use parking_lot::Mutex;

use super::rpc_registry::{RateLimitResult, RpcRateLimiter};

/// 频控配置
#[derive(Debug, Clone)]
pub struct RateLimitConfig {
    /// 默认窗口大小
    pub window: Duration,
    /// 默认窗口内最大请求数
    pub max_requests: u32,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            window: Duration::from_secs(60),
            max_requests: std::env::var("IM_RPC_RATE_LIMIT_MAX_REQUESTS")
                .ok()
                .and_then(|value| value.parse().ok())
                .filter(|value: &u32| *value > 0)
                .unwrap_or(60),
        }
    }
}

/// 每方法频控覆盖
#[derive(Debug, Clone)]
pub struct MethodRateLimit {
    pub window: Duration,
    pub max_requests: u32,
}

/// 滑动窗口单元
#[derive(Debug)]
struct WindowEntry {
    /// 请求时间戳
    timestamps: Vec<Instant>,
}

impl WindowEntry {
    fn new() -> Self {
        Self {
            timestamps: Vec::new(),
        }
    }

    fn cleanup(&mut self, window: Duration, now: Instant) {
        let cutoff = now.checked_sub(window).unwrap_or(now);
        self.timestamps.retain(|ts| *ts > cutoff);
    }

    fn count_and_record(&mut self, window: Duration, max: u32, now: Instant) -> RateLimitResult {
        self.cleanup(window, now);
        if self.timestamps.len() as u32 >= max {
            // 计算最早请求到窗口过期的时间
            let oldest = self.timestamps[0];
            let expires_at = oldest + window;
            let retry_after = expires_at.saturating_duration_since(now);
            RateLimitResult::Limited { retry_after }
        } else {
            self.timestamps.push(now);
            RateLimitResult::Allowed
        }
    }
}

/// 频控键 (user_id, method_id)
type RateLimitKey = (i64, i32);

/// 频控服务
pub struct RateLimiter {
    config: RateLimitConfig,
    /// 每方法覆盖规则
    method_overrides: HashMap<i32, MethodRateLimit>,
    /// 窗口映射
    windows: Arc<Mutex<HashMap<RateLimitKey, WindowEntry>>>,
    /// Redis 连接（启用 redis-cache 且配置为 redis 时生效）
    #[cfg(feature = "redis-cache")]
    redis_window: Option<RedisSlidingWindow>,
    #[cfg(feature = "redis-cache")]
    redis_key_prefix: String,
}

impl RateLimiter {
    /// Creates a limiter backed by local sliding windows.
    pub fn new(config: RateLimitConfig) -> Self {
        Self {
            config,
            method_overrides: HashMap::new(),
            windows: Arc::new(Mutex::new(HashMap::new())),
            #[cfg(feature = "redis-cache")]
            redis_window: None,
            #[cfg(feature = "redis-cache")]
            redis_key_prefix: "mp:gateway:ratelimit".to_string(),
        }
    }

    /// 从环境变量创建限流器。
    ///
    /// - RATE_LIMIT_BACKEND=inmemory|redis
    /// - RATE_LIMIT_REDIS_URL（可选，默认回退 REDIS_URL）
    /// - RATE_LIMIT_REDIS_PREFIX（可选）
    pub fn from_env(config: RateLimitConfig) -> Self {
        Self::from_env_using(
            config,
            #[cfg(feature = "redis-cache")]
            CacheKeyspace::from_env,
        )
    }

    /// Selects local windows for a host that did not enable the Redis adapter.
    pub fn from_env_local(config: RateLimitConfig) -> Self {
        if redis_requested() {
            warn!(
                "RATE_LIMIT_BACKEND=redis ignored because binary was built without redis-cache feature"
            );
        }
        Self::new(config)
    }

    /// Reads the limiter settings using the host's existing cache namespace.
    pub fn from_env_using(
        config: RateLimitConfig,
        #[cfg(feature = "redis-cache")] keyspace: impl FnOnce()
            -> Result<CacheKeyspace, CachePolicyError>,
    ) -> Self {
        #[cfg(not(feature = "redis-cache"))]
        {
            Self::from_env_local(config)
        }
        #[cfg(feature = "redis-cache")]
        {
            let mut limiter = Self::new(config);
            if redis_requested() {
                limiter.try_enable_redis_backend(keyspace());
            }
            limiter
        }
    }

    #[cfg(feature = "redis-cache")]
    fn try_enable_redis_backend(&mut self, keyspace: Result<CacheKeyspace, CachePolicyError>) {
        let redis_url = std::env::var("RATE_LIMIT_REDIS_URL")
            .or_else(|_| std::env::var("REDIS_URL"))
            .unwrap_or_else(|_| "redis://127.0.0.1:6379".to_string());

        let window = keyspace
            .map_err(CacheOperationError::from)
            .and_then(|keys| RedisSlidingWindow::connect(&redis_url, keys));
        match window {
            Ok(window) => {
                self.redis_window = Some(window);
                let prefix = std::env::var("RATE_LIMIT_REDIS_PREFIX")
                    .unwrap_or_else(|_| "mp:gateway:ratelimit".to_string());
                self.redis_key_prefix =
                    format!("mp:{}", prefix.strip_prefix("mp:").unwrap_or(&prefix));
            }
            Err(e) => {
                warn!(
                    "Failed to initialize redis rate limiter (fallback to in-memory): {}",
                    e
                );
            }
        }
    }

    /// 为特定方法设置频控覆盖
    pub fn set_method_limit(&mut self, method_id: i32, limit: MethodRateLimit) {
        self.method_overrides.insert(method_id, limit);
    }

    /// 检查并记录请求
    pub fn check(&self, user_id: i64, method_id: i32) -> RateLimitResult {
        #[cfg(feature = "redis-cache")]
        if let Some(result) = self.check_redis(user_id, method_id) {
            return result;
        }

        let now = Instant::now();
        let (window, max) = self.get_limits(method_id);

        let mut windows = self.windows.lock();
        let entry = windows
            .entry((user_id, method_id))
            .or_insert_with(WindowEntry::new);
        entry.count_and_record(window, max, now)
    }

    #[cfg(feature = "redis-cache")]
    fn check_redis(&self, user_id: i64, method_id: i32) -> Option<RateLimitResult> {
        let redis = self.redis_window.as_ref()?;
        let (window, max) = self.get_limits(method_id);
        let key = format!("{}:{}:{}", self.redis_key_prefix, user_id, method_id);
        match redis.check(&key, SystemTime::now(), window, max) {
            Ok(SlidingWindowDecision::Allowed { .. }) => Some(RateLimitResult::Allowed),
            Ok(SlidingWindowDecision::Limited { retry_after }) => {
                Some(RateLimitResult::Limited { retry_after })
            }
            Err(error) => {
                warn!("Redis rate limiter failed, fallback to memory: {error}");
                None
            }
        }
    }

    /// 获取方法的限流参数（优先使用覆盖，否则用默认）
    fn get_limits(&self, method_id: i32) -> (Duration, u32) {
        if let Some(override_limit) = self.method_overrides.get(&method_id) {
            (override_limit.window, override_limit.max_requests)
        } else {
            (self.config.window, self.config.max_requests)
        }
    }

    /// 定期清理过期窗口（应由后台任务调用）
    pub fn cleanup_expired(&self) {
        let now = Instant::now();
        let mut windows = self.windows.lock();
        windows.retain(|(_user_id, method_id), entry| {
            let (window, _) = if let Some(ol) = self.method_overrides.get(method_id) {
                (ol.window, ol.max_requests)
            } else {
                (self.config.window, self.config.max_requests)
            };
            entry.cleanup(window, now);
            !entry.timestamps.is_empty()
        });
    }

    /// 当前活跃窗口数（监控用）
    pub fn active_window_count(&self) -> usize {
        self.windows.lock().len()
    }
}

/// Reads the same backend selection for local and Redis-capable hosts.
fn redis_requested() -> bool {
    std::env::var("RATE_LIMIT_BACKEND").is_ok_and(|backend| backend.eq_ignore_ascii_case("redis"))
}

impl RpcRateLimiter for RateLimiter {
    /// Uses the platform's configured in-memory or Redis sliding window.
    fn check(&self, user_id: i64, method_id: i32) -> RateLimitResult {
        RateLimiter::check(self, user_id, method_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic_rate_limit() {
        let config = RateLimitConfig {
            window: Duration::from_secs(1),
            max_requests: 3,
        };
        let limiter = RateLimiter::new(config);

        // 前3次应该放行
        for _ in 0..3 {
            assert!(matches!(limiter.check(1, 100), RateLimitResult::Allowed));
        }
        // 第4次应该限流
        assert!(matches!(
            limiter.check(1, 100),
            RateLimitResult::Limited { .. }
        ));
    }

    #[test]
    fn test_different_users_independent() {
        let config = RateLimitConfig {
            window: Duration::from_secs(1),
            max_requests: 2,
        };
        let limiter = RateLimiter::new(config);

        // 用户1消耗配额
        assert!(matches!(limiter.check(1, 100), RateLimitResult::Allowed));
        assert!(matches!(limiter.check(1, 100), RateLimitResult::Allowed));
        assert!(matches!(
            limiter.check(1, 100),
            RateLimitResult::Limited { .. }
        ));

        // 用户2不受影响
        assert!(matches!(limiter.check(2, 100), RateLimitResult::Allowed));
    }

    #[test]
    fn test_method_override() {
        let config = RateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: 100,
        };
        let mut limiter = RateLimiter::new(config);
        limiter.set_method_limit(
            200,
            MethodRateLimit {
                window: Duration::from_secs(60),
                max_requests: 1,
            },
        );

        assert!(matches!(limiter.check(1, 200), RateLimitResult::Allowed));
        assert!(matches!(
            limiter.check(1, 200),
            RateLimitResult::Limited { .. }
        ));

        // 其他方法不受 method_id=200 的限制
        assert!(matches!(limiter.check(1, 300), RateLimitResult::Allowed));
    }

    #[test]
    fn test_cleanup() {
        let config = RateLimitConfig {
            // Use a wider window to avoid flaky scheduling jitter in CI/debug runs.
            window: Duration::from_millis(100),
            max_requests: 1,
        };
        let limiter = RateLimiter::new(config);

        assert!(matches!(limiter.check(1, 100), RateLimitResult::Allowed));
        assert!(matches!(
            limiter.check(1, 100),
            RateLimitResult::Limited { .. }
        ));

        // 等待窗口过期
        std::thread::sleep(Duration::from_millis(150));

        limiter.cleanup_expired();
        assert_eq!(limiter.active_window_count(), 0);

        // 应该再次放行
        assert!(matches!(limiter.check(1, 100), RateLimitResult::Allowed));
    }
}
