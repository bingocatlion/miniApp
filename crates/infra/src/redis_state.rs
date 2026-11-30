//! Redis transport for existing IM state. Its callers own the persisted addresses and lifecycles.
//! New expiring cache entries use [crate::cache].

use std::collections::HashMap;
use std::time::Duration;

/// An error opening, connecting to, or operating on Redis state.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct RedisStateError(#[from] redis::RedisError);

/// A connection factory for existing IM Redis state.
#[derive(Clone)]
pub struct RedisStateClient(redis::Client);

impl std::fmt::Debug for RedisStateClient {
    /// Omit the configured endpoint and its credentials.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisStateClient").finish_non_exhaustive()
    }
}

impl RedisStateClient {
    /// Parse the endpoint without connecting.
    pub fn open(url: &str) -> Result<Self, RedisStateError> {
        Ok(Self(redis::Client::open(url)?))
    }

    /// Open a synchronous connection for the existing state adapters.
    pub fn connect(&self) -> Result<RedisStateConnection, RedisStateError> {
        Ok(RedisStateConnection(self.0.get_connection()?))
    }

    /// Open a synchronous connection with bounded connect, read and write operations.
    pub fn connect_with_timeout(
        &self,
        timeout: Duration,
    ) -> Result<RedisStateConnection, RedisStateError> {
        let connection = self.0.get_connection_with_timeout(timeout)?;
        connection.set_read_timeout(Some(timeout))?;
        connection.set_write_timeout(Some(timeout))?;
        Ok(RedisStateConnection(connection))
    }
}

/// A connection that exposes the operations used by IM state adapters.
pub struct RedisStateConnection(redis::Connection);

impl RedisStateConnection {
    /// Read a stored integer, preserving a missing value.
    pub fn get_integer(&mut self, key: &str) -> Result<Option<i64>, RedisStateError> {
        Ok(redis::cmd("GET").arg(key).query(&mut self.0)?)
    }

    /// Read stored bytes, preserving a missing value.
    pub fn get_bytes(&mut self, key: &str) -> Result<Option<Vec<u8>>, RedisStateError> {
        Ok(redis::cmd("GET").arg(key).query(&mut self.0)?)
    }

    /// Replace the stored integer.
    pub fn set_integer(&mut self, key: &str, value: i64) -> Result<(), RedisStateError> {
        Ok(redis::cmd("SET").arg(key).arg(value).query(&mut self.0)?)
    }

    /// Replace the stored bytes.
    pub fn set_bytes(&mut self, key: &str, value: &[u8]) -> Result<(), RedisStateError> {
        Ok(redis::cmd("SET").arg(key).arg(value).query(&mut self.0)?)
    }

    /// Increment the stored integer atomically, returning its new value.
    pub fn increment(&mut self, key: &str, delta: i64) -> Result<i64, RedisStateError> {
        Ok(redis::cmd("INCRBY")
            .arg(key)
            .arg(delta)
            .query(&mut self.0)?)
    }

    /// Advance a configuration version by one and return the new version.
    pub fn next_version(&mut self, key: &str) -> Result<i64, RedisStateError> {
        Ok(redis::cmd("INCR").arg(key).query(&mut self.0)?)
    }

    /// Create the integer if it does not yet exist, returning whether it was created.
    pub fn init_integer(&mut self, key: &str, initial: i64) -> Result<bool, RedisStateError> {
        Ok(redis::cmd("SETNX")
            .arg(key)
            .arg(initial)
            .query(&mut self.0)?)
    }

    /// Advance the current leased counter to at least the supplied value atomically.
    pub fn advance_integer(&mut self, key: &str, target: i64) -> Result<i64, RedisStateError> {
        let script = redis::Script::new(
            r#"
            local current = redis.call("GET", KEYS[1])
            if current == false or tonumber(current) < tonumber(ARGV[1]) then
                redis.call("SET", KEYS[1], ARGV[1])
                return tonumber(ARGV[1])
            end
            return tonumber(current)
            "#,
        );
        Ok(script.key(key).arg(target).invoke(&mut self.0)?)
    }

    /// Delete a state key and return the number of keys removed.
    pub fn delete(&mut self, key: &str) -> Result<i64, RedisStateError> {
        Ok(redis::cmd("DEL").arg(key).query(&mut self.0)?)
    }

    /// Check whether a state key exists.
    pub fn exists(&mut self, key: &str) -> Result<bool, RedisStateError> {
        Ok(redis::cmd("EXISTS").arg(key).query(&mut self.0)?)
    }

    /// Read the TTL in seconds, including Redis's missing and persistent sentinel values.
    pub fn ttl(&mut self, key: &str) -> Result<i64, RedisStateError> {
        Ok(redis::cmd("TTL").arg(key).query(&mut self.0)?)
    }

    /// Set the lifecycle of an existing sequence queue.
    pub fn set_expiry(&mut self, key: &str, seconds: i64) -> Result<bool, RedisStateError> {
        Ok(redis::cmd("EXPIRE")
            .arg(key)
            .arg(seconds)
            .query(&mut self.0)?)
    }

    /// Remove the expiry of an existing sequence queue.
    pub fn persist(&mut self, key: &str) -> Result<bool, RedisStateError> {
        Ok(redis::cmd("PERSIST").arg(key).query(&mut self.0)?)
    }

    /// Insert a sequence queue member with its delivery sequence as score.
    pub fn queue_add(&mut self, key: &str, seq: i64, member: &str) -> Result<i64, RedisStateError> {
        Ok(redis::cmd("ZADD")
            .arg(key)
            .arg(seq)
            .arg(member)
            .query(&mut self.0)?)
    }

    /// Read ordered members, optionally starting strictly after a delivery sequence.
    pub fn queue_range(
        &mut self,
        key: &str,
        after: Option<i64>,
        limit: usize,
    ) -> Result<Vec<String>, RedisStateError> {
        let lower = after.map_or_else(|| "-inf".to_owned(), |seq| format!("({seq}"));
        Ok(redis::cmd("ZRANGEBYSCORE")
            .arg(key)
            .arg(lower)
            .arg("+inf")
            .arg("LIMIT")
            .arg(0)
            .arg(limit)
            .query(&mut self.0)?)
    }

    /// Reads members whose scores lie within the inclusive bounds.
    pub fn queue_score_range(
        &mut self,
        key: &str,
        first: i64,
        last: i64,
    ) -> Result<Vec<String>, RedisStateError> {
        Ok(redis::cmd("ZRANGEBYSCORE")
            .arg(key)
            .arg(first)
            .arg(last)
            .query(&mut self.0)?)
    }

    /// Remove a batch of sequence queue members by their stored representation.
    pub fn queue_remove(&mut self, key: &str, members: &[String]) -> Result<i64, RedisStateError> {
        if members.is_empty() {
            return Ok(0);
        }
        Ok(redis::cmd("ZREM")
            .arg(key)
            .arg(members)
            .query(&mut self.0)?)
    }

    /// Return the number of sequence queue members.
    pub fn queue_count(&mut self, key: &str) -> Result<i64, RedisStateError> {
        Ok(redis::cmd("ZCARD").arg(key).query(&mut self.0)?)
    }

    /// Remove all sequence queue members strictly below the supplied sequence.
    pub fn queue_trim_before(&mut self, key: &str, seq: i64) -> Result<i64, RedisStateError> {
        Ok(redis::cmd("ZREMRANGEBYSCORE")
            .arg(key)
            .arg("-inf")
            .arg(format!("({seq}"))
            .query(&mut self.0)?)
    }

    /// Write a field in a cluster registry hash.
    pub fn hash_set(
        &mut self,
        key: &str,
        field: &str,
        value: &str,
    ) -> Result<usize, RedisStateError> {
        Ok(redis::cmd("HSET")
            .arg(key)
            .arg(field)
            .arg(value)
            .query(&mut self.0)?)
    }

    /// Insert a field without overwriting a concurrent registry entry.
    pub fn hash_set_if_absent(
        &mut self,
        key: &str,
        field: &str,
        value: &str,
    ) -> Result<bool, RedisStateError> {
        Ok(redis::cmd("HSETNX")
            .arg(key)
            .arg(field)
            .arg(value)
            .query(&mut self.0)?)
    }

    /// Initialize all entries together only when the shared hash is empty.
    pub fn hash_initialize_if_empty(
        &mut self,
        key: &str,
        fields: &[(String, String)],
    ) -> Result<(), RedisStateError> {
        let script = redis::Script::new(
            r#"
            if redis.call("HLEN", KEYS[1]) == 0 then
                for i = 1, #ARGV, 2 do
                    redis.call("HSET", KEYS[1], ARGV[i], ARGV[i + 1])
                end
            end
            "#,
        );
        let mut invocation = script.prepare_invoke();
        invocation.key(key);
        for (field, value) in fields {
            invocation.arg(field).arg(value);
        }
        Ok(invocation.invoke(&mut self.0)?)
    }

    /// Replace a hash field only if its stored value still matches an earlier read.
    pub fn hash_replace_if_current(
        &mut self,
        key: &str,
        field: &str,
        expected: &str,
        value: &str,
    ) -> Result<bool, RedisStateError> {
        let script = redis::Script::new(
            r#"
            if redis.call("HGET", KEYS[1], ARGV[1]) ~= ARGV[2] then
                return 0
            end
            redis.call("HSET", KEYS[1], ARGV[1], ARGV[3])
            return 1
            "#,
        );
        Ok(script
            .key(key)
            .arg(field)
            .arg(expected)
            .arg(value)
            .invoke(&mut self.0)?)
    }

    /// Read a field in a cluster registry hash.
    pub fn hash_get(&mut self, key: &str, field: &str) -> Result<Option<String>, RedisStateError> {
        Ok(redis::cmd("HGET").arg(key).arg(field).query(&mut self.0)?)
    }

    /// Read all fields in a cluster registry hash.
    pub fn hash_entries(&mut self, key: &str) -> Result<HashMap<String, String>, RedisStateError> {
        Ok(redis::cmd("HGETALL").arg(key).query(&mut self.0)?)
    }

    /// Delete a field in a cluster registry hash.
    pub fn hash_delete(&mut self, key: &str, field: &str) -> Result<usize, RedisStateError> {
        Ok(redis::cmd("HDEL").arg(key).arg(field).query(&mut self.0)?)
    }

    /// Publish a configuration change to listeners.
    pub fn publish(&mut self, channel: &str, payload: &[u8]) -> Result<i64, RedisStateError> {
        Ok(redis::cmd("PUBLISH")
            .arg(channel)
            .arg(payload)
            .query(&mut self.0)?)
    }

    /// Subscribe on this connection to a configuration change channel.
    pub fn subscribe(
        &mut self,
        channel: &str,
    ) -> Result<RedisStateSubscription<'_>, RedisStateError> {
        let mut subscription = self.0.as_pubsub();
        subscription.subscribe(channel)?;
        Ok(RedisStateSubscription(subscription))
    }
}

/// A blocking configuration change subscription.
pub struct RedisStateSubscription<'a>(redis::PubSub<'a>);

impl RedisStateSubscription<'_> {
    /// Receive the next change. Returns `None` after an idle timeout or for an undecodable payload.
    pub fn next_payload(&mut self) -> Result<Option<Vec<u8>>, RedisStateError> {
        match self.0.get_message() {
            Ok(message) => Ok(message.get_payload().ok()),
            Err(error) if error.is_timeout() => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Reuse the isolated Redis fixture used by the runtime tests.
    fn fixture() -> Option<RedisStateClient> {
        let Ok(url) = std::env::var("MP_TEST_REDIS_URL") else {
            eprintln!("skip Redis IM state contract: set MP_TEST_REDIS_URL");
            return None;
        };
        Some(RedisStateClient::open(&url).unwrap())
    }

    /// Allocate a physical key shared by the opaque interface and the independent SDK reader.
    fn test_key() -> String {
        format!("updates:test:redis_state:{}", uuid::Uuid::new_v4())
    }

    /// Invalid URLs fail during construction and debug formatting protects the credentials.
    #[test]
    fn client_reports_invalid_endpoints_and_omits_credentials_from_debug() {
        assert!(RedisStateClient::open("://bad-url").is_err());
        let client = RedisStateClient::open("redis://user:secret@127.0.0.1/").unwrap();
        assert_eq!(format!("{client:?}"), "RedisStateClient { .. }");
    }

    /// Existing sequence watermarks retain their numerical value and indefinite lifetime.
    #[test]
    fn redis_state_reads_existing_leased_counters_without_changing_their_lifetime() {
        let Some(client) = fixture() else {
            return;
        };
        let key = test_key();
        let mut sdk = client.0.get_connection().unwrap();
        let mut state = client.connect().unwrap();

        redis::cmd("SET").arg(&key).arg(12).exec(&mut sdk).unwrap();
        assert_eq!(state.get_integer(&key).unwrap(), Some(12));
        assert!(!state.init_integer(&key, 18).unwrap());
        assert_eq!(state.increment(&key, 4).unwrap(), 16);
        assert_eq!(state.advance_integer(&key, 14).unwrap(), 16);
        assert_eq!(state.advance_integer(&key, 20).unwrap(), 20);
        state.set_integer(&key, 21).unwrap();
        assert_eq!(
            redis::cmd("GET").arg(&key).query::<i64>(&mut sdk).unwrap(),
            21
        );
        assert_eq!(state.ttl(&key).unwrap(), -1);
        assert_eq!(state.delete(&key).unwrap(), 1);
        assert_eq!(state.get_integer(&key).unwrap(), None);
        assert!(state.init_integer(&key, 8).unwrap());
        assert_eq!(state.get_integer(&key).unwrap(), Some(8));
        state.delete(&key).unwrap();
    }

    /// The queue reads old members in delivery order and keeps its explicit lifecycle.
    #[test]
    fn redis_state_preserves_sequence_queue_members_and_exclusive_score_bounds() {
        let Some(client) = fixture() else {
            return;
        };
        let key = test_key();
        let mut sdk = client.0.get_connection().unwrap();
        let mut state = client.connect().unwrap();

        redis::cmd("ZADD")
            .arg(&key)
            .arg(1)
            .arg("old")
            .exec(&mut sdk)
            .unwrap();
        state.queue_add(&key, 3, "latest").unwrap();
        state.queue_add(&key, 2, "middle").unwrap();
        assert!(state.exists(&key).unwrap());
        assert_eq!(state.queue_count(&key).unwrap(), 3);
        assert_eq!(state.queue_range(&key, None, 2).unwrap(), ["old", "middle"]);
        assert_eq!(state.queue_range(&key, Some(2), 5).unwrap(), ["latest"]);
        assert!(state.set_expiry(&key, 60).unwrap());
        assert!((1..=60).contains(&state.ttl(&key).unwrap()));
        assert!(state.persist(&key).unwrap());
        assert_eq!(state.ttl(&key).unwrap(), -1);
        assert_eq!(state.queue_trim_before(&key, 2).unwrap(), 1);
        assert_eq!(state.queue_remove(&key, &["latest".to_owned()]).unwrap(), 1);
        assert_eq!(state.queue_remove(&key, &[]).unwrap(), 0);
        assert_eq!(state.queue_range(&key, None, 5).unwrap(), ["middle"]);
        state.delete(&key).unwrap();
        assert!(!state.exists(&key).unwrap());
    }

    /// Configuration uses binary-safe payloads and the registry still stores text fields.
    #[test]
    fn redis_state_round_trips_binary_config_notifications_and_registry_fields() {
        let Some(client) = fixture() else {
            return;
        };
        let config_key = test_key();
        let version_key = test_key();
        let registry_key = test_key();
        let channel = test_key();
        let payload = b"\x00\xff";
        let mut state = client.connect().unwrap();
        let mut listening = client.connect().unwrap();
        listening
            .0
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut subscription = listening.subscribe(&channel).unwrap();

        assert_eq!(state.get_bytes(&config_key).unwrap(), None);
        assert_eq!(state.next_version(&version_key).unwrap(), 1);
        assert_eq!(state.next_version(&version_key).unwrap(), 2);
        state.set_bytes(&config_key, payload).unwrap();
        assert_eq!(
            state.get_bytes(&config_key).unwrap().as_deref(),
            Some(&payload[..])
        );
        assert_eq!(state.publish(&channel, payload).unwrap(), 1);
        assert_eq!(
            subscription.next_payload().unwrap().as_deref(),
            Some(&payload[..])
        );

        assert_eq!(state.hash_get(&registry_key, "node").unwrap(), None);
        assert_eq!(state.hash_set(&registry_key, "node", "29").unwrap(), 1);
        assert_eq!(
            state.hash_get(&registry_key, "node").unwrap().as_deref(),
            Some("29")
        );
        assert_eq!(
            state.hash_entries(&registry_key).unwrap(),
            HashMap::from([("node".to_owned(), "29".to_owned())])
        );
        assert_eq!(state.hash_delete(&registry_key, "node").unwrap(), 1);
        assert!(state.hash_entries(&registry_key).unwrap().is_empty());
        state.delete(&config_key).unwrap();
        state.delete(&version_key).unwrap();
    }
}
