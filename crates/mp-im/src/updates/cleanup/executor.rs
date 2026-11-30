//! Cleanup 执行器实现（P6-2 / P6-3）。

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::updates::traits::cleanup::CleanupExecutor;
use crate::updates::traits::event_dedup::EventDedupStore;
use crate::updates::types::{
    CleanupTask, CleanupTaskType, UpdatePartitionKey, UpdatesStorageError,
};

/// Retention 清理目标后端。
pub trait RetentionCleanupTarget: Send + Sync {
    /// 删除 `pts <= max_pts` 的记录，返回删除条数。
    fn delete_pts_up_to(&self, partition: UpdatePartitionKey, max_pts: i64) -> usize;

    /// 删除 `created_at < cutoff_unix_seconds` 的 PTS 记录，返回删除条数。
    fn delete_pts_created_before(
        &self,
        partition: UpdatePartitionKey,
        cutoff_unix_seconds: i64,
    ) -> usize;

    /// 删除 `qts <= max_qts` 的记录，返回删除条数。
    fn delete_qts_up_to(&self, partition: UpdatePartitionKey, max_qts: i64) -> usize;

    /// 更新 deleted_pts（单调递增语义由后端保证）。
    fn update_deleted_pts(&self, partition: UpdatePartitionKey, deleted_pts: i64);

    /// 更新 deleted_qts（单调递增语义由后端保证）。
    fn update_deleted_qts(&self, partition: UpdatePartitionKey, deleted_qts: i64);

    /// 删除分区 seq_queue（DeviceLogout 使用）。
    fn delete_seq_queue(&self, partition: UpdatePartitionKey);

    /// 删除 `delivery_seq < before_seq` 的 L1 队列记录，返回删除条数。
    fn delete_seq_before(&self, partition: UpdatePartitionKey, before_seq: i64) -> usize;

    /// 清空设备 push_progress（DeviceLogout 使用）。
    fn clear_push_progress(&self, partition: UpdatePartitionKey);

    /// 删除分区所有 PTS 消息（用户/频道删除级联）。
    fn delete_all_pts(&self, partition: UpdatePartitionKey) -> usize;

    /// 删除分区所有 QTS 消息（用户删除级联）。
    fn delete_all_qts(&self, partition: UpdatePartitionKey) -> usize;

    /// 删除分区所有频道消息（频道删除级联）。
    fn delete_all_channel_messages(&self, partition: UpdatePartitionKey) -> usize;

    /// 删除 `channel_pts < before_pts` 的频道消息，返回删除数量。
    fn delete_channel_before(&self, partition: UpdatePartitionKey, before_pts: i64) -> usize;
}

/// Retention 清理游标解析器。
pub trait RetentionCursorResolver: Send + Sync {
    /// 解析分区的 retention 删除边界。
    fn resolve_cutoff(&self, partition: UpdatePartitionKey) -> Option<(i64, i64)>;
}

/// Reports cleanup outcomes and lag to the host's metric registry.
pub trait CleanupMetrics: Send + Sync {
    /// Records a successful cleanup.
    fn record_updates_cleanup_executed(&self);

    /// Records a failed cleanup.
    fn record_updates_cleanup_failed(&self);

    /// Records the age of a successful device queue cleanup.
    fn set_updates_l1_gc_lag_seconds(&self, seconds: u64);
}

/// Cleanup 执行器（Retention + QtsConfirmed）。
pub struct RetentionCleanupExecutor {
    target: Arc<dyn RetentionCleanupTarget>,
    resolver: Arc<dyn RetentionCursorResolver>,
    system_metrics: Option<Arc<dyn CleanupMetrics>>,
    event_dedup_store: Option<Arc<dyn EventDedupStore>>,
}

impl RetentionCleanupExecutor {
    pub fn new(
        target: Arc<dyn RetentionCleanupTarget>,
        resolver: Arc<dyn RetentionCursorResolver>,
    ) -> Self {
        Self {
            target,
            resolver,
            system_metrics: None,
            event_dedup_store: None,
        }
    }

    pub fn new_with_metrics(
        target: Arc<dyn RetentionCleanupTarget>,
        resolver: Arc<dyn RetentionCursorResolver>,
        system_metrics: Arc<dyn CleanupMetrics>,
    ) -> Self {
        Self {
            target,
            resolver,
            system_metrics: Some(system_metrics),
            event_dedup_store: None,
        }
    }

    pub fn new_with_event_dedup_store(
        target: Arc<dyn RetentionCleanupTarget>,
        resolver: Arc<dyn RetentionCursorResolver>,
        event_dedup_store: Arc<dyn EventDedupStore>,
    ) -> Self {
        Self {
            target,
            resolver,
            system_metrics: None,
            event_dedup_store: Some(event_dedup_store),
        }
    }

    /// 执行 retention 任务并返回删除统计。
    pub fn execute_retention_task(
        &self,
        task: &CleanupTask,
    ) -> Result<(usize, usize), UpdatesStorageError> {
        if !matches!(
            task.task_type,
            CleanupTaskType::PtsTimeCleanup | CleanupTaskType::PtsCountCleanup
        ) {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "unsupported cleanup task type: {:?}",
                task.task_type
            )));
        }

        let Some((max_pts, max_qts)) = self.resolver.resolve_cutoff(task.partition) else {
            return Ok((0, 0));
        };

        let deleted_pts = self.target.delete_pts_up_to(task.partition, max_pts);
        let deleted_qts = self.target.delete_qts_up_to(task.partition, max_qts);
        self.target.update_deleted_pts(task.partition, max_pts);
        self.target.update_deleted_qts(task.partition, max_qts);
        Ok((deleted_pts, deleted_qts))
    }

    /// 执行 qts-confirmed 任务并返回删除条数。
    pub fn execute_qts_confirmed_task(
        &self,
        task: &CleanupTask,
    ) -> Result<usize, UpdatesStorageError> {
        if task.task_type != CleanupTaskType::QtsConfirmedCleanup {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "unsupported cleanup task type: {:?}",
                task.task_type
            )));
        }
        // Parse confirmed_qts from parameters JSON: {"confirmed_qts": 88}
        let confirmed_qts: i64 = serde_json::from_str::<serde_json::Value>(&task.parameters)
            .ok()
            .and_then(|v| v.get("confirmed_qts")?.as_i64())
            .ok_or_else(|| {
                UpdatesStorageError::QueryFailed(
                    "qts-confirmed cleanup task missing confirmed_qts in parameters".to_string(),
                )
            })?;
        let deleted_qts = self.target.delete_qts_up_to(task.partition, confirmed_qts);
        self.target
            .update_deleted_qts(task.partition, confirmed_qts);
        Ok(deleted_qts)
    }

    /// 执行 device-logout 任务。
    pub fn execute_device_logout_task(
        &self,
        task: &CleanupTask,
    ) -> Result<(), UpdatesStorageError> {
        if task.task_type != CleanupTaskType::QtsDeviceLogout {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "unsupported cleanup task type: {:?}",
                task.task_type
            )));
        }
        self.target.delete_seq_queue(task.partition);
        self.target.clear_push_progress(task.partition);
        Ok(())
    }

    /// 执行用户删除级联任务（GDPR）。
    ///
    /// 清除该用户分区下所有 PTS、QTS 消息，以及 seq_queue 和 push_progress。
    pub fn execute_user_deleted_task(
        &self,
        task: &CleanupTask,
    ) -> Result<(usize, usize), UpdatesStorageError> {
        if task.task_type != CleanupTaskType::UserDeletedCleanup {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "unsupported cleanup task type: {:?}",
                task.task_type
            )));
        }
        let deleted_pts = self.target.delete_all_pts(task.partition);
        let deleted_qts = self.target.delete_all_qts(task.partition);
        self.target.delete_seq_queue(task.partition);
        self.target.clear_push_progress(task.partition);
        Ok((deleted_pts, deleted_qts))
    }

    /// 执行频道删除级联任务。
    ///
    /// 清除该频道分区下所有频道消息。
    pub fn execute_channel_deleted_task(
        &self,
        task: &CleanupTask,
    ) -> Result<usize, UpdatesStorageError> {
        if task.task_type != CleanupTaskType::ChannelDeletedCleanup {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "unsupported cleanup task type: {:?}",
                task.task_type
            )));
        }
        let deleted = self.target.delete_all_channel_messages(task.partition);
        Ok(deleted)
    }

    /// 执行 L1 seq 溢出任务并返回删除条数。
    pub fn execute_seq_overflow_task(
        &self,
        task: &CleanupTask,
    ) -> Result<usize, UpdatesStorageError> {
        if task.task_type != CleanupTaskType::SeqOverflowCleanup {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "unsupported cleanup task type: {:?}",
                task.task_type
            )));
        }
        let before_seq = required_i64_parameter(task, "before_seq")?;
        if before_seq <= 0 {
            return Ok(0);
        }
        Ok(self.target.delete_seq_before(task.partition, before_seq))
    }

    /// 执行 L2 数量/时间保留任务并返回删除统计。
    pub fn execute_l2_retention_task(
        &self,
        task: &CleanupTask,
    ) -> Result<(usize, usize), UpdatesStorageError> {
        if !matches!(
            task.task_type,
            CleanupTaskType::PtsTimeCleanup | CleanupTaskType::PtsCountCleanup
        ) {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "unsupported cleanup task type: {:?}",
                task.task_type
            )));
        }
        if task.task_type == CleanupTaskType::PtsTimeCleanup {
            let cutoff_unix_seconds = required_i64_parameter(task, "cutoff_unix_seconds")?;
            if cutoff_unix_seconds <= 0 {
                return Ok((0, 0));
            }
            let deleted_pts = self
                .target
                .delete_pts_created_before(task.partition, cutoff_unix_seconds);
            return Ok((deleted_pts, 0));
        }

        let max_pts = optional_i64_parameter(task, "max_pts")?;
        let max_qts = optional_i64_parameter(task, "max_qts")?;
        let deleted_pts = if let Some(max_pts) = max_pts {
            let deleted = self.target.delete_pts_up_to(task.partition, max_pts);
            self.target.update_deleted_pts(task.partition, max_pts);
            deleted
        } else {
            0
        };
        let deleted_qts = if let Some(max_qts) = max_qts {
            let deleted = self.target.delete_qts_up_to(task.partition, max_qts);
            self.target.update_deleted_qts(task.partition, max_qts);
            deleted
        } else {
            0
        };
        Ok((deleted_pts, deleted_qts))
    }

    /// 执行 L3 channel active/inactive 保留任务并返回删除条数。
    pub fn execute_channel_retention_task(
        &self,
        task: &CleanupTask,
    ) -> Result<usize, UpdatesStorageError> {
        if !matches!(
            task.task_type,
            CleanupTaskType::ChannelActiveCleanup | CleanupTaskType::ChannelInactiveCleanup
        ) {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "unsupported cleanup task type: {:?}",
                task.task_type
            )));
        }
        let before_pts = required_i64_parameter(task, "before_pts")?;
        if before_pts <= 0 {
            return Ok(0);
        }
        Ok(self
            .target
            .delete_channel_before(task.partition, before_pts))
    }

    /// 执行事件幂等记录过期清理任务。
    pub fn execute_event_dedup_expired_task(
        &self,
        task: &CleanupTask,
    ) -> Result<u64, UpdatesStorageError> {
        if task.task_type != CleanupTaskType::EventDedupExpiredCleanup {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "unsupported cleanup task type: {:?}",
                task.task_type
            )));
        }

        let now_unix_seconds = parse_now_unix_seconds(task)?;
        let Some(event_dedup_store) = &self.event_dedup_store else {
            return Err(UpdatesStorageError::Unavailable(
                "event dedup store is not configured for cleanup executor".to_string(),
            ));
        };
        event_dedup_store.delete_expired_events(now_unix_seconds)
    }

    fn record_cleanup_execution_metrics(&self, result: &Result<(), UpdatesStorageError>) {
        let Some(system_metrics) = &self.system_metrics else {
            return;
        };
        if result.is_ok() {
            system_metrics.record_updates_cleanup_executed();
        } else {
            system_metrics.record_updates_cleanup_failed();
        }
    }

    fn record_l1_gc_lag_metrics(
        &self,
        task: &CleanupTask,
        result: &Result<(), UpdatesStorageError>,
    ) {
        if result.is_err()
            || !matches!(
                task.task_type,
                CleanupTaskType::QtsDeviceLogout | CleanupTaskType::UserDeletedCleanup
            )
        {
            return;
        }

        let Some(system_metrics) = &self.system_metrics else {
            return;
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(task.created_at);
        let lag = now.saturating_sub(task.created_at).max(0) as u64;
        system_metrics.set_updates_l1_gc_lag_seconds(lag);
    }
}

impl CleanupExecutor for RetentionCleanupExecutor {
    fn execute(&self, task: &CleanupTask) -> Result<(), UpdatesStorageError> {
        let result = match task.task_type {
            CleanupTaskType::PtsTimeCleanup | CleanupTaskType::PtsCountCleanup => {
                self.execute_l2_retention_task(task).map(|_| ())
            }
            CleanupTaskType::QtsConfirmedCleanup => {
                self.execute_qts_confirmed_task(task).map(|_| ())
            }
            CleanupTaskType::QtsDeviceLogout => self.execute_device_logout_task(task),
            CleanupTaskType::UserDeletedCleanup => self.execute_user_deleted_task(task).map(|_| ()),
            CleanupTaskType::ChannelDeletedCleanup => {
                self.execute_channel_deleted_task(task).map(|_| ())
            }
            CleanupTaskType::SeqOverflowCleanup => self.execute_seq_overflow_task(task).map(|_| ()),
            CleanupTaskType::ChannelActiveCleanup | CleanupTaskType::ChannelInactiveCleanup => {
                self.execute_channel_retention_task(task).map(|_| ())
            }
            CleanupTaskType::EventDedupExpiredCleanup => {
                self.execute_event_dedup_expired_task(task).map(|_| ())
            }
        };
        self.record_cleanup_execution_metrics(&result);
        self.record_l1_gc_lag_metrics(task, &result);
        result
    }
}

fn optional_i64_parameter(
    task: &CleanupTask,
    key: &str,
) -> Result<Option<i64>, UpdatesStorageError> {
    if task.parameters.trim().is_empty() {
        return Ok(None);
    }
    let value = serde_json::from_str::<serde_json::Value>(&task.parameters).map_err(|err| {
        UpdatesStorageError::QueryFailed(format!(
            "cleanup task parameters must be valid JSON: {err}"
        ))
    })?;
    Ok(value.get(key).and_then(|value| value.as_i64()))
}

fn required_i64_parameter(task: &CleanupTask, key: &str) -> Result<i64, UpdatesStorageError> {
    optional_i64_parameter(task, key)?.ok_or_else(|| {
        UpdatesStorageError::QueryFailed(format!(
            "cleanup task missing required i64 parameter: {key}"
        ))
    })
}

fn parse_now_unix_seconds(task: &CleanupTask) -> Result<i64, UpdatesStorageError> {
    if task.parameters.trim().is_empty() {
        return SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .map_err(|err| {
                UpdatesStorageError::QueryFailed(format!("system clock before unix epoch: {err}"))
            });
    }

    serde_json::from_str::<serde_json::Value>(&task.parameters)
        .ok()
        .and_then(|value| value.get("now_unix_seconds")?.as_i64())
        .ok_or_else(|| {
            UpdatesStorageError::QueryFailed(
                "event-dedup cleanup task missing now_unix_seconds in parameters".to_string(),
            )
        })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;

    use super::*;
    use crate::updates::backends::memory::MemoryEventDedupStore;
    use crate::updates::traits::event_dedup::EventDedupStore;
    use crate::updates::types::{TaskStatus, UpdatePartitionKey};

    #[derive(Default)]
    struct RecordingCleanupMetrics {
        updates: CleanupMetricValues,
    }

    #[derive(Default)]
    struct CleanupMetricValues {
        cleanup_executed_total: AtomicU64,
        cleanup_failed_total: AtomicU64,
        l1_gc_lag_seconds: AtomicU64,
    }

    impl CleanupMetrics for RecordingCleanupMetrics {
        fn record_updates_cleanup_executed(&self) {
            self.updates
                .cleanup_executed_total
                .fetch_add(1, Ordering::Relaxed);
        }

        fn record_updates_cleanup_failed(&self) {
            self.updates
                .cleanup_failed_total
                .fetch_add(1, Ordering::Relaxed);
        }

        fn set_updates_l1_gc_lag_seconds(&self, seconds: u64) {
            self.updates
                .l1_gc_lag_seconds
                .store(seconds, Ordering::Relaxed);
        }
    }

    #[derive(Default)]
    struct MockTarget {
        pts_deletes: Mutex<Vec<(UpdatePartitionKey, i64)>>,
        pts_time_deletes: Mutex<Vec<(UpdatePartitionKey, i64)>>,
        qts_deletes: Mutex<Vec<(UpdatePartitionKey, i64)>>,
        pts_marks: Mutex<Vec<(UpdatePartitionKey, i64)>>,
        qts_marks: Mutex<Vec<(UpdatePartitionKey, i64)>>,
        seq_queue_deletes: Mutex<Vec<UpdatePartitionKey>>,
        seq_deletes_before: Mutex<Vec<(UpdatePartitionKey, i64)>>,
        push_progress_clears: Mutex<Vec<UpdatePartitionKey>>,
        channel_deletes_before: Mutex<Vec<(UpdatePartitionKey, i64)>>,
    }

    #[derive(Default)]
    struct StatefulIdempotentTarget {
        pts_rows: Mutex<HashMap<UpdatePartitionKey, Vec<i64>>>,
        qts_rows: Mutex<HashMap<UpdatePartitionKey, Vec<i64>>>,
        deleted_pts: Mutex<HashMap<UpdatePartitionKey, i64>>,
        deleted_qts: Mutex<HashMap<UpdatePartitionKey, i64>>,
        seq_queue_exists: Mutex<HashMap<UpdatePartitionKey, bool>>,
        seq_rows: Mutex<HashMap<UpdatePartitionKey, Vec<i64>>>,
        push_progress_exists: Mutex<HashMap<UpdatePartitionKey, bool>>,
        channel_rows: Mutex<HashMap<UpdatePartitionKey, Vec<i64>>>,
        pts_created_at_rows: Mutex<HashMap<UpdatePartitionKey, Vec<(i64, i64)>>>,
    }

    impl StatefulIdempotentTarget {
        fn seed_partition(
            &self,
            partition: UpdatePartitionKey,
            pts_rows: Vec<i64>,
            qts_rows: Vec<i64>,
            has_seq_queue: bool,
            has_push_progress: bool,
        ) {
            self.pts_rows
                .lock()
                .expect("pts_rows lock poisoned")
                .insert(partition, pts_rows);
            self.qts_rows
                .lock()
                .expect("qts_rows lock poisoned")
                .insert(partition, qts_rows);
            self.seq_queue_exists
                .lock()
                .expect("seq_queue_exists lock poisoned")
                .insert(partition, has_seq_queue);
            if has_seq_queue {
                self.seq_rows
                    .lock()
                    .expect("seq_rows lock poisoned")
                    .entry(partition)
                    .or_insert_with(|| vec![1, 2, 3]);
            }
            self.push_progress_exists
                .lock()
                .expect("push_progress_exists lock poisoned")
                .insert(partition, has_push_progress);
        }

        fn seed_seq_rows(&self, partition: UpdatePartitionKey, rows: Vec<i64>) {
            self.seq_rows
                .lock()
                .expect("seq_rows lock poisoned")
                .insert(partition, rows);
        }

        fn seed_channel_rows(&self, partition: UpdatePartitionKey, rows: Vec<i64>) {
            self.channel_rows
                .lock()
                .expect("channel_rows lock poisoned")
                .insert(partition, rows);
        }

        fn seed_pts_created_at_rows(&self, partition: UpdatePartitionKey, rows: Vec<(i64, i64)>) {
            self.pts_created_at_rows
                .lock()
                .expect("pts_created_at_rows lock poisoned")
                .insert(partition, rows);
        }

        fn seq_rows(&self, partition: UpdatePartitionKey) -> Vec<i64> {
            self.seq_rows
                .lock()
                .expect("seq_rows lock poisoned")
                .get(&partition)
                .cloned()
                .unwrap_or_default()
        }

        fn channel_rows(&self, partition: UpdatePartitionKey) -> Vec<i64> {
            self.channel_rows
                .lock()
                .expect("channel_rows lock poisoned")
                .get(&partition)
                .cloned()
                .unwrap_or_default()
        }

        fn pts_created_at_rows(&self, partition: UpdatePartitionKey) -> Vec<(i64, i64)> {
            self.pts_created_at_rows
                .lock()
                .expect("pts_created_at_rows lock poisoned")
                .get(&partition)
                .cloned()
                .unwrap_or_default()
        }

        fn snapshot(
            &self,
            partition: UpdatePartitionKey,
        ) -> (Vec<i64>, Vec<i64>, i64, i64, bool, bool) {
            let pts = self
                .pts_rows
                .lock()
                .expect("pts_rows lock poisoned")
                .get(&partition)
                .cloned()
                .unwrap_or_default();
            let qts = self
                .qts_rows
                .lock()
                .expect("qts_rows lock poisoned")
                .get(&partition)
                .cloned()
                .unwrap_or_default();
            let deleted_pts = *self
                .deleted_pts
                .lock()
                .expect("deleted_pts lock poisoned")
                .get(&partition)
                .unwrap_or(&0);
            let deleted_qts = *self
                .deleted_qts
                .lock()
                .expect("deleted_qts lock poisoned")
                .get(&partition)
                .unwrap_or(&0);
            let seq_exists = *self
                .seq_queue_exists
                .lock()
                .expect("seq_queue_exists lock poisoned")
                .get(&partition)
                .unwrap_or(&false);
            let push_exists = *self
                .push_progress_exists
                .lock()
                .expect("push_progress_exists lock poisoned")
                .get(&partition)
                .unwrap_or(&false);
            (pts, qts, deleted_pts, deleted_qts, seq_exists, push_exists)
        }
    }

    impl RetentionCleanupTarget for StatefulIdempotentTarget {
        fn delete_pts_up_to(&self, partition: UpdatePartitionKey, max_pts: i64) -> usize {
            let mut guard = self.pts_rows.lock().expect("pts_rows lock poisoned");
            let rows = guard.entry(partition).or_default();
            let before = rows.len();
            rows.retain(|pts| *pts > max_pts);
            before.saturating_sub(rows.len())
        }

        fn delete_pts_created_before(
            &self,
            partition: UpdatePartitionKey,
            cutoff_unix_seconds: i64,
        ) -> usize {
            let mut guard = self
                .pts_created_at_rows
                .lock()
                .expect("pts_created_at_rows lock poisoned");
            let rows = guard.entry(partition).or_default();
            let before = rows.len();
            rows.retain(|(_, created_at)| *created_at >= cutoff_unix_seconds);
            before.saturating_sub(rows.len())
        }

        fn delete_qts_up_to(&self, partition: UpdatePartitionKey, max_qts: i64) -> usize {
            let mut guard = self.qts_rows.lock().expect("qts_rows lock poisoned");
            let rows = guard.entry(partition).or_default();
            let before = rows.len();
            rows.retain(|qts| *qts > max_qts);
            before.saturating_sub(rows.len())
        }

        fn update_deleted_pts(&self, partition: UpdatePartitionKey, deleted_pts: i64) {
            let mut guard = self.deleted_pts.lock().expect("deleted_pts lock poisoned");
            let current = guard.entry(partition).or_insert(0);
            *current = (*current).max(deleted_pts);
        }

        fn update_deleted_qts(&self, partition: UpdatePartitionKey, deleted_qts: i64) {
            let mut guard = self.deleted_qts.lock().expect("deleted_qts lock poisoned");
            let current = guard.entry(partition).or_insert(0);
            *current = (*current).max(deleted_qts);
        }

        fn delete_seq_queue(&self, partition: UpdatePartitionKey) {
            self.seq_queue_exists
                .lock()
                .expect("seq_queue_exists lock poisoned")
                .insert(partition, false);
            self.seq_rows
                .lock()
                .expect("seq_rows lock poisoned")
                .remove(&partition);
        }

        fn delete_seq_before(&self, partition: UpdatePartitionKey, before_seq: i64) -> usize {
            let mut guard = self.seq_rows.lock().expect("seq_rows lock poisoned");
            let rows = guard.entry(partition).or_default();
            let before = rows.len();
            rows.retain(|seq| *seq >= before_seq);
            before.saturating_sub(rows.len())
        }

        fn clear_push_progress(&self, partition: UpdatePartitionKey) {
            self.push_progress_exists
                .lock()
                .expect("push_progress_exists lock poisoned")
                .insert(partition, false);
        }

        fn delete_all_pts(&self, partition: UpdatePartitionKey) -> usize {
            let mut guard = self.pts_rows.lock().expect("pts_rows lock poisoned");
            let rows = guard.entry(partition).or_default();
            let count = rows.len();
            rows.clear();
            count
        }

        fn delete_all_qts(&self, partition: UpdatePartitionKey) -> usize {
            let mut guard = self.qts_rows.lock().expect("qts_rows lock poisoned");
            let rows = guard.entry(partition).or_default();
            let count = rows.len();
            rows.clear();
            count
        }

        fn delete_all_channel_messages(&self, partition: UpdatePartitionKey) -> usize {
            let mut guard = self
                .channel_rows
                .lock()
                .expect("channel_rows lock poisoned");
            let rows = guard.entry(partition).or_default();
            let count = rows.len();
            rows.clear();
            count
        }

        fn delete_channel_before(&self, partition: UpdatePartitionKey, before_pts: i64) -> usize {
            let mut guard = self
                .channel_rows
                .lock()
                .expect("channel_rows lock poisoned");
            let rows = guard.entry(partition).or_default();
            let before = rows.len();
            rows.retain(|pts| *pts >= before_pts);
            before.saturating_sub(rows.len())
        }
    }

    impl RetentionCleanupTarget for MockTarget {
        fn delete_pts_up_to(&self, partition: UpdatePartitionKey, max_pts: i64) -> usize {
            self.pts_deletes
                .lock()
                .expect("pts_deletes lock poisoned")
                .push((partition, max_pts));
            3
        }

        fn delete_pts_created_before(
            &self,
            partition: UpdatePartitionKey,
            cutoff_unix_seconds: i64,
        ) -> usize {
            self.pts_time_deletes
                .lock()
                .expect("pts_time_deletes lock poisoned")
                .push((partition, cutoff_unix_seconds));
            4
        }

        fn delete_qts_up_to(&self, partition: UpdatePartitionKey, max_qts: i64) -> usize {
            self.qts_deletes
                .lock()
                .expect("qts_deletes lock poisoned")
                .push((partition, max_qts));
            2
        }

        fn update_deleted_pts(&self, partition: UpdatePartitionKey, deleted_pts: i64) {
            self.pts_marks
                .lock()
                .expect("pts_marks lock poisoned")
                .push((partition, deleted_pts));
        }

        fn update_deleted_qts(&self, partition: UpdatePartitionKey, deleted_qts: i64) {
            self.qts_marks
                .lock()
                .expect("qts_marks lock poisoned")
                .push((partition, deleted_qts));
        }

        fn delete_seq_queue(&self, partition: UpdatePartitionKey) {
            self.seq_queue_deletes
                .lock()
                .expect("seq_queue_deletes lock poisoned")
                .push(partition);
        }

        fn delete_seq_before(&self, partition: UpdatePartitionKey, before_seq: i64) -> usize {
            self.seq_deletes_before
                .lock()
                .expect("seq_deletes_before lock poisoned")
                .push((partition, before_seq));
            4
        }

        fn clear_push_progress(&self, partition: UpdatePartitionKey) {
            self.push_progress_clears
                .lock()
                .expect("push_progress_clears lock poisoned")
                .push(partition);
        }

        fn delete_all_pts(&self, _partition: UpdatePartitionKey) -> usize {
            5
        }

        fn delete_all_qts(&self, _partition: UpdatePartitionKey) -> usize {
            4
        }

        fn delete_all_channel_messages(&self, _partition: UpdatePartitionKey) -> usize {
            7
        }

        fn delete_channel_before(&self, partition: UpdatePartitionKey, before_pts: i64) -> usize {
            self.channel_deletes_before
                .lock()
                .expect("channel_deletes_before lock poisoned")
                .push((partition, before_pts));
            6
        }
    }

    #[derive(Default)]
    struct MockResolver {
        cutoffs: Mutex<HashMap<UpdatePartitionKey, (i64, i64)>>,
    }

    impl MockResolver {
        fn insert(&self, key: UpdatePartitionKey, pts: i64, qts: i64) {
            self.cutoffs
                .lock()
                .expect("cutoffs lock poisoned")
                .insert(key, (pts, qts));
        }
    }

    impl RetentionCursorResolver for MockResolver {
        fn resolve_cutoff(&self, partition: UpdatePartitionKey) -> Option<(i64, i64)> {
            self.cutoffs
                .lock()
                .expect("cutoffs lock poisoned")
                .get(&partition)
                .copied()
        }
    }

    fn retention_task(partition: UpdatePartitionKey) -> CleanupTask {
        CleanupTask {
            id: "retention-task".to_string(),
            partition,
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

    fn count_retention_task(partition: UpdatePartitionKey) -> CleanupTask {
        test_task(
            "count-retention-task",
            partition,
            CleanupTaskType::PtsCountCleanup,
            r#"{"max_pts":100,"max_qts":70}"#,
        )
    }

    fn test_task(
        id: &str,
        partition: UpdatePartitionKey,
        task_type: CleanupTaskType,
        params: &str,
    ) -> CleanupTask {
        CleanupTask {
            id: id.to_string(),
            partition,
            task_type,
            status: TaskStatus::Pending,
            shard_id: 0,
            parameters: params.to_string(),
            retry_count: 0,
            created_at: 0,
            scheduled_at: 0,
            started_at: None,
            completed_at: None,
            error_message: None,
        }
    }

    #[test]
    fn retention_executor_deletes_records_and_updates_deleted_markers() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        resolver.insert(partition, 100, 70);
        let executor = RetentionCleanupExecutor::new(target.clone(), resolver);

        let (deleted_pts, deleted_qts) = executor
            .execute_retention_task(&retention_task(partition))
            .expect("retention execute should pass");
        assert_eq!((deleted_pts, deleted_qts), (3, 2));

        assert_eq!(
            target
                .pts_deletes
                .lock()
                .expect("pts_deletes lock poisoned")
                .as_slice(),
            &[(partition, 100)]
        );
        assert_eq!(
            target
                .qts_deletes
                .lock()
                .expect("qts_deletes lock poisoned")
                .as_slice(),
            &[(partition, 70)]
        );
        assert_eq!(
            target
                .pts_marks
                .lock()
                .expect("pts_marks lock poisoned")
                .as_slice(),
            &[(partition, 100)]
        );
        assert_eq!(
            target
                .qts_marks
                .lock()
                .expect("qts_marks lock poisoned")
                .as_slice(),
            &[(partition, 70)]
        );
    }

    #[test]
    fn retention_executor_returns_zero_when_no_cutoff_available() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 1,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target.clone(), resolver);

        let result = executor
            .execute_retention_task(&retention_task(partition))
            .expect("retention execute should pass");
        assert_eq!(result, (0, 0));
        assert!(target
            .pts_deletes
            .lock()
            .expect("pts_deletes lock poisoned")
            .is_empty());
    }

    #[test]
    fn retention_executor_rejects_non_retention_task() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target, resolver);

        let mut task = retention_task(partition);
        task.task_type = CleanupTaskType::QtsConfirmedCleanup;
        let result = executor.execute_retention_task(&task);
        assert!(result.is_err());
    }

    #[test]
    fn qts_confirmed_executor_deletes_qts_and_updates_deleted_qts() {
        let partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target.clone(), resolver);

        let task = test_task(
            "qts-confirmed-task",
            partition,
            CleanupTaskType::QtsConfirmedCleanup,
            r#"{"confirmed_qts":88}"#,
        );

        let deleted = executor
            .execute_qts_confirmed_task(&task)
            .expect("qts confirmed execute should pass");
        assert_eq!(deleted, 2);
        assert_eq!(
            target
                .qts_deletes
                .lock()
                .expect("qts_deletes lock poisoned")
                .as_slice(),
            &[(partition, 88)]
        );
        assert_eq!(
            target
                .qts_marks
                .lock()
                .expect("qts_marks lock poisoned")
                .as_slice(),
            &[(partition, 88)]
        );
    }

    #[test]
    fn qts_confirmed_cleanup_deletes_only_target_device_partition() {
        let target_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        let other_device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 4,
        };
        let user_partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target = Arc::new(StatefulIdempotentTarget::default());
        target.seed_partition(target_partition, vec![], vec![4, 5, 88, 89], false, false);
        target.seed_partition(other_device_partition, vec![], vec![4, 88], false, false);
        target.seed_partition(user_partition, vec![], vec![4, 88], false, false);

        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target.clone(), resolver);
        let task = test_task(
            "qts-confirmed-task",
            target_partition,
            CleanupTaskType::QtsConfirmedCleanup,
            r#"{"confirmed_qts":88}"#,
        );

        let deleted = executor
            .execute_qts_confirmed_task(&task)
            .expect("qts confirmed cleanup should pass");

        assert_eq!(deleted, 3);
        assert_eq!(
            target.snapshot(target_partition).1,
            vec![89],
            "target device should retain only qts greater than confirmed_qts"
        );
        assert_eq!(
            target.snapshot(target_partition).3,
            88,
            "target device deleted_qts should advance to confirmed_qts"
        );
        assert_eq!(
            target.snapshot(other_device_partition).1,
            vec![4, 88],
            "other device partition must not be cleaned"
        );
        assert_eq!(
            target.snapshot(user_partition).1,
            vec![4, 88],
            "legacy user partition must not be used for device qts cleanup"
        );
        assert_eq!(target.snapshot(other_device_partition).3, 0);
        assert_eq!(target.snapshot(user_partition).3, 0);
    }

    #[test]
    fn qts_confirmed_executor_requires_confirmed_qts() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target, resolver);
        let task = test_task(
            "qts-confirmed-task",
            partition,
            CleanupTaskType::QtsConfirmedCleanup,
            "",
        );

        let result = executor.execute_qts_confirmed_task(&task);
        assert!(result.is_err());
    }

    #[test]
    fn cleanup_executor_dispatches_retention_qts_confirmed_and_device_logout() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        resolver.insert(partition, 100, 70);
        let executor = RetentionCleanupExecutor::new(target.clone(), resolver);

        executor
            .execute(&count_retention_task(partition))
            .expect("retention dispatch should pass");
        executor
            .execute(&test_task(
                "qts-confirmed-task",
                partition,
                CleanupTaskType::QtsConfirmedCleanup,
                r#"{"confirmed_qts":55}"#,
            ))
            .expect("qts confirmed dispatch should pass");
        executor
            .execute(&test_task(
                "device-logout-task",
                partition,
                CleanupTaskType::QtsDeviceLogout,
                "",
            ))
            .expect("device logout dispatch should pass");
        let result = executor.execute(&count_retention_task(partition));
        assert!(result.is_ok());
        assert_eq!(
            target
                .seq_queue_deletes
                .lock()
                .expect("seq_queue_deletes lock poisoned")
                .as_slice(),
            &[partition]
        );
        assert_eq!(
            target
                .push_progress_clears
                .lock()
                .expect("push_progress_clears lock poisoned")
                .as_slice(),
            &[partition]
        );
    }

    #[test]
    fn cleanup_executor_rejects_unimplemented_task_types() {
        let partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target, resolver);

        for task_type in [
            CleanupTaskType::SeqOverflowCleanup,
            CleanupTaskType::ChannelActiveCleanup,
            CleanupTaskType::ChannelInactiveCleanup,
        ] {
            let result = executor.execute(&test_task("unsupported", partition, task_type, "{}"));
            assert!(
                result.is_err(),
                "{task_type:?} must not be silently accepted without an implementation"
            );
        }
    }

    #[test]
    fn l1_seq_queue_respects_max_seq_messages() {
        let partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        let target = Arc::new(StatefulIdempotentTarget::default());
        target.seed_seq_rows(partition, vec![1, 2, 3, 4, 5]);
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target.clone(), resolver);
        let task = test_task(
            "seq-overflow",
            partition,
            CleanupTaskType::SeqOverflowCleanup,
            r#"{"before_seq":3,"max_seq_messages":3}"#,
        );

        let deleted = executor
            .execute_seq_overflow_task(&task)
            .expect("seq overflow cleanup should pass");

        assert_eq!(deleted, 2);
        assert_eq!(target.seq_rows(partition), vec![3, 4, 5]);
    }

    #[test]
    fn l2_pts_retention_respects_days_and_message_limit() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target = Arc::new(StatefulIdempotentTarget::default());
        target.seed_partition(
            partition,
            vec![1, 2, 3, 4, 5],
            vec![1, 2, 3, 4],
            false,
            false,
        );
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target.clone(), resolver);
        let task = test_task(
            "l2-retention",
            partition,
            CleanupTaskType::PtsCountCleanup,
            r#"{"max_pts":3,"max_qts":2,"retention_days":30,"max_pts_messages_per_user":2,"max_qts_messages":2}"#,
        );

        let (deleted_pts, deleted_qts) = executor
            .execute_l2_retention_task(&task)
            .expect("l2 retention cleanup should pass");

        assert_eq!((deleted_pts, deleted_qts), (3, 2));
        let snapshot = target.snapshot(partition);
        assert_eq!(snapshot.0, vec![4, 5]);
        assert_eq!(snapshot.1, vec![3, 4]);
        assert_eq!(snapshot.2, 3);
        assert_eq!(snapshot.3, 2);
    }

    #[test]
    fn l2_pts_time_retention_respects_cutoff_without_pts_cursor() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target = Arc::new(StatefulIdempotentTarget::default());
        target.seed_pts_created_at_rows(partition, vec![(1, 99), (2, 100), (3, 101)]);
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target.clone(), resolver);
        let task = test_task(
            "l2-time-retention",
            partition,
            CleanupTaskType::PtsTimeCleanup,
            r#"{"cutoff_unix_seconds":100,"retention_days":1}"#,
        );

        let (deleted_pts, deleted_qts) = executor
            .execute_l2_retention_task(&task)
            .expect("l2 time retention cleanup should pass");

        assert_eq!((deleted_pts, deleted_qts), (1, 0));
        assert_eq!(
            target.pts_created_at_rows(partition),
            vec![(2, 100), (3, 101)]
        );
        assert_eq!(
            target.snapshot(partition).2,
            0,
            "time cleanup must not advance deleted_pts using a timestamp"
        );
    }

    #[test]
    fn l3_channel_retention_respects_active_inactive_limits() {
        let active = UpdatePartitionKey::Channel {
            app_id: 9,
            channel_id: 100,
        };
        let inactive = UpdatePartitionKey::Channel {
            app_id: 9,
            channel_id: 200,
        };
        let target = Arc::new(StatefulIdempotentTarget::default());
        target.seed_channel_rows(active, vec![1, 2, 3, 4, 5]);
        target.seed_channel_rows(inactive, vec![1, 2, 3, 4, 5]);
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target.clone(), resolver);

        let active_deleted = executor
            .execute_channel_retention_task(&test_task(
                "channel-active",
                active,
                CleanupTaskType::ChannelActiveCleanup,
                r#"{"before_pts":3,"active_channel_days":30,"active_channel_message_limit":3}"#,
            ))
            .expect("active channel retention should pass");
        let inactive_deleted = executor
            .execute_channel_retention_task(&test_task(
                "channel-inactive",
                inactive,
                CleanupTaskType::ChannelInactiveCleanup,
                r#"{"before_pts":5,"inactive_channel_days":7,"inactive_channel_message_limit":1}"#,
            ))
            .expect("inactive channel retention should pass");

        assert_eq!(active_deleted, 2);
        assert_eq!(inactive_deleted, 4);
        assert_eq!(target.channel_rows(active), vec![3, 4, 5]);
        assert_eq!(target.channel_rows(inactive), vec![5]);
    }

    #[test]
    fn device_logout_executor_rejects_non_device_logout_task() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target, resolver);

        let task = retention_task(partition);
        let result = executor.execute_device_logout_task(&task);
        assert!(result.is_err());
    }

    #[test]
    fn cleanup_tasks_are_idempotent_when_executed_repeatedly() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target = Arc::new(StatefulIdempotentTarget::default());
        target.seed_partition(partition, vec![1, 2, 3, 100], vec![4, 5, 8, 99], true, true);

        let resolver = Arc::new(MockResolver::default());
        resolver.insert(partition, 3, 8);
        let executor = RetentionCleanupExecutor::new(target.clone(), resolver);

        let retention = count_retention_task(partition);
        executor
            .execute(&retention)
            .expect("first retention execution should pass");
        let snapshot_after_first_retention = target.snapshot(partition);
        executor
            .execute(&retention)
            .expect("second retention execution should pass");
        let snapshot_after_second_retention = target.snapshot(partition);
        assert_eq!(
            snapshot_after_first_retention, snapshot_after_second_retention,
            "retention cleanup should be idempotent"
        );

        let qts_task = test_task(
            "qts-confirmed-task",
            partition,
            CleanupTaskType::QtsConfirmedCleanup,
            r#"{"confirmed_qts":8}"#,
        );
        executor
            .execute(&qts_task)
            .expect("first qts-confirmed execution should pass");
        let snapshot_after_first_qts = target.snapshot(partition);
        executor
            .execute(&qts_task)
            .expect("second qts-confirmed execution should pass");
        let snapshot_after_second_qts = target.snapshot(partition);
        assert_eq!(
            snapshot_after_first_qts, snapshot_after_second_qts,
            "qts-confirmed cleanup should be idempotent"
        );

        let logout_task = test_task(
            "device-logout-task",
            partition,
            CleanupTaskType::QtsDeviceLogout,
            "",
        );
        executor
            .execute(&logout_task)
            .expect("first device-logout execution should pass");
        let snapshot_after_first_logout = target.snapshot(partition);
        executor
            .execute(&logout_task)
            .expect("second device-logout execution should pass");
        let snapshot_after_second_logout = target.snapshot(partition);
        assert_eq!(
            snapshot_after_first_logout, snapshot_after_second_logout,
            "device-logout cleanup should be idempotent"
        );
    }

    #[test]
    fn cleanup_executor_records_cleanup_metrics_for_success_and_failure() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        resolver.insert(partition, 100, 70);
        let metrics = Arc::new(RecordingCleanupMetrics::default());
        let executor =
            RetentionCleanupExecutor::new_with_metrics(target, resolver, metrics.clone());

        executor
            .execute(&count_retention_task(partition))
            .expect("retention dispatch should pass");
        let failed = executor.execute(&test_task(
            "qts-confirmed-task",
            partition,
            CleanupTaskType::QtsConfirmedCleanup,
            "",
        ));
        assert!(failed.is_err());

        assert_eq!(
            metrics
                .updates
                .cleanup_executed_total
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics.updates.cleanup_failed_total.load(Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn cleanup_executor_records_l1_gc_lag_for_seq_queue_cleanup_tasks() {
        let partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        let metrics = Arc::new(RecordingCleanupMetrics::default());
        let executor =
            RetentionCleanupExecutor::new_with_metrics(target, resolver, metrics.clone());
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after unix epoch")
            .as_secs() as i64;
        let mut task = test_task(
            "device-logout-task",
            partition,
            CleanupTaskType::QtsDeviceLogout,
            "",
        );
        task.created_at = now - 17;

        executor
            .execute(&task)
            .expect("device logout cleanup should pass");

        assert!(
            metrics.updates.l1_gc_lag_seconds.load(Ordering::Relaxed) >= 17,
            "L1 GC lag should reflect cleanup task age"
        );
    }

    #[test]
    fn cleanup_executor_does_not_record_l1_gc_lag_for_failed_tasks() {
        let partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        let metrics = Arc::new(RecordingCleanupMetrics::default());
        metrics.set_updates_l1_gc_lag_seconds(5);
        let executor =
            RetentionCleanupExecutor::new_with_metrics(target, resolver, metrics.clone());
        let mut task = test_task(
            "bad-qts-confirmed-task",
            partition,
            CleanupTaskType::QtsConfirmedCleanup,
            "",
        );
        task.created_at = 1;

        let result = executor.execute(&task);

        assert!(result.is_err());
        assert_eq!(
            metrics.updates.l1_gc_lag_seconds.load(Ordering::Relaxed),
            5,
            "failed cleanup tasks must not overwrite the last successful L1 GC lag"
        );
    }

    #[test]
    fn user_deleted_cleanup_clears_all_user_data() {
        let partition = UpdatePartitionKey::User {
            app_id: 1,
            user_id: 100,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target.clone(), resolver);

        let task = test_task(
            "user-delete-task",
            partition,
            CleanupTaskType::UserDeletedCleanup,
            "",
        );
        let (pts_deleted, qts_deleted) = executor
            .execute_user_deleted_task(&task)
            .expect("user deleted execute should pass");
        assert_eq!(pts_deleted, 5);
        assert_eq!(qts_deleted, 4);
        assert_eq!(
            target.seq_queue_deletes.lock().expect("lock").as_slice(),
            &[partition]
        );
        assert_eq!(
            target.push_progress_clears.lock().expect("lock").as_slice(),
            &[partition]
        );
    }

    #[test]
    fn user_deleted_cleanup_rejects_wrong_task_type() {
        let partition = UpdatePartitionKey::User {
            app_id: 1,
            user_id: 100,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target, resolver);

        let task = test_task("wrong-type", partition, CleanupTaskType::PtsTimeCleanup, "");
        let result = executor.execute_user_deleted_task(&task);
        assert!(result.is_err());
    }

    #[test]
    fn channel_deleted_cleanup_removes_all_channel_messages() {
        let partition = UpdatePartitionKey::Channel {
            app_id: 1,
            channel_id: 200,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target, resolver);

        let task = test_task(
            "channel-delete-task",
            partition,
            CleanupTaskType::ChannelDeletedCleanup,
            "",
        );
        let deleted = executor
            .execute_channel_deleted_task(&task)
            .expect("channel deleted execute should pass");
        assert_eq!(deleted, 7);
    }

    #[test]
    fn channel_deleted_cleanup_rejects_wrong_task_type() {
        let partition = UpdatePartitionKey::Channel {
            app_id: 1,
            channel_id: 200,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target, resolver);

        let task = test_task(
            "wrong-type",
            partition,
            CleanupTaskType::QtsConfirmedCleanup,
            "",
        );
        let result = executor.execute_channel_deleted_task(&task);
        assert!(result.is_err());
    }

    #[test]
    fn cleanup_executor_dispatches_user_and_channel_delete() {
        let user_partition = UpdatePartitionKey::User {
            app_id: 1,
            user_id: 100,
        };
        let channel_partition = UpdatePartitionKey::Channel {
            app_id: 1,
            channel_id: 200,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target.clone(), resolver);

        executor
            .execute(&test_task(
                "u-del",
                user_partition,
                CleanupTaskType::UserDeletedCleanup,
                "",
            ))
            .expect("user delete dispatch should pass");
        executor
            .execute(&test_task(
                "c-del",
                channel_partition,
                CleanupTaskType::ChannelDeletedCleanup,
                "",
            ))
            .expect("channel delete dispatch should pass");

        assert_eq!(
            target.seq_queue_deletes.lock().expect("lock").as_slice(),
            &[user_partition]
        );
        assert_eq!(
            target.push_progress_clears.lock().expect("lock").as_slice(),
            &[user_partition]
        );
    }

    #[test]
    fn cleanup_executor_event_dedup_expired_task_deletes_expired_records() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target = Arc::new(MockTarget::default());
        let resolver = Arc::new(MockResolver::default());
        let event_dedup_store = Arc::new(MemoryEventDedupStore::default());
        assert!(event_dedup_store
            .claim_event("expired-event", 10)
            .expect("claim expired event should pass"));
        assert!(event_dedup_store
            .claim_event("active-event", 30)
            .expect("claim active event should pass"));

        let executor = RetentionCleanupExecutor::new_with_event_dedup_store(
            target,
            resolver,
            event_dedup_store.clone(),
        );
        let task = test_task(
            "event-dedup-expired",
            partition,
            CleanupTaskType::EventDedupExpiredCleanup,
            r#"{"now_unix_seconds":20}"#,
        );

        executor
            .execute(&task)
            .expect("event dedup cleanup dispatch should pass");
        assert!(
            event_dedup_store
                .claim_event("expired-event", 40)
                .expect("expired event can be reclaimed after cleanup"),
            "expired event should have been deleted"
        );
        assert!(
            !event_dedup_store
                .claim_event("active-event", 40)
                .expect("active event should remain claimed"),
            "active event must not be deleted"
        );
    }

    #[test]
    fn user_deleted_cleanup_is_idempotent() {
        let partition = UpdatePartitionKey::User {
            app_id: 1,
            user_id: 100,
        };
        let target = Arc::new(StatefulIdempotentTarget::default());
        target.seed_partition(partition, vec![1, 2, 3], vec![4, 5], true, true);

        let resolver = Arc::new(MockResolver::default());
        let executor = RetentionCleanupExecutor::new(target.clone(), resolver);

        let task = test_task("u-del", partition, CleanupTaskType::UserDeletedCleanup, "");
        executor
            .execute(&task)
            .expect("first user delete should pass");
        let snap1 = target.snapshot(partition);
        executor
            .execute(&task)
            .expect("second user delete should pass");
        let snap2 = target.snapshot(partition);
        assert_eq!(snap1, snap2, "user deleted cleanup should be idempotent");
        // pts and qts should be empty after deletion
        assert!(snap1.0.is_empty(), "pts should be empty");
        assert!(snap1.1.is_empty(), "qts should be empty");
        assert!(!snap1.4, "seq_queue should be deleted");
        assert!(!snap1.5, "push_progress should be cleared");
    }
}
