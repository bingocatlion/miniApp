//! Platform cache namespace adapter for the shared IM rate limiter.

use std::ops::{Deref, DerefMut};

use mp_im::routing::rate_limiter::RateLimiter as SharedRateLimiter;
use mp_im::routing::rpc_registry::RpcRateLimiter;

pub use mp_im::routing::rate_limiter::{MethodRateLimit, RateLimitConfig};
pub use mp_im::routing::rpc_registry::RateLimitResult;

/// Configures the shared limiter with the platform's deployment namespace.
pub struct RateLimiter(SharedRateLimiter);

impl RateLimiter {
    /// Creates a platform limiter with local windows.
    pub fn new(config: RateLimitConfig) -> Self {
        Self(SharedRateLimiter::new(config))
    }

    /// Reads the existing limiter settings and uses the loaded platform cache configuration.
    pub fn from_env(config: RateLimitConfig) -> Self {
        #[cfg(feature = "redis-cache")]
        let limiter =
            SharedRateLimiter::from_env_using(config, crate::config::redis_cache_keyspace);
        #[cfg(not(feature = "redis-cache"))]
        let limiter = SharedRateLimiter::from_env_local(config);
        Self(limiter)
    }
}

impl Deref for RateLimiter {
    type Target = SharedRateLimiter;

    /// Exposes the existing limiter operations.
    fn deref(&self) -> &SharedRateLimiter {
        &self.0
    }
}

impl DerefMut for RateLimiter {
    /// Lets the host configure method limits during startup.
    fn deref_mut(&mut self) -> &mut SharedRateLimiter {
        &mut self.0
    }
}

impl RpcRateLimiter for RateLimiter {
    /// Checks the configured Redis or local window.
    fn check(&self, user_id: i64, method_id: i32) -> RateLimitResult {
        self.0.check(user_id, method_id)
    }
}
