#![allow(dead_code)]

//! 频控（Rate Limiter）
//!
//! 按 user_id + method_id 维度的滑动窗口限流器。
//! 设计文档 §14：按用户+Chat/Channel 维度的速率限制；机器人命令单独限流。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(feature = "redis-cache")]
use std::time::{SystemTime, UNIX_EPOCH};

use log::warn;
use parking_lot::Mutex;

#[cfg(feature = "redis-cache")]
use redis::Commands;

/// 频控判定结果
#[derive(Debug, Clone)]
pub enum RateLimitResult {
    /// 放行
    Allowed,
    /// 限流，剩余冷却时间
    Limited { retry_after: Duration },
}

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
            max_requests: 60,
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
    redis_conn: Option<Arc<Mutex<redis::Connection>>>,
    #[cfg(feature = "redis-cache")]
    redis_key_prefix: String,
}

impl RateLimiter {
    pub fn new(config: RateLimitConfig) -> Self {
        Self {
            config,
            method_overrides: HashMap::new(),
            windows: Arc::new(Mutex::new(HashMap::new())),
            #[cfg(feature = "redis-cache")]
            redis_conn: None,
            #[cfg(feature = "redis-cache")]
            redis_key_prefix: "uakweb:gateway:ratelimit".to_string(),
        }
    }

    /// 从环境变量创建限流器。
    ///
    /// - RATE_LIMIT_BACKEND=inmemory|redis
    /// - RATE_LIMIT_REDIS_URL（可选，默认回退 REDIS_URL）
    /// - RATE_LIMIT_REDIS_PREFIX（可选）
    pub fn from_env(config: RateLimitConfig) -> Self {
        #[cfg(feature = "redis-cache")]
        let mut limiter = Self::new(config);
        #[cfg(not(feature = "redis-cache"))]
        let limiter = Self::new(config);

        let backend = std::env::var("RATE_LIMIT_BACKEND")
            .unwrap_or_else(|_| "inmemory".to_string())
            .to_lowercase();
        if backend == "redis" {
            #[cfg(feature = "redis-cache")]
            {
                limiter.try_enable_redis_backend();
            }
            #[cfg(not(feature = "redis-cache"))]
            {
                warn!(
                    "RATE_LIMIT_BACKEND=redis ignored because binary was built without redis-cache feature"
                );
            }
        }

        limiter
    }

    #[cfg(feature = "redis-cache")]
    fn try_enable_redis_backend(&mut self) {
        let redis_url = std::env::var("RATE_LIMIT_REDIS_URL")
            .or_else(|_| std::env::var("REDIS_URL"))
            .unwrap_or_else(|_| "redis://127.0.0.1:6379".to_string());

        match redis::Client::open(redis_url.clone()).and_then(|c| c.get_connection()) {
            Ok(conn) => {
                self.redis_conn = Some(Arc::new(Mutex::new(conn)));
                self.redis_key_prefix = std::env::var("RATE_LIMIT_REDIS_PREFIX")
                    .unwrap_or_else(|_| "uakweb:gateway:ratelimit".to_string());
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
        let conn = self.redis_conn.as_ref()?;
        let (window, max) = self.get_limits(method_id);
        let window_ms = (window.as_millis() as i64).max(1);

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis() as i64;

        // Single key per user+method, no bucket suffix (true sliding window)
        let key = format!("{}:{}:{}", self.redis_key_prefix, user_id, method_id);

        let mut conn_guard = conn.lock();

        // Lua sliding window: ZREMRANGEBYSCORE cleanup → ZCARD count → conditional ZADD
        // Sorted set members are unique timestamps (with microsecond suffix to avoid collision)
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

        let ttl_secs = (window.as_secs() + 1).max(1) as i64;

        let result: Result<(i64, i64), _> = redis::Script::new(lua_script)
            .key(&key)
            .arg(now_ms)
            .arg(window_ms)
            .arg(max as i64)
            .arg(ttl_secs)
            .invoke(&mut *conn_guard);

        let (status, value) = match result {
            Ok(v) => v,
            Err(e) => {
                warn!(
                    "Redis rate limiter script failed, fallback to memory: {}",
                    e
                );
                return None;
            }
        };

        if status == 0 {
            Some(RateLimitResult::Allowed)
        } else {
            let retry_after_ms = value.max(1);
            Some(RateLimitResult::Limited {
                retry_after: Duration::from_millis(retry_after_ms as u64),
            })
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
