//! Seq 投递队列抽象。
//!
//! Seq 队列是设备级的在线推送投递队列，带 TTL 机制：
//! - 设备在线时 `persist()` 取消 TTL
//! - 设备离线时 `set_ttl()` 启动过期倒计时
//! - 设备登出时 `delete_all()` 立即清空

use std::{ops::RangeInclusive, sync::Arc};

use crate::updates::types::{UpdateMessage, UpdatePartitionKey, UpdatesStorageError};

/// Seq 队列存储（设备级，带 TTL）。
pub trait SeqQueueStore: Send + Sync {
    /// 入队一条消息。
    fn enqueue(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError>;

    /// 批量入队多条消息。
    fn enqueue_batch(
        &self,
        key: UpdatePartitionKey,
        messages: Vec<UpdateMessage>,
    ) -> Result<(), UpdatesStorageError>;

    /// 查询 `delivery_seq > after_seq` 的消息，最多返回 `limit` 条。
    fn get_after(
        &self,
        key: UpdatePartitionKey,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError>;

    /// 消费型批量出队（兼容旧接口：取出最早的 `limit` 条）。
    fn dequeue_batch(
        &self,
        key: UpdatePartitionKey,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError>;

    /// 统计该设备队列中的消息数量。
    fn count(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError>;

    /// 删除 `delivery_seq < before_seq` 的所有消息，返回删除数量。
    fn delete_before(
        &self,
        key: UpdatePartitionKey,
        before_seq: i64,
    ) -> Result<u64, UpdatesStorageError>;

    /// Removes only the positions covered by a transport frame.
    fn delete_delivery_range(
        &self,
        _key: UpdatePartitionKey,
        _range: RangeInclusive<i64>,
    ) -> Result<u64, UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "exact delivery deletion is not supported by this queue".into(),
        ))
    }

    /// 删除该设备队列中的所有消息，返回删除数量。
    fn delete_all(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError>;

    /// 设置队列 TTL（秒），用于设备离线后自动过期。
    fn set_ttl(&self, key: UpdatePartitionKey, ttl_seconds: u64)
        -> Result<(), UpdatesStorageError>;

    /// 持久化队列（取消 TTL），用于设备上线时恢复。
    fn persist(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError>;

    /// 检查该设备队列是否存在（已分配且未过期）。
    fn exists(&self, key: UpdatePartitionKey) -> Result<bool, UpdatesStorageError>;
}

impl SeqQueueStore for Arc<dyn SeqQueueStore> {
    fn enqueue(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.as_ref().enqueue(key, message)
    }

    fn enqueue_batch(
        &self,
        key: UpdatePartitionKey,
        messages: Vec<UpdateMessage>,
    ) -> Result<(), UpdatesStorageError> {
        self.as_ref().enqueue_batch(key, messages)
    }

    fn get_after(
        &self,
        key: UpdatePartitionKey,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        self.as_ref().get_after(key, after_seq, limit)
    }

    fn dequeue_batch(
        &self,
        key: UpdatePartitionKey,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        self.as_ref().dequeue_batch(key, limit)
    }

    fn count(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.as_ref().count(key)
    }

    fn delete_before(
        &self,
        key: UpdatePartitionKey,
        before_seq: i64,
    ) -> Result<u64, UpdatesStorageError> {
        self.as_ref().delete_before(key, before_seq)
    }

    fn delete_all(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.as_ref().delete_all(key)
    }

    fn delete_delivery_range(
        &self,
        key: UpdatePartitionKey,
        range: RangeInclusive<i64>,
    ) -> Result<u64, UpdatesStorageError> {
        self.as_ref().delete_delivery_range(key, range)
    }

    fn set_ttl(
        &self,
        key: UpdatePartitionKey,
        ttl_seconds: u64,
    ) -> Result<(), UpdatesStorageError> {
        self.as_ref().set_ttl(key, ttl_seconds)
    }

    fn persist(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.as_ref().persist(key)
    }

    fn exists(&self, key: UpdatePartitionKey) -> Result<bool, UpdatesStorageError> {
        self.as_ref().exists(key)
    }
}
