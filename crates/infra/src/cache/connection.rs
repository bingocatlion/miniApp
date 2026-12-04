//! Sends only cache operations that have passed the cache key and expiry policies.

use futures_util::StreamExt;
use redis::{
    aio::{ConnectionLike, MultiplexedConnection},
    Cmd, FromRedisValue, Pipeline, RedisFuture, Value,
};
#[cfg(feature = "redis-runtime")]
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use super::{CacheKeyspace, CachePolicyError, CacheTtl};
#[cfg(feature = "redis-runtime")]
use crate::redis_runtime::{CacheError, RedisConfig, UnifiedRedisClient, UnifiedRedisConnection};

// Redis performs exact 64-bit increment arithmetic. Read the decimal representation for
// the reply so Lua never rounds a counter larger than its exactly representable integer range.
const INCREMENT_EXPIRING: &str = r#"
local key = KEYS[1]
local deadline = ARGV[1]
if not redis.call('GET', key) then
    redis.call('SET', key, '1', 'PXAT', deadline)
    return '1'
end
if not redis.acl_check_cmd('PEXPIREAT', key, deadline) then
    return redis.error_reply('NOPERM cache increment requires PEXPIREAT')
end
redis.call('INCR', key)
local value = redis.call('GET', key)
redis.call('PEXPIREAT', key, deadline)
return value
"#;
const DELETE_IF_VALUE: &str = r#"
if redis.call('GET', KEYS[1]) ~= ARGV[1] then return 0 end
return redis.call('DEL', KEYS[1])
"#;
const GET_EXPIRING: &str = r#"
local key = KEYS[1]
local expiry = redis.call('PEXPIRETIME', key)
if expiry <= 0 then return nil end
local value = redis.call('GET', key)
if not value then return nil end
return {value, expiry}
"#;

/// Connects to a Redis endpoint and gives callers only scoped cache connections.
#[derive(Clone)]
pub struct CacheClient {
    backend: Backend,
    keys: CacheKeyspace,
}

#[derive(Clone)]
enum Backend {
    Standalone(redis::Client),
    #[cfg(feature = "redis-runtime")]
    Topology(Arc<UnifiedRedisClient>),
}

impl CacheClient {
    /// Select the Redis topology before opening any connections.
    #[cfg(feature = "redis-runtime")]
    pub fn from_topology(
        config: RedisConfig,
        keys: CacheKeyspace,
    ) -> Result<Self, CacheOperationError> {
        config.validate()?;
        Ok(Self {
            backend: Backend::Topology(Arc::new(UnifiedRedisClient::new_lazy(config)?)),
            keys,
        })
    }

    /// Validates a standalone endpoint and holds the namespace for each connection it opens.
    pub fn open(url: &str, keys: CacheKeyspace) -> Result<Self, CacheOperationError> {
        Ok(Self {
            backend: Backend::Standalone(redis::Client::open(url)?),
            keys,
        })
    }

    /// Connects to Redis for a batch of cache operations in the configured keyspace.
    pub async fn connect(&self) -> Result<CacheConnection, CacheOperationError> {
        let transport = match &self.backend {
            Backend::Standalone(client) => {
                Transport::Standalone(client.get_multiplexed_async_connection().await?)
            }
            #[cfg(feature = "redis-runtime")]
            Backend::Topology(client) => {
                if let Some(connection) = client.shared_standalone_cache_connection().await? {
                    Transport::ManagedStandalone(connection)
                } else {
                    match client.get_connection().await? {
                        UnifiedRedisConnection::Standalone { connection, .. } => {
                            Transport::Standalone(connection)
                        }
                        UnifiedRedisConnection::Cluster { connection, .. } => {
                            Transport::Cluster(connection)
                        }
                    }
                }
            }
        };
        Ok(CacheConnection::new(
            CacheTransport(transport),
            self.keys.clone(),
        ))
    }

    /// Subscribe to an environment-scoped cache notification channel.
    pub async fn subscribe(&self, logical: &str) -> Result<CacheSubscription, CacheOperationError> {
        let channel = self.keys.key(logical)?;
        let pubsub = match &self.backend {
            Backend::Standalone(client) => {
                let mut pubsub = client.get_async_pubsub().await?;
                pubsub.subscribe(channel.as_str()).await?;
                pubsub
            }
            #[cfg(feature = "redis-runtime")]
            Backend::Topology(client) => client.cache_subscription(channel.as_str()).await?,
        };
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
pub struct CacheConnection<C = CacheTransport> {
    transport: C,
    keys: CacheKeyspace,
}

/// Redis transport selected by the cache client. Its underlying connection stays private.
#[derive(Clone)]
pub struct CacheTransport(Transport);

#[derive(Clone)]
enum Transport {
    Standalone(MultiplexedConnection),
    #[cfg(feature = "redis-runtime")]
    ManagedStandalone(redis::aio::ConnectionManager),
    #[cfg(feature = "redis-runtime")]
    Cluster(redis::cluster_async::ClusterConnection),
}

impl ConnectionLike for CacheTransport {
    fn req_packed_command<'a>(&'a mut self, cmd: &'a Cmd) -> RedisFuture<'a, Value> {
        match &mut self.0 {
            Transport::Standalone(connection) => connection.req_packed_command(cmd),
            #[cfg(feature = "redis-runtime")]
            Transport::ManagedStandalone(connection) => connection.req_packed_command(cmd),
            #[cfg(feature = "redis-runtime")]
            Transport::Cluster(connection) => connection.req_packed_command(cmd),
        }
    }

    fn req_packed_commands<'a>(
        &'a mut self,
        pipeline: &'a Pipeline,
        offset: usize,
        count: usize,
    ) -> RedisFuture<'a, Vec<Value>> {
        match &mut self.0 {
            Transport::Standalone(connection) => {
                connection.req_packed_commands(pipeline, offset, count)
            }
            #[cfg(feature = "redis-runtime")]
            Transport::ManagedStandalone(connection) => {
                connection.req_packed_commands(pipeline, offset, count)
            }
            #[cfg(feature = "redis-runtime")]
            Transport::Cluster(connection) => {
                connection.req_packed_commands(pipeline, offset, count)
            }
        }
    }

    fn get_db(&self) -> i64 {
        match &self.0 {
            Transport::Standalone(connection) => connection.get_db(),
            #[cfg(feature = "redis-runtime")]
            Transport::ManagedStandalone(connection) => connection.get_db(),
            #[cfg(feature = "redis-runtime")]
            Transport::Cluster(connection) => connection.get_db(),
        }
    }
}

/// Distinguishes rejected cache requests from failures to execute them.
#[derive(Debug, thiserror::Error)]
pub enum CacheOperationError {
    #[error(transparent)]
    Policy(#[from] CachePolicyError),
    #[error("Redis cache command failed")]
    Backend(#[from] redis::RedisError),
    #[cfg(feature = "redis-runtime")]
    #[error("Redis cache topology connection failed")]
    Topology(#[from] CacheError),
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

    /// Reads a value and its Unix-millisecond deadline in one scoped Redis 7 operation.
    /// Missing keys and keys without an expiry return `None`.
    pub async fn get_expiring<T: FromRedisValue>(
        &mut self,
        logical: &str,
    ) -> Result<Option<(T, i64)>, CacheOperationError> {
        let key = self.keys.key(logical)?;
        Ok(redis::cmd("EVAL")
            .arg(GET_EXPIRING)
            .arg(1)
            .arg(key.as_str())
            .query_async(&mut self.transport)
            .await?)
    }

    /// Reads and removes a value atomically using its logical name.
    pub async fn get_delete<T: FromRedisValue>(
        &mut self,
        logical: &str,
    ) -> Result<T, CacheOperationError> {
        let key = self.keys.key(logical)?;
        Ok(redis::cmd("GETDEL")
            .arg(key.as_str())
            .query_async(&mut self.transport)
            .await?)
    }

    /// Removes an entry atomically when its current bytes match the verified value.
    pub async fn delete_if_value(
        &mut self,
        logical: &str,
        expected: &[u8],
    ) -> Result<bool, CacheOperationError> {
        let key = self.keys.key(logical)?;
        Ok(redis::cmd("EVAL")
            .arg(DELETE_IF_VALUE)
            .arg(1)
            .arg(key.as_str())
            .arg(expected)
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

    /// Store an entry only while its key is absent, with an explicit expiration.
    pub async fn set_if_absent(
        &mut self,
        logical: &str,
        value: &[u8],
        ttl_seconds: Option<u64>,
    ) -> Result<bool, CacheOperationError> {
        let key = self.keys.key(logical)?;
        let ttl = CacheTtl::from_seconds(ttl_seconds)?;
        let response: Option<String> = redis::cmd("SET")
            .arg(key.as_str())
            .arg(value)
            .arg("NX")
            .arg("EX")
            .arg(ttl.seconds())
            .query_async(&mut self.transport)
            .await?;
        Ok(response.is_some())
    }

    /// Update the expiration of an existing cache entry.
    pub async fn expire(
        &mut self,
        logical: &str,
        ttl_seconds: Option<u64>,
    ) -> Result<bool, CacheOperationError> {
        let key = self.keys.key(logical)?;
        let ttl = CacheTtl::from_seconds(ttl_seconds)?;
        Ok(redis::cmd("EXPIRE")
            .arg(key.as_str())
            .arg(ttl.seconds())
            .query_async(&mut self.transport)
            .await?)
    }

    /// Increment a cache integer and reset its expiration atomically.
    pub async fn increment(
        &mut self,
        logical: &str,
        ttl_seconds: Option<u64>,
    ) -> Result<i64, CacheOperationError> {
        let key = self.keys.key(logical)?;
        let ttl = CacheTtl::from_seconds(ttl_seconds)?;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
            .ok_or(CachePolicyError::InvalidExpiry)?;
        let deadline = ttl
            .seconds()
            .checked_mul(1_000)
            .and_then(|millis| i64::try_from(millis).ok())
            .and_then(|millis| now_ms.checked_add(millis))
            .ok_or(CachePolicyError::InvalidExpiry)?;
        Ok(redis::cmd("EVAL")
            .arg(INCREMENT_EXPIRING)
            .arg(1)
            .arg(key.as_str())
            .arg(deadline)
            .query_async(&mut self.transport)
            .await?)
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

    /// The standalone topology reuses one connection across cache requests and reconnects after loss.
    #[cfg(feature = "redis-runtime")]
    #[tokio::test]
    #[ignore = "requires the disposable test-env Redis"]
    async fn standalone_cache_reuses_connections_and_recovers() {
        let url = std::env::var("MP_TEST_REDIS_URL").expect("disposable Redis URL");
        assert!(url.starts_with("redis://127.0.0.1:"));
        let keys = CacheKeyspace::new("test", None).expect("test namespace");
        let client = CacheClient::from_topology(RedisConfig::standalone(&url), keys)
            .expect("standalone cache configuration");

        let ids = futures_util::future::join_all((0..32).map(|_| async {
            let mut connection = client.connect().await.expect("cache connection");
            redis::cmd("CLIENT")
                .arg("ID")
                .query_async::<i64>(&mut connection.transport)
                .await
                .expect("cache connection ID")
        }))
        .await;
        let original = ids[0];
        assert!(ids.iter().all(|id| *id == original), "Redis IDs: {ids:?}");

        let mut control = redis::Client::open(url)
            .expect("Redis client")
            .get_multiplexed_async_connection()
            .await
            .expect("separate test connection");
        let killed: i64 = redis::cmd("CLIENT")
            .arg(("KILL", "ID", original))
            .query_async(&mut control)
            .await
            .expect("close the test cache connection");
        assert_eq!(killed, 1);

        let recovered = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let mut connection = client.connect().await.expect("cache connection");
                if let Ok(id) = redis::cmd("CLIENT")
                    .arg("ID")
                    .query_async::<i64>(&mut connection.transport)
                    .await
                {
                    break id;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("connection should recover");
        assert_ne!(recovered, original);
    }

    /// Records the commands that would cross the Redis transport boundary.
    #[derive(Default)]
    struct CapturedRedis {
        sent: Vec<Vec<u8>>,
        response: Option<Value>,
    }

    impl ConnectionLike for CapturedRedis {
        /// Captures the request and returns the configured Redis reply.
        fn req_packed_command<'a>(&'a mut self, command: &'a Cmd) -> RedisFuture<'a, Value> {
            self.sent.push(command.get_packed_command());
            let response = self.response.take().unwrap_or(Value::Okay);
            Box::pin(async { Ok(response) })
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
        assert!(matches!(
            cache.delete_if_value("other:hostkey:a", b"value").await,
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

    /// Consumes a previously verified value with a single scoped Redis command.
    #[tokio::test]
    async fn should_compare_and_consume_in_one_scoped_command() {
        let keys = CacheKeyspace::new("staging", None).unwrap();
        let mut cache = CacheConnection::new(CapturedRedis::default(), keys);
        let expected = b"verified\0binary\xffvalue";
        for (reply, consumed) in [(0, false), (1, true)] {
            cache.transport.response = Some(Value::Int(reply));
            assert_eq!(
                cache
                    .delete_if_value("mp:consent:fixture", expected)
                    .await
                    .unwrap(),
                consumed
            );
        }
        let command = redis::cmd("EVAL")
            .arg(DELETE_IF_VALUE)
            .arg(1)
            .arg("mp:staging:consent:fixture")
            .arg(expected.as_slice())
            .get_packed_command();
        assert_eq!(cache.transport.sent, [command.clone(), command]);
    }
}
