//! Sends only cache operations that have passed the cache key and expiry policies.

use redis::aio::ConnectionLike;

use super::{CacheKeyspace, CachePolicyError, CacheTtl};

/// An established Redis connection with an environment-scoped cache API.
#[derive(Clone)]
pub struct CacheConnection<C> {
    transport: C,
    keys: CacheKeyspace,
}

/// Distinguishes rejected cache requests from failures to execute them.
#[derive(Debug, thiserror::Error)]
pub enum CacheOperationError {
    #[error(transparent)]
    Policy(#[from] CachePolicyError),
    #[error("Redis cache command failed")]
    Backend(#[from] redis::RedisError),
}

impl<C: ConnectionLike> CacheConnection<C> {
    /// Restricts a Redis transport to scoped cache operations.
    pub fn new(transport: C, keys: CacheKeyspace) -> Self {
        Self { transport, keys }
    }

    /// Stores one value with an explicit expiration.
    pub async fn set(
        &mut self,
        logical: &str,
        value: &[u8],
        ttl_seconds: Option<u64>,
    ) -> Result<(), CacheOperationError> {
        let key = self.keys.key(logical)?;
        let ttl = CacheTtl::from_seconds(ttl_seconds)?;
        redis::cmd("SET")
            .arg(key.as_str())
            .arg(value)
            .arg("EX")
            .arg(ttl.seconds())
            .query_async::<()>(&mut self.transport)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use redis::{Cmd, Pipeline, RedisFuture, Value};

    use super::*;

    /// Records the commands that would cross the Redis transport boundary.
    #[derive(Default)]
    struct CapturedRedis {
        sent: Vec<Vec<u8>>,
    }

    impl ConnectionLike for CapturedRedis {
        /// Captures the request and acknowledges SET.
        fn req_packed_command<'a>(&'a mut self, command: &'a Cmd) -> RedisFuture<'a, Value> {
            self.sent.push(command.get_packed_command());
            Box::pin(async { Ok(Value::Okay) })
        }

        /// The operations in this test should never send a pipeline.
        fn req_packed_commands<'a>(
            &'a mut self,
            _: &'a Pipeline,
            _: usize,
            _: usize,
        ) -> RedisFuture<'a, Vec<Value>> {
            panic!("unexpected Redis pipeline")
        }

        /// The test transport uses Redis database zero.
        fn get_db(&self) -> i64 {
            0
        }
    }

    /// A cache write without a valid key and expiry never reaches Redis.
    #[tokio::test]
    async fn should_reject_invalid_cache_writes_before_dispatch() {
        let keys = CacheKeyspace::new("staging", None).unwrap();
        let mut cache = CacheConnection::new(CapturedRedis::default(), keys);
        assert!(matches!(
            cache.set("mp:hostkey:a", b"value", None).await,
            Err(CacheOperationError::Policy(CachePolicyError::MissingTtl))
        ));
        assert!(matches!(
            cache.set("mp:hostkey:a", b"value", Some(0)).await,
            Err(CacheOperationError::Policy(CachePolicyError::InvalidTtl))
        ));
        assert!(matches!(
            cache.set("other:hostkey:a", b"value", Some(10)).await,
            Err(CacheOperationError::Policy(CachePolicyError::InvalidKey))
        ));
        assert!(cache.transport.sent.is_empty());
    }

    /// The physical key and expiry are present in the same command.
    #[tokio::test]
    async fn should_send_the_rewritten_key_with_expiration_in_one_command() {
        let keys = CacheKeyspace::new("staging", None).unwrap();
        let mut cache = CacheConnection::new(CapturedRedis::default(), keys);
        cache.set("mp:hostkey:a", b"value", Some(10)).await.unwrap();
        assert_eq!(cache.transport.sent, [b"*5\r\n$3\r\nSET\r\n$20\r\nmp:staging:hostkey:a\r\n$5\r\nvalue\r\n$2\r\nEX\r\n$2\r\n10\r\n".to_vec()]);
    }
}
