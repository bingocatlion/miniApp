//! 清理子系统抽象。
//!
//! 清理系统采用 Scanner → TaskStore → Executor 三级流水线：
//! 1. Scanner 定期扫描产生 `CleanupTask`
//! 2. TaskStore 持久化任务，支持分片和状态管理
//! 3. Executor 按分片消费任务并执行清理

use crate::updates::types::{CleanupTask, TaskStatus, UpdatesStorageError};

/// 清理任务存储。
pub trait CleanupTaskStore: Send + Sync {
    /// 插入新任务（幂等：相同 task_id 不重复插入）。
    fn save_task(&self, task: CleanupTask) -> Result<(), UpdatesStorageError>;

    /// 拉取指定分片的待处理任务（按 created_at 升序）。
    fn pending_tasks(
        &self,
        shard_id: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError>;

    /// Starts the pending attempt if its task, shard and retry generation still match.
    fn claim_pending(&self, task: &CleanupTask) -> Result<bool, UpdatesStorageError>;

    /// Requeues the matching failed attempt and increments its retry count up to the limit.
    fn requeue_failed(
        &self,
        task: &CleanupTask,
        max_retries: i32,
    ) -> Result<bool, UpdatesStorageError>;

    /// 更新任务状态，可选附带错误信息。
    fn update_status(
        &self,
        task_id: &str,
        status: TaskStatus,
        error: Option<String>,
    ) -> Result<(), UpdatesStorageError>;

    /// 删除单个任务。
    fn delete_task(&self, task_id: &str) -> Result<(), UpdatesStorageError>;

    /// 按 ID 查询任务。
    fn get_by_id(&self, task_id: &str) -> Result<Option<CleanupTask>, UpdatesStorageError>;

    /// 统计指定分片 + 状态的任务数量。
    fn count_by_status(
        &self,
        shard_id: i32,
        status: TaskStatus,
    ) -> Result<u64, UpdatesStorageError>;

    /// 获取指定分片的失败任务（用于重试）。
    fn get_failed_tasks(
        &self,
        shard_id: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError>;

    /// 删除 `completed_at < before` 的已完成任务（归档清理）。
    fn delete_completed_before(&self, before: i64) -> Result<u64, UpdatesStorageError>;

    /// 迁移任务到新分片（分片再平衡场景）。
    fn update_shard_id(&self, task_id: &str, new_shard_id: i32) -> Result<(), UpdatesStorageError>;
}

/// 清理任务扫描器。
pub trait CleanupScanner: Send + Sync {
    /// 扫描需要清理的分区，生成 `CleanupTask` 列表。
    fn scan(&self) -> Result<Vec<CleanupTask>, UpdatesStorageError>;
}

/// 清理任务执行器。
pub trait CleanupExecutor: Send + Sync {
    /// 执行单个清理任务（幂等）。
    fn execute(&self, task: &CleanupTask) -> Result<(), UpdatesStorageError>;
}
