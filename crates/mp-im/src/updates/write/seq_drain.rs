//! Seq 队列消耗与清理 (Drain/Flush)。
//!
//! 提供设备级 seq 队列的主动消耗和清理能力：
//! - **Drain**：设备重连时批量消费排队消息并返回。
//! - **Flush**：设备登出或超时后清空队列数据。
//! - **Cleanup**：定期扫描并删除已确认的旧消息。
//!
//! 这些操作围绕 `SeqQueueStore` trait 构建，
//! 由 `SeqDrainer` 协调排队、确认、清除等生命周期操作。

use std::{ops::RangeInclusive, sync::Arc};

use crate::updates::traits::push_progress::DevicePushProgress;
use crate::updates::traits::seq_queue::SeqQueueStore;
use crate::updates::types::{UpdateMessage, UpdatePartitionKey, UpdatesStorageError};

/// Seq 队列 Drain/Flush 默认配置。
pub const DEFAULT_DRAIN_BATCH_SIZE: usize = 100;
pub const DEFAULT_OFFLINE_TTL_SECONDS: u64 = 300;

/// The stored cursor and queue changes from confirming a device delivery.
pub struct DeliveryProgress {
    pub previous_seq: i64,
    pub last_pushed_seq: i64,
    pub deleted_count: u64,
}

/// Seq 队列消耗/清理器。
///
/// 封装 `SeqQueueStore` 的排队→消费→清除完整生命周期，
/// 对上层暴露语义化的 drain/flush/ack 接口。
#[derive(Clone)]
pub struct SeqDrainer {
    store: Arc<dyn SeqQueueStore>,
    drain_batch_size: usize,
    offline_ttl_seconds: u64,
}

impl SeqDrainer {
    /// 创建 Seq 队列消耗器。
    pub fn new(store: Arc<dyn SeqQueueStore>) -> Self {
        Self {
            store,
            drain_batch_size: DEFAULT_DRAIN_BATCH_SIZE,
            offline_ttl_seconds: DEFAULT_OFFLINE_TTL_SECONDS,
        }
    }

    /// 配置批量消耗大小。
    pub fn with_drain_batch_size(mut self, size: usize) -> Self {
        self.drain_batch_size = size;
        self
    }

    /// 配置离线 TTL（秒）。
    pub fn with_offline_ttl(mut self, ttl_seconds: u64) -> Self {
        self.offline_ttl_seconds = ttl_seconds;
        self
    }

    /// 设备重连时：取出从 `after_seq` 开始的待投递消息（非破坏性读）。
    ///
    /// 客户端带上上次收到的最大 seq，服务端返回后续排队消息。
    #[cfg_attr(feature = "otel", tracing::instrument(skip_all, fields(key = ?key)))]
    pub fn drain_pending(
        &self,
        key: UpdatePartitionKey,
        after_seq: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        tracing::debug!(
            target: "updates.write.seq_drain",
            ?key,
            after_seq,
            batch_size = self.drain_batch_size,
            "drain_pending start"
        );

        let messages = self
            .store
            .get_after(key, after_seq, self.drain_batch_size)?;

        tracing::debug!(
            target: "updates.write.seq_drain",
            ?key,
            after_seq,
            fetched = messages.len(),
            "drain_pending completed"
        );

        Ok(messages)
    }

    /// Loads the unacknowledged part of an already enqueued device delivery batch.
    ///
    /// A missing row must not be replaced by a later row. The transport receipt
    /// covers the batch end, so the caller can only send a complete suffix.
    pub fn pending_delivery_batch(
        &self,
        progress: &dyn DevicePushProgress,
        key: UpdatePartitionKey,
        first: i64,
        last: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        } = key
        else {
            return Err(UpdatesStorageError::QueryFailed(
                "expected a device queue for L1 delivery".into(),
            ));
        };
        if first <= 0 || last < first {
            return Err(UpdatesStorageError::QueryFailed(
                "invalid L1 batch range".into(),
            ));
        }
        let mut after = (first - 1).max(progress.get_last_pushed_seq(key)?);
        let mut messages = Vec::new();
        while after < last {
            let limit =
                DEFAULT_DRAIN_BATCH_SIZE.min(usize::try_from(last - after).unwrap_or(usize::MAX));
            let page = self.store.get_after(key, after, limit)?;
            if page.is_empty() || page.len() > limit {
                return Err(UpdatesStorageError::QueryFailed(
                    "incomplete L1 delivery batch".into(),
                ));
            }
            for message in page {
                after += 1;
                if message.delivery_seq != Some(after)
                    || (message.app_id, message.user_id, message.device_id)
                        != (app_id, user_id, device_id)
                    || message
                        .target_device_id
                        .is_some_and(|target| target != device_id)
                {
                    return Err(UpdatesStorageError::QueryFailed(
                        "incomplete or mismatched L1 delivery batch".into(),
                    ));
                }
                messages.push(message);
            }
        }
        tracing::debug!(
            ?key,
            first,
            last,
            fetched = messages.len(),
            "loaded L1 delivery batch"
        );
        Ok(messages)
    }

    /// 设备重连时：破坏性取出最早的一批排队消息（消费后删除）。
    #[cfg_attr(feature = "otel", tracing::instrument(skip_all, fields(key = ?key)))]
    pub fn drain_consume(
        &self,
        key: UpdatePartitionKey,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        tracing::debug!(
            target: "updates.write.seq_drain",
            ?key,
            batch_size = self.drain_batch_size,
            "drain_consume start"
        );

        let messages = self.store.dequeue_batch(key, self.drain_batch_size)?;

        tracing::debug!(
            target: "updates.write.seq_drain",
            ?key,
            consumed = messages.len(),
            "drain_consume completed"
        );

        Ok(messages)
    }

    /// 客户端 ACK 确认：删除 `delivery_seq < confirmed_seq` 的已确认消息。
    ///
    /// 返回实际清除的消息数量。
    #[cfg_attr(feature = "otel", tracing::instrument(skip_all, fields(key = ?key, confirmed_seq)))]
    pub fn ack(
        &self,
        key: UpdatePartitionKey,
        confirmed_seq: i64,
    ) -> Result<u64, UpdatesStorageError> {
        tracing::debug!(
            target: "updates.write.seq_drain",
            ?key,
            confirmed_seq,
            "ack start"
        );

        let deleted = self.store.delete_before(key, confirmed_seq)?;

        tracing::debug!(
            target: "updates.write.seq_drain",
            ?key,
            confirmed_seq,
            deleted,
            "ack completed"
        );

        Ok(deleted)
    }

    /// Stores a device ACK, then removes queued deliveries through the stored cursor.
    ///
    /// A positive ACK also retries cleanup when a previous call stored the cursor
    /// but failed to delete the queue entries. The zero position only reads progress.
    pub fn confirm_delivery(
        &self,
        progress: &dyn DevicePushProgress,
        key: UpdatePartitionKey,
        acked_seq: i64,
    ) -> Result<DeliveryProgress, UpdatesStorageError> {
        if acked_seq < 0 {
            return Err(UpdatesStorageError::QueryFailed(
                "acked_seq must be non-negative".to_string(),
            ));
        }
        let previous_seq = progress.get_last_pushed_seq(key)?;
        let last_pushed_seq = progress.advance_last_pushed_seq(key, acked_seq)?;
        let deleted_count = if acked_seq > 0 {
            self.ack(key, last_pushed_seq.saturating_add(1))?
        } else {
            0
        };
        Ok(DeliveryProgress {
            previous_seq,
            last_pushed_seq,
            deleted_count,
        })
    }

    /// Confirms one frame without skipping earlier deliveries still awaiting a receipt.
    pub fn confirm_delivery_range(
        &self,
        progress: &dyn DevicePushProgress,
        key: UpdatePartitionKey,
        range: RangeInclusive<i64>,
    ) -> Result<DeliveryProgress, UpdatesStorageError> {
        if *range.start() <= 0 || range.is_empty() {
            return Err(UpdatesStorageError::QueryFailed(
                "invalid L1 receipt range".into(),
            ));
        }
        let previous_seq = progress.get_last_pushed_seq(key)?;
        let last_pushed_seq = if *range.start() <= previous_seq.saturating_add(1) {
            progress.advance_last_pushed_seq(key, *range.end())?
        } else {
            previous_seq
        };
        let deleted_count = self.store.delete_delivery_range(key, range.clone())?;
        tracing::debug!(
            ?key,
            ?range,
            last_pushed_seq,
            deleted_count,
            "confirmed L1 frame"
        );
        Ok(DeliveryProgress {
            previous_seq,
            last_pushed_seq,
            deleted_count,
        })
    }

    /// 设备上线事件：取消 TTL，持久化队列。
    pub fn on_device_online(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        tracing::debug!(
            target: "updates.write.seq_drain",
            ?key,
            "on_device_online: persist queue"
        );
        self.store.persist(key)
    }

    /// 设备离线事件：设置 TTL，到期后自动清理。
    pub fn on_device_offline(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        tracing::debug!(
            target: "updates.write.seq_drain",
            ?key,
            ttl = self.offline_ttl_seconds,
            "on_device_offline: set TTL"
        );
        self.store.set_ttl(key, self.offline_ttl_seconds)
    }

    /// 设备登出事件：立即清空该设备的全部排队消息。
    ///
    /// 返回清空的消息数量。
    #[cfg_attr(feature = "otel", tracing::instrument(skip_all, fields(key = ?key)))]
    pub fn flush(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        tracing::debug!(
            target: "updates.write.seq_drain",
            ?key,
            "flush: delete_all"
        );

        let deleted = self.store.delete_all(key)?;

        tracing::debug!(
            target: "updates.write.seq_drain",
            ?key,
            deleted,
            "flush completed"
        );

        Ok(deleted)
    }

    /// 查询队列中的待投递消息数量。
    pub fn pending_count(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.store.count(key)
    }

    /// 检查设备队列是否存在。
    pub fn queue_exists(&self, key: UpdatePartitionKey) -> Result<bool, UpdatesStorageError> {
        self.store.exists(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::backends::memory::{MemoryDevicePushProgress, MemorySeqQueueStore};
    use im_protocol::protocol::UkUpdate;

    fn make_message(app_id: i64, user_id: i64, seq: i64) -> UpdateMessage {
        UpdateMessage {
            app_id,
            channel_id: None,
            user_id,
            device_id: 1,
            pts: 0,
            qts: 0,
            seq,
            event_id: None,
            update: UkUpdate { kind: None },
            pts_count: 0,
            qts_count: 0,
            target_device_id: Some(1),
            account_seq: None,
            delivery_seq: Some(seq),
        }
    }

    fn user_key(app_id: i64, user_id: i64) -> UpdatePartitionKey {
        UpdatePartitionKey::User { app_id, user_id }
    }

    #[test]
    fn drain_pending_returns_messages_after_seq() {
        let store = Arc::new(MemorySeqQueueStore::default());
        let drainer = SeqDrainer::new(Arc::clone(&store) as Arc<dyn SeqQueueStore>);

        let key = user_key(9, 42);
        store.enqueue(key, make_message(9, 42, 1)).unwrap();
        store.enqueue(key, make_message(9, 42, 2)).unwrap();
        store.enqueue(key, make_message(9, 42, 3)).unwrap();

        let result = drainer.drain_pending(key, 1).unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].seq, 2);
        assert_eq!(result[1].seq, 3);

        // Non-destructive: queue still has all 3
        assert_eq!(store.count(key).unwrap(), 3);
    }

    /// Rebuilds a persisted suffix in position order even when writers committed out of order.
    #[test]
    fn pending_delivery_batch_reads_the_unacknowledged_suffix_in_order() {
        let store: Arc<dyn SeqQueueStore> = Arc::new(MemorySeqQueueStore::default());
        let drainer = SeqDrainer::new(Arc::clone(&store));
        let progress = MemoryDevicePushProgress::default();
        let key = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 1,
        };
        progress.set_last_pushed_seq(key, 1).unwrap();
        // More than one page, with a later batch already visible before this one.
        let last = DEFAULT_DRAIN_BATCH_SIZE as i64 + 3;
        for position in (2..=last + 1).rev() {
            store.enqueue(key, make_message(9, 42, position)).unwrap();
        }
        let pending = drainer
            .pending_delivery_batch(&progress, key, 1, last)
            .unwrap();
        assert_eq!(
            pending.iter().map(|row| row.seq).collect::<Vec<_>>(),
            (2..=last).collect::<Vec<_>>()
        );
        assert_eq!(store.count(key).unwrap(), last as u64);
        progress.set_last_pushed_seq(key, last).unwrap();
        assert!(drainer
            .pending_delivery_batch(&progress, key, 1, last)
            .unwrap()
            .is_empty());
    }

    /// A later queued position cannot stand in for a missing row in an L1 packet.
    #[test]
    fn pending_delivery_batch_rejects_a_gap_without_moving_the_cursor() {
        let store: Arc<dyn SeqQueueStore> = Arc::new(MemorySeqQueueStore::default());
        let drainer = SeqDrainer::new(Arc::clone(&store));
        let progress = MemoryDevicePushProgress::default();
        let key = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 1,
        };
        for position in [1, 3] {
            store.enqueue(key, make_message(9, 42, position)).unwrap();
        }
        assert!(drainer
            .pending_delivery_batch(&progress, key, 1, 2)
            .is_err());
        assert_eq!(store.count(key).unwrap(), 2);
        assert_eq!(progress.get_last_pushed_seq(key).unwrap(), 0);
    }

    #[test]
    fn drain_consume_removes_messages() {
        let store = Arc::new(MemorySeqQueueStore::default());
        let drainer =
            SeqDrainer::new(Arc::clone(&store) as Arc<dyn SeqQueueStore>).with_drain_batch_size(2);

        let key = user_key(9, 42);
        store.enqueue(key, make_message(9, 42, 1)).unwrap();
        store.enqueue(key, make_message(9, 42, 2)).unwrap();
        store.enqueue(key, make_message(9, 42, 3)).unwrap();

        let consumed = drainer.drain_consume(key).unwrap();
        assert_eq!(consumed.len(), 2);
        assert_eq!(consumed[0].seq, 1);
        assert_eq!(consumed[1].seq, 2);

        // Only 1 remaining
        assert_eq!(store.count(key).unwrap(), 1);
    }

    #[test]
    fn ack_deletes_confirmed_messages() {
        let store = Arc::new(MemorySeqQueueStore::default());
        let drainer = SeqDrainer::new(Arc::clone(&store) as Arc<dyn SeqQueueStore>);

        let key = user_key(9, 42);
        store.enqueue(key, make_message(9, 42, 1)).unwrap();
        store.enqueue(key, make_message(9, 42, 2)).unwrap();
        store.enqueue(key, make_message(9, 42, 3)).unwrap();

        let deleted = drainer.ack(key, 3).unwrap();
        assert_eq!(deleted, 2); // seq 1 and 2 deleted

        let remaining = store.get_after(key, 0, 10).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].seq, 3);
    }

    #[test]
    fn flush_clears_all_messages() {
        let store = Arc::new(MemorySeqQueueStore::default());
        let drainer = SeqDrainer::new(Arc::clone(&store) as Arc<dyn SeqQueueStore>);

        let key = user_key(9, 42);
        store.enqueue(key, make_message(9, 42, 1)).unwrap();
        store.enqueue(key, make_message(9, 42, 2)).unwrap();

        let deleted = drainer.flush(key).unwrap();
        assert_eq!(deleted, 2);
        assert_eq!(store.count(key).unwrap(), 0);
    }

    #[test]
    fn device_lifecycle_online_offline() {
        let store = Arc::new(MemorySeqQueueStore::default());
        let drainer =
            SeqDrainer::new(Arc::clone(&store) as Arc<dyn SeqQueueStore>).with_offline_ttl(60);

        let key = user_key(9, 42);
        store.enqueue(key, make_message(9, 42, 1)).unwrap();

        // Device online → persist
        drainer.on_device_online(key).unwrap();
        assert!(store.exists(key).unwrap());

        // Device offline → set TTL
        drainer.on_device_offline(key).unwrap();
        // Queue still exists (TTL not yet expired)
        assert!(store.exists(key).unwrap());
    }

    #[test]
    fn pending_count_and_exists() {
        let store = Arc::new(MemorySeqQueueStore::default());
        let drainer = SeqDrainer::new(Arc::clone(&store) as Arc<dyn SeqQueueStore>);

        let key = user_key(9, 42);
        assert_eq!(drainer.pending_count(key).unwrap(), 0);
        assert!(!drainer.queue_exists(key).unwrap());

        store.enqueue(key, make_message(9, 42, 1)).unwrap();
        assert_eq!(drainer.pending_count(key).unwrap(), 1);
        assert!(drainer.queue_exists(key).unwrap());
    }

    #[test]
    fn drain_pending_on_empty_queue() {
        let store = Arc::new(MemorySeqQueueStore::default());
        let drainer = SeqDrainer::new(Arc::clone(&store) as Arc<dyn SeqQueueStore>);

        let key = user_key(9, 42);
        let result = drainer.drain_pending(key, 0).unwrap();
        assert!(result.is_empty());
    }
}
