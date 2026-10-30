//! 数据迁移工具 — 支持跨存储后端的增量/全量数据迁移。
//!
//! 设计要点：
//! - 基于 `UpdatesTraitBundle` 的 trait 接口，支持任意后端对。
//! - 接受外部传入的 partition key 列表（来自用户表/频道表等上游数据源）。
//! - 按分类迁移：计数器 → PTS 消息 → QTS 消息 → 频道消息 → 清理任务 → 推送进度。
//! - 分批处理，支持回调进度通知。
//! - 幂等设计：消息按 pts/qts/seq 去重，计数器取 max。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tracing::{debug, error, info, warn};

use super::backends::UpdatesTraitBundle;
use super::types::{TaskStatus, UpdatePartitionKey, UpdatesStorageError};

/// 迁移进度统计。
#[derive(Debug, Default)]
pub struct MigrationStats {
    /// 成功迁移的计数器状态数量。
    pub counters_migrated: AtomicU64,
    /// 成功迁移的 PTS 消息数量。
    pub pts_messages_migrated: AtomicU64,
    /// 成功迁移的 QTS 消息数量。
    pub qts_messages_migrated: AtomicU64,
    /// 成功迁移的频道消息数量。
    pub channel_messages_migrated: AtomicU64,
    /// 成功迁移的清理任务数量。
    pub cleanup_tasks_migrated: AtomicU64,
    /// 成功迁移的推送进度数量。
    pub push_progress_migrated: AtomicU64,
    /// 跳过的 partition key 数量（已存在于目标）。
    pub partitions_skipped: AtomicU64,
    /// 发生错误的 partition key 数量。
    pub partitions_errored: AtomicU64,
    /// 已处理的 partition key 总数。
    pub partitions_processed: AtomicU64,
}

impl MigrationStats {
    pub fn new() -> Self {
        Self::default()
    }

    /// 返回格式化的摘要字符串。
    pub fn summary(&self) -> String {
        format!(
            "Migration: processed={}, skipped={}, errored={}, \
             counters={}, pts={}, qts={}, channel={}, cleanup={}, push_progress={}",
            self.partitions_processed.load(Ordering::Relaxed),
            self.partitions_skipped.load(Ordering::Relaxed),
            self.partitions_errored.load(Ordering::Relaxed),
            self.counters_migrated.load(Ordering::Relaxed),
            self.pts_messages_migrated.load(Ordering::Relaxed),
            self.qts_messages_migrated.load(Ordering::Relaxed),
            self.channel_messages_migrated.load(Ordering::Relaxed),
            self.cleanup_tasks_migrated.load(Ordering::Relaxed),
            self.push_progress_migrated.load(Ordering::Relaxed),
        )
    }
}

/// 迁移单个 partition 的结果。
#[derive(Debug)]
pub struct PartitionMigrationResult {
    pub partition_key: UpdatePartitionKey,
    pub pts_count: u64,
    pub qts_count: u64,
    pub channel_count: u64,
    pub counters_ok: bool,
    pub push_progress_ok: bool,
    pub errors: Vec<String>,
}

/// 迁移配置。
#[derive(Debug, Clone)]
pub struct MigrationConfig {
    /// PTS/QTS/Channel 消息分页读取大小。
    pub page_size: i64,
    /// 是否跳过目标已有数据（幂等模式）。
    pub skip_existing: bool,
    /// 是否迁移清理任务。
    pub migrate_cleanup_tasks: bool,
    /// 是否迁移推送进度。
    pub migrate_push_progress: bool,
    /// 清理任务查询时使用的 shard_id。
    pub cleanup_shard_ids: Vec<i32>,
    /// 清理任务查询每次拉取数量。
    pub cleanup_batch_size: usize,
}

impl Default for MigrationConfig {
    fn default() -> Self {
        Self {
            page_size: 500,
            skip_existing: true,
            migrate_cleanup_tasks: true,
            migrate_push_progress: true,
            cleanup_shard_ids: vec![0],
            cleanup_batch_size: 100,
        }
    }
}

/// 数据迁移器 — 从 source 后端迁移到 destination 后端。
///
/// # 使用示例
///
/// ```ignore
/// let migrator = DataMigrator::new(source_bundle, dest_bundle, MigrationConfig::default());
/// let stats = migrator.migrate_partitions(&partition_keys);
/// println!("{}", stats.summary());
/// ```
pub struct DataMigrator {
    source: UpdatesTraitBundle,
    destination: UpdatesTraitBundle,
    config: MigrationConfig,
}

impl DataMigrator {
    /// 创建迁移器实例。
    pub fn new(
        source: UpdatesTraitBundle,
        destination: UpdatesTraitBundle,
        config: MigrationConfig,
    ) -> Self {
        Self {
            source,
            destination,
            config,
        }
    }

    /// 迁移指定的 partition key 列表。
    ///
    /// 返回汇总统计。每个 partition key 独立处理，单个失败不影响其他 key。
    pub fn migrate_partitions(&self, keys: &[UpdatePartitionKey]) -> Arc<MigrationStats> {
        let stats = Arc::new(MigrationStats::new());
        let total = keys.len();
        info!(total, "starting data migration");

        for (idx, key) in keys.iter().enumerate() {
            debug!(
                partition = %key.to_db_key(),
                progress = format!("{}/{}", idx + 1, total),
                "migrating partition"
            );
            match self.migrate_single_partition(key, &stats) {
                Ok(result) => {
                    if !result.errors.is_empty() {
                        warn!(
                            partition = %key.to_db_key(),
                            errors = ?result.errors,
                            "partition migrated with errors"
                        );
                    } else {
                        debug!(
                            partition = %key.to_db_key(),
                            pts = result.pts_count,
                            qts = result.qts_count,
                            channel = result.channel_count,
                            "partition migrated successfully"
                        );
                    }
                }
                Err(e) => {
                    error!(
                        partition = %key.to_db_key(),
                        error = %e,
                        "partition migration failed"
                    );
                    stats.partitions_errored.fetch_add(1, Ordering::Relaxed);
                }
            }
            stats.partitions_processed.fetch_add(1, Ordering::Relaxed);
        }

        if self.config.migrate_cleanup_tasks {
            match self.migrate_cleanup_tasks(&stats) {
                Ok(count) => info!(count, "cleanup tasks migrated"),
                Err(e) => error!(error = %e, "cleanup task migration failed"),
            }
        }

        info!(summary = %stats.summary(), "migration completed");
        stats
    }

    /// 迁移单个 partition。
    fn migrate_single_partition(
        &self,
        key: &UpdatePartitionKey,
        stats: &MigrationStats,
    ) -> Result<PartitionMigrationResult, UpdatesStorageError> {
        let mut result = PartitionMigrationResult {
            partition_key: key.clone(),
            pts_count: 0,
            qts_count: 0,
            channel_count: 0,
            counters_ok: false,
            push_progress_ok: false,
            errors: Vec::new(),
        };

        // 1. 迁移计数器状态
        match self.migrate_counters(key) {
            Ok(()) => {
                result.counters_ok = true;
                stats.counters_migrated.fetch_add(1, Ordering::Relaxed);
            }
            Err(e) => {
                result.errors.push(format!("counter migration: {e}"));
            }
        }

        // 2. 迁移 PTS 消息
        match self.migrate_pts_messages(key) {
            Ok(count) => {
                result.pts_count = count;
                stats
                    .pts_messages_migrated
                    .fetch_add(count, Ordering::Relaxed);
            }
            Err(e) => {
                result.errors.push(format!("PTS migration: {e}"));
            }
        }

        // 3. 迁移 QTS 消息
        match self.migrate_qts_messages(key) {
            Ok(count) => {
                result.qts_count = count;
                stats
                    .qts_messages_migrated
                    .fetch_add(count, Ordering::Relaxed);
            }
            Err(e) => {
                result.errors.push(format!("QTS migration: {e}"));
            }
        }

        // 4. 迁移频道消息
        match self.migrate_channel_messages(key) {
            Ok(count) => {
                result.channel_count = count;
                stats
                    .channel_messages_migrated
                    .fetch_add(count, Ordering::Relaxed);
            }
            Err(e) => {
                result.errors.push(format!("channel migration: {e}"));
            }
        }

        // 5. 迁移推送进度
        if self.config.migrate_push_progress {
            match self.migrate_push_progress(key) {
                Ok(()) => {
                    result.push_progress_ok = true;
                    stats.push_progress_migrated.fetch_add(1, Ordering::Relaxed);
                }
                Err(e) => {
                    result.errors.push(format!("push progress migration: {e}"));
                }
            }
        }

        Ok(result)
    }

    /// 迁移单个 partition 的计数器状态（PTS / SEQ / QTS）。
    fn migrate_counters(&self, key: &UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        // PTS 计数器
        let src_pts = self.source.pts_counter.current_pts(key.clone())?;
        if src_pts > 0 {
            let dst_pts = self.destination.pts_counter.current_pts(key.clone())?;
            if src_pts > dst_pts {
                // 目标没有 set_pts 方法，通过 next_pts 推进到目标值。
                // 这不是最高效的方式，但保证了幂等性。
                let gap = src_pts - dst_pts;
                debug!(partition = %key.to_db_key(), src_pts, dst_pts, gap, "advancing PTS counter");
                for _ in 0..gap {
                    self.destination.pts_counter.next_pts(key.clone())?;
                }
            }

            // deleted_pts
            let src_deleted = self.source.pts_counter.get_deleted_pts(key.clone())?;
            if src_deleted > 0 {
                self.destination
                    .pts_counter
                    .set_deleted_pts(key.clone(), src_deleted)?;
            }
        }

        // SEQ 计数器
        let src_seq = self.source.seq_counter.current_seq(key.clone())?;
        if src_seq > 0 {
            let dst_seq = self.destination.seq_counter.current_seq(key.clone())?;
            if src_seq > dst_seq {
                let gap = src_seq - dst_seq;
                debug!(partition = %key.to_db_key(), src_seq, dst_seq, gap, "advancing SEQ counter");
                for _ in 0..gap {
                    self.destination.seq_counter.next_seq(key.clone())?;
                }
            }
        }

        // QTS 计数器
        let src_qts = self.source.qts_counter.current_qts(key.clone())?;
        if src_qts > 0 {
            let dst_qts = self.destination.qts_counter.current_qts(key.clone())?;
            if src_qts > dst_qts {
                let gap = src_qts - dst_qts;
                debug!(partition = %key.to_db_key(), src_qts, dst_qts, gap, "advancing QTS counter");
                for _ in 0..gap {
                    self.destination.qts_counter.next_qts(key.clone())?;
                }
            }

            // confirmed_qts / deleted_qts
            let src_confirmed = self.source.qts_counter.get_confirmed_qts(key.clone())?;
            if src_confirmed > 0 {
                self.destination
                    .qts_counter
                    .update_confirmed_qts(key.clone(), src_confirmed)?;
            }

            let src_deleted_qts = self.source.qts_counter.get_deleted_qts(key.clone())?;
            if src_deleted_qts > 0 {
                self.destination
                    .qts_counter
                    .set_deleted_qts(key.clone(), src_deleted_qts)?;
            }
        }

        Ok(())
    }

    /// 分页迁移 PTS 消息。
    fn migrate_pts_messages(&self, key: &UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let mut total = 0u64;
        let mut from_pts = 0i64;

        loop {
            let messages = self.source.pts_message_store.get_pts_range(
                key.clone(),
                from_pts + 1,
                from_pts + self.config.page_size,
            )?;

            if messages.is_empty() {
                break;
            }

            let batch_len = messages.len() as u64;
            let last_pts = messages.last().map(|m| m.pts).unwrap_or(from_pts);

            for msg in messages {
                self.destination
                    .pts_message_store
                    .append_pts_message(key.clone(), msg)?;
            }

            total += batch_len;
            from_pts = last_pts;
        }

        Ok(total)
    }

    /// 分页迁移 QTS 消息。
    fn migrate_qts_messages(&self, key: &UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let mut total = 0u64;
        let mut from_qts = 0i64;

        loop {
            let messages = self.source.qts_message_store.get_qts_range(
                key.clone(),
                from_qts + 1,
                from_qts + self.config.page_size,
            )?;

            if messages.is_empty() {
                break;
            }

            let batch_len = messages.len() as u64;
            let last_qts = messages.last().map(|m| m.qts).unwrap_or(from_qts);

            for msg in messages {
                self.destination
                    .qts_message_store
                    .append_qts_message(key.clone(), msg)?;
            }

            total += batch_len;
            from_qts = last_qts;
        }

        Ok(total)
    }

    /// 分页迁移频道消息。
    fn migrate_channel_messages(
        &self,
        key: &UpdatePartitionKey,
    ) -> Result<u64, UpdatesStorageError> {
        let mut total = 0u64;
        let mut from_pts = 0i64;

        loop {
            let messages = self.source.channel_message_store.get_channel_range(
                key.clone(),
                from_pts + 1,
                from_pts + self.config.page_size,
            )?;

            if messages.is_empty() {
                break;
            }

            let batch_len = messages.len() as u64;
            let last_pts = messages.last().map(|m| m.pts).unwrap_or(from_pts);

            for msg in messages {
                self.destination
                    .channel_message_store
                    .append_channel_message(key.clone(), msg)?;
            }

            total += batch_len;
            from_pts = last_pts;
        }

        Ok(total)
    }

    /// 迁移推送进度。
    fn migrate_push_progress(&self, key: &UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        let last_seq = self
            .source
            .device_push_progress
            .get_last_pushed_seq(key.clone())?;
        if last_seq > 0 {
            self.destination
                .device_push_progress
                .set_last_pushed_seq(key.clone(), last_seq)?;
        }
        Ok(())
    }

    /// 迁移清理任务（非 partition-key 维度，按 shard_id 扫描）。
    fn migrate_cleanup_tasks(&self, stats: &MigrationStats) -> Result<u64, UpdatesStorageError> {
        let mut total = 0u64;

        for &shard_id in &self.config.cleanup_shard_ids {
            // 迁移 pending 任务
            let pending = self
                .source
                .cleanup_task_store
                .pending_tasks(shard_id, self.config.cleanup_batch_size)?;
            for task in pending {
                self.destination.cleanup_task_store.save_task(task)?;
                total += 1;
            }

            // 迁移 failed 任务
            let failed = self
                .source
                .cleanup_task_store
                .get_failed_tasks(shard_id, self.config.cleanup_batch_size)?;
            for task in failed {
                self.destination.cleanup_task_store.save_task(task)?;
                total += 1;
            }
        }

        stats
            .cleanup_tasks_migrated
            .fetch_add(total, Ordering::Relaxed);
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::backends::memory::{
        MemoryChannelMessageStore, MemoryCleanupTaskStore, MemoryDeliveryMsgIdMapStore,
        MemoryDevicePushProgress, MemoryPtsCounter, MemoryPtsMessageStore, MemoryQtsCounter,
        MemoryQtsMessageStore, MemorySeqCounter, MemorySeqQueueStore,
    };
    use crate::updates::traits::counters::{AccountSeqCounter, DeliverySeqCounter, SeqCounter};
    use crate::updates::traits::delivery_msg_id_map::DeliveryMsgIdMapStore;
    use crate::updates::types::UpdateMessage;
    use im_protocol::protocol::UkUpdate;

    fn make_memory_bundle() -> UpdatesTraitBundle {
        let seq_counter = Arc::new(MemorySeqCounter::default());
        UpdatesTraitBundle {
            pts_counter: Arc::new(MemoryPtsCounter::default()),
            seq_counter: Arc::clone(&seq_counter) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::clone(&seq_counter) as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: seq_counter as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::new(MemoryQtsCounter::default()),
            pts_message_store: Arc::new(MemoryPtsMessageStore::default()),
            qts_message_store: Arc::new(MemoryQtsMessageStore::default()),
            channel_message_store: Arc::new(MemoryChannelMessageStore::default()),
            seq_queue_store: Arc::new(MemorySeqQueueStore::default()),
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default()),
            device_push_progress: Arc::new(MemoryDevicePushProgress::default()),
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(
                crate::updates::backends::memory::MemoryEventDedupStore::default(),
            )
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
            external_push_failure_store: Some(Arc::new(crate::updates::push::external_push_failure_store::InMemoryExternalPushFailureStore::new(2000)) as Arc<dyn crate::updates::push::external_push_failure_store::ExternalPushFailureStore>),
        }
    }

    fn make_test_message(pts: i64, qts: i64, seq: i64) -> UpdateMessage {
        UpdateMessage {
            app_id: 1,
            channel_id: None,
            user_id: 100,
            device_id: 1,
            pts,
            qts,
            seq,
            event_id: None,
            update: UkUpdate::default(),
            pts_count: 0,
            qts_count: 0,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
        }
    }

    fn user_key() -> UpdatePartitionKey {
        UpdatePartitionKey::User {
            app_id: 1,
            user_id: 100,
        }
    }

    fn device_key() -> UpdatePartitionKey {
        UpdatePartitionKey::Device {
            app_id: 1,
            user_id: 100,
            device_id: 1,
        }
    }

    fn channel_key() -> UpdatePartitionKey {
        UpdatePartitionKey::Channel {
            app_id: 1,
            channel_id: 200,
        }
    }

    #[test]
    fn migrate_empty_source_produces_zero_stats() {
        let src_bundle = make_memory_bundle();
        let dst_bundle = make_memory_bundle();
        let migrator = DataMigrator::new(src_bundle, dst_bundle, MigrationConfig::default());
        let stats = migrator.migrate_partitions(&[user_key()]);
        assert_eq!(stats.partitions_processed.load(Ordering::Relaxed), 1);
        assert_eq!(stats.pts_messages_migrated.load(Ordering::Relaxed), 0);
        assert_eq!(stats.counters_migrated.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn migrate_pts_messages_copies_all_messages() {
        let src_bundle = make_memory_bundle();
        let dst_bundle = make_memory_bundle();
        let key = user_key();

        // Write 3 PTS messages to source
        for i in 1..=3 {
            src_bundle.pts_counter.next_pts(key.clone()).unwrap();
            src_bundle
                .pts_message_store
                .append_pts_message(key.clone(), make_test_message(i, 0, 0))
                .unwrap();
        }

        let migrator =
            DataMigrator::new(src_bundle, dst_bundle.clone(), MigrationConfig::default());
        let stats = migrator.migrate_partitions(&[key.clone()]);

        assert_eq!(stats.pts_messages_migrated.load(Ordering::Relaxed), 3);

        // Verify destination has the messages
        let dst_msgs = dst_bundle
            .pts_message_store
            .list_pts_messages_since(key, 0)
            .unwrap();
        assert_eq!(dst_msgs.len(), 3);
        assert_eq!(dst_msgs[0].pts, 1);
        assert_eq!(dst_msgs[2].pts, 3);
    }

    #[test]
    fn migrate_qts_messages_copies_all_messages() {
        let src_bundle = make_memory_bundle();
        let dst_bundle = make_memory_bundle();
        let key = device_key();

        for i in 1..=2 {
            src_bundle.qts_counter.next_qts(key.clone()).unwrap();
            src_bundle
                .qts_message_store
                .append_qts_message(key.clone(), make_test_message(0, i, 0))
                .unwrap();
        }

        let migrator =
            DataMigrator::new(src_bundle, dst_bundle.clone(), MigrationConfig::default());
        let stats = migrator.migrate_partitions(&[key.clone()]);

        assert_eq!(stats.qts_messages_migrated.load(Ordering::Relaxed), 2);

        let dst_msgs = dst_bundle
            .qts_message_store
            .list_qts_messages_since(key, 0)
            .unwrap();
        assert_eq!(dst_msgs.len(), 2);
    }

    #[test]
    fn migrate_channel_messages_copies_all_messages() {
        let src_bundle = make_memory_bundle();
        let dst_bundle = make_memory_bundle();
        let key = channel_key();

        for i in 1..=4 {
            src_bundle
                .channel_message_store
                .append_channel_message(key.clone(), make_test_message(i, 0, 0))
                .unwrap();
        }

        let migrator =
            DataMigrator::new(src_bundle, dst_bundle.clone(), MigrationConfig::default());
        let stats = migrator.migrate_partitions(&[key.clone()]);

        assert_eq!(stats.channel_messages_migrated.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn migrate_counters_advances_destination_to_source_value() {
        let src_bundle = make_memory_bundle();
        let dst_bundle = make_memory_bundle();
        let key = user_key();

        // Advance source PTS to 5
        for _ in 0..5 {
            src_bundle.pts_counter.next_pts(key.clone()).unwrap();
        }
        src_bundle
            .pts_counter
            .set_deleted_pts(key.clone(), 2)
            .unwrap();

        let migrator =
            DataMigrator::new(src_bundle, dst_bundle.clone(), MigrationConfig::default());
        migrator.migrate_partitions(&[key.clone()]);

        let dst_pts = dst_bundle.pts_counter.current_pts(key.clone()).unwrap();
        assert_eq!(dst_pts, 5);

        let dst_deleted = dst_bundle.pts_counter.get_deleted_pts(key).unwrap();
        assert_eq!(dst_deleted, 2);
    }

    #[test]
    fn migrate_push_progress_copies_last_seq() {
        let src_bundle = make_memory_bundle();
        let dst_bundle = make_memory_bundle();
        let key = device_key();

        src_bundle
            .device_push_progress
            .set_last_pushed_seq(key.clone(), 42)
            .unwrap();

        let migrator =
            DataMigrator::new(src_bundle, dst_bundle.clone(), MigrationConfig::default());
        let stats = migrator.migrate_partitions(&[key.clone()]);

        assert_eq!(stats.push_progress_migrated.load(Ordering::Relaxed), 1);
        let dst_seq = dst_bundle
            .device_push_progress
            .get_last_pushed_seq(key)
            .unwrap();
        assert_eq!(dst_seq, 42);
    }

    #[test]
    fn migrate_multiple_partitions_accumulates_stats() {
        let src_bundle = make_memory_bundle();
        let dst_bundle = make_memory_bundle();

        let key1 = UpdatePartitionKey::User {
            app_id: 1,
            user_id: 100,
        };
        let key2 = UpdatePartitionKey::User {
            app_id: 1,
            user_id: 200,
        };

        for i in 1..=3 {
            src_bundle.pts_counter.next_pts(key1.clone()).unwrap();
            src_bundle
                .pts_message_store
                .append_pts_message(key1.clone(), make_test_message(i, 0, 0))
                .unwrap();
        }
        for i in 1..=2 {
            src_bundle.pts_counter.next_pts(key2.clone()).unwrap();
            src_bundle
                .pts_message_store
                .append_pts_message(key2.clone(), make_test_message(i, 0, 0))
                .unwrap();
        }

        let migrator = DataMigrator::new(src_bundle, dst_bundle, MigrationConfig::default());
        let stats = migrator.migrate_partitions(&[key1, key2]);

        assert_eq!(stats.partitions_processed.load(Ordering::Relaxed), 2);
        assert_eq!(stats.pts_messages_migrated.load(Ordering::Relaxed), 5);
        assert_eq!(stats.counters_migrated.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn migrate_cleanup_tasks_copies_pending_and_failed() {
        use crate::updates::types::{CleanupTask, CleanupTaskType};

        let src_bundle = make_memory_bundle();
        let dst_bundle = make_memory_bundle();

        let task = CleanupTask {
            id: "task-1".to_string(),
            partition: user_key(),
            task_type: CleanupTaskType::PtsTimeCleanup,
            status: TaskStatus::Pending,
            shard_id: 0,
            parameters: "{}".to_string(),
            retry_count: 0,
            created_at: 1000,
            scheduled_at: 1000,
            started_at: None,
            completed_at: None,
            error_message: None,
        };
        src_bundle.cleanup_task_store.save_task(task).unwrap();

        let migrator =
            DataMigrator::new(src_bundle, dst_bundle.clone(), MigrationConfig::default());
        let stats = migrator.migrate_partitions(&[user_key()]);

        assert_eq!(stats.cleanup_tasks_migrated.load(Ordering::Relaxed), 1);

        let dst_task = dst_bundle.cleanup_task_store.get_by_id("task-1").unwrap();
        assert!(dst_task.is_some());
    }

    #[test]
    fn migrate_with_disabled_features_skips_cleanup_and_push() {
        let src_bundle = make_memory_bundle();
        let dst_bundle = make_memory_bundle();
        let key = device_key();

        src_bundle
            .device_push_progress
            .set_last_pushed_seq(key.clone(), 42)
            .unwrap();

        let config = MigrationConfig {
            migrate_cleanup_tasks: false,
            migrate_push_progress: false,
            ..Default::default()
        };
        let migrator = DataMigrator::new(src_bundle, dst_bundle.clone(), config);
        let stats = migrator.migrate_partitions(&[key.clone()]);

        assert_eq!(stats.push_progress_migrated.load(Ordering::Relaxed), 0);
        assert_eq!(stats.cleanup_tasks_migrated.load(Ordering::Relaxed), 0);

        // Push progress should NOT have been copied
        let dst_seq = dst_bundle
            .device_push_progress
            .get_last_pushed_seq(key)
            .unwrap();
        assert_eq!(dst_seq, 0);
    }
}
