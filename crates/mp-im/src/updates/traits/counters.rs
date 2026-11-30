//! 计数器抽象。
//!
//! 三种计数器分别用于：
//! - **PTS**：用户级持久化更新序列号
//! - **SEQ**：旧兼容在线推送序列号
//! - **AccountSeq**：协议 Updates 容器的账户级 seq
//! - **DeliverySeq**：L1 设备定向投递的内部 seq
//! - **QTS**：设备级短期存储序列号

use std::sync::Arc;

use crate::updates::types::{UpdatePartitionKey, UpdatesStorageError};

/// PTS 计数器（用户级，跨设备共享）。
///
/// 分区键：`UpdatePartitionKey::User` 或 `UpdatePartitionKey::Channel` / `Supergroup`。
pub trait PtsCounter: Send + Sync {
    /// 原子自增并返回新 PTS 值。
    fn next_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError>;

    /// 获取当前 PTS 值（不自增）。
    fn current_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError>;

    /// 按协议 `pts_count` 原子推进 PTS 并返回推进后的 PTS。
    ///
    /// 默认实现逐次调用 `next_pts`，用于保持现有后端兼容；生产持久化后端应覆盖为
    /// 单条原子加法，避免大跨度 count 在高并发下产生额外往返。
    fn advance_pts(&self, key: UpdatePartitionKey, count: i32) -> Result<i64, UpdatesStorageError> {
        if count <= 0 {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "pts_count must be positive, got {count}"
            )));
        }

        let mut current = self.current_pts(key)?;
        for _ in 0..count {
            current = self.next_pts(key)?;
        }
        Ok(current)
    }

    /// 将当前 PTS 水位线单调推进到指定值。
    ///
    /// 默认实现逐次调用 `next_pts`，保证所有现有后端兼容；生产后端应覆盖为
    /// 原子 `MAX/GREATEST` 或等价单调更新，避免跨节点消费大跨度 PTS 时长循环。
    fn advance_pts_to(
        &self,
        key: UpdatePartitionKey,
        target_pts: i64,
    ) -> Result<(), UpdatesStorageError> {
        let mut current = self.current_pts(key)?;
        while current < target_pts {
            current = self.next_pts(key)?;
        }
        Ok(())
    }

    /// 重置 PTS 计数器为 0（用户注销/数据迁移场景）。
    fn reset_pts(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError>;

    /// 获取已删除的 PTS 水位线（低于此值的消息已被清理）。
    fn get_deleted_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError>;

    /// 设置已删除的 PTS 水位线。
    fn set_deleted_pts(&self, key: UpdatePartitionKey, pts: i64)
        -> Result<(), UpdatesStorageError>;
}

/// SEQ 计数器（设备级，在线推送序列号）。
///
/// 分区键：`UpdatePartitionKey::Device`。
pub trait SeqCounter: Send + Sync {
    /// 原子自增并返回新 SEQ 值。
    fn next_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError>;

    /// 获取当前 SEQ 值（不自增）。
    fn current_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError>;

    /// 重置 SEQ 计数器为 0（设备登出场景）。
    fn reset_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError>;
}

/// 协议账户级 seq 计数器。
///
/// 该计数器只用于 `updates` / `updatesCombined` 等在线协议容器的 `seq` 字段，
/// 不得作为 L1 设备投递确认游标。
pub trait AccountSeqCounter: Send + Sync {
    /// 原子自增并返回新的账户级协议 seq。
    fn next_account_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError>;

    /// 获取当前账户级协议 seq（不自增）。
    fn current_account_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError>;

    /// 重置账户级协议 seq。
    fn reset_account_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError>;
}

/// L1 设备定向投递 seq 计数器。
///
/// 该计数器只用于 `SeqQueueStore(Device)` 中的临时投递序号和 ACK/GC 游标，
/// 不得暴露为协议 `updates.getState.seq`。
pub trait DeliverySeqCounter: Send + Sync {
    /// 原子自增并返回新的 L1 投递 seq。
    fn next_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError>;

    /// Reserves `count` contiguous delivery positions and returns the inclusive end.
    /// Native stores reserve the range atomically. Older custom stores can only return
    /// success when each individually allocated position is consecutive.
    fn advance_delivery_seq(
        &self,
        key: UpdatePartitionKey,
        count: i64,
    ) -> Result<i64, UpdatesStorageError> {
        if count <= 0 {
            return Err(UpdatesStorageError::QueryFailed(
                "delivery sequence count must be positive".into(),
            ));
        }
        let first = self.next_delivery_seq(key)?;
        let end = first.checked_add(count - 1).ok_or_else(|| {
            UpdatesStorageError::QueryFailed("delivery sequence range overflow".into())
        })?;
        for offset in 1..count {
            if self.next_delivery_seq(key)? != first + offset {
                return Err(UpdatesStorageError::QueryFailed(
                    "delivery sequence reservation was not contiguous".into(),
                ));
            }
        }
        Ok(end)
    }

    /// 获取当前 L1 投递 seq（不自增）。
    fn current_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError>;

    /// 重置 L1 投递 seq。
    fn reset_delivery_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError>;
}

impl DeliverySeqCounter for Arc<dyn DeliverySeqCounter> {
    fn next_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.as_ref().next_delivery_seq(key)
    }

    fn advance_delivery_seq(
        &self,
        key: UpdatePartitionKey,
        count: i64,
    ) -> Result<i64, UpdatesStorageError> {
        self.as_ref().advance_delivery_seq(key, count)
    }

    fn current_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.as_ref().current_delivery_seq(key)
    }

    fn reset_delivery_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.as_ref().reset_delivery_seq(key)
    }
}

/// QTS 计数器（设备级，短期存储序列号）。
///
/// 分区键：`UpdatePartitionKey::Device`。
/// QTS 额外管理 confirmed / deleted 水位线，用于清理已确认消息。
pub trait QtsCounter: Send + Sync {
    /// 原子自增并返回新 QTS 值。
    fn next_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError>;

    /// 获取当前 QTS 值（不自增）。
    fn current_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError>;

    /// 按协议 `qts_count` 原子推进 QTS 并返回推进后的 QTS。
    ///
    /// 默认实现逐次调用 `next_qts`，用于保持现有后端兼容；生产持久化后端应覆盖为
    /// 单条原子加法，避免大跨度 count 在高并发下产生额外往返。
    fn advance_qts(&self, key: UpdatePartitionKey, count: i32) -> Result<i64, UpdatesStorageError> {
        if count <= 0 {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "qts_count must be positive, got {count}"
            )));
        }

        let mut current = self.current_qts(key)?;
        for _ in 0..count {
            current = self.next_qts(key)?;
        }
        Ok(current)
    }

    /// 将当前 QTS 水位线单调推进到指定值。
    ///
    /// 默认实现逐次调用 `next_qts`，保证所有现有后端兼容；生产后端应覆盖为
    /// 原子 `MAX/GREATEST` 或等价单调更新，避免跨节点消费大跨度 QTS 时长循环。
    fn advance_qts_to(
        &self,
        key: UpdatePartitionKey,
        target_qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        let mut current = self.current_qts(key)?;
        while current < target_qts {
            current = self.next_qts(key)?;
        }
        Ok(())
    }

    /// 重置 QTS 计数器为 0（设备登出场景）。
    fn reset_qts(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError>;

    /// 更新客户端已确认的 QTS 水位线（`messages.receivedQueue` 调用）。
    fn update_confirmed_qts(
        &self,
        key: UpdatePartitionKey,
        qts: i64,
    ) -> Result<(), UpdatesStorageError>;

    /// 获取客户端已确认的 QTS 水位线。
    fn get_confirmed_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError>;

    /// 获取已删除的 QTS 水位线。
    fn get_deleted_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError>;

    /// 设置已删除的 QTS 水位线。
    fn set_deleted_qts(&self, key: UpdatePartitionKey, qts: i64)
        -> Result<(), UpdatesStorageError>;
}
