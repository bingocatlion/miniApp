//! Cleanup 失败恢复管理（P6-6）。

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::updates::types::{CleanupTask, TaskStatus};

/// 失败恢复策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// 超过该次数后转为 `Failed`。
    pub max_retries: u32,
    /// 失败任务重置为 `Pending` 的延迟秒数。
    pub reset_delay_seconds: i64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 3,
            reset_delay_seconds: 3600,
        }
    }
}

/// 清理任务重试元信息。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CleanupRetryMeta {
    pub retry_count: u32,
    pub next_retry_at: Option<i64>,
}

/// 重试元信息存储。
pub trait CleanupRetryMetaStore: Send + Sync {
    fn load_meta(&self, task_id: &str) -> CleanupRetryMeta;
    fn save_meta(&self, task_id: &str, meta: CleanupRetryMeta);
}

/// 失败恢复需要的任务存储能力。
pub trait CleanupFailureTaskStore: Send + Sync {
    fn save_task(&self, task: CleanupTask);
    fn failed_tasks(&self, limit: usize) -> Vec<CleanupTask>;
}

/// 失败处理决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupRecoveryDecision {
    RequeuePending { retry_count: u32 },
    MarkFailed { retry_count: u32, reset_at: i64 },
}

/// Cleanup 失败恢复管理器。
pub struct CleanupFailureRecovery {
    task_store: Arc<dyn CleanupFailureTaskStore>,
    meta_store: Arc<dyn CleanupRetryMetaStore>,
    policy: RetryPolicy,
    now_provider: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl CleanupFailureRecovery {
    pub fn new(
        task_store: Arc<dyn CleanupFailureTaskStore>,
        meta_store: Arc<dyn CleanupRetryMetaStore>,
        policy: RetryPolicy,
    ) -> Self {
        Self::with_clock(
            task_store,
            meta_store,
            policy,
            Arc::new(current_unix_seconds),
        )
    }

    pub fn with_clock(
        task_store: Arc<dyn CleanupFailureTaskStore>,
        meta_store: Arc<dyn CleanupRetryMetaStore>,
        policy: RetryPolicy,
        now_provider: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self {
            task_store,
            meta_store,
            policy,
            now_provider,
        }
    }

    /// 记录执行失败并返回状态决策。
    ///
    /// 规则：
    /// - `retry_count <= max_retries`：立即回到 `Pending`；
    /// - `retry_count > max_retries`：标记 `Failed`，并设置 `next_retry_at = now + 3600`。
    pub fn record_failure(&self, task: &CleanupTask) -> CleanupRecoveryDecision {
        let now = (self.now_provider)();
        let mut meta = self.meta_store.load_meta(task.id.as_str());
        meta.retry_count = meta.retry_count.saturating_add(1);

        if meta.retry_count > self.policy.max_retries {
            let reset_at = now.saturating_add(self.policy.reset_delay_seconds.max(1));
            meta.next_retry_at = Some(reset_at);
            self.meta_store.save_meta(task.id.as_str(), meta);
            let mut failed = task.clone();
            failed.status = TaskStatus::Failed;
            self.task_store.save_task(failed);
            return CleanupRecoveryDecision::MarkFailed {
                retry_count: meta.retry_count,
                reset_at,
            };
        }

        meta.next_retry_at = None;
        self.meta_store.save_meta(task.id.as_str(), meta);
        let mut pending = task.clone();
        pending.status = TaskStatus::Pending;
        self.task_store.save_task(pending);
        CleanupRecoveryDecision::RequeuePending {
            retry_count: meta.retry_count,
        }
    }

    /// 扫描并重置到期失败任务。
    ///
    /// 返回重置为 `Pending` 的任务 id 列表。
    pub fn reset_due_failed_tasks(&self, limit: usize) -> Vec<String> {
        let now = (self.now_provider)();
        let mut reset_ids = Vec::new();
        for mut task in self.task_store.failed_tasks(limit.max(1)) {
            let meta = self.meta_store.load_meta(task.id.as_str());
            let Some(next_retry_at) = meta.next_retry_at else {
                continue;
            };
            if next_retry_at > now {
                continue;
            }

            task.status = TaskStatus::Pending;
            self.task_store.save_task(task.clone());
            self.meta_store.save_meta(
                task.id.as_str(),
                CleanupRetryMeta {
                    retry_count: 0,
                    next_retry_at: None,
                },
            );
            reset_ids.push(task.id);
        }
        reset_ids
    }
}

fn current_unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;
    use crate::updates::types::{CleanupTaskType, UpdatePartitionKey};

    #[derive(Default)]
    struct MemoryRecoveryTaskStore {
        tasks: Mutex<HashMap<String, CleanupTask>>,
    }

    impl MemoryRecoveryTaskStore {
        fn upsert(&self, task: CleanupTask) {
            self.tasks
                .lock()
                .expect("tasks lock poisoned")
                .insert(task.id.clone(), task);
        }
    }

    impl CleanupFailureTaskStore for MemoryRecoveryTaskStore {
        fn save_task(&self, task: CleanupTask) {
            self.upsert(task);
        }

        fn failed_tasks(&self, limit: usize) -> Vec<CleanupTask> {
            self.tasks
                .lock()
                .expect("tasks lock poisoned")
                .values()
                .filter(|task| task.status == TaskStatus::Failed)
                .take(limit)
                .cloned()
                .collect()
        }
    }

    #[derive(Default)]
    struct MemoryRetryMetaStore {
        metas: Mutex<HashMap<String, CleanupRetryMeta>>,
    }

    impl CleanupRetryMetaStore for MemoryRetryMetaStore {
        fn load_meta(&self, task_id: &str) -> CleanupRetryMeta {
            self.metas
                .lock()
                .expect("metas lock poisoned")
                .get(task_id)
                .copied()
                .unwrap_or_default()
        }

        fn save_meta(&self, task_id: &str, meta: CleanupRetryMeta) {
            self.metas
                .lock()
                .expect("metas lock poisoned")
                .insert(task_id.to_string(), meta);
        }
    }

    fn pending_task(id: &str) -> CleanupTask {
        CleanupTask {
            id: id.to_string(),
            partition: UpdatePartitionKey::User {
                app_id: 9,
                user_id: 42,
            },
            task_type: CleanupTaskType::PtsTimeCleanup,
            status: TaskStatus::Pending,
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
    fn failure_recovery_marks_failed_after_max_retries() {
        let task_store = Arc::new(MemoryRecoveryTaskStore::default());
        let meta_store = Arc::new(MemoryRetryMetaStore::default());
        let recovery = CleanupFailureRecovery::with_clock(
            task_store.clone(),
            meta_store.clone(),
            RetryPolicy::default(),
            Arc::new(|| 1_000),
        );
        let task = pending_task("task-a");

        for _ in 0..3 {
            let decision = recovery.record_failure(&task);
            assert!(matches!(
                decision,
                CleanupRecoveryDecision::RequeuePending { .. }
            ));
        }
        let decision = recovery.record_failure(&task);
        assert!(matches!(
            decision,
            CleanupRecoveryDecision::MarkFailed {
                retry_count: 4,
                reset_at: 4_600
            }
        ));

        let stored = task_store
            .tasks
            .lock()
            .expect("tasks lock poisoned")
            .get("task-a")
            .expect("task should exist")
            .clone();
        assert_eq!(stored.status, TaskStatus::Failed);
    }

    #[test]
    fn failure_recovery_resets_due_failed_task_to_pending_after_delay() {
        let task_store = Arc::new(MemoryRecoveryTaskStore::default());
        let meta_store = Arc::new(MemoryRetryMetaStore::default());
        let recovery = CleanupFailureRecovery::with_clock(
            task_store.clone(),
            meta_store.clone(),
            RetryPolicy::default(),
            Arc::new(|| 2_000),
        );
        let task = pending_task("task-b");
        task_store.upsert(CleanupTask {
            status: TaskStatus::Failed,
            ..task.clone()
        });
        meta_store.save_meta(
            "task-b",
            CleanupRetryMeta {
                retry_count: 4,
                next_retry_at: Some(1_800),
            },
        );

        let reset_ids = recovery.reset_due_failed_tasks(10);
        assert_eq!(reset_ids, vec!["task-b".to_string()]);

        let stored = task_store
            .tasks
            .lock()
            .expect("tasks lock poisoned")
            .get("task-b")
            .expect("task should exist")
            .clone();
        assert_eq!(stored.status, TaskStatus::Pending);
        let meta = meta_store.load_meta("task-b");
        assert_eq!(meta.retry_count, 0);
        assert!(meta.next_retry_at.is_none());
    }

    #[test]
    fn failure_recovery_keeps_failed_task_when_delay_not_reached() {
        let task_store = Arc::new(MemoryRecoveryTaskStore::default());
        let meta_store = Arc::new(MemoryRetryMetaStore::default());
        let recovery = CleanupFailureRecovery::with_clock(
            task_store.clone(),
            meta_store.clone(),
            RetryPolicy::default(),
            Arc::new(|| 2_000),
        );
        let task = pending_task("task-c");
        task_store.upsert(CleanupTask {
            status: TaskStatus::Failed,
            ..task.clone()
        });
        meta_store.save_meta(
            "task-c",
            CleanupRetryMeta {
                retry_count: 4,
                next_retry_at: Some(2_500),
            },
        );

        let reset_ids = recovery.reset_due_failed_tasks(10);
        assert!(reset_ids.is_empty());
        let stored = task_store
            .tasks
            .lock()
            .expect("tasks lock poisoned")
            .get("task-c")
            .expect("task should exist")
            .clone();
        assert_eq!(stored.status, TaskStatus::Failed);
    }
}
