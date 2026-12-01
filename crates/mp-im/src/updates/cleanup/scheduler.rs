//! Event-driven retention scheduling for the shared Updates stores.

use crate::updates::config::UpdatesConfig;
use crate::updates::traits::cleanup::CleanupTaskStore;
use crate::updates::types::{
    CleanupTask, CleanupTaskType, TaskStatus, UpdatePartitionKey, UpdatesStorageError,
};

/// Converts committed Updates positions into idempotent cleanup requests.
pub struct RetentionScheduler<'a> {
    config: &'a UpdatesConfig,
    store: &'a dyn CleanupTaskStore,
    now: i64,
}

impl<'a> RetentionScheduler<'a> {
    /// Binds a configured cleanup store and the current Unix time supplied by the caller.
    pub fn new(config: &'a UpdatesConfig, store: &'a dyn CleanupTaskStore, now: i64) -> Self {
        Self { config, store, now }
    }

    /// Requests immediate PTS retention work after a difference exceeds the replay window.
    pub fn schedule_difference_too_long(
        &self,
        partition: UpdatePartitionKey,
    ) -> Result<bool, UpdatesStorageError> {
        let id = match partition {
            UpdatePartitionKey::User { app_id, user_id } => {
                format!("difference-too-long:{app_id}:{user_id}")
            }
            UpdatePartitionKey::Channel { app_id, channel_id } => {
                format!("difference-too-long-channel:{app_id}:{channel_id}")
            }
            UpdatePartitionKey::Supergroup {
                app_id,
                supergroup_id,
            } => {
                format!("difference-too-long-supergroup:{app_id}:{supergroup_id}")
            }
            UpdatePartitionKey::Device {
                app_id,
                user_id,
                device_id,
            } => {
                format!("difference-too-long-device:{app_id}:{user_id}:{device_id}")
            }
        };
        self.enqueue(
            partition,
            id,
            CleanupTaskType::PtsTimeCleanup,
            String::new(),
        )
    }

    /// Requests SEQ cleanup below the oldest retained delivery position.
    pub fn schedule_seq_overflow(
        &self,
        partition: UpdatePartitionKey,
        seq: i64,
    ) -> Result<bool, UpdatesStorageError> {
        let max_seq_messages = self.config.max_seq_messages.max(1);
        if seq <= max_seq_messages {
            return Ok(false);
        }
        let before_seq = seq.saturating_sub(max_seq_messages).saturating_add(1);
        self.enqueue(
            partition,
            format!("seq_overflow:{}:{before_seq}", partition.to_db_key()),
            CleanupTaskType::SeqOverflowCleanup,
            serde_json::json!({
                "before_seq": before_seq,
                "max_seq_messages": max_seq_messages,
            })
            .to_string(),
        )
    }

    /// Requests PTS or QTS cleanup up to the positions beyond the retention limits.
    pub fn schedule_l2_retention(
        &self,
        partition: UpdatePartitionKey,
        pts: Option<i64>,
        qts: Option<i64>,
    ) -> Result<bool, UpdatesStorageError> {
        let max_pts_messages = self.config.max_pts_messages_per_user.max(1);
        let max_qts_messages = self.config.max_qts_messages.max(1);
        let max_pts = pts
            .filter(|value| *value > max_pts_messages)
            .map(|value| value.saturating_sub(max_pts_messages));
        let max_qts = qts
            .filter(|value| *value > max_qts_messages)
            .map(|value| value.saturating_sub(max_qts_messages));
        if max_pts.is_none() && max_qts.is_none() {
            return Ok(false);
        }
        self.enqueue(
            partition,
            format!(
                "l2_retention:{}:{}:{}",
                partition.to_db_key(),
                max_pts.unwrap_or(0),
                max_qts.unwrap_or(0)
            ),
            CleanupTaskType::PtsCountCleanup,
            serde_json::json!({
                "max_pts": max_pts,
                "max_qts": max_qts,
                "retention_days": self.config.pts_retention_days,
                "max_pts_messages_per_user": max_pts_messages,
                "max_qts_messages": max_qts_messages,
            })
            .to_string(),
        )
    }

    /// Requests channel PTS cleanup using the activity state supplied by the caller.
    pub fn schedule_channel_retention(
        &self,
        partition: UpdatePartitionKey,
        pts: i64,
        active: bool,
    ) -> Result<bool, UpdatesStorageError> {
        let (limit, task_type) = if active {
            (
                self.config.active_channel_message_limit.max(1),
                CleanupTaskType::ChannelActiveCleanup,
            )
        } else {
            (
                self.config.inactive_channel_message_limit.max(1),
                CleanupTaskType::ChannelInactiveCleanup,
            )
        };
        if pts <= limit {
            return Ok(false);
        }
        let before_pts = pts.saturating_sub(limit).saturating_add(1);
        self.enqueue(
            partition,
            format!("channel_retention:{}:{before_pts}", partition.to_db_key()),
            task_type,
            serde_json::json!({
                "before_pts": before_pts,
                "active_channel_days": self.config.active_channel_days,
                "active_channel_message_limit": self.config.active_channel_message_limit,
                "inactive_channel_days": self.config.inactive_channel_days,
                "inactive_channel_message_limit": self.config.inactive_channel_message_limit,
            })
            .to_string(),
        )
    }

    /// Submits by deterministic task ID. The store owns duplicate handling.
    fn enqueue(
        &self,
        partition: UpdatePartitionKey,
        id: String,
        task_type: CleanupTaskType,
        parameters: String,
    ) -> Result<bool, UpdatesStorageError> {
        let shard_id = partition.shard_id(self.config.cluster_total_shards) as i32;
        tracing::debug!(?task_type, shard_id, "submitting Updates cleanup task");
        self.store.save_task(CleanupTask {
            id,
            partition,
            task_type,
            status: TaskStatus::Pending,
            shard_id,
            parameters,
            retry_count: 0,
            created_at: self.now,
            scheduled_at: 0,
            started_at: None,
            completed_at: None,
            error_message: None,
        })?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::backends::memory::MemoryCleanupTaskStore;

    /// A repeat on the same partition leaves its claimed attempt intact.
    #[test]
    fn should_keep_the_claimed_attempt_when_a_partition_is_scheduled_again() {
        // given
        let config = UpdatesConfig {
            cluster_total_shards: 8,
            max_seq_messages: 2,
            ..Default::default()
        };
        let store = MemoryCleanupTaskStore::default();
        let partition = (1..=16)
            .map(|device_id| UpdatePartitionKey::Device {
                app_id: 9,
                user_id: 42,
                device_id,
            })
            .find(|partition| partition.shard_id(config.cluster_total_shards) != 0)
            .expect("fixture must use a nonzero shard");
        let shard = partition.shard_id(config.cluster_total_shards) as i32;
        let schedule = RetentionScheduler::new(&config, &store, 10);
        assert!(schedule.schedule_seq_overflow(partition, 3).unwrap());
        let task = store.pending_tasks(shard, 1).unwrap().pop().unwrap();
        assert!(store.claim_pending(&task).unwrap());

        // when
        let repeat = RetentionScheduler::new(&config, &store, 20);
        assert!(repeat.schedule_seq_overflow(partition, 3).unwrap());

        // then
        let claimed = store.get_by_id(&task.id).unwrap().unwrap();
        assert_eq!(claimed.status, TaskStatus::Running);
        assert_eq!(claimed.partition, partition);
        assert_eq!(claimed.created_at, 10);
        assert_eq!(claimed.task_type, CleanupTaskType::SeqOverflowCleanup);
        assert_eq!(
            store.count_by_status(shard, TaskStatus::Pending).unwrap(),
            0
        );
    }
}
