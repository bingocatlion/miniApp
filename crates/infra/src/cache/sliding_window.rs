//! Atomically checks tenant or client rate windows in the deployment keyspace.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use uuid::Uuid;

use super::{CacheKeyspace, CacheOperationError, CachePolicyError};

const CHECK_WINDOW: &str = r#"
    local key = KEYS[1]
    local now = tonumber(ARGV[1])
    local window = tonumber(ARGV[2])
    local limit = tonumber(ARGV[3])
    redis.call('ZREMRANGEBYSCORE', key, '-inf', now - window)
    local count = redis.call('ZCARD', key)
    if count >= limit then
        local oldest = redis.call('ZRANGE', key, 0, 0, 'WITHSCORES')
        local remaining = oldest[2] and (tonumber(oldest[2]) + window - now) or 0
        return {1, remaining}
    end
    redis.call('ZADD', key, now, ARGV[5])
    redis.call('PEXPIREAT', key, ARGV[4])
    return {0, limit - count - 1}
"#;

/// Shared Redis state for one group of rate limit keys.
pub struct RedisSlidingWindow {
    connection: Mutex<redis::Connection>,
    keys: CacheKeyspace,
}

/// Result of checking one request against Redis.
pub enum SlidingWindowDecision {
    Allowed { remaining: u32 },
    Limited { retry_after: Duration },
}

impl RedisSlidingWindow {
    /// Opens the shared rate-limit connection in the configured deployment namespace.
    pub fn connect(url: &str, keys: CacheKeyspace) -> Result<Self, CacheOperationError> {
        let connection = redis::Client::open(url)?.get_connection()?;
        Ok(Self {
            connection: Mutex::new(connection),
            keys,
        })
    }

    /// Drops old entries and records the request only when the window has capacity.
    pub fn check(
        &self,
        logical_key: &str,
        now: SystemTime,
        window: Duration,
        limit: u32,
    ) -> Result<SlidingWindowDecision, CacheOperationError> {
        let key = self.keys.key(logical_key)?;
        let now_ms = now
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
            .ok_or(CachePolicyError::InvalidExpiry)?;
        let window_ms = i64::try_from(window.as_millis())
            .map_err(|_| CachePolicyError::InvalidExpiry)?
            .max(1);
        let expires_at = window
            .as_secs()
            .checked_add(1)
            .and_then(|ttl| ttl.checked_mul(1000))
            .and_then(|ttl| i64::try_from(ttl).ok())
            .and_then(|ttl| now_ms.checked_add(ttl))
            .ok_or(CachePolicyError::InvalidExpiry)?;

        let (limited, value): (bool, i64) = redis::Script::new(CHECK_WINDOW)
            .key(key.as_str())
            .arg(now_ms)
            .arg(window_ms)
            .arg(limit)
            .arg(expires_at)
            .arg(Uuid::new_v4().to_string())
            .invoke(&mut *self.connection.lock())?;
        if limited {
            Ok(SlidingWindowDecision::Limited {
                retry_after: Duration::from_millis(value.max(1) as u64),
            })
        } else {
            Ok(SlidingWindowDecision::Allowed {
                remaining: value.max(0) as u32,
            })
        }
    }
}
