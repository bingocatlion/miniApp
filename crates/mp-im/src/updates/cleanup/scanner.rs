//! Cleanup 扫描器实现（P6-1）。

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::updates::traits::cleanup::{CleanupScanner, CleanupTaskStore};
use crate::updates::traits::message_stores::PtsMessageStore;
use crate::updates::types::{
    CleanupTask, CleanupTaskType, TaskStatus, UpdatePartitionKey, UpdatesStorageError,
};

/// 过期分区候选提供器。
pub trait RetentionCandidateProvider: Send + Sync {
    /// 按 `cutoff_unix_seconds` 扫描超过保留期的分区候选。
    fn scan_expired_partitions(
        &self,
        cutoff_unix_seconds: i64,
        limit: usize,
    ) -> Vec<UpdatePartitionKey>;
}

/// 基于 PTS 消息存储 metadata 的 L2 保留期候选提供器。
pub struct PtsRetentionCandidateProvider {
    pts_store: Arc<dyn PtsMessageStore>,
}

impl PtsRetentionCandidateProvider {
    pub fn new(pts_store: Arc<dyn PtsMessageStore>) -> Self {
        Self { pts_store }
    }
}

impl RetentionCandidateProvider for PtsRetentionCandidateProvider {
    fn scan_expired_partitions(
        &self,
        cutoff_unix_seconds: i64,
        limit: usize,
    ) -> Vec<UpdatePartitionKey> {
        self.pts_store
            .scan_expired_pts_partitions(cutoff_unix_seconds, limit)
            .unwrap_or_default()
    }
}

/// 清理任务分片归属范围。
#[derive(Debug, Clone)]
pub struct CleanupShardScope {
    pub(crate) total_shards: usize,
    owned_shards: HashSet<usize>,
}

impl CleanupShardScope {
    pub fn new(total_shards: usize, owned_shards: impl IntoIterator<Item = usize>) -> Self {
        let total_shards = total_shards.max(1);
        let owned_shards = owned_shards
            .into_iter()
            .map(|shard| shard % total_shards)
            .collect::<HashSet<_>>();
        Self {
            total_shards,
            owned_shards,
        }
    }

    pub fn owns(&self, partition: UpdatePartitionKey) -> bool {
        let shard_id = partition.shard_id(self.total_shards);
        self.owned_shards.contains(&shard_id)
    }
}

/// 保留期清理扫描器。
///
/// 扫描结果会直接写入 `CleanupTaskStore`，并返回本轮创建的任务列表。
pub struct RetentionCleanupScanner {
    provider: Arc<dyn RetentionCandidateProvider>,
    task_store: Arc<dyn CleanupTaskStore>,
    retention_seconds: i64,
    scan_limit: usize,
    shard_scope: Option<CleanupShardScope>,
    now_provider: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl RetentionCleanupScanner {
    /// 使用系统时间构建扫描器。
    pub fn new(
        provider: Arc<dyn RetentionCandidateProvider>,
        task_store: Arc<dyn CleanupTaskStore>,
        retention_seconds: i64,
        scan_limit: usize,
    ) -> Self {
        Self::with_clock(
            provider,
            task_store,
            retention_seconds,
            scan_limit,
            None,
            Arc::new(current_unix_seconds),
        )
    }

    /// 使用显式时间提供器构建扫描器（测试用途）。
    pub fn with_clock(
        provider: Arc<dyn RetentionCandidateProvider>,
        task_store: Arc<dyn CleanupTaskStore>,
        retention_seconds: i64,
        scan_limit: usize,
        shard_scope: Option<CleanupShardScope>,
        now_provider: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self {
            provider,
            task_store,
            retention_seconds: retention_seconds.max(1),
            scan_limit: scan_limit.max(1),
            shard_scope,
            now_provider,
        }
    }

    /// 执行一次扫描并写入任务表。
    pub fn scan_and_enqueue(&self) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        let now = (self.now_provider)();
        let cutoff = now.saturating_sub(self.retention_seconds);
        let candidates = self
            .provider
            .scan_expired_partitions(cutoff, self.scan_limit);

        let mut created = Vec::new();
        let mut dedup = HashSet::new();
        for partition in candidates {
            if let Some(scope) = &self.shard_scope {
                if !scope.owns(partition) {
                    continue;
                }
            }
            let task_id = format!("retention:{}:{cutoff}", partition.to_db_key());
            if !dedup.insert(task_id.clone()) {
                continue;
            }
            let task = CleanupTask {
                id: task_id,
                partition,
                task_type: CleanupTaskType::PtsTimeCleanup,
                status: TaskStatus::Pending,
                shard_id: if let Some(scope) = &self.shard_scope {
                    partition.shard_id(scope.total_shards) as i32
                } else {
                    0
                },
                parameters: serde_json::json!({
                    "cutoff_unix_seconds": cutoff,
                    "retention_seconds": self.retention_seconds,
                })
                .to_string(),
                retry_count: 0,
                created_at: (self.now_provider)(),
                scheduled_at: 0,
                started_at: None,
                completed_at: None,
                error_message: None,
            };
            self.task_store.save_task(task.clone())?;
            created.push(task);
        }
        Ok(created)
    }
}

impl CleanupScanner for RetentionCleanupScanner {
    fn scan(&self) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        self.scan_and_enqueue()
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
    use std::sync::Mutex;

    use super::*;
    use crate::updates::backends::memory::MemoryCleanupTaskStore;

    #[derive(Default)]
    struct MockRetentionSource {
        partitions: Vec<UpdatePartitionKey>,
        observed_cutoff: Mutex<Option<i64>>,
        observed_limit: Mutex<Option<usize>>,
    }

    impl MockRetentionSource {
        fn with_partitions(partitions: Vec<UpdatePartitionKey>) -> Self {
            Self {
                partitions,
                observed_cutoff: Mutex::new(None),
                observed_limit: Mutex::new(None),
            }
        }

        fn cutoff(&self) -> Option<i64> {
            *self
                .observed_cutoff
                .lock()
                .expect("mock cutoff lock poisoned")
        }

        fn limit(&self) -> Option<usize> {
            *self
                .observed_limit
                .lock()
                .expect("mock limit lock poisoned")
        }
    }

    impl RetentionCandidateProvider for MockRetentionSource {
        fn scan_expired_partitions(
            &self,
            cutoff_unix_seconds: i64,
            limit: usize,
        ) -> Vec<UpdatePartitionKey> {
            *self
                .observed_cutoff
                .lock()
                .expect("mock cutoff lock poisoned") = Some(cutoff_unix_seconds);
            *self
                .observed_limit
                .lock()
                .expect("mock limit lock poisoned") = Some(limit);
            self.partitions.iter().take(limit).copied().collect()
        }
    }

    #[test]
    fn retention_scanner_creates_pending_tasks_and_persists_to_store() {
        let source = Arc::new(MockRetentionSource::with_partitions(vec![
            UpdatePartitionKey::User {
                app_id: 9,
                user_id: 42,
            },
            UpdatePartitionKey::Channel {
                app_id: 9,
                channel_id: 7,
            },
            UpdatePartitionKey::User {
                app_id: 9,
                user_id: 99,
            },
        ]));
        let store = Arc::new(MemoryCleanupTaskStore::default());
        let scanner = RetentionCleanupScanner::with_clock(
            source.clone(),
            store.clone(),
            3600,
            2,
            None,
            Arc::new(|| 10_000),
        );

        let tasks = scanner.scan_and_enqueue().unwrap();
        assert_eq!(tasks.len(), 2);
        assert_eq!(source.cutoff(), Some(6_400));
        assert_eq!(source.limit(), Some(2));
        assert!(tasks
            .iter()
            .all(|task| task.task_type == CleanupTaskType::PtsTimeCleanup));
        assert!(tasks
            .iter()
            .all(|task| task.parameters.contains("\"cutoff_unix_seconds\":6400")));
        assert!(tasks.iter().all(|task| task.status == TaskStatus::Pending));

        let pending = store.pending_tasks(0, 10).unwrap();
        assert_eq!(pending.len(), 2);
    }

    #[test]
    fn retention_scanner_deduplicates_same_partition_within_single_scan() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let source = Arc::new(MockRetentionSource::with_partitions(vec![
            partition, partition, partition,
        ]));
        let store = Arc::new(MemoryCleanupTaskStore::default());
        let scanner = RetentionCleanupScanner::with_clock(
            source,
            store.clone(),
            120,
            10,
            None,
            Arc::new(|| 2_000),
        );

        let tasks = scanner.scan().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(store.pending_tasks(0, 10).unwrap().len(), 1);
        assert_eq!(
            tasks[0].id,
            format!("retention:{}:1880", partition.to_db_key())
        );
    }

    #[test]
    fn retention_scanner_normalizes_non_positive_retention_and_limit() {
        let source = Arc::new(MockRetentionSource::with_partitions(vec![
            UpdatePartitionKey::User {
                app_id: 9,
                user_id: 1,
            },
            UpdatePartitionKey::User {
                app_id: 9,
                user_id: 2,
            },
        ]));
        let store = Arc::new(MemoryCleanupTaskStore::default());
        let scanner =
            RetentionCleanupScanner::with_clock(source.clone(), store, 0, 0, None, Arc::new(|| 99));

        let tasks = scanner.scan().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(source.cutoff(), Some(98));
        assert_eq!(source.limit(), Some(1));
    }

    #[test]
    fn retention_scanner_filters_candidates_by_owned_shards() {
        let candidates = vec![
            UpdatePartitionKey::User {
                app_id: 9,
                user_id: 1,
            },
            UpdatePartitionKey::User {
                app_id: 9,
                user_id: 2,
            },
            UpdatePartitionKey::Channel {
                app_id: 9,
                channel_id: 7,
            },
        ];
        let source = Arc::new(MockRetentionSource::with_partitions(candidates.clone()));
        let store = Arc::new(MemoryCleanupTaskStore::default());

        let total_shards = 4;
        let owned_shard = candidates[1].shard_id(total_shards);
        let scanner = RetentionCleanupScanner::with_clock(
            source,
            store.clone(),
            60,
            10,
            Some(CleanupShardScope::new(total_shards, [owned_shard])),
            Arc::new(|| 1000),
        );

        let tasks = scanner.scan().unwrap();
        assert!(tasks
            .iter()
            .all(|task| task.partition.shard_id(total_shards) == owned_shard));
        assert_eq!(
            tasks.len(),
            store.pending_tasks(owned_shard as i32, 10).unwrap().len()
        );
    }
}
