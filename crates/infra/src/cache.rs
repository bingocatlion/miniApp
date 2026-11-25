//! Environment-scoped keys and expiration rules for platform caches.

use std::num::NonZeroU64;

#[cfg(feature = "redis")]
mod connection;
#[cfg(feature = "redis")]
pub use connection::{
    CacheClient, CacheConnection, CacheOperationError, CacheSubscription, CacheTransport,
};
#[cfg(feature = "redis")]
mod sliding_window;
#[cfg(feature = "redis")]
pub use sliding_window::{RedisSlidingWindow, SlidingWindowDecision};

/// The explicit expiration attached to a cache write.
pub struct CacheTtl(NonZeroU64);

impl CacheTtl {
    /// Validates the caller's expiration before an operation is dispatched.
    pub fn from_seconds(seconds: Option<u64>) -> Result<Self, CachePolicyError> {
        let seconds = seconds.ok_or(CachePolicyError::MissingTtl)?;
        let seconds = NonZeroU64::new(seconds).ok_or(CachePolicyError::InvalidTtl)?;
        Ok(Self(seconds))
    }

    /// Returns the positive number of seconds sent to Redis.
    pub fn seconds(&self) -> u64 {
        self.0.get()
    }
}

/// Maps platform cache addresses into one deployment's physical keyspace.
#[derive(Clone)]
pub struct CacheKeyspace {
    prefix: String,
}

impl CacheKeyspace {
    /// Resolves the deployment prefix from the server's environment settings.
    pub fn from_env() -> Result<Self, CachePolicyError> {
        use std::env::{var, VarError};

        let mode = var("RUN_MODE").or_else(|error| match error {
            VarError::NotPresent => Ok("development".into()),
            _ => Err(CachePolicyError::InvalidPrefix),
        })?;
        let prefix = match var("REDIS_KEY_PREFIX") {
            Ok(prefix) => Some(prefix),
            Err(VarError::NotPresent) => None,
            Err(_) => return Err(CachePolicyError::InvalidPrefix),
        };
        Self::new(&mode, prefix.as_deref())
    }

    /// Resolves a cache keyspace from the run mode and optional configured prefix.
    pub fn new(run_mode: &str, prefix: Option<&str>) -> Result<Self, CachePolicyError> {
        let prefix = match prefix {
            Some(prefix) if !prefix.trim().is_empty() => prefix.to_owned(),
            None if !run_mode.trim().is_empty() => format!("mp:{run_mode}:"),
            _ => return Err(CachePolicyError::InvalidPrefix),
        };
        Ok(Self { prefix })
    }

    /// Maps an `mp:` logical key or channel to its physical Redis address.
    pub fn key(&self, logical: &str) -> Result<CacheKey, CachePolicyError> {
        let suffix = logical
            .strip_prefix("mp:")
            .filter(|suffix| !suffix.is_empty())
            .ok_or(CachePolicyError::InvalidKey)?;
        Ok(CacheKey(format!("{}{suffix}", self.prefix)))
    }
}

/// An address validated and rewritten by a cache keyspace.
pub struct CacheKey(String);

impl CacheKey {
    /// Supplies the physical address to the transport.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A configuration or programming error identified before contacting Redis.
#[derive(Debug, thiserror::Error)]
pub enum CachePolicyError {
    #[error("REDIS_KEY_PREFIX must be nonempty or derived from a nonempty RUN_MODE")]
    InvalidPrefix,
    #[error("logical cache keys must start with mp: and include a suffix")]
    InvalidKey,
    #[error("tenant cache domain and resource ID must each be a nonempty key segment")]
    InvalidKeySegment,
    #[error("cache writes require a TTL")]
    MissingTtl,
    #[error("cache TTL must be positive")]
    InvalidTtl,
    #[error("cache expiration cannot be represented as a Redis timestamp")]
    InvalidExpiry,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both the default and an explicit prefix replace just the leading logical prefix.
    #[test]
    fn should_rewrite_the_logical_prefix_before_sending_a_redis_key() {
        // given
        let logical = "mp:hostkey:mp:hk_ABC";
        let staging = CacheKeyspace::new("staging", None).unwrap();
        let custom = CacheKeyspace::new("staging", Some("mp:smoke:")).unwrap();

        // when / then
        assert_eq!(
            staging.key(logical).unwrap().as_str(),
            "mp:staging:hostkey:mp:hk_ABC"
        );
        assert_eq!(
            custom.key(logical).unwrap().as_str(),
            "mp:smoke:hostkey:mp:hk_ABC"
        );
        assert!(matches!(
            staging.key("foo:bar"),
            Err(CachePolicyError::InvalidKey)
        ));
        assert!(matches!(
            staging.key("mp:"),
            Err(CachePolicyError::InvalidKey)
        ));
        assert!(matches!(
            CacheKeyspace::new("staging", Some("")),
            Err(CachePolicyError::InvalidPrefix)
        ));
    }

    /// Absent and zero expirations fail before a cache command can use them.
    #[test]
    fn should_require_a_positive_ttl_for_cache_writes() {
        assert!(matches!(
            CacheTtl::from_seconds(None),
            Err(CachePolicyError::MissingTtl)
        ));
        assert!(matches!(
            CacheTtl::from_seconds(Some(0)),
            Err(CachePolicyError::InvalidTtl)
        ));
        assert_eq!(CacheTtl::from_seconds(Some(600)).unwrap().seconds(), 600);
    }
}
