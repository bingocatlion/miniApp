//! 消息存储抽象。
//!
//! 三种消息存储分别用于：
//! - **PTS 消息**：用户级持久化更新消息（长期存储）
//! - **QTS 消息**：设备级短期存储消息（确认后删除）
//! - **频道消息**：频道/超级群级持久化更新消息

use crate::updates::types::{UpdateMessage, UpdatePartitionKey, UpdatesStorageError};

/// PTS 消息存储（用户级，长期持久化）。
pub trait PtsMessageStore: Send + Sync {
    /// 追加一条 PTS 消息。
    fn append_pts_message(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError>;

    /// 查询从 `from_pts` 起的所有 PTS 消息（用于 getDifference）。
    fn list_pts_messages_since(
        &self,
        key: UpdatePartitionKey,
        from_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError>;

    /// 查询 `[min_pts, max_pts]` 区间内的 PTS 消息。
    fn get_pts_range(
        &self,
        key: UpdatePartitionKey,
        min_pts: i64,
        max_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError>;

    /// 删除 `pts < before_pts` 的所有消息，返回删除数量。
    fn delete_pts_before(
        &self,
        key: UpdatePartitionKey,
        before_pts: i64,
    ) -> Result<u64, UpdatesStorageError>;

    /// 扫描存在 `created_at < cutoff_unix_seconds` PTS 消息的用户分区。
    ///
    /// 只返回 `UpdatePartitionKey::User` 分区，供 L2 PTS 按时间保留清理使用。
    fn scan_expired_pts_partitions(
        &self,
        _cutoff_unix_seconds: i64,
        _limit: usize,
    ) -> Result<Vec<UpdatePartitionKey>, UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "pts time retention scan is not supported by this backend".to_string(),
        ))
    }

    /// 删除 `created_at < cutoff_unix_seconds` 的 PTS 消息，返回删除数量。
    fn delete_pts_created_before(
        &self,
        _key: UpdatePartitionKey,
        _cutoff_unix_seconds: i64,
    ) -> Result<u64, UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "pts time retention delete is not supported by this backend".to_string(),
        ))
    }

    /// 删除该分区键下的所有 PTS 消息，返回删除数量。
    fn delete_all_pts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError>;

    /// 统计该分区键下的 PTS 消息总数。
    fn count_pts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError>;
}

/// QTS 消息存储（设备级，短期存储，确认后删除）。
pub trait QtsMessageStore: Send + Sync {
    /// 追加一条 QTS 消息。
    fn append_qts_message(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError>;

    /// 查询从 `from_qts` 起的所有 QTS 消息。
    fn list_qts_messages_since(
        &self,
        key: UpdatePartitionKey,
        from_qts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError>;

    /// 查询 `[min_qts, max_qts]` 区间内的 QTS 消息。
    fn get_qts_range(
        &self,
        key: UpdatePartitionKey,
        min_qts: i64,
        max_qts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError>;

    /// 删除 `qts < before_qts` 的所有消息，返回删除数量。
    fn delete_qts_before(
        &self,
        key: UpdatePartitionKey,
        before_qts: i64,
    ) -> Result<u64, UpdatesStorageError>;

    /// 删除该分区键下的所有 QTS 消息，返回删除数量。
    fn delete_all_qts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError>;

    /// 统计该分区键下的 QTS 消息总数。
    fn count_qts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError>;
}

/// 频道消息存储（频道/超级群级，长期持久化）。
pub trait ChannelMessageStore: Send + Sync {
    /// 追加一条频道消息。
    fn append_channel_message(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError>;

    /// 查询从 `from_pts` 起的所有频道消息。
    fn list_channel_messages_since(
        &self,
        key: UpdatePartitionKey,
        from_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError>;

    /// 查询 `[min_pts, max_pts]` 区间内的频道消息。
    fn get_channel_range(
        &self,
        key: UpdatePartitionKey,
        min_pts: i64,
        max_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError>;

    /// 删除 `pts < before_pts` 的所有频道消息，返回删除数量。
    fn delete_channel_before(
        &self,
        key: UpdatePartitionKey,
        before_pts: i64,
    ) -> Result<u64, UpdatesStorageError>;

    /// 删除该分区键下的所有频道消息，返回删除数量。
    fn delete_all_channel(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError>;
}
