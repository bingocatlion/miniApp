//! Redis SeqQueueStore（P5-5-4）。
//!
//! 核心语义：
//! - `ZADD` 写入（score = `delivery_seq`）；
//! - `ZRANGEBYSCORE` 有序读取；
//! - `EXPIRE/PERSIST` 管理队列 key 生命周期。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use im_protocol::protocol::UkUpdate;
use prost::Message;
use serde::{Deserialize, Serialize};

use crate::updates::traits::seq_queue::SeqQueueStore;
use crate::updates::types::{UpdateMessage, UpdatePartitionKey, UpdatesStorageError};

/// Redis seq queue 存储。
#[derive(Debug)]
pub struct RedisSeqQueueStore {
    client: redis::Client,
    key_prefix: String,
    ttl_seconds: i64,
    nonce: AtomicU64,
}

#[derive(Debug, Serialize, Deserialize)]
struct RedisSeqQueueItem {
    nonce: u64,
    app_id: i64,
    channel_id: Option<i64>,
    user_id: i64,
    device_id: i64,
    pts: i64,
    qts: i64,
    seq: i64,
    #[serde(default)]
    event_id: Option<String>,
    payload_b64: String,
    #[serde(default)]
    pts_count: Option<i32>,
    #[serde(default)]
    qts_count: Option<i32>,
    #[serde(default)]
    target_device_id: Option<i64>,
    #[serde(default)]
    account_seq: Option<i64>,
    #[serde(default)]
    delivery_seq: Option<i64>,
}

impl RedisSeqQueueStore {
    /// 使用 redis url 构建 seq queue。
    pub fn new(
        redis_url: &str,
        key_prefix: impl Into<String>,
        ttl: Duration,
    ) -> Result<Self, String> {
        let client = redis::Client::open(redis_url)
            .map_err(|err| format!("create redis client failed: {err}"))?;
        Ok(Self::with_client(client, key_prefix, ttl))
    }

    /// 使用已有 redis client 构建 seq queue。
    pub fn with_client(
        client: redis::Client,
        key_prefix: impl Into<String>,
        ttl: Duration,
    ) -> Self {
        Self {
            client,
            key_prefix: key_prefix.into(),
            ttl_seconds: ttl.as_secs().max(1) as i64,
            nonce: AtomicU64::new(0),
        }
    }

    fn next_nonce(&self) -> u64 {
        self.nonce.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn queue_key(&self, partition: UpdatePartitionKey) -> String {
        format!("{}:{}:seq_queue", self.key_prefix, partition.to_db_key())
    }

    fn redis_connection(&self) -> Result<redis::Connection, UpdatesStorageError> {
        self.client.get_connection().map_err(|err| {
            UpdatesStorageError::ConnectionPool(format!("redis get_connection failed: {err}"))
        })
    }

    fn push_internal(
        &self,
        partition: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        let redis_key = self.queue_key(partition);
        let delivery_seq = message.delivery_seq.ok_or_else(|| {
            UpdatesStorageError::QueryFailed(
                "redis seq_queue enqueue requires delivery_seq".to_string(),
            )
        })?;
        let member = encode_queue_item(&message, self.next_nonce())?;
        let mut conn = self.redis_connection()?;
        redis::cmd("ZADD")
            .arg(&redis_key)
            .arg(delivery_seq)
            .arg(member)
            .query::<i64>(&mut conn)
            .map_err(|err| {
                UpdatesStorageError::QueryFailed(format!("redis ZADD seq_queue failed: {err}"))
            })?;
        redis::cmd("EXPIRE")
            .arg(&redis_key)
            .arg(self.ttl_seconds)
            .query::<bool>(&mut conn)
            .map_err(|err| {
                UpdatesStorageError::QueryFailed(format!("redis EXPIRE seq_queue failed: {err}"))
            })?;
        Ok(())
    }

    fn pop_batch_internal(
        &self,
        partition: UpdatePartitionKey,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let redis_key = self.queue_key(partition);
        let mut conn = self.redis_connection()?;

        let rows = redis::cmd("ZRANGEBYSCORE")
            .arg(&redis_key)
            .arg("-inf")
            .arg("+inf")
            .arg("LIMIT")
            .arg(0)
            .arg(limit)
            .query::<Vec<String>>(&mut conn)
            .map_err(|err| {
                UpdatesStorageError::QueryFailed(format!(
                    "redis ZRANGEBYSCORE seq_queue failed: {err}"
                ))
            })?;

        if rows.is_empty() {
            return Ok(Vec::new());
        }

        let mut result = Vec::with_capacity(rows.len());
        for row in &rows {
            result.push(decode_queue_item(row)?);
        }

        let mut remove_cmd = redis::cmd("ZREM");
        remove_cmd.arg(&redis_key);
        for row in &rows {
            remove_cmd.arg(row);
        }
        remove_cmd.query::<i64>(&mut conn).map_err(|err| {
            UpdatesStorageError::QueryFailed(format!("redis ZREM seq_queue failed: {err}"))
        })?;

        let remain = redis::cmd("ZCARD")
            .arg(&redis_key)
            .query::<i64>(&mut conn)
            .map_err(|err| {
                UpdatesStorageError::QueryFailed(format!("redis ZCARD seq_queue failed: {err}"))
            })?;
        if remain == 0 {
            redis::cmd("PERSIST")
                .arg(&redis_key)
                .query::<bool>(&mut conn)
                .map_err(|err| {
                    UpdatesStorageError::QueryFailed(format!(
                        "redis PERSIST seq_queue failed: {err}"
                    ))
                })?;
        }

        Ok(result)
    }

    fn get_after_internal(
        &self,
        partition: UpdatePartitionKey,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let redis_key = self.queue_key(partition);
        let mut conn = self.redis_connection()?;
        let rows = redis::cmd("ZRANGEBYSCORE")
            .arg(&redis_key)
            .arg(format!("({after_seq}"))
            .arg("+inf")
            .arg("LIMIT")
            .arg(0)
            .arg(limit)
            .query::<Vec<String>>(&mut conn)
            .map_err(|err| {
                UpdatesStorageError::QueryFailed(format!(
                    "redis ZRANGEBYSCORE get_after failed: {err}"
                ))
            })?;

        rows.iter().map(|row| decode_queue_item(row)).collect()
    }

    fn count_internal(&self, partition: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let redis_key = self.queue_key(partition);
        let mut conn = self.redis_connection()?;
        let count = redis::cmd("ZCARD")
            .arg(&redis_key)
            .query::<i64>(&mut conn)
            .map_err(|err| {
                UpdatesStorageError::QueryFailed(format!("redis ZCARD seq_queue failed: {err}"))
            })?;
        Ok(count.max(0) as u64)
    }

    fn delete_before_internal(
        &self,
        partition: UpdatePartitionKey,
        before_seq: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let redis_key = self.queue_key(partition);
        let mut conn = self.redis_connection()?;
        let removed = redis::cmd("ZREMRANGEBYSCORE")
            .arg(&redis_key)
            .arg("-inf")
            .arg(format!("({before_seq}"))
            .query::<i64>(&mut conn)
            .map_err(|err| {
                UpdatesStorageError::QueryFailed(format!("redis ZREMRANGEBYSCORE failed: {err}"))
            })?;
        Ok(removed.max(0) as u64)
    }

    fn delete_all_internal(
        &self,
        partition: UpdatePartitionKey,
    ) -> Result<u64, UpdatesStorageError> {
        let redis_key = self.queue_key(partition);
        let mut conn = self.redis_connection()?;
        let removed = redis::cmd("DEL")
            .arg(&redis_key)
            .query::<i64>(&mut conn)
            .map_err(|err| {
                UpdatesStorageError::QueryFailed(format!("redis DEL seq_queue failed: {err}"))
            })?;
        Ok(removed.max(0) as u64)
    }

    fn set_ttl_internal(
        &self,
        partition: UpdatePartitionKey,
        ttl_seconds: u64,
    ) -> Result<(), UpdatesStorageError> {
        let redis_key = self.queue_key(partition);
        let mut conn = self.redis_connection()?;
        redis::cmd("EXPIRE")
            .arg(redis_key)
            .arg(ttl_seconds.max(1))
            .query::<bool>(&mut conn)
            .map_err(|err| {
                UpdatesStorageError::QueryFailed(format!("redis EXPIRE seq_queue failed: {err}"))
            })?;
        Ok(())
    }

    fn persist_internal(&self, partition: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        let redis_key = self.queue_key(partition);
        let mut conn = self.redis_connection()?;
        redis::cmd("PERSIST")
            .arg(redis_key)
            .query::<bool>(&mut conn)
            .map_err(|err| {
                UpdatesStorageError::QueryFailed(format!("redis PERSIST seq_queue failed: {err}"))
            })?;
        Ok(())
    }

    fn exists_internal(&self, partition: UpdatePartitionKey) -> Result<bool, UpdatesStorageError> {
        let redis_key = self.queue_key(partition);
        let mut conn = self.redis_connection()?;
        let exists = redis::cmd("EXISTS")
            .arg(redis_key)
            .query::<i64>(&mut conn)
            .map_err(|err| {
                UpdatesStorageError::QueryFailed(format!("redis EXISTS seq_queue failed: {err}"))
            })?;
        Ok(exists > 0)
    }
}

impl SeqQueueStore for RedisSeqQueueStore {
    fn enqueue(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.push_internal(key, message)
    }

    fn enqueue_batch(
        &self,
        key: UpdatePartitionKey,
        messages: Vec<UpdateMessage>,
    ) -> Result<(), UpdatesStorageError> {
        for message in messages {
            self.push_internal(key, message)?;
        }
        Ok(())
    }

    fn get_after(
        &self,
        key: UpdatePartitionKey,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        self.get_after_internal(key, after_seq, limit)
    }

    fn dequeue_batch(
        &self,
        key: UpdatePartitionKey,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        self.pop_batch_internal(key, limit)
    }

    fn count(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.count_internal(key)
    }

    fn delete_before(
        &self,
        key: UpdatePartitionKey,
        before_seq: i64,
    ) -> Result<u64, UpdatesStorageError> {
        self.delete_before_internal(key, before_seq)
    }

    fn delete_all(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.delete_all_internal(key)
    }

    fn set_ttl(
        &self,
        key: UpdatePartitionKey,
        ttl_seconds: u64,
    ) -> Result<(), UpdatesStorageError> {
        self.set_ttl_internal(key, ttl_seconds)
    }

    fn persist(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.persist_internal(key)
    }

    fn exists(&self, key: UpdatePartitionKey) -> Result<bool, UpdatesStorageError> {
        self.exists_internal(key)
    }
}

fn encode_queue_item(message: &UpdateMessage, nonce: u64) -> Result<String, UpdatesStorageError> {
    let item = RedisSeqQueueItem {
        nonce,
        app_id: message.app_id,
        channel_id: message.channel_id,
        user_id: message.user_id,
        device_id: message.device_id,
        pts: message.pts,
        qts: message.qts,
        seq: message.seq,
        event_id: message.event_id.clone(),
        payload_b64: BASE64_STANDARD.encode(message.update.encode_to_vec()),
        pts_count: Some(message.pts_count),
        qts_count: Some(message.qts_count),
        target_device_id: message.target_device_id,
        account_seq: message.account_seq,
        delivery_seq: message.delivery_seq,
    };
    serde_json::to_string(&item).map_err(|err| {
        UpdatesStorageError::Codec(format!("serialize redis seq queue item failed: {err}"))
    })
}

fn decode_queue_item(raw: &str) -> Result<UpdateMessage, UpdatesStorageError> {
    let item: RedisSeqQueueItem = serde_json::from_str(raw).map_err(|err| {
        UpdatesStorageError::Codec(format!("deserialize redis seq queue item failed: {err}"))
    })?;
    let payload = BASE64_STANDARD.decode(item.payload_b64).map_err(|err| {
        UpdatesStorageError::Codec(format!("decode redis seq queue payload failed: {err}"))
    })?;
    let update = UkUpdate::decode(payload.as_slice()).map_err(|err| {
        UpdatesStorageError::Codec(format!("decode UkUpdate payload failed: {err}"))
    })?;
    Ok(UpdateMessage {
        app_id: item.app_id,
        channel_id: item.channel_id,
        user_id: item.user_id,
        device_id: item.device_id,
        pts: item.pts,
        qts: item.qts,
        seq: item.seq,
        event_id: item.event_id,
        update,

        pts_count: item
            .pts_count
            .unwrap_or_else(|| if item.pts > 0 { 1 } else { 0 }),
        qts_count: item
            .qts_count
            .unwrap_or_else(|| if item.qts > 0 { 1 } else { 0 }),
        target_device_id: item.target_device_id,
        account_seq: item.account_seq,
        delivery_seq: item.delivery_seq,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::*;
    use crate::updates::backends::counter_cache::{
        CachedPtsCounter, FollowStorageCounterSegmentStore, InMemoryCounterCache,
    };
    use crate::updates::traits::counters::{
        AccountSeqCounter, DeliverySeqCounter, PtsCounter, QtsCounter, SeqCounter,
    };

    fn message(seq: i64) -> UpdateMessage {
        UpdateMessage {
            app_id: 9,
            channel_id: None,
            user_id: 42,
            device_id: 7,
            pts: seq,
            qts: 0,
            seq,
            event_id: None,
            update: UkUpdate { kind: None },

            pts_count: 1,
            qts_count: 1,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
        }
    }

    #[derive(Debug)]
    struct MockPtsBase {
        value: AtomicI64,
        current_calls: AtomicUsize,
    }

    impl MockPtsBase {
        fn new(current: i64) -> Self {
            Self {
                value: AtomicI64::new(current),
                current_calls: AtomicUsize::new(0),
            }
        }
    }

    impl PtsCounter for MockPtsBase {
        fn next_pts(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.fetch_add(1, Ordering::SeqCst) + 1)
        }

        fn current_pts(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            self.current_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.value.load(Ordering::SeqCst))
        }

        fn reset_pts(&self, _key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
            Ok(())
        }
        fn advance_pts(
            &self,
            _key: UpdatePartitionKey,
            count: i32,
        ) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.fetch_add(count as i64, Ordering::SeqCst) + count as i64)
        }
        fn get_deleted_pts(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(0)
        }
        fn set_deleted_pts(
            &self,
            _key: UpdatePartitionKey,
            _pts: i64,
        ) -> Result<(), UpdatesStorageError> {
            Ok(())
        }
    }

    impl SeqCounter for MockPtsBase {
        fn next_seq(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.fetch_add(1, Ordering::SeqCst) + 1)
        }

        fn current_seq(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.load(Ordering::SeqCst))
        }

        fn reset_seq(&self, _key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
            Ok(())
        }
    }

    impl AccountSeqCounter for MockPtsBase {
        fn next_account_seq(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.fetch_add(1, Ordering::SeqCst) + 1)
        }

        fn current_account_seq(
            &self,
            _key: UpdatePartitionKey,
        ) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.load(Ordering::SeqCst))
        }

        fn reset_account_seq(&self, _key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
            Ok(())
        }
    }

    impl DeliverySeqCounter for MockPtsBase {
        fn next_delivery_seq(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.fetch_add(1, Ordering::SeqCst) + 1)
        }

        fn current_delivery_seq(
            &self,
            _key: UpdatePartitionKey,
        ) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.load(Ordering::SeqCst))
        }

        fn reset_delivery_seq(&self, _key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
            Ok(())
        }
    }

    impl QtsCounter for MockPtsBase {
        fn next_qts(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.fetch_add(1, Ordering::SeqCst) + 1)
        }

        fn current_qts(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.load(Ordering::SeqCst))
        }

        fn advance_qts(
            &self,
            _key: UpdatePartitionKey,
            count: i32,
        ) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.fetch_add(count as i64, Ordering::SeqCst) + count as i64)
        }

        fn reset_qts(&self, _key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
            Ok(())
        }

        fn update_confirmed_qts(
            &self,
            _key: UpdatePartitionKey,
            _qts: i64,
        ) -> Result<(), UpdatesStorageError> {
            Ok(())
        }

        fn get_confirmed_qts(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(0)
        }

        fn get_deleted_qts(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(0)
        }

        fn set_deleted_qts(
            &self,
            _key: UpdatePartitionKey,
            _qts: i64,
        ) -> Result<(), UpdatesStorageError> {
            Ok(())
        }
    }

    fn segment_store(base: Arc<MockPtsBase>) -> Arc<FollowStorageCounterSegmentStore> {
        Arc::new(FollowStorageCounterSegmentStore::new(
            base.clone() as Arc<dyn PtsCounter>,
            base.clone() as Arc<dyn SeqCounter>,
            base.clone() as Arc<dyn AccountSeqCounter>,
            base.clone() as Arc<dyn DeliverySeqCounter>,
            base as Arc<dyn QtsCounter>,
        ))
    }

    #[test]
    fn redis_seq_queue_key_format_for_user_partition() {
        let client = redis::Client::open("redis://127.0.0.1/")
            .expect("redis client url parse should succeed");
        let store = RedisSeqQueueStore::with_client(client, "updates", Duration::from_secs(30));
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let key = store.queue_key(partition);
        assert_eq!(key, format!("updates:{}:seq_queue", partition.to_db_key()));
    }

    #[test]
    fn redis_seq_queue_key_format_for_channel_partition() {
        let client = redis::Client::open("redis://127.0.0.1/")
            .expect("redis client url parse should succeed");
        let store = RedisSeqQueueStore::with_client(client, "updates", Duration::from_secs(30));
        let partition = UpdatePartitionKey::Channel {
            app_id: 9,
            channel_id: 99,
        };
        let key = store.queue_key(partition);
        assert_eq!(key, format!("updates:{}:seq_queue", partition.to_db_key()));
    }

    #[test]
    fn redis_seq_queue_item_roundtrip_preserves_message_fields() {
        let encoded = encode_queue_item(&message(100), 7).unwrap();
        let decoded = decode_queue_item(&encoded).unwrap();
        assert_eq!(decoded.app_id, 9);
        assert_eq!(decoded.channel_id, None);
        assert_eq!(decoded.user_id, 42);
        assert_eq!(decoded.device_id, 7);
        assert_eq!(decoded.pts, 100);
        assert_eq!(decoded.qts, 0);
        assert_eq!(decoded.seq, 100);
    }

    #[test]
    fn redis_seq_queue_item_roundtrip_preserves_four_layer_fields() {
        let mut message = message(100);
        message.pts_count = 3;
        message.qts_count = 0;
        message.target_device_id = Some(7);
        message.account_seq = Some(11);
        message.delivery_seq = Some(13);
        message.event_id = Some("redis-l1-event-100".to_string());

        let encoded = encode_queue_item(&message, 7).unwrap();
        let decoded = decode_queue_item(&encoded).unwrap();

        assert_eq!(decoded.pts_count, 3);
        assert_eq!(decoded.qts_count, 0);
        assert_eq!(decoded.target_device_id, Some(7));
        assert_eq!(decoded.account_seq, Some(11));
        assert_eq!(decoded.delivery_seq, Some(13));
        assert_eq!(decoded.event_id.as_deref(), Some("redis-l1-event-100"));
    }

    #[test]
    fn redis_seq_queue_new_rejects_invalid_url() {
        let result = RedisSeqQueueStore::new("://bad-url", "updates", Duration::from_secs(60));
        assert!(result.is_err());
    }

    #[test]
    fn redis_seq_queue_ttl_is_normalized_to_at_least_one_second() {
        let client = redis::Client::open("redis://127.0.0.1/")
            .expect("redis client url parse should succeed");
        let store = RedisSeqQueueStore::with_client(client, "updates", Duration::from_secs(0));
        assert_eq!(store.ttl_seconds, 1);
    }

    #[test]
    fn redis_enhancement_cached_pts_value_is_written_into_seq_queue_payload() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let cache = Arc::new(InMemoryCounterCache::new());
        let base = Arc::new(MockPtsBase::new(100));
        let counter = CachedPtsCounter::new(
            cache,
            base.clone(),
            segment_store(base),
            "updates:counter_cache",
        );

        let pts = counter.next_pts(partition).unwrap();
        assert_eq!(pts, 101);

        let mut msg = message(pts);
        msg.pts = pts;
        let encoded = encode_queue_item(&msg, 1).unwrap();
        let decoded = decode_queue_item(&encoded).unwrap();

        assert_eq!(decoded.seq, 101);
        assert_eq!(decoded.pts, 101);
        assert_eq!(decoded.user_id, 42);
    }

    #[test]
    fn redis_enhancement_cached_pts_monotonic_values_keep_queue_payload_order() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 77,
        };
        let cache = Arc::new(InMemoryCounterCache::new());
        let base = Arc::new(MockPtsBase::new(7));
        let counter = CachedPtsCounter::new(
            cache,
            base.clone(),
            segment_store(base),
            "updates:counter_cache",
        );

        let first_pts = counter.next_pts(partition).unwrap();
        let second_pts = counter.next_pts(partition).unwrap();
        assert_eq!((first_pts, second_pts), (8, 9));

        let first =
            decode_queue_item(&encode_queue_item(&message(first_pts), 11).unwrap()).unwrap();
        let second =
            decode_queue_item(&encode_queue_item(&message(second_pts), 12).unwrap()).unwrap();
        assert!(first.seq < second.seq);
        assert!(first.pts < second.pts);
    }
}
