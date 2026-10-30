//! 设备推送进度抽象。
//!
//! 记录每个设备最后成功推送的 seq，断线重连时用于确定从哪里开始补推。

use crate::updates::types::{UpdatePartitionKey, UpdatesStorageError};

/// 设备推送进度存储。
pub trait DevicePushProgress: Send + Sync {
    /// 获取设备最后成功推送的 seq。
    fn get_last_pushed_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError>;

    /// 更新设备最后成功推送的 seq。
    fn set_last_pushed_seq(
        &self,
        key: UpdatePartitionKey,
        seq: i64,
    ) -> Result<(), UpdatesStorageError>;

    /// 单调推进设备最后成功推送的 seq，返回推进后的值。
    fn advance_last_pushed_seq(
        &self,
        key: UpdatePartitionKey,
        seq: i64,
    ) -> Result<i64, UpdatesStorageError> {
        let current = self.get_last_pushed_seq(key)?;
        let next = current.max(seq);
        if next != current {
            self.set_last_pushed_seq(key, next)?;
        }
        Ok(next)
    }

    /// 删除设备推送进度记录（设备登出场景）。
    fn delete_progress(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError>;
}
