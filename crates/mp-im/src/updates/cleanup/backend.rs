//! Assembles maintenance from the selected Updates stores and configuration.

use std::sync::Arc;
use std::time::Duration;

use crate::updates::backends::storage::UpdatesTraitBundle;
use crate::updates::config::UpdatesConfig;
use crate::updates::types::UpdatePartitionKey;

use super::coordinator::{CleanupCoordinator, CleanupCoordinatorConfig};
use super::executor::{
    CleanupMetrics, RetentionCleanupExecutor, RetentionCleanupTarget, RetentionCursorResolver,
};
use super::scanner::{PtsRetentionCandidateProvider, RetentionCleanupScanner};

/// Builds the background cleanup loop with the selected backend and optional host metrics.
pub fn from_backend(
    config: &UpdatesConfig,
    backend: UpdatesTraitBundle,
    metrics: Option<Arc<dyn CleanupMetrics>>,
) -> Option<CleanupCoordinator> {
    if !config.cleanup_enabled {
        return None;
    }

    let batch_size = config.cleanup_batch_size.max(1) as usize;
    let coordinator_config = CleanupCoordinatorConfig {
        scan_interval: Duration::from_secs(
            (config.cleanup_scan_interval_minutes.max(1) as u64).saturating_mul(60),
        ),
        task_timeout: Duration::from_secs(config.cleanup_task_timeout_seconds.max(1) as u64),
        batch_size,
        failed_batch_size: batch_size,
        max_retries: config.cleanup_task_retry_limit.max(0),
        completed_retention_seconds: (config.failed_task_retention_days.max(1) as i64)
            .saturating_mul(86_400),
    };
    let task_store = Arc::clone(&backend.cleanup_task_store);
    let scanner = Arc::new(RetentionCleanupScanner::new(
        Arc::new(PtsRetentionCandidateProvider::new(Arc::clone(
            &backend.pts_message_store,
        ))),
        Arc::clone(&task_store),
        (config.pts_retention_days.max(1) as i64).saturating_mul(86_400),
        batch_size,
    ));
    let target = Arc::new(BackendCleanup { backend });
    let executor = match metrics {
        Some(metrics) => {
            RetentionCleanupExecutor::new_with_metrics(target.clone(), target, metrics)
        }
        None => RetentionCleanupExecutor::new(target.clone(), target),
    };
    let owned_shards = (0..config.cluster_total_shards.max(1))
        .map(|shard| shard as i32)
        .collect();

    Some(CleanupCoordinator::new(
        coordinator_config,
        task_store,
        scanner,
        Arc::new(executor),
        owned_shards,
    ))
}

struct BackendCleanup {
    backend: UpdatesTraitBundle,
}

impl RetentionCleanupTarget for BackendCleanup {
    fn delete_pts_up_to(&self, partition: UpdatePartitionKey, max_pts: i64) -> usize {
        self.backend
            .pts_message_store
            .delete_pts_before(partition, max_pts.saturating_add(1))
            .unwrap_or(0) as usize
    }

    fn delete_pts_created_before(
        &self,
        partition: UpdatePartitionKey,
        cutoff_unix_seconds: i64,
    ) -> usize {
        self.backend
            .pts_message_store
            .delete_pts_created_before(partition, cutoff_unix_seconds)
            .unwrap_or(0) as usize
    }

    fn delete_qts_up_to(&self, partition: UpdatePartitionKey, max_qts: i64) -> usize {
        self.backend
            .qts_message_store
            .delete_qts_before(partition, max_qts.saturating_add(1))
            .unwrap_or(0) as usize
    }

    fn update_deleted_pts(&self, partition: UpdatePartitionKey, deleted_pts: i64) {
        let _ = self
            .backend
            .pts_counter
            .set_deleted_pts(partition, deleted_pts);
    }

    fn update_deleted_qts(&self, partition: UpdatePartitionKey, deleted_qts: i64) {
        let _ = self
            .backend
            .qts_counter
            .set_deleted_qts(partition, deleted_qts);
    }

    fn delete_seq_queue(&self, partition: UpdatePartitionKey) {
        let _ = self.backend.seq_queue_store.delete_all(partition);
    }

    fn delete_seq_before(&self, partition: UpdatePartitionKey, before_seq: i64) -> usize {
        self.backend
            .seq_queue_store
            .delete_before(partition, before_seq)
            .unwrap_or(0) as usize
    }

    fn clear_push_progress(&self, partition: UpdatePartitionKey) {
        let _ = self.backend.device_push_progress.delete_progress(partition);
    }

    fn delete_all_pts(&self, partition: UpdatePartitionKey) -> usize {
        self.backend
            .pts_message_store
            .delete_all_pts(partition)
            .unwrap_or(0) as usize
    }

    fn delete_all_qts(&self, partition: UpdatePartitionKey) -> usize {
        self.backend
            .qts_message_store
            .delete_all_qts(partition)
            .unwrap_or(0) as usize
    }

    fn delete_all_channel_messages(&self, partition: UpdatePartitionKey) -> usize {
        self.backend
            .channel_message_store
            .delete_all_channel(partition)
            .unwrap_or(0) as usize
    }

    fn delete_channel_before(&self, partition: UpdatePartitionKey, before_pts: i64) -> usize {
        self.backend
            .channel_message_store
            .delete_channel_before(partition, before_pts)
            .unwrap_or(0) as usize
    }
}

impl RetentionCursorResolver for BackendCleanup {
    fn resolve_cutoff(&self, partition: UpdatePartitionKey) -> Option<(i64, i64)> {
        let deleted_pts = self
            .backend
            .pts_counter
            .get_deleted_pts(partition)
            .unwrap_or(0);
        let deleted_qts = self
            .backend
            .qts_counter
            .get_deleted_qts(partition)
            .unwrap_or(0);
        Some((deleted_pts, deleted_qts))
    }
}
