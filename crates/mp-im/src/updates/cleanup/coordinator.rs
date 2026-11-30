//! 清理任务协调器 — 集群感知的后台清理调度。
//!
//! `CleanupCoordinator` 将 Scanner、Executor、Recovery 串联为可运行的后台服务：
//! - 周期性扫描产生的新清理任务；
//! - 按本节点拥有的分片拉取并执行 pending 任务；
//! - 处理失败重试；
//! - 支持优雅关闭与分片归属动态变更。

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use tokio::sync::watch;
use tracing::{debug, error, info, warn};

use crate::runtime::stop_requested;
use crate::updates::traits::cleanup::{CleanupExecutor, CleanupScanner, CleanupTaskStore};
use crate::updates::types::TaskStatus;
use crate::PeriodicTask;

// ── 配置 ──────────────────────────────────────────────────

/// 清理协调器配置。
#[derive(Debug, Clone)]
pub struct CleanupCoordinatorConfig {
    /// 扫描间隔。
    pub scan_interval: Duration,
    /// 单个清理任务允许运行的最长时间。
    pub task_timeout: Duration,
    /// 每轮拉取 pending 任务的上限。
    pub batch_size: usize,
    /// 拉取失败任务的上限（每轮）。
    pub failed_batch_size: usize,
    /// 失败任务最大重试次数。
    pub max_retries: i32,
    /// 已完成任务保留时长（秒），超过后自动删除。
    pub completed_retention_seconds: i64,
}

impl Default for CleanupCoordinatorConfig {
    fn default() -> Self {
        Self {
            scan_interval: Duration::from_secs(60),
            task_timeout: Duration::from_secs(300),
            batch_size: 100,
            failed_batch_size: 50,
            max_retries: 3,
            completed_retention_seconds: 86400, // 24h
        }
    }
}

// ── 统计 ──────────────────────────────────────────────────

/// 清理协调器运行时统计。
#[derive(Debug, Default)]
pub struct CleanupCoordinatorStats {
    pub ticks: AtomicU64,
    pub tasks_executed: AtomicU64,
    pub tasks_failed: AtomicU64,
    pub tasks_retried: AtomicU64,
    pub tasks_purged: AtomicU64,
}

impl CleanupCoordinatorStats {
    pub fn snapshot(&self) -> CleanupStatsSnapshot {
        CleanupStatsSnapshot {
            ticks: self.ticks.load(Ordering::Relaxed),
            tasks_executed: self.tasks_executed.load(Ordering::Relaxed),
            tasks_failed: self.tasks_failed.load(Ordering::Relaxed),
            tasks_retried: self.tasks_retried.load(Ordering::Relaxed),
            tasks_purged: self.tasks_purged.load(Ordering::Relaxed),
        }
    }
}

/// 不可变统计快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupStatsSnapshot {
    pub ticks: u64,
    pub tasks_executed: u64,
    pub tasks_failed: u64,
    pub tasks_retried: u64,
    pub tasks_purged: u64,
}

// ── 协调器 ────────────────────────────────────────────────

/// 集群感知的清理任务协调器。
///
/// 将 Scanner → 拉取 Pending 任务 → Executor → Recovery 串成后台循环。
pub struct CleanupCoordinator {
    config: CleanupCoordinatorConfig,
    task_store: Arc<dyn CleanupTaskStore>,
    scanner: Arc<dyn CleanupScanner>,
    executor: Arc<dyn CleanupExecutor>,
    /// 当前本节点拥有的分片 ID 集合。
    owned_shards: Arc<RwLock<HashSet<i32>>>,
    stats: Arc<CleanupCoordinatorStats>,
}

impl CleanupCoordinator {
    /// 创建协调器。
    pub fn new(
        config: CleanupCoordinatorConfig,
        task_store: Arc<dyn CleanupTaskStore>,
        scanner: Arc<dyn CleanupScanner>,
        executor: Arc<dyn CleanupExecutor>,
        owned_shards: HashSet<i32>,
    ) -> Self {
        Self {
            config,
            task_store,
            scanner,
            executor,
            owned_shards: Arc::new(RwLock::new(owned_shards)),
            stats: Arc::new(CleanupCoordinatorStats::default()),
        }
    }

    /// 获取统计信息引用。
    pub fn stats(&self) -> &Arc<CleanupCoordinatorStats> {
        &self.stats
    }

    /// 动态更新本节点拥有的分片集合（分片扩容/ failover 后调用）。
    pub fn update_owned_shards(&self, new_shards: HashSet<i32>) {
        let mut guard = self.owned_shards.write().expect("owned_shards poisoned");
        info!(
            "owned shards updated: old_count={}, new_count={}",
            guard.len(),
            new_shards.len()
        );
        *guard = new_shards;
    }

    /// 获取当前拥有的分片 ID（只读快照）。
    pub fn current_owned_shards(&self) -> HashSet<i32> {
        self.owned_shards
            .read()
            .expect("owned_shards poisoned")
            .clone()
    }

    /// 返回当前配置快照，供启动装配测试和运行期诊断确认配置已接线。
    pub fn config(&self) -> &CleanupCoordinatorConfig {
        &self.config
    }

    /// 启动后台清理循环，返回 shutdown 发送端。
    ///
    /// 调用方通过 `tx.send(())` 或 drop `tx` 来终止循环。
    pub fn spawn(self) -> watch::Sender<()> {
        self.spawn_managed().stop_signal()
    }

    /// Runs the coordinator under a handle that can wait for task settlement.
    pub fn spawn_managed(self) -> PeriodicTask {
        let interval = self.config.scan_interval;
        PeriodicTask::spawn_blocking_with_stop("updates-cleanup", interval, interval, move |stop| {
            self.tick_until_stopped(Some(&stop));
        })
    }

    /// 单次 tick：扫描 → 执行 pending → 重试失败 → 清理已完成。
    pub fn tick(&self) {
        self.tick_until_stopped(None);
    }

    /// Checks the stop signal between storage phases and lets the current task write back.
    fn tick_until_stopped(&self, stop: Option<&watch::Receiver<()>>) {
        if stop_requested(stop) {
            return;
        }
        self.stats.ticks.fetch_add(1, Ordering::Relaxed);

        self.run_scan();
        self.run_pending(stop);
        self.run_failed_retry(stop);
        if !stop_requested(stop) {
            self.run_purge_completed();
        }
    }

    /// 阶段 1：调用 Scanner 产生新清理任务。
    fn run_scan(&self) {
        match self.scanner.scan() {
            Ok(tasks) => {
                if !tasks.is_empty() {
                    debug!("scanner produced {} new tasks", tasks.len());
                }
            }
            Err(e) => {
                error!("scanner error: {}", e);
            }
        }
    }

    /// 阶段 2：拉取并执行本节点拥有分片的 pending 任务。
    fn run_pending(&self, stop: Option<&watch::Receiver<()>>) {
        let shards = self.current_owned_shards();
        for shard_id in &shards {
            if stop_requested(stop) {
                return;
            }
            match self
                .task_store
                .pending_tasks(*shard_id, self.config.batch_size)
            {
                Ok(tasks) => {
                    for task in tasks {
                        if stop_requested(stop) {
                            return;
                        }
                        match self.task_store.claim_pending(&task) {
                            Ok(true) => {}
                            Ok(false) => continue,
                            Err(error) => {
                                warn!(task_id = %task.id, %error, "could not start cleanup task");
                                continue;
                            }
                        }

                        match self.executor.execute(&task) {
                            Ok(()) => {
                                let _ = self.task_store.update_status(
                                    &task.id,
                                    TaskStatus::Completed,
                                    None,
                                );
                                self.stats.tasks_executed.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(e) => {
                                warn!("task {} execution failed: {}", task.id, e);
                                let _ = self.task_store.update_status(
                                    &task.id,
                                    TaskStatus::Failed,
                                    Some(e.to_string()),
                                );
                                self.stats.tasks_failed.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
                Err(e) => {
                    error!(
                        "failed to fetch pending tasks for shard {}: {}",
                        shard_id, e
                    );
                }
            }
        }
    }

    /// 阶段 3：重试失败任务（retry_count < max_retries → 重设为 Pending）。
    fn run_failed_retry(&self, stop: Option<&watch::Receiver<()>>) {
        let shards = self.current_owned_shards();
        for shard_id in &shards {
            if stop_requested(stop) {
                return;
            }
            match self
                .task_store
                .get_failed_tasks(*shard_id, self.config.failed_batch_size)
            {
                Ok(tasks) => {
                    for task in tasks {
                        if stop_requested(stop) {
                            return;
                        }
                        if task.retry_count < self.config.max_retries {
                            match self
                                .task_store
                                .requeue_failed(&task, self.config.max_retries)
                            {
                                Ok(true) => {
                                    self.stats.tasks_retried.fetch_add(1, Ordering::Relaxed);
                                }
                                Ok(false) => {}
                                Err(error) => {
                                    error!(task_id = %task.id, %error, "could not requeue cleanup task")
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    error!("failed to fetch failed tasks for shard {}: {}", shard_id, e);
                }
            }
        }
    }

    /// 阶段 4：清理过期的已完成任务。
    fn run_purge_completed(&self) {
        let cutoff = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64
            - self.config.completed_retention_seconds;

        match self.task_store.delete_completed_before(cutoff) {
            Ok(n) => {
                if n > 0 {
                    debug!("purged {} completed tasks", n);
                    self.stats.tasks_purged.fetch_add(n, Ordering::Relaxed);
                }
            }
            Err(e) => {
                error!("failed to purge completed tasks: {}", e);
            }
        }
    }
}

// ── 测试 ──────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::backends::memory::MemoryCleanupTaskStore;
    use crate::updates::types::{
        CleanupTask, CleanupTaskType, TaskStatus, UpdatePartitionKey, UpdatesStorageError,
    };
    use std::sync::{Barrier, Mutex};

    // ── Mock CleanupTaskStore ──

    #[derive(Default)]
    struct MockTaskStore {
        tasks: Mutex<Vec<CleanupTask>>,
        fail_start_once: Mutex<HashSet<String>>,
        pending_barrier: Option<Barrier>,
    }

    impl CleanupTaskStore for MockTaskStore {
        fn save_task(&self, task: CleanupTask) -> Result<(), UpdatesStorageError> {
            self.tasks.lock().unwrap().push(task);
            Ok(())
        }
        fn pending_tasks(
            &self,
            shard_id: i32,
            limit: usize,
        ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
            let tasks = self
                .tasks
                .lock()
                .unwrap()
                .iter()
                .filter(|t| t.shard_id == shard_id && t.status == TaskStatus::Pending)
                .take(limit)
                .cloned()
                .collect();
            if let Some(barrier) = &self.pending_barrier {
                barrier.wait();
            }
            Ok(tasks)
        }
        fn claim_pending(&self, task: &CleanupTask) -> Result<bool, UpdatesStorageError> {
            if self.fail_start_once.lock().unwrap().remove(&task.id) {
                return Err(UpdatesStorageError::Unavailable(
                    "cannot persist Running".into(),
                ));
            }
            let mut tasks = self.tasks.lock().unwrap();
            let Some(current) = tasks
                .iter_mut()
                .find(|current| current.matches_attempt(task, TaskStatus::Pending))
            else {
                return Ok(false);
            };
            current.status = TaskStatus::Running;
            Ok(true)
        }

        fn requeue_failed(
            &self,
            task: &CleanupTask,
            max_retries: i32,
        ) -> Result<bool, UpdatesStorageError> {
            let mut tasks = self.tasks.lock().unwrap();
            Ok(tasks
                .iter_mut()
                .find(|current| current.matches_attempt(task, TaskStatus::Failed))
                .is_some_and(|current| current.prepare_retry(max_retries)))
        }

        fn update_status(
            &self,
            task_id: &str,
            status: TaskStatus,
            error: Option<String>,
        ) -> Result<(), UpdatesStorageError> {
            let mut guard = self.tasks.lock().unwrap();
            for t in guard.iter_mut() {
                if t.id == task_id {
                    t.status = status;
                    t.error_message = error;
                    break;
                }
            }
            Ok(())
        }
        fn delete_task(&self, task_id: &str) -> Result<(), UpdatesStorageError> {
            self.tasks.lock().unwrap().retain(|t| t.id != task_id);
            Ok(())
        }
        fn get_by_id(&self, task_id: &str) -> Result<Option<CleanupTask>, UpdatesStorageError> {
            let guard = self.tasks.lock().unwrap();
            Ok(guard.iter().find(|t| t.id == task_id).cloned())
        }
        fn count_by_status(
            &self,
            shard_id: i32,
            status: TaskStatus,
        ) -> Result<u64, UpdatesStorageError> {
            let guard = self.tasks.lock().unwrap();
            Ok(guard
                .iter()
                .filter(|t| t.shard_id == shard_id && t.status == status)
                .count() as u64)
        }
        fn get_failed_tasks(
            &self,
            shard_id: i32,
            limit: usize,
        ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
            let guard = self.tasks.lock().unwrap();
            Ok(guard
                .iter()
                .filter(|t| t.shard_id == shard_id && t.status == TaskStatus::Failed)
                .take(limit)
                .cloned()
                .collect())
        }
        fn delete_completed_before(&self, before: i64) -> Result<u64, UpdatesStorageError> {
            let mut guard = self.tasks.lock().unwrap();
            let before_len = guard.len();
            guard.retain(|t| {
                !(t.status == TaskStatus::Completed && t.completed_at.is_some_and(|at| at < before))
            });
            Ok((before_len - guard.len()) as u64)
        }
        fn update_shard_id(
            &self,
            task_id: &str,
            new_shard_id: i32,
        ) -> Result<(), UpdatesStorageError> {
            let mut guard = self.tasks.lock().unwrap();
            for t in guard.iter_mut() {
                if t.id == task_id {
                    t.shard_id = new_shard_id;
                    break;
                }
            }
            Ok(())
        }
    }

    // ── Mock Scanner ──

    struct MockScanner {
        /// 每次 scan 产生的任务（写入 task_store）。
        tasks_to_produce: Mutex<Vec<CleanupTask>>,
        task_store: Arc<dyn CleanupTaskStore>,
    }

    impl MockScanner {
        fn new(task_store: Arc<dyn CleanupTaskStore>) -> Self {
            Self {
                tasks_to_produce: Mutex::new(Vec::new()),
                task_store,
            }
        }
        fn add_pending(&self, task: CleanupTask) {
            self.tasks_to_produce.lock().unwrap().push(task);
        }
    }

    impl CleanupScanner for MockScanner {
        fn scan(&self) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
            let tasks: Vec<CleanupTask> = self.tasks_to_produce.lock().unwrap().drain(..).collect();
            for t in &tasks {
                self.task_store.save_task(t.clone())?;
            }
            Ok(tasks)
        }
    }

    // ── Mock Executor ──

    struct MockExecutor {
        fail_ids: Mutex<HashSet<String>>,
    }

    impl MockExecutor {
        fn new() -> Self {
            Self {
                fail_ids: Mutex::new(HashSet::new()),
            }
        }
        fn set_fail(&self, task_id: &str) {
            self.fail_ids.lock().unwrap().insert(task_id.to_string());
        }
    }

    impl CleanupExecutor for MockExecutor {
        fn execute(&self, task: &CleanupTask) -> Result<(), UpdatesStorageError> {
            if self.fail_ids.lock().unwrap().contains(&task.id) {
                Err(UpdatesStorageError::QueryFailed(format!(
                    "mock fail: {}",
                    task.id
                )))
            } else {
                Ok(())
            }
        }
    }

    // ── 辅助 ──

    fn make_task(id: &str, shard_id: i32, status: TaskStatus) -> CleanupTask {
        CleanupTask {
            id: id.to_string(),
            partition: UpdatePartitionKey::User {
                app_id: 1,
                user_id: 100,
            },
            task_type: CleanupTaskType::PtsTimeCleanup,
            status,
            shard_id,
            parameters: "{}".to_string(),
            retry_count: 0,
            created_at: 1000,
            scheduled_at: 1000,
            started_at: None,
            completed_at: None,
            error_message: None,
        }
    }

    fn build_coordinator(
        task_store: Arc<MockTaskStore>,
        scanner: Arc<MockScanner>,
        executor: Arc<MockExecutor>,
        owned_shards: HashSet<i32>,
    ) -> CleanupCoordinator {
        CleanupCoordinator::new(
            CleanupCoordinatorConfig {
                scan_interval: Duration::from_secs(60),
                task_timeout: Duration::from_secs(300),
                batch_size: 50,
                failed_batch_size: 20,
                max_retries: 3,
                completed_retention_seconds: 3600,
            },
            task_store,
            scanner,
            executor,
            owned_shards,
        )
    }

    // ── 测试用例 ──

    struct BlockingExecutor {
        started: tokio::sync::Notify,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl CleanupExecutor for BlockingExecutor {
        /// Keeps the claimed task running until the shutdown wait has been polled.
        fn execute(&self, task: &CleanupTask) -> Result<(), UpdatesStorageError> {
            assert_eq!(task.id, "active");
            self.started.notify_one();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            Ok(())
        }
    }

    /// Stopping a cleanup tick finishes its active task and leaves the following job pending.
    #[tokio::test]
    async fn cleanup_shutdown_settles_the_claimed_task_only() {
        let store = Arc::new(MockTaskStore::default());
        for id in ["active", "next"] {
            store
                .save_task(make_task(id, 0, TaskStatus::Pending))
                .unwrap();
        }
        let (release, held) = std::sync::mpsc::channel();
        let executor = Arc::new(BlockingExecutor {
            started: tokio::sync::Notify::new(),
            release: Mutex::new(held),
        });
        let task = CleanupCoordinator::new(
            CleanupCoordinatorConfig {
                scan_interval: Duration::from_millis(1),
                ..Default::default()
            },
            store.clone(),
            Arc::new(MockScanner::new(store.clone())),
            executor.clone(),
            HashSet::from([0]),
        )
        .spawn_managed();

        tokio::time::timeout(Duration::from_secs(2), executor.started.notified())
            .await
            .expect("cleanup claims the first task");
        let waiting = tokio::select! {
            biased;
            () = task.shutdown() => false,
            () = std::future::ready(()) => true,
        };
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), task.shutdown())
            .await
            .expect("cleanup shutdown follows writeback");

        assert!(waiting, "shutdown must wait for the claimed cleanup task");
        assert_eq!(
            store.get_by_id("active").unwrap().unwrap().status,
            TaskStatus::Completed
        );
        assert_eq!(
            store.get_by_id("next").unwrap().unwrap().status,
            TaskStatus::Pending
        );
    }

    #[test]
    fn tick_executes_pending_tasks() {
        let store = Arc::new(MockTaskStore::default());
        let scanner = Arc::new(MockScanner::new(store.clone()));
        let executor = Arc::new(MockExecutor::new());

        // 预装一个 pending 任务（shard=0）
        store
            .save_task(make_task("t1", 0, TaskStatus::Pending))
            .unwrap();

        let coord = build_coordinator(store.clone(), scanner, executor, HashSet::from([0]));
        coord.tick();

        // 任务应标记为 Completed
        let t = store.get_by_id("t1").unwrap().unwrap();
        assert_eq!(t.status, TaskStatus::Completed);
        assert_eq!(coord.stats().tasks_executed.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn tick_leaves_task_pending_when_saving_running_fails_and_retries_next_tick() {
        let store = Arc::new(MockTaskStore::default());
        let scanner = Arc::new(MockScanner::new(store.clone()));
        let executor = Arc::new(MockExecutor::new());
        store
            .save_task(make_task("unavailable", 0, TaskStatus::Pending))
            .unwrap();
        store
            .save_task(make_task("ready", 0, TaskStatus::Pending))
            .unwrap();
        store
            .fail_start_once
            .lock()
            .unwrap()
            .insert("unavailable".into());
        let coord = build_coordinator(store.clone(), scanner, executor, HashSet::from([0]));

        coord.tick();
        assert_eq!(
            store.get_by_id("unavailable").unwrap().unwrap().status,
            TaskStatus::Pending
        );
        assert_eq!(
            store.get_by_id("ready").unwrap().unwrap().status,
            TaskStatus::Completed
        );
        assert_eq!(coord.stats().snapshot().tasks_executed, 1);

        coord.tick();
        assert_eq!(
            store.get_by_id("unavailable").unwrap().unwrap().status,
            TaskStatus::Completed
        );
        assert_eq!(coord.stats().snapshot().tasks_executed, 2);
    }

    #[test]
    fn two_coordinators_execute_the_same_pending_snapshot_once() {
        let store = Arc::new(MockTaskStore {
            pending_barrier: Some(Barrier::new(2)),
            ..Default::default()
        });
        let scanner = Arc::new(MockScanner::new(store.clone()));
        let executor = Arc::new(MockExecutor::new());
        store
            .save_task(make_task("shared", 0, TaskStatus::Pending))
            .unwrap();
        let first = build_coordinator(
            store.clone(),
            scanner.clone(),
            executor.clone(),
            HashSet::from([0]),
        );
        let second = build_coordinator(store.clone(), scanner, executor, HashSet::from([0]));

        std::thread::scope(|threads| {
            threads.spawn(|| first.tick());
            threads.spawn(|| second.tick());
        });

        let executed =
            first.stats().snapshot().tasks_executed + second.stats().snapshot().tasks_executed;
        assert_eq!(executed, 1);
        assert_eq!(
            store.get_by_id("shared").unwrap().unwrap().status,
            TaskStatus::Completed
        );
    }

    #[test]
    fn tick_ignores_unowned_shards() {
        let store = Arc::new(MockTaskStore::default());
        let scanner = Arc::new(MockScanner::new(store.clone()));
        let executor = Arc::new(MockExecutor::new());

        // 任务在 shard=1，但协调器只拥有 shard=0
        store
            .save_task(make_task("t2", 1, TaskStatus::Pending))
            .unwrap();

        let coord = build_coordinator(store.clone(), scanner, executor, HashSet::from([0]));
        coord.tick();

        // 任务仍为 Pending
        let t = store.get_by_id("t2").unwrap().unwrap();
        assert_eq!(t.status, TaskStatus::Pending);
        assert_eq!(coord.stats().tasks_executed.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn tick_handles_execution_failure() {
        let store = Arc::new(MockTaskStore::default());
        let scanner = Arc::new(MockScanner::new(store.clone()));
        let executor = Arc::new(MockExecutor::new());

        let mut last_attempt = make_task("t3", 0, TaskStatus::Pending);
        last_attempt.retry_count = 3;
        store.save_task(last_attempt).unwrap();
        executor.set_fail("t3");

        let coord = build_coordinator(store.clone(), scanner, executor, HashSet::from([0]));
        coord.tick();

        let t = store.get_by_id("t3").unwrap().unwrap();
        assert_eq!(t.status, TaskStatus::Failed);
        assert!(t.error_message.is_some());
        assert_eq!(coord.stats().tasks_failed.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn tick_retries_failed_tasks() {
        let store = Arc::new(MockTaskStore::default());
        let scanner = Arc::new(MockScanner::new(store.clone()));
        let executor = Arc::new(MockExecutor::new());

        let mut failed_task = make_task("t4", 0, TaskStatus::Failed);
        failed_task.retry_count = 1; // < max_retries(3)
        store.save_task(failed_task).unwrap();

        let coord = build_coordinator(store.clone(), scanner, executor, HashSet::from([0]));
        // run_failed_retry 会将 retry_count < max 的 Failed 任务重设为 Pending
        coord.tick();

        // 检查 store 中是否存在 retry_count=2 的 Pending 任务
        let tasks = store.tasks.lock().unwrap();
        let retried = tasks
            .iter()
            .find(|t| t.id == "t4" && t.status == TaskStatus::Pending);
        assert!(retried.is_some());
        assert_eq!(retried.unwrap().retry_count, 2);
        assert_eq!(coord.stats().tasks_retried.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn memory_failed_attempt_requeues_once_and_respects_the_retry_limit() {
        let store = Arc::new(MemoryCleanupTaskStore::default());
        let scanner = Arc::new(MockScanner::new(store.clone()));
        let executor = Arc::new(MockExecutor::new());
        executor.set_fail("failing");
        store
            .save_task(make_task("failing", 0, TaskStatus::Pending))
            .unwrap();
        let coordinator = CleanupCoordinator::new(
            CleanupCoordinatorConfig {
                max_retries: 1,
                ..Default::default()
            },
            store.clone(),
            scanner,
            executor,
            HashSet::from([0]),
        );

        coordinator.tick();
        let retry = store.get_by_id("failing").unwrap().unwrap();
        assert_eq!(retry.status, TaskStatus::Pending);
        assert_eq!(retry.retry_count, 1);
        assert_eq!(retry.started_at, None);
        assert_eq!(retry.completed_at, None);
        assert_eq!(retry.error_message, None);

        coordinator.tick();
        coordinator.tick();
        let exhausted = store.get_by_id("failing").unwrap().unwrap();
        assert_eq!(exhausted.status, TaskStatus::Failed);
        assert_eq!(exhausted.retry_count, 1);
        assert_eq!(coordinator.stats().snapshot().tasks_failed, 2);
        assert_eq!(coordinator.stats().snapshot().tasks_retried, 1);
    }

    #[test]
    fn tick_does_not_retry_exhausted_tasks() {
        let store = Arc::new(MockTaskStore::default());
        let scanner = Arc::new(MockScanner::new(store.clone()));
        let executor = Arc::new(MockExecutor::new());

        let mut exhausted = make_task("t5", 0, TaskStatus::Failed);
        exhausted.retry_count = 3; // == max_retries
        store.save_task(exhausted).unwrap();

        let coord = build_coordinator(store.clone(), scanner, executor, HashSet::from([0]));
        coord.tick();

        // 不应重试
        assert_eq!(coord.stats().tasks_retried.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn scanner_produces_tasks_and_tick_executes_them() {
        let store = Arc::new(MockTaskStore::default());
        let scanner = Arc::new(MockScanner::new(store.clone()));
        let executor = Arc::new(MockExecutor::new());

        // Scanner 产生的任务
        scanner.add_pending(make_task("ts1", 0, TaskStatus::Pending));

        let coord = build_coordinator(store.clone(), scanner, executor, HashSet::from([0]));
        coord.tick();

        // 应该被 scan 写入 store → pending 拉取 → 执行 → completed
        let t = store.get_by_id("ts1").unwrap().unwrap();
        assert_eq!(t.status, TaskStatus::Completed);
    }

    #[test]
    fn update_owned_shards_takes_effect() {
        let store = Arc::new(MockTaskStore::default());
        let scanner = Arc::new(MockScanner::new(store.clone()));
        let executor = Arc::new(MockExecutor::new());

        store
            .save_task(make_task("t6", 2, TaskStatus::Pending))
            .unwrap();

        let coord = build_coordinator(store.clone(), scanner, executor, HashSet::from([0]));

        // 初始不拥有 shard_id=2 → 不处理
        coord.tick();
        assert_eq!(coord.stats().tasks_executed.load(Ordering::Relaxed), 0);

        // 动态添加 shard=2
        coord.update_owned_shards(HashSet::from([0, 2]));
        coord.tick();

        let t = store.get_by_id("t6").unwrap().unwrap();
        assert_eq!(t.status, TaskStatus::Completed);
        assert_eq!(coord.stats().tasks_executed.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn purge_removes_old_completed_tasks() {
        let store = Arc::new(MockTaskStore::default());
        let scanner = Arc::new(MockScanner::new(store.clone()));
        let executor = Arc::new(MockExecutor::new());

        let mut completed = make_task("c1", 0, TaskStatus::Completed);
        completed.completed_at = Some(1); // very old
        store.save_task(completed).unwrap();

        let coord = build_coordinator(store.clone(), scanner, executor, HashSet::from([0]));
        coord.tick();

        // 过期的已完成任务应被清理
        assert!(store.get_by_id("c1").unwrap().is_none());
        assert!(coord.stats().tasks_purged.load(Ordering::Relaxed) >= 1);
    }

    #[test]
    fn stats_snapshot_reflects_activity() {
        let store = Arc::new(MockTaskStore::default());
        let scanner = Arc::new(MockScanner::new(store.clone()));
        let executor = Arc::new(MockExecutor::new());

        let coord = build_coordinator(store, scanner, executor, HashSet::from([0]));

        let snap1 = coord.stats().snapshot();
        assert_eq!(snap1.ticks, 0);

        coord.tick();
        let snap2 = coord.stats().snapshot();
        assert_eq!(snap2.ticks, 1);

        coord.tick();
        coord.tick();
        let snap3 = coord.stats().snapshot();
        assert_eq!(snap3.ticks, 3);
    }
}
