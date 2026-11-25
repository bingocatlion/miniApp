//! Sends only cache operations that have passed the cache key and expiry policies.

use futures_util::StreamExt;
use redis::{
    aio::{ConnectionLike, MultiplexedConnection},
    FromRedisValue,
};

use super::{CacheKeyspace, CachePolicyError, CacheTtl};

/// Connects to a Redis endpoint and gives callers only scoped cache connections.
#[derive(Clone)]
pub struct CacheClient {
    client: redis::Client,
    keys: CacheKeyspace,
}

impl CacheClient {
    /// Validates a standalone endpoint and holds the namespace for each connection it opens.
    pub fn open(url: &str, keys: CacheKeyspace) -> Result<Self, CacheOperationError> {
        Ok(Self {
            client: redis::Client::open(url)?,
            keys,
        })
    }

    /// Connects to Redis for a batch of cache operations in the configured keyspace.
    pub async fn connect(&self) -> Result<CacheConnection, CacheOperationError> {
        let connection = self.client.get_multiplexed_async_connection().await?;
        Ok(CacheConnection::new(connection, self.keys.clone()))
    }

    /// Subscribe to an environment-scoped cache notification channel.
    pub async fn subscribe(&self, logical: &str) -> Result<CacheSubscription, CacheOperationError> {
        let channel = self.keys.key(logical)?;
        let mut pubsub = self.client.get_async_pubsub().await?;
        pubsub.subscribe(channel.as_str()).await?;
        Ok(CacheSubscription(pubsub))
    }
}

/// A received cache notification stream with scoped subscription.
pub struct CacheSubscription(redis::aio::PubSub);

impl CacheSubscription {
    /// Receive the next binary payload, or `None` when the connection closes.
    pub async fn next_payload(&mut self) -> Result<Option<Vec<u8>>, CacheOperationError> {
        self.0
            .on_message()
            .next()
            .await
            .map(|message| {
                message
                    .get_payload::<Vec<u8>>()
                    .map_err(CacheOperationError::from)
            })
            .transpose()
    }
}

/// An established Redis connection with an environment-scoped cache API.
#[derive(Clone)]
pub struct CacheConnection<C = MultiplexedConnection> {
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

    /// Checks the established connection before a caller relies on cache state.
    pub async fn ping(&mut self) -> Result<(), CacheOperationError> {
        redis::cmd("PING")
            .query_async::<String>(&mut self.transport)
            .await?;
        Ok(())
    }

    /// Gets a single value using its logical name.
    pub async fn get<T: FromRedisValue>(
        &mut self,
        logical: &str,
    ) -> Result<T, CacheOperationError> {
        let key = self.keys.key(logical)?;
        Ok(redis::cmd("GET")
            .arg(key.as_str())
            .query_async(&mut self.transport)
            .await?)
    }

    /// Remove an entry using its logical name.
    pub async fn delete(&mut self, logical: &str) -> Result<(), CacheOperationError> {
        let key = self.keys.key(logical)?;
        redis::cmd("DEL")
            .arg(key.as_str())
            .query_async::<i64>(&mut self.transport)
            .await?;
        Ok(())
    }

    /// Publish a notification to an environment-scoped channel.
    pub async fn publish(
        &mut self,
        logical: &str,
        payload: &[u8],
    ) -> Result<(), CacheOperationError> {
        let channel = self.keys.key(logical)?;
        redis::cmd("PUBLISH")
            .arg(channel.as_str())
            .arg(payload)
            .query_async::<i64>(&mut self.transport)
            .await?;
        Ok(())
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

    /// Advances a nonnegative marker atomically and expires the resulting key.
    pub async fn store_maximum(
        &mut self,
        logical: &str,
        value: u64,
        ttl_seconds: Option<u64>,
    ) -> Result<bool, CacheOperationError> {
        let key = self.keys.key(logical)?;
        let ttl = CacheTtl::from_seconds(ttl_seconds)?;
        // Compare decimal strings so Lua never rounds a generation to floating point.
        Ok(redis::cmd("EVAL")
            .arg(
                "local old = redis.call('GET', KEYS[1])
                  local new = ARGV[1]
                  if old and (#old > #new or (#old == #new and old > new)) then return 0 end
                  redis.call('SET', KEYS[1], new, 'EX', ARGV[2])
                  return 1",
            )
            .arg(1)
            .arg(key.as_str())
            .arg(value)
            .arg(ttl.seconds())
            .query_async(&mut self.transport)
            .await?)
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
        assert!(matches!(
            cache
                .store_maximum("mp:search:tomb:index:a", 17, None)
                .await,
            Err(CacheOperationError::Policy(CachePolicyError::MissingTtl))
        ));
        assert!(matches!(
            cache.get::<Option<String>>("other:hostkey:a").await,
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
