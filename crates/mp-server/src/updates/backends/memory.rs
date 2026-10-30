//! 内存后端实现。

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ops::Bound::{Excluded, Unbounded};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Mutex, RwLock};

use crate::updates::traits::cleanup::{CleanupExecutor, CleanupScanner, CleanupTaskStore};
use crate::updates::traits::counters::{
    AccountSeqCounter, DeliverySeqCounter, PtsCounter, QtsCounter, SeqCounter,
};
use crate::updates::traits::delivery_msg_id_map::{DeliveryMsgIdMapStore, DeliveryMsgIdMapping};
use crate::updates::traits::event_dedup::EventDedupStore;
use crate::updates::traits::message_stores::{
    ChannelMessageStore, PtsMessageStore, QtsMessageStore,
};
use crate::updates::traits::push_progress::DevicePushProgress;
use crate::updates::traits::seq_queue::SeqQueueStore;
use crate::updates::types::{
    CleanupTask, TaskStatus, UpdateMessage, UpdatePartitionKey, UpdatesStorageError,
};

/// 内存后端标记类型（用于配置与选型输出）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MemoryUpdatesBackend;

/// 内存 PTS 计数器。
#[derive(Debug, Default, Clone)]
pub struct MemoryPtsCounter {
    counters: Arc<RwLock<HashMap<UpdatePartitionKey, i64>>>,
    deleted_pts: Arc<RwLock<HashMap<UpdatePartitionKey, i64>>>,
}

impl PtsCounter for MemoryPtsCounter {
    fn next_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        let mut counters = self.counters.write();
        let next = counters.get(&key).copied().unwrap_or(0) + 1;
        counters.insert(key, next);
        Ok(next)
    }

    fn current_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        Ok(self.counters.read().get(&key).copied().unwrap_or(0))
    }

    fn advance_pts_to(
        &self,
        key: UpdatePartitionKey,
        target_pts: i64,
    ) -> Result<(), UpdatesStorageError> {
        let mut counters = self.counters.write();
        let current = counters.get(&key).copied().unwrap_or(0);
        if target_pts > current {
            counters.insert(key, target_pts);
        }
        Ok(())
    }

    fn reset_pts(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.counters.write().remove(&key);
        self.deleted_pts.write().remove(&key);
        Ok(())
    }

    fn get_deleted_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        Ok(self.deleted_pts.read().get(&key).copied().unwrap_or(0))
    }

    fn set_deleted_pts(
        &self,
        key: UpdatePartitionKey,
        pts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.deleted_pts.write().insert(key, pts);
        Ok(())
    }
}

/// 内存 SEQ 计数器。
#[derive(Debug, Default, Clone)]
pub struct MemorySeqCounter {
    counters: Arc<RwLock<HashMap<UpdatePartitionKey, i64>>>,
    account_seq_counters: Arc<RwLock<HashMap<UpdatePartitionKey, i64>>>,
    delivery_seq_counters: Arc<RwLock<HashMap<UpdatePartitionKey, i64>>>,
}

impl SeqCounter for MemorySeqCounter {
    fn next_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        let mut counters = self.counters.write();
        let next = counters.get(&key).copied().unwrap_or(0) + 1;
        counters.insert(key, next);
        Ok(next)
    }

    fn current_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        Ok(self.counters.read().get(&key).copied().unwrap_or(0))
    }

    fn reset_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.counters.write().remove(&key);
        Ok(())
    }
}

impl AccountSeqCounter for MemorySeqCounter {
    fn next_account_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        let mut counters = self.account_seq_counters.write();
        let next = counters.get(&key).copied().unwrap_or(0) + 1;
        counters.insert(key, next);
        Ok(next)
    }

    fn current_account_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        Ok(self
            .account_seq_counters
            .read()
            .get(&key)
            .copied()
            .unwrap_or(0))
    }

    fn reset_account_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.account_seq_counters.write().remove(&key);
        Ok(())
    }
}

impl DeliverySeqCounter for MemorySeqCounter {
    fn next_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        let mut counters = self.delivery_seq_counters.write();
        let next = counters.get(&key).copied().unwrap_or(0) + 1;
        counters.insert(key, next);
        Ok(next)
    }

    fn current_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        Ok(self
            .delivery_seq_counters
            .read()
            .get(&key)
            .copied()
            .unwrap_or(0))
    }

    fn reset_delivery_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.delivery_seq_counters.write().remove(&key);
        Ok(())
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct QtsState {
    qts: i64,
    confirmed_qts: i64,
    deleted_qts: i64,
}

/// 内存 QTS 计数器。
#[derive(Debug, Default, Clone)]
pub struct MemoryQtsCounter {
    counters: Arc<RwLock<HashMap<UpdatePartitionKey, QtsState>>>,
}

impl MemoryQtsCounter {
    /// 读取当前 confirmed_qts。
    pub fn current_confirmed_qts(&self, key: UpdatePartitionKey) -> i64 {
        self.counters
            .read()
            .get(&key)
            .map(|state| state.confirmed_qts)
            .unwrap_or(0)
    }

    /// 读取当前 deleted_qts。
    pub fn current_deleted_qts(&self, key: UpdatePartitionKey) -> i64 {
        self.counters
            .read()
            .get(&key)
            .map(|state| state.deleted_qts)
            .unwrap_or(0)
    }

    /// 更新 confirmed_qts（单调递增）。
    pub fn update_confirmed_qts(&self, key: UpdatePartitionKey, confirmed_qts: i64) {
        let mut counters = self.counters.write();
        let mut state = counters.get(&key).copied().unwrap_or_default();
        state.confirmed_qts = state.confirmed_qts.max(confirmed_qts);
        counters.insert(key, state);
    }

    /// 更新 deleted_qts（单调递增）。
    pub fn update_deleted_qts(&self, key: UpdatePartitionKey, deleted_qts: i64) {
        let mut counters = self.counters.write();
        let mut state = counters.get(&key).copied().unwrap_or_default();
        state.deleted_qts = state.deleted_qts.max(deleted_qts);
        counters.insert(key, state);
    }
}

impl QtsCounter for MemoryQtsCounter {
    fn next_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        let mut counters = self.counters.write();
        let mut state = counters.get(&key).copied().unwrap_or_default();
        state.qts += 1;
        counters.insert(key, state);
        Ok(state.qts)
    }

    fn current_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        Ok(self
            .counters
            .read()
            .get(&key)
            .map(|state| state.qts)
            .unwrap_or(0))
    }

    fn advance_qts_to(
        &self,
        key: UpdatePartitionKey,
        target_qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        let mut counters = self.counters.write();
        let mut state = counters.get(&key).copied().unwrap_or_default();
        state.qts = state.qts.max(target_qts);
        counters.insert(key, state);
        Ok(())
    }

    fn reset_qts(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.counters.write().remove(&key);
        Ok(())
    }

    fn update_confirmed_qts(
        &self,
        key: UpdatePartitionKey,
        qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        let mut counters = self.counters.write();
        let mut state = counters.get(&key).copied().unwrap_or_default();
        state.confirmed_qts = state.confirmed_qts.max(qts);
        counters.insert(key, state);
        Ok(())
    }

    fn get_confirmed_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        Ok(self
            .counters
            .read()
            .get(&key)
            .map(|state| state.confirmed_qts)
            .unwrap_or(0))
    }

    fn get_deleted_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        Ok(self
            .counters
            .read()
            .get(&key)
            .map(|state| state.deleted_qts)
            .unwrap_or(0))
    }

    fn set_deleted_qts(
        &self,
        key: UpdatePartitionKey,
        qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        let mut counters = self.counters.write();
        let mut state = counters.get(&key).copied().unwrap_or_default();
        state.deleted_qts = state.deleted_qts.max(qts);
        counters.insert(key, state);
        Ok(())
    }
}

/// 内存 L1 transport msg_id 映射存储。
type DeliveryMsgIdMapKey = (i64, i64, i64, i64);

#[derive(Debug, Default, Clone)]
pub struct MemoryDeliveryMsgIdMapStore {
    mappings: Arc<RwLock<HashMap<DeliveryMsgIdMapKey, DeliveryMsgIdMapping>>>,
}

impl DeliveryMsgIdMapStore for MemoryDeliveryMsgIdMapStore {
    fn put_mapping(&self, mapping: DeliveryMsgIdMapping) -> Result<(), UpdatesStorageError> {
        self.mappings.write().insert(
            (
                mapping.app_id,
                mapping.user_id,
                mapping.device_id,
                mapping.msg_id,
            ),
            mapping,
        );
        Ok(())
    }

    fn get_mapping(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        msg_id: i64,
    ) -> Result<Option<DeliveryMsgIdMapping>, UpdatesStorageError> {
        let key = (app_id, user_id, device_id, msg_id);
        let Some(mapping) = self.mappings.read().get(&key).copied() else {
            return Ok(None);
        };
        if mapping.is_expired_at(current_unix_timestamp_seconds()) {
            self.mappings.write().remove(&key);
            return Ok(None);
        }
        Ok(Some(mapping))
    }

    fn delete_mapping(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        msg_id: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.mappings
            .write()
            .remove(&(app_id, user_id, device_id, msg_id));
        Ok(())
    }

    fn delete_expired_mappings(&self, now_unix_seconds: i64) -> Result<u64, UpdatesStorageError> {
        let mut mappings = self.mappings.write();
        let before = mappings.len();
        mappings.retain(|_, mapping| !mapping.is_expired_at(now_unix_seconds));
        Ok((before - mappings.len()) as u64)
    }
}

/// 内存事件幂等存储。
#[derive(Debug, Default, Clone)]
pub struct MemoryEventDedupStore {
    events: Arc<RwLock<HashMap<String, i64>>>,
}

impl EventDedupStore for MemoryEventDedupStore {
    fn claim_event(&self, event_id: &str, expires_at: i64) -> Result<bool, UpdatesStorageError> {
        let mut events = self.events.write();
        if events.contains_key(event_id) {
            return Ok(false);
        }
        events.insert(event_id.to_string(), expires_at);
        Ok(true)
    }

    fn delete_expired_events(&self, now_unix_seconds: i64) -> Result<u64, UpdatesStorageError> {
        let mut events = self.events.write();
        let before = events.len();
        events.retain(|_, expires_at| *expires_at > now_unix_seconds);
        Ok((before - events.len()) as u64)
    }
}

/// 内存 PTS 消息存储。
#[derive(Debug, Default, Clone)]
pub struct MemoryPtsMessageStore {
    messages: Arc<RwLock<HashMap<UpdatePartitionKey, BTreeMap<i64, UpdateMessage>>>>,
    created_at: Arc<RwLock<HashMap<UpdatePartitionKey, BTreeMap<i64, i64>>>>,
}

impl PtsMessageStore for MemoryPtsMessageStore {
    fn append_pts_message(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        let mut messages = self.messages.write();
        let pts = message.pts;
        messages.entry(key).or_default().insert(pts, message);
        self.created_at
            .write()
            .entry(key)
            .or_default()
            .insert(pts, current_unix_timestamp_seconds());
        Ok(())
    }

    fn list_pts_messages_since(
        &self,
        key: UpdatePartitionKey,
        from_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        Ok(self
            .messages
            .read()
            .get(&key)
            .map(|messages| {
                messages
                    .range((Excluded(from_pts), Unbounded))
                    .map(|(_, message)| message.clone())
                    .collect()
            })
            .unwrap_or_default())
    }

    fn get_pts_range(
        &self,
        key: UpdatePartitionKey,
        min_pts: i64,
        max_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        use std::ops::Bound::Included;
        Ok(self
            .messages
            .read()
            .get(&key)
            .map(|messages| {
                messages
                    .range((Included(min_pts), Included(max_pts)))
                    .map(|(_, message)| message.clone())
                    .collect()
            })
            .unwrap_or_default())
    }

    fn delete_pts_before(
        &self,
        key: UpdatePartitionKey,
        before_pts: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let mut messages = self.messages.write();
        let Some(btree) = messages.get_mut(&key) else {
            return Ok(0);
        };
        let to_remove: Vec<i64> = btree.range(..before_pts).map(|(&k, _)| k).collect();
        let count = to_remove.len() as u64;
        for k in &to_remove {
            btree.remove(k);
        }
        if let Some(times) = self.created_at.write().get_mut(&key) {
            for k in &to_remove {
                times.remove(k);
            }
        }
        Ok(count)
    }

    fn scan_expired_pts_partitions(
        &self,
        cutoff_unix_seconds: i64,
        limit: usize,
    ) -> Result<Vec<UpdatePartitionKey>, UpdatesStorageError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let created_at = self.created_at.read();
        let mut partitions = Vec::new();
        for (partition, timestamps) in created_at.iter() {
            if !matches!(partition, UpdatePartitionKey::User { .. }) {
                continue;
            }
            if timestamps
                .values()
                .any(|created_at| *created_at < cutoff_unix_seconds)
            {
                partitions.push(*partition);
                if partitions.len() >= limit {
                    break;
                }
            }
        }
        Ok(partitions)
    }

    fn delete_pts_created_before(
        &self,
        key: UpdatePartitionKey,
        cutoff_unix_seconds: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let to_remove = self
            .created_at
            .read()
            .get(&key)
            .map(|timestamps| {
                timestamps
                    .iter()
                    .filter_map(|(&pts, &created_at)| {
                        (created_at < cutoff_unix_seconds).then_some(pts)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if to_remove.is_empty() {
            return Ok(0);
        }

        if let Some(messages) = self.messages.write().get_mut(&key) {
            for pts in &to_remove {
                messages.remove(pts);
            }
        }
        if let Some(timestamps) = self.created_at.write().get_mut(&key) {
            for pts in &to_remove {
                timestamps.remove(pts);
            }
        }
        Ok(to_remove.len() as u64)
    }

    fn delete_all_pts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let mut messages = self.messages.write();
        let count = messages
            .get(&key)
            .map(|btree| btree.len() as u64)
            .unwrap_or(0);
        messages.remove(&key);
        self.created_at.write().remove(&key);
        Ok(count)
    }

    fn count_pts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        Ok(self
            .messages
            .read()
            .get(&key)
            .map(|btree| btree.len() as u64)
            .unwrap_or(0))
    }
}

/// 内存 QTS 消息存储。
#[derive(Debug, Default, Clone)]
pub struct MemoryQtsMessageStore {
    messages: Arc<RwLock<HashMap<UpdatePartitionKey, BTreeMap<i64, UpdateMessage>>>>,
}

impl QtsMessageStore for MemoryQtsMessageStore {
    fn append_qts_message(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        let mut messages = self.messages.write();
        messages
            .entry(key)
            .or_default()
            .insert(message.qts, message);
        Ok(())
    }

    fn list_qts_messages_since(
        &self,
        key: UpdatePartitionKey,
        from_qts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        Ok(self
            .messages
            .read()
            .get(&key)
            .map(|messages| {
                messages
                    .range((Excluded(from_qts), Unbounded))
                    .map(|(_, message)| message.clone())
                    .collect()
            })
            .unwrap_or_default())
    }

    fn get_qts_range(
        &self,
        key: UpdatePartitionKey,
        min_qts: i64,
        max_qts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        use std::ops::Bound::Included;
        Ok(self
            .messages
            .read()
            .get(&key)
            .map(|messages| {
                messages
                    .range((Included(min_qts), Included(max_qts)))
                    .map(|(_, message)| message.clone())
                    .collect()
            })
            .unwrap_or_default())
    }

    fn delete_qts_before(
        &self,
        key: UpdatePartitionKey,
        before_qts: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let mut messages = self.messages.write();
        let Some(btree) = messages.get_mut(&key) else {
            return Ok(0);
        };
        let to_remove: Vec<i64> = btree.range(..before_qts).map(|(&k, _)| k).collect();
        let count = to_remove.len() as u64;
        for k in to_remove {
            btree.remove(&k);
        }
        Ok(count)
    }

    fn delete_all_qts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let mut messages = self.messages.write();
        let count = messages
            .get(&key)
            .map(|btree| btree.len() as u64)
            .unwrap_or(0);
        messages.remove(&key);
        Ok(count)
    }

    fn count_qts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        Ok(self
            .messages
            .read()
            .get(&key)
            .map(|btree| btree.len() as u64)
            .unwrap_or(0))
    }
}

/// 内存 Channel PTS 消息存储。
#[derive(Debug, Default, Clone)]
pub struct MemoryChannelMessageStore {
    messages: Arc<RwLock<HashMap<UpdatePartitionKey, BTreeMap<i64, UpdateMessage>>>>,
}

impl ChannelMessageStore for MemoryChannelMessageStore {
    fn append_channel_message(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        let mut messages = self.messages.write();
        messages
            .entry(key)
            .or_default()
            .insert(message.pts, message);
        Ok(())
    }

    fn list_channel_messages_since(
        &self,
        key: UpdatePartitionKey,
        from_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        Ok(self
            .messages
            .read()
            .get(&key)
            .map(|messages| {
                messages
                    .range((Excluded(from_pts), Unbounded))
                    .map(|(_, message)| message.clone())
                    .collect()
            })
            .unwrap_or_default())
    }

    fn get_channel_range(
        &self,
        key: UpdatePartitionKey,
        min_pts: i64,
        max_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        use std::ops::Bound::Included;
        Ok(self
            .messages
            .read()
            .get(&key)
            .map(|messages| {
                messages
                    .range((Included(min_pts), Included(max_pts)))
                    .map(|(_, message)| message.clone())
                    .collect()
            })
            .unwrap_or_default())
    }

    fn delete_channel_before(
        &self,
        key: UpdatePartitionKey,
        before_pts: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let mut messages = self.messages.write();
        let Some(btree) = messages.get_mut(&key) else {
            return Ok(0);
        };
        let to_remove: Vec<i64> = btree.range(..before_pts).map(|(&k, _)| k).collect();
        let count = to_remove.len() as u64;
        for k in to_remove {
            btree.remove(&k);
        }
        Ok(count)
    }

    fn delete_all_channel(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let mut messages = self.messages.write();
        let count = messages
            .get(&key)
            .map(|btree| btree.len() as u64)
            .unwrap_or(0);
        messages.remove(&key);
        Ok(count)
    }
}

#[derive(Debug, Clone)]
struct SeqQueueEntry {
    message: UpdateMessage,
    expire_at: Instant,
}

/// 内存 Seq 队列存储（含 TTL 模拟）。
#[derive(Debug, Clone)]
pub struct MemorySeqQueueStore {
    queue: Arc<Mutex<HashMap<UpdatePartitionKey, VecDeque<SeqQueueEntry>>>>,
    default_ttl: Duration,
}

impl Default for MemorySeqQueueStore {
    fn default() -> Self {
        Self::new(Duration::from_secs(300))
    }
}

impl MemorySeqQueueStore {
    pub fn new(default_ttl: Duration) -> Self {
        Self {
            queue: Arc::new(Mutex::new(HashMap::new())),
            default_ttl,
        }
    }

    /// 为分区现有消息统一设置 TTL（模拟设备离线后倒计时）。
    pub fn set_ttl(&self, key: UpdatePartitionKey, ttl: Duration) {
        let mut queue = self.queue.lock();
        let Some(entries) = queue.get_mut(&key) else {
            return;
        };
        let expire_at = Instant::now() + ttl;
        for entry in entries.iter_mut() {
            entry.expire_at = expire_at;
        }
    }

    /// 取消分区 TTL（模拟设备上线后持久保留队列）。
    pub fn persist(&self, key: UpdatePartitionKey) {
        const PERSIST_TTL: Duration = Duration::from_secs(60 * 60 * 24 * 365 * 100);
        self.set_ttl(key, PERSIST_TTL);
    }

    /// 删除整分区队列（模拟设备登出后的立即清理）。
    pub fn delete_partition(&self, key: UpdatePartitionKey) {
        self.queue.lock().remove(&key);
    }

    pub fn enqueue_with_ttl(&self, key: UpdatePartitionKey, message: UpdateMessage, ttl: Duration) {
        let mut queue = self.queue.lock();
        queue.entry(key).or_default().push_back(SeqQueueEntry {
            message,
            expire_at: Instant::now() + ttl,
        });
    }

    /// 读取大于指定 seq 的消息（不出队，用于模拟重连续传）。
    pub fn list_after_seq(
        &self,
        key: UpdatePartitionKey,
        after_seq: i64,
        limit: usize,
    ) -> Vec<UpdateMessage> {
        let mut queue = self.queue.lock();
        let Some(entries) = queue.get_mut(&key) else {
            return Vec::new();
        };
        let now = Instant::now();
        entries.retain(|entry| entry.expire_at > now);
        entries
            .iter()
            .filter(|entry| {
                entry
                    .message
                    .delivery_seq
                    .is_some_and(|seq| seq > after_seq)
            })
            .take(limit)
            .map(|entry| entry.message.clone())
            .collect()
    }

    /// 清理单个分区的过期消息并返回清理数量。
    pub fn prune_expired(&self, key: UpdatePartitionKey) -> usize {
        let mut queue = self.queue.lock();
        let Some(entries) = queue.get_mut(&key) else {
            return 0;
        };
        let now = Instant::now();
        let before = entries.len();
        entries.retain(|entry| entry.expire_at > now);
        before.saturating_sub(entries.len())
    }
}

impl SeqQueueStore for MemorySeqQueueStore {
    fn enqueue(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.enqueue_with_ttl(key, message, self.default_ttl);
        Ok(())
    }

    fn enqueue_batch(
        &self,
        key: UpdatePartitionKey,
        messages: Vec<UpdateMessage>,
    ) -> Result<(), UpdatesStorageError> {
        let mut queue = self.queue.lock();
        let entries = queue.entry(key).or_default();
        let expire_at = Instant::now() + self.default_ttl;
        for message in messages {
            entries.push_back(SeqQueueEntry { message, expire_at });
        }
        Ok(())
    }

    fn get_after(
        &self,
        key: UpdatePartitionKey,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        Ok(self.list_after_seq(key, after_seq, limit))
    }

    fn dequeue_batch(
        &self,
        key: UpdatePartitionKey,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let mut queue = self.queue.lock();
        let Some(entries) = queue.get_mut(&key) else {
            return Ok(Vec::new());
        };

        let now = Instant::now();
        entries.retain(|entry| entry.expire_at > now);

        let mut drained = Vec::with_capacity(limit);
        while drained.len() < limit {
            let Some(entry) = entries.pop_front() else {
                break;
            };
            drained.push(entry.message);
        }
        Ok(drained)
    }

    fn count(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let mut queue = self.queue.lock();
        let Some(entries) = queue.get_mut(&key) else {
            return Ok(0);
        };
        let now = Instant::now();
        entries.retain(|entry| entry.expire_at > now);
        Ok(entries.len() as u64)
    }

    fn delete_before(
        &self,
        key: UpdatePartitionKey,
        before_seq: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let mut queue = self.queue.lock();
        let Some(entries) = queue.get_mut(&key) else {
            return Ok(0);
        };
        let before_len = entries.len();
        entries.retain(|entry| {
            entry
                .message
                .delivery_seq
                .is_none_or(|seq| seq >= before_seq)
        });
        Ok((before_len - entries.len()) as u64)
    }

    fn delete_all(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let mut queue = self.queue.lock();
        let count = queue.get(&key).map(|e| e.len() as u64).unwrap_or(0);
        queue.remove(&key);
        Ok(count)
    }

    fn set_ttl(
        &self,
        key: UpdatePartitionKey,
        ttl_seconds: u64,
    ) -> Result<(), UpdatesStorageError> {
        MemorySeqQueueStore::set_ttl(self, key, Duration::from_secs(ttl_seconds));
        Ok(())
    }

    fn persist(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        MemorySeqQueueStore::persist(self, key);
        Ok(())
    }

    fn exists(&self, key: UpdatePartitionKey) -> Result<bool, UpdatesStorageError> {
        let mut queue = self.queue.lock();
        let Some(entries) = queue.get_mut(&key) else {
            return Ok(false);
        };
        let now = Instant::now();
        entries.retain(|entry| entry.expire_at > now);
        Ok(!entries.is_empty())
    }
}

/// 内存清理任务存储。
#[derive(Debug, Default, Clone)]
pub struct MemoryCleanupTaskStore {
    tasks: Arc<RwLock<Vec<CleanupTask>>>,
}

impl CleanupTaskStore for MemoryCleanupTaskStore {
    fn save_task(&self, task: CleanupTask) -> Result<(), UpdatesStorageError> {
        let mut tasks = self.tasks.write();
        // 幂等：相同 task_id 不重复插入
        if tasks.iter().any(|t| t.id == task.id) {
            return Ok(());
        }
        tasks.push(task);
        Ok(())
    }

    fn pending_tasks(
        &self,
        shard_id: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        Ok(self
            .tasks
            .read()
            .iter()
            .filter(|task| task.shard_id == shard_id && matches!(task.status, TaskStatus::Pending))
            .take(limit)
            .cloned()
            .collect())
    }

    fn update_status(
        &self,
        task_id: &str,
        status: TaskStatus,
        error: Option<String>,
    ) -> Result<(), UpdatesStorageError> {
        let mut tasks = self.tasks.write();
        if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
            task.status = status;
            task.error_message = error;
            match status {
                TaskStatus::Running => {
                    task.started_at = Some(
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs() as i64,
                    )
                }
                TaskStatus::Completed | TaskStatus::Failed => {
                    task.completed_at = Some(
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs() as i64,
                    )
                }
                _ => {}
            }
            Ok(())
        } else {
            Err(UpdatesStorageError::QueryFailed(format!(
                "task not found: {}",
                task_id
            )))
        }
    }

    fn delete_task(&self, task_id: &str) -> Result<(), UpdatesStorageError> {
        let mut tasks = self.tasks.write();
        tasks.retain(|t| t.id != task_id);
        Ok(())
    }

    fn get_by_id(&self, task_id: &str) -> Result<Option<CleanupTask>, UpdatesStorageError> {
        Ok(self.tasks.read().iter().find(|t| t.id == task_id).cloned())
    }

    fn count_by_status(
        &self,
        shard_id: i32,
        status: TaskStatus,
    ) -> Result<u64, UpdatesStorageError> {
        Ok(self
            .tasks
            .read()
            .iter()
            .filter(|t| t.shard_id == shard_id && t.status == status)
            .count() as u64)
    }

    fn get_failed_tasks(
        &self,
        shard_id: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        Ok(self
            .tasks
            .read()
            .iter()
            .filter(|t| t.shard_id == shard_id && matches!(t.status, TaskStatus::Failed))
            .take(limit)
            .cloned()
            .collect())
    }

    fn delete_completed_before(&self, before: i64) -> Result<u64, UpdatesStorageError> {
        let mut tasks = self.tasks.write();
        let before_len = tasks.len();
        tasks.retain(|t| {
            !(matches!(t.status, TaskStatus::Completed)
                && t.completed_at.is_some_and(|ts| ts < before))
        });
        Ok((before_len - tasks.len()) as u64)
    }

    fn update_shard_id(&self, task_id: &str, new_shard_id: i32) -> Result<(), UpdatesStorageError> {
        let mut tasks = self.tasks.write();
        if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
            task.shard_id = new_shard_id;
            Ok(())
        } else {
            Err(UpdatesStorageError::QueryFailed(format!(
                "task not found: {}",
                task_id
            )))
        }
    }
}

/// 内存清理扫描器（当前为占位 no-op）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MemoryCleanupScanner;

impl CleanupScanner for MemoryCleanupScanner {
    fn scan(&self) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        Ok(Vec::new())
    }
}

/// 内存清理执行器（当前为占位 no-op）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MemoryCleanupExecutor;

impl CleanupExecutor for MemoryCleanupExecutor {
    fn execute(&self, _task: &CleanupTask) -> Result<(), UpdatesStorageError> {
        Ok(())
    }
}

/// 内存设备推送进度存储。
#[derive(Debug, Default, Clone)]
pub struct MemoryDevicePushProgress {
    progress: Arc<RwLock<HashMap<UpdatePartitionKey, i64>>>,
}

impl MemoryDevicePushProgress {
    /// 清除设备推送进度。
    pub fn clear(&self, key: UpdatePartitionKey) {
        self.progress.write().remove(&key);
    }
}

impl DevicePushProgress for MemoryDevicePushProgress {
    fn get_last_pushed_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        Ok(self.progress.read().get(&key).copied().unwrap_or(0))
    }

    fn set_last_pushed_seq(
        &self,
        key: UpdatePartitionKey,
        seq: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.progress.write().insert(key, seq);
        Ok(())
    }

    fn delete_progress(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.progress.write().remove(&key);
        Ok(())
    }
}

fn current_unix_timestamp_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::cleanup::executor::{
        RetentionCleanupExecutor, RetentionCleanupTarget, RetentionCursorResolver,
    };
    use im_protocol::protocol::UkUpdate;
    use std::thread;

    fn user_key(app_id: i64, user_id: i64) -> UpdatePartitionKey {
        UpdatePartitionKey::User { app_id, user_id }
    }

    fn channel_key(app_id: i64, channel_id: i64) -> UpdatePartitionKey {
        UpdatePartitionKey::Channel { app_id, channel_id }
    }

    fn message_with(pts: i64, qts: i64, seq: i64) -> UpdateMessage {
        UpdateMessage {
            app_id: 9,
            channel_id: None,
            user_id: 42,
            device_id: 7,
            pts,
            qts,
            seq,
            event_id: None,
            update: UkUpdate { kind: None },
            pts_count: 0,
            qts_count: 0,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
        }
    }

    fn test_cleanup_task(
        id: &str,
        partition: UpdatePartitionKey,
        task_type: crate::updates::types::CleanupTaskType,
        status: TaskStatus,
    ) -> CleanupTask {
        CleanupTask {
            id: id.to_string(),
            partition,
            task_type,
            status,
            shard_id: 0,
            parameters: String::new(),
            retry_count: 0,
            created_at: 0,
            scheduled_at: 0,
            started_at: None,
            completed_at: None,
            error_message: None,
        }
    }

    #[test]
    fn event_dedup_store_claims_event_once() {
        let store = MemoryEventDedupStore::default();

        assert!(store.claim_event("event-1", 100).unwrap());
        assert!(!store.claim_event("event-1", 200).unwrap());
        assert!(store.claim_event("event-2", 100).unwrap());
    }

    #[test]
    fn event_dedup_store_gc_removes_expired_records() {
        let store = MemoryEventDedupStore::default();

        assert!(store.claim_event("expired-1", 10).unwrap());
        assert!(store.claim_event("expired-2", 20).unwrap());
        assert!(store.claim_event("active", 30).unwrap());

        assert_eq!(store.delete_expired_events(20).unwrap(), 2);
        assert!(store.claim_event("expired-1", 40).unwrap());
        assert!(store.claim_event("expired-2", 40).unwrap());
        assert!(!store.claim_event("active", 40).unwrap());
    }

    #[test]
    fn memory_pts_counter_increments_per_partition() {
        let counter = MemoryPtsCounter::default();
        let key_a = user_key(9, 1);
        let key_b = user_key(9, 2);

        assert_eq!(counter.current_pts(key_a).unwrap(), 0);
        assert_eq!(counter.next_pts(key_a).unwrap(), 1);
        assert_eq!(counter.next_pts(key_a).unwrap(), 2);
        assert_eq!(counter.next_pts(key_b).unwrap(), 1);
        assert_eq!(counter.current_pts(key_a).unwrap(), 2);
        assert_eq!(counter.current_pts(key_b).unwrap(), 1);
    }

    #[test]
    fn memory_pts_counter_advances_by_count() {
        let counter = MemoryPtsCounter::default();
        let key = user_key(9, 42);

        assert_eq!(counter.advance_pts(key, 3).unwrap(), 3);
        assert_eq!(counter.current_pts(key).unwrap(), 3);
        assert_eq!(counter.advance_pts(key, 2).unwrap(), 5);
        assert_eq!(counter.current_pts(key).unwrap(), 5);
    }

    #[test]
    fn memory_pts_counter_rejects_non_positive_count() {
        let counter = MemoryPtsCounter::default();
        let key = user_key(9, 42);

        assert!(matches!(
            counter.advance_pts(key, 0),
            Err(UpdatesStorageError::QueryFailed(_))
        ));
        assert_eq!(counter.current_pts(key).unwrap(), 0);
    }

    #[test]
    fn memory_seq_counter_increments_per_partition() {
        let counter = MemorySeqCounter::default();
        let key_a = user_key(9, 1);
        let key_b = channel_key(9, 777);

        assert_eq!(counter.current_seq(key_a).unwrap(), 0);
        assert_eq!(counter.next_seq(key_a).unwrap(), 1);
        assert_eq!(counter.next_seq(key_a).unwrap(), 2);
        assert_eq!(counter.next_seq(key_b).unwrap(), 1);
        assert_eq!(counter.current_seq(key_a).unwrap(), 2);
        assert_eq!(counter.current_seq(key_b).unwrap(), 1);
    }

    #[test]
    fn memory_account_seq_and_delivery_seq_are_independent() {
        let counter = MemorySeqCounter::default();
        let account_key = user_key(9, 42);
        let delivery_key = user_key(9, 42);

        assert_eq!(counter.current_account_seq(account_key).unwrap(), 0);
        assert_eq!(counter.current_delivery_seq(delivery_key).unwrap(), 0);
        assert_eq!(counter.next_account_seq(account_key).unwrap(), 1);
        assert_eq!(counter.next_account_seq(account_key).unwrap(), 2);
        assert_eq!(counter.current_delivery_seq(delivery_key).unwrap(), 0);
        assert_eq!(counter.next_delivery_seq(delivery_key).unwrap(), 1);
        assert_eq!(counter.current_account_seq(account_key).unwrap(), 2);
        assert_eq!(counter.current_delivery_seq(delivery_key).unwrap(), 1);
    }

    #[test]
    fn memory_delivery_seq_is_allocated_and_enqueued_per_device() {
        let counter = MemorySeqCounter::default();
        let queue = MemorySeqQueueStore::default();
        let target_device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        let other_device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 4,
        };

        let delivery_seq = counter.next_delivery_seq(target_device_partition).unwrap();
        let mut message = message_with(0, 0, 99);
        message.delivery_seq = Some(delivery_seq);
        queue.enqueue(target_device_partition, message).unwrap();

        assert_eq!(delivery_seq, 1);
        assert_eq!(
            counter
                .current_delivery_seq(target_device_partition)
                .unwrap(),
            1
        );
        assert_eq!(
            queue
                .get_after(target_device_partition, 0, 10)
                .unwrap()
                .len(),
            1
        );
        assert!(queue
            .get_after(other_device_partition, 0, 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn memory_delivery_msg_id_map_store_round_trips_and_deletes_mapping() {
        let store = MemoryDeliveryMsgIdMapStore::default();
        let now = current_unix_timestamp_seconds();
        let mapping = DeliveryMsgIdMapping {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            msg_id: 8_000,
            delivery_seq: 7,
            created_at: now,
            expires_at: now + 300,
        };

        assert!(store.get_mapping(9, 42, 3, 8_000).unwrap().is_none());
        store.put_mapping(mapping).unwrap();
        assert_eq!(store.get_mapping(9, 42, 3, 8_000).unwrap(), Some(mapping));
        assert!(store.get_mapping(9, 42, 4, 8_000).unwrap().is_none());

        store.delete_mapping(9, 42, 3, 8_000).unwrap();
        assert!(store.get_mapping(9, 42, 3, 8_000).unwrap().is_none());
    }

    #[test]
    fn memory_delivery_msg_id_map_gc_removes_expired_mappings() {
        let store = MemoryDeliveryMsgIdMapStore::default();
        let now = current_unix_timestamp_seconds();
        store
            .put_mapping(DeliveryMsgIdMapping {
                app_id: 9,
                user_id: 42,
                device_id: 3,
                msg_id: 8_000,
                delivery_seq: 1,
                created_at: now - 300,
                expires_at: now - 1,
            })
            .expect("put expired mapping");
        store
            .put_mapping(DeliveryMsgIdMapping {
                app_id: 9,
                user_id: 42,
                device_id: 3,
                msg_id: 8_001,
                delivery_seq: 2,
                created_at: now,
                expires_at: now + 300,
            })
            .expect("put unexpired mapping");

        let removed = store
            .delete_expired_mappings(now)
            .expect("delete expired mappings");

        assert_eq!(removed, 1);
        assert!(store.get_mapping(9, 42, 3, 8_000).unwrap().is_none());
        assert_eq!(
            store.get_mapping(9, 42, 3, 8_001).unwrap(),
            Some(DeliveryMsgIdMapping {
                app_id: 9,
                user_id: 42,
                device_id: 3,
                msg_id: 8_001,
                delivery_seq: 2,
                created_at: now,
                expires_at: now + 300,
            })
        );
    }

    #[test]
    fn retention_provider_scans_user_pts_partitions_by_created_at_cutoff_and_limit() {
        let store = MemoryPtsMessageStore::default();
        let user = user_key(9, 42);
        let other_user = user_key(9, 43);
        let channel = channel_key(9, 777);

        store
            .append_pts_message(user, message_with(1, 0, 0))
            .unwrap();
        store
            .created_at
            .write()
            .get_mut(&user)
            .expect("user timestamps should exist")
            .insert(1, 100);
        store
            .append_pts_message(other_user, message_with(1, 0, 0))
            .unwrap();
        store
            .created_at
            .write()
            .get_mut(&other_user)
            .expect("other user timestamps should exist")
            .insert(1, 99);
        store
            .append_pts_message(channel, message_with(1, 0, 0))
            .unwrap();
        store
            .created_at
            .write()
            .get_mut(&channel)
            .expect("channel timestamps should exist")
            .insert(1, 1);

        let candidates = store.scan_expired_pts_partitions(100, 1).unwrap();

        assert_eq!(candidates, vec![other_user]);
    }

    #[test]
    fn retention_delete_removes_only_pts_rows_created_before_cutoff() {
        let store = MemoryPtsMessageStore::default();
        let user = user_key(9, 42);
        for pts in 1..=3 {
            store
                .append_pts_message(user, message_with(pts, 0, 0))
                .unwrap();
        }
        {
            let mut timestamps = store.created_at.write();
            let rows = timestamps
                .get_mut(&user)
                .expect("user timestamps should exist");
            rows.insert(1, 99);
            rows.insert(2, 100);
            rows.insert(3, 101);
        }

        let deleted = store.delete_pts_created_before(user, 100).unwrap();

        assert_eq!(deleted, 1);
        let remaining = store.list_pts_messages_since(user, 0).unwrap();
        assert_eq!(
            remaining
                .into_iter()
                .map(|message| message.pts)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
    }

    #[test]
    fn delivery_msg_id_map_gc_keeps_unexpired_mappings() {
        let store = MemoryDeliveryMsgIdMapStore::default();
        let now = current_unix_timestamp_seconds();
        let mapping = DeliveryMsgIdMapping {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            msg_id: 8_000,
            delivery_seq: 1,
            created_at: now,
            expires_at: now + 300,
        };
        store.put_mapping(mapping).expect("put mapping");

        let removed = store
            .delete_expired_mappings(now + 299)
            .expect("delete expired mappings");

        assert_eq!(removed, 0);
        assert_eq!(store.get_mapping(9, 42, 3, 8_000).unwrap(), Some(mapping));
    }

    #[test]
    fn memory_qts_counter_tracks_confirmed_and_deleted_qts() {
        let counter = MemoryQtsCounter::default();
        let key = user_key(9, 42);

        assert_eq!(counter.current_qts(key).unwrap(), 0);
        assert_eq!(counter.next_qts(key).unwrap(), 1);
        assert_eq!(counter.next_qts(key).unwrap(), 2);
        QtsCounter::update_confirmed_qts(&counter, key, 1).unwrap();
        QtsCounter::update_confirmed_qts(&counter, key, 1).unwrap();
        counter.update_deleted_qts(key, 1);
        counter.update_deleted_qts(key, 0);

        assert_eq!(counter.current_qts(key).unwrap(), 2);
        assert_eq!(QtsCounter::get_confirmed_qts(&counter, key).unwrap(), 1);
        assert_eq!(counter.current_deleted_qts(key), 1);
    }

    #[test]
    fn memory_qts_counter_advances_by_count() {
        let counter = MemoryQtsCounter::default();
        let key = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };

        assert_eq!(counter.advance_qts(key, 4).unwrap(), 4);
        assert_eq!(counter.current_qts(key).unwrap(), 4);
        assert_eq!(counter.advance_qts(key, 1).unwrap(), 5);
        assert_eq!(counter.current_qts(key).unwrap(), 5);
    }

    #[test]
    fn memory_qts_counter_rejects_non_positive_count() {
        let counter = MemoryQtsCounter::default();
        let key = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };

        assert!(matches!(
            counter.advance_qts(key, 0),
            Err(UpdatesStorageError::QueryFailed(_))
        ));
        assert_eq!(counter.current_qts(key).unwrap(), 0);
    }

    #[test]
    fn memory_pts_message_store_lists_sorted_since_boundary() {
        let store = MemoryPtsMessageStore::default();
        let key = user_key(9, 42);
        store
            .append_pts_message(key, message_with(1, 0, 1))
            .unwrap();
        store
            .append_pts_message(key, message_with(3, 0, 3))
            .unwrap();
        store
            .append_pts_message(key, message_with(2, 0, 2))
            .unwrap();

        let result = store.list_pts_messages_since(key, 1).unwrap();
        let pts: Vec<i64> = result.iter().map(|msg| msg.pts).collect();
        assert_eq!(pts, vec![2, 3]);
    }

    #[test]
    fn memory_pts_message_store_duplicate_pts_write_is_idempotent() {
        let store = MemoryPtsMessageStore::default();
        let key = user_key(9, 42);
        store
            .append_pts_message(key, message_with(7, 0, 1))
            .unwrap();
        store
            .append_pts_message(key, message_with(7, 0, 1))
            .unwrap();

        let result = store.list_pts_messages_since(key, 0).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].pts, 7);
        assert_eq!(store.count_pts(key).unwrap(), 1);
    }

    #[test]
    fn memory_qts_message_store_lists_sorted_since_boundary() {
        let store = MemoryQtsMessageStore::default();
        let key = user_key(9, 42);
        store
            .append_qts_message(key, message_with(0, 1, 1))
            .unwrap();
        store
            .append_qts_message(key, message_with(0, 3, 3))
            .unwrap();
        store
            .append_qts_message(key, message_with(0, 2, 2))
            .unwrap();

        let result = store.list_qts_messages_since(key, 1).unwrap();
        let qts: Vec<i64> = result.iter().map(|msg| msg.qts).collect();
        assert_eq!(qts, vec![2, 3]);
    }

    #[test]
    fn memory_channel_message_store_lists_sorted_since_boundary() {
        let store = MemoryChannelMessageStore::default();
        let key = channel_key(9, 777);
        store
            .append_channel_message(key, message_with(1, 0, 1))
            .unwrap();
        store
            .append_channel_message(key, message_with(2, 0, 2))
            .unwrap();
        store
            .append_channel_message(key, message_with(4, 0, 4))
            .unwrap();

        let result = store.list_channel_messages_since(key, 1).unwrap();
        let pts: Vec<i64> = result.iter().map(|msg| msg.pts).collect();
        assert_eq!(pts, vec![2, 4]);
    }

    #[test]
    fn memory_seq_queue_store_dequeues_in_fifo_order() {
        let store = MemorySeqQueueStore::default();
        let key = user_key(9, 42);
        store.enqueue(key, message_with(1, 0, 1)).unwrap();
        store.enqueue(key, message_with(2, 0, 2)).unwrap();
        store.enqueue(key, message_with(3, 0, 3)).unwrap();

        let batch = store.dequeue_batch(key, 2).unwrap();
        let seqs: Vec<i64> = batch.iter().map(|message| message.seq).collect();
        assert_eq!(seqs, vec![1, 2]);

        let remaining = store.dequeue_batch(key, 10).unwrap();
        let remaining_seqs: Vec<i64> = remaining.iter().map(|message| message.seq).collect();
        assert_eq!(remaining_seqs, vec![3]);
    }

    #[test]
    fn memory_seq_queue_store_prunes_expired_entries() {
        let store = MemorySeqQueueStore::new(Duration::from_millis(10));
        let key = user_key(9, 42);
        store.enqueue(key, message_with(1, 0, 1)).unwrap();
        thread::sleep(Duration::from_millis(30));

        let batch = store.dequeue_batch(key, 10).unwrap();
        assert!(batch.is_empty());
    }

    #[test]
    fn memory_seq_queue_get_after_uses_delivery_seq_not_legacy_seq() {
        let store = MemorySeqQueueStore::default();
        let key = user_key(9, 42);
        let mut legacy_only = message_with(0, 0, 99);
        legacy_only.delivery_seq = None;
        store.enqueue(key, legacy_only).unwrap();

        let pending = store.get_after(key, 0, 10).unwrap();
        assert!(
            pending.is_empty(),
            "L1 replay must ignore legacy seq when delivery_seq is missing"
        );
    }

    #[test]
    fn memory_seq_queue_delete_before_uses_delivery_seq_not_legacy_seq() {
        let store = MemorySeqQueueStore::default();
        let key = user_key(9, 42);
        let mut acknowledged = message_with(0, 0, 99);
        acknowledged.delivery_seq = Some(1);
        let mut legacy_only = message_with(0, 0, 1);
        legacy_only.delivery_seq = None;
        store.enqueue(key, acknowledged).unwrap();
        store.enqueue(key, legacy_only).unwrap();

        let deleted = store.delete_before(key, 2).unwrap();
        assert_eq!(deleted, 1);
        assert_eq!(store.count(key).unwrap(), 1);
        let remaining = store.dequeue_batch(key, 10).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].delivery_seq, None);
    }

    #[test]
    fn memory_cleanup_task_store_returns_pending_only() {
        let store = MemoryCleanupTaskStore::default();
        let pending = test_cleanup_task(
            "pending",
            user_key(9, 1),
            crate::updates::types::CleanupTaskType::PtsTimeCleanup,
            TaskStatus::Pending,
        );
        let completed = test_cleanup_task(
            "completed",
            user_key(9, 1),
            crate::updates::types::CleanupTaskType::PtsTimeCleanup,
            TaskStatus::Completed,
        );

        store.save_task(pending.clone()).unwrap();
        store.save_task(completed).unwrap();

        let tasks = store.pending_tasks(0, 10).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].id, pending.id);
    }

    #[test]
    fn memory_cleanup_scanner_returns_empty_tasks() {
        let scanner = MemoryCleanupScanner;
        let tasks = scanner.scan().unwrap();
        assert!(tasks.is_empty());
    }

    #[test]
    fn memory_cleanup_executor_executes_noop_successfully() {
        let executor = MemoryCleanupExecutor;
        let task = test_cleanup_task(
            "noop",
            user_key(9, 42),
            crate::updates::types::CleanupTaskType::PtsTimeCleanup,
            TaskStatus::Pending,
        );
        assert!(executor.execute(&task).is_ok());
    }

    #[test]
    fn memory_device_push_progress_get_set_round_trip() {
        let progress = MemoryDevicePushProgress::default();
        let key = user_key(9, 42);

        assert_eq!(progress.get_last_pushed_seq(key).unwrap(), 0);
        progress.set_last_pushed_seq(key, 7).unwrap();
        assert_eq!(progress.get_last_pushed_seq(key).unwrap(), 7);
    }

    #[derive(Clone)]
    struct LifecycleCleanupTarget {
        seq_queue: MemorySeqQueueStore,
        push_progress: MemoryDevicePushProgress,
    }

    impl RetentionCleanupTarget for LifecycleCleanupTarget {
        fn delete_pts_up_to(&self, _partition: UpdatePartitionKey, _max_pts: i64) -> usize {
            0
        }

        fn delete_pts_created_before(
            &self,
            _partition: UpdatePartitionKey,
            _cutoff_unix_seconds: i64,
        ) -> usize {
            0
        }

        fn delete_qts_up_to(&self, _partition: UpdatePartitionKey, _max_qts: i64) -> usize {
            0
        }

        fn update_deleted_pts(&self, _partition: UpdatePartitionKey, _deleted_pts: i64) {}

        fn update_deleted_qts(&self, _partition: UpdatePartitionKey, _deleted_qts: i64) {}

        fn delete_seq_queue(&self, partition: UpdatePartitionKey) {
            self.seq_queue.delete_partition(partition);
        }

        fn delete_seq_before(&self, partition: UpdatePartitionKey, before_seq: i64) -> usize {
            self.seq_queue
                .delete_before(partition, before_seq)
                .unwrap_or(0) as usize
        }

        fn clear_push_progress(&self, partition: UpdatePartitionKey) {
            self.push_progress.clear(partition);
        }

        fn delete_all_pts(&self, _partition: UpdatePartitionKey) -> usize {
            0
        }

        fn delete_all_qts(&self, _partition: UpdatePartitionKey) -> usize {
            0
        }

        fn delete_all_channel_messages(&self, _partition: UpdatePartitionKey) -> usize {
            0
        }

        fn delete_channel_before(&self, _partition: UpdatePartitionKey, _before_pts: i64) -> usize {
            0
        }
    }

    struct NoopRetentionCursorResolver;

    impl RetentionCursorResolver for NoopRetentionCursorResolver {
        fn resolve_cutoff(&self, _partition: UpdatePartitionKey) -> Option<(i64, i64)> {
            None
        }
    }

    #[test]
    fn memory_device_lifecycle_online_resume_offline_ttl_and_logout_cleanup() {
        let key = user_key(9, 42);
        let seq_queue = MemorySeqQueueStore::new(Duration::from_secs(60));
        let push_progress = MemoryDevicePushProgress::default();

        let mut first = message_with(0, 0, 1);
        first.delivery_seq = Some(1);
        let mut second = message_with(0, 0, 2);
        second.delivery_seq = Some(2);
        let mut third = message_with(0, 0, 3);
        third.delivery_seq = Some(3);
        seq_queue.enqueue(key, first).unwrap();
        seq_queue.enqueue(key, second).unwrap();
        seq_queue.enqueue(key, third).unwrap();

        push_progress.set_last_pushed_seq(key, 1).unwrap();
        seq_queue.persist(key);
        let resume_batch =
            seq_queue.list_after_seq(key, push_progress.get_last_pushed_seq(key).unwrap(), 10);
        let resumed_seqs: Vec<i64> = resume_batch
            .iter()
            .filter_map(|item| item.delivery_seq)
            .collect();
        assert_eq!(resumed_seqs, vec![2, 3]);
        push_progress.set_last_pushed_seq(key, 3).unwrap();

        seq_queue.set_ttl(key, Duration::from_millis(20));
        thread::sleep(Duration::from_millis(30));
        assert!(
            seq_queue.dequeue_batch(key, 10).unwrap().is_empty(),
            "offline TTL should expire seq queue"
        );

        let mut fourth = message_with(0, 0, 4);
        fourth.delivery_seq = Some(4);
        seq_queue.enqueue(key, fourth).unwrap();
        push_progress.set_last_pushed_seq(key, 4).unwrap();
        assert_eq!(seq_queue.list_after_seq(key, 0, 10).len(), 1);
        assert_eq!(push_progress.get_last_pushed_seq(key).unwrap(), 4);

        let cleanup_target = std::sync::Arc::new(LifecycleCleanupTarget {
            seq_queue: seq_queue.clone(),
            push_progress: push_progress.clone(),
        });
        let resolver = std::sync::Arc::new(NoopRetentionCursorResolver);
        let executor = RetentionCleanupExecutor::new(cleanup_target, resolver);
        let logout_task = test_cleanup_task(
            "device-logout-lifecycle",
            key,
            crate::updates::types::CleanupTaskType::QtsDeviceLogout,
            TaskStatus::Pending,
        );

        executor
            .execute_device_logout_task(&logout_task)
            .expect("device logout cleanup should succeed");

        assert!(
            seq_queue.list_after_seq(key, 0, 10).is_empty(),
            "logout cleanup should clear seq queue"
        );
        assert_eq!(
            push_progress.get_last_pushed_seq(key).unwrap(),
            0,
            "logout cleanup should clear push progress"
        );
    }
}
