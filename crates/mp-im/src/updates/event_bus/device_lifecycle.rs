//! Device queue lifecycle and confirmed QTS cleanup.

use std::sync::Arc;

use super::dead_letter_store::now_unix_ts;
use crate::updates::backends::storage::UpdatesTraitBundle;
use crate::updates::traits::cleanup::CleanupTaskStore;
use crate::updates::traits::counters::QtsCounter;
use crate::updates::types::{
    CleanupTask, CleanupTaskType, PushNotification, PushType, TaskStatus, UpdatePartitionKey,
    UpdatesStorageError,
};
use crate::updates::write::seq_drain::SeqDrainer;

/// Stores a QTS acknowledgment and ensures its outstanding cleanup task exists.
/// The sink implements the cleanup store's idempotent insertion contract.
pub fn confirm_qts(
    counter: &dyn QtsCounter,
    partition: UpdatePartitionKey,
    confirmed_qts: i64,
    total_shards: usize,
    created_at: i64,
    save_task: impl FnOnce(CleanupTask) -> Result<(), UpdatesStorageError>,
) -> Result<i64, UpdatesStorageError> {
    let UpdatePartitionKey::Device {
        app_id,
        user_id,
        device_id,
    } = partition
    else {
        return Err(UpdatesStorageError::QueryFailed(
            "QTS cleanup requires a device partition".into(),
        ));
    };
    if confirmed_qts < 0 {
        return Err(UpdatesStorageError::QueryFailed(
            "CONFIRMED_QTS_INVALID".into(),
        ));
    }
    counter.update_confirmed_qts(partition, confirmed_qts)?;
    let current = counter.get_confirmed_qts(partition)?;
    if current > 0 && current > counter.get_deleted_qts(partition)? {
        save_task(CleanupTask {
            id: format!("qts-confirmed:{app_id}:{user_id}:{device_id}:{current}"),
            partition,
            task_type: CleanupTaskType::QtsConfirmedCleanup,
            status: TaskStatus::Pending,
            shard_id: partition.shard_id(total_shards) as i32,
            parameters: format!(r#"{{"confirmed_qts":{current}}}"#),
            retry_count: 0,
            created_at,
            scheduled_at: 0,
            started_at: None,
            completed_at: None,
            error_message: None,
        })?;
    }
    Ok(current)
}

/// Implements device delivery and cleanup using the supplied storage adapters.
pub struct DeviceLifecycle<'a> {
    backend: Option<&'a UpdatesTraitBundle>,
    cleanup_task_store: &'a dyn CleanupTaskStore,
    total_shards: usize,
}

impl<'a> DeviceLifecycle<'a> {
    /// Uses the repository bundle when available and retains legacy cleanup scheduling.
    pub fn new(
        backend: Option<&'a UpdatesTraitBundle>,
        cleanup_task_store: &'a dyn CleanupTaskStore,
        total_shards: usize,
    ) -> Self {
        Self {
            backend,
            cleanup_task_store,
            total_shards,
        }
    }

    /// Applies the event bus acknowledgement using its existing cleanup timestamp and errors.
    pub(super) fn confirm_event_qts(
        &self,
        counter: &dyn QtsCounter,
        partition: UpdatePartitionKey,
        confirmed_qts: i64,
    ) -> Result<(), String> {
        if confirmed_qts < 0 {
            return Err("CONFIRMED_QTS_INVALID".to_string());
        }
        confirm_qts(
            counter,
            partition,
            confirmed_qts,
            self.total_shards,
            0,
            |task| self.cleanup_task_store.save_task(task),
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
    }

    /// 处理设备上线事件：恢复 L1 队列并补投未确认的设备级更新。
    pub fn online(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        observe_replay: Option<impl FnOnce(usize, Option<u64>)>,
        mut deliver: impl FnMut(&PushNotification) -> Result<(), String>,
    ) -> Result<(), String> {
        let partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        if let Some(backend) = self.backend {
            let drainer = SeqDrainer::new(Arc::clone(&backend.seq_queue_store));
            drainer
                .on_device_online(partition)
                .map_err(|e| e.to_string())?;
            let last_seq = backend
                .device_push_progress
                .get_last_pushed_seq(partition)
                .map_err(|e| e.to_string())?;
            let pending = drainer
                .drain_pending(partition, last_seq)
                .map_err(|e| e.to_string())?;
            if let Some(observe) = observe_replay {
                observe(pending.len(), backend.seq_queue_store.count(partition).ok());
            }
            log::debug!(
                "device_online: app_id={}, user_id={}, device_id={}, recovered_last_seq={}, replay_pending={}",
                app_id,
                user_id,
                device_id,
                last_seq,
                pending.len(),
            );
            for message in pending {
                let seq = message.delivery_seq.unwrap_or(message.seq);
                let notification = PushNotification {
                    app_id,
                    user_id,
                    device_ids: vec![device_id],
                    push_type: PushType::DeviceSeqUpdate,
                    update_message: Some(message),
                    seq: Some(seq),
                };
                deliver(&notification)?;
            }
        } else {
            log::debug!(
                "device_online(legacy): app_id={}, user_id={}, device_id={}",
                app_id,
                user_id,
                device_id,
            );
        }
        Ok(())
    }

    /// 处理设备离线事件：为 L1 队列设置 TTL，保留最后推送进度。
    pub fn offline(&self, app_id: i64, user_id: i64, device_id: i64) -> Result<(), String> {
        let partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        if let Some(backend) = self.backend {
            SeqDrainer::new(Arc::clone(&backend.seq_queue_store))
                .on_device_offline(partition)
                .map_err(|e| e.to_string())?;
            let last_seq = backend
                .device_push_progress
                .get_last_pushed_seq(partition)
                .map_err(|e| e.to_string())?;
            log::debug!(
                "device_offline: app_id={}, user_id={}, device_id={}, persisted_last_seq={}",
                app_id,
                user_id,
                device_id,
                last_seq,
            );
        } else {
            log::debug!(
                "device_offline(legacy): app_id={}, user_id={}, device_id={}",
                app_id,
                user_id,
                device_id,
            );
        }
        Ok(())
    }

    /// 处理设备登出事件：清理 L1 队列/推送进度并创建 QtsDeviceLogout 清理任务。
    pub fn logout(&self, app_id: i64, user_id: i64, device_id: i64) -> Result<(), String> {
        let partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let task_id = format!("device-logout:{app_id}:{user_id}:{device_id}");
        let now = now_unix_ts();
        if let Some(backend) = self.backend {
            let deleted = SeqDrainer::new(Arc::clone(&backend.seq_queue_store))
                .flush(partition)
                .map_err(|e| e.to_string())?;
            backend
                .device_push_progress
                .delete_progress(partition)
                .map_err(|e| e.to_string())?;
            log::info!(
                "device_logout: cleared L1 queue for app_id={}, user_id={}, device_id={}, deleted={}",
                app_id,
                user_id,
                device_id,
                deleted,
            );
        }

        self.cleanup_task_store
            .save_task(CleanupTask {
                id: task_id,
                partition,
                task_type: CleanupTaskType::QtsDeviceLogout,
                status: TaskStatus::Pending,
                shard_id: partition.shard_id(self.total_shards) as i32,
                parameters: format!(
                    r#"{{"app_id":{},"user_id":{},"device_id":{}}}"#,
                    app_id, user_id, device_id
                ),
                retry_count: 0,
                created_at: now,
                scheduled_at: now,
                started_at: None,
                completed_at: None,
                error_message: None,
            })
            .map_err(|e| e.to_string())?;

        log::info!(
            "device_logout: enqueued QtsDeviceLogout cleanup task for app_id={}, user_id={}, device_id={}",
            app_id,
            user_id,
            device_id,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::backends::memory::{MemoryCleanupTaskStore, MemoryQtsCounter};
    use crate::updates::traits::cleanup::CleanupTaskStore;

    /// Retries the task after a durable counter update, then skips completed work.
    #[test]
    fn qts_retry_repairs_missing_cleanup_without_requeueing_completed_watermarks() {
        let counter = MemoryQtsCounter::default();
        let store = MemoryCleanupTaskStore::default();
        let key = UpdatePartitionKey::Device {
            app_id: 7,
            user_id: 10,
            device_id: 22,
        };
        let first = confirm_qts(&counter, key, 8, 3, 11, |_| {
            Err(UpdatesStorageError::Unavailable(
                "test cleanup store unavailable".into(),
            ))
        });
        assert!(first.is_err());
        assert_eq!(counter.get_confirmed_qts(key).unwrap(), 8);

        let retry = confirm_qts(&counter, key, 8, 3, 12, |task| store.save_task(task)).unwrap();
        assert_eq!(retry, 8);
        let task = store
            .get_by_id("qts-confirmed:7:10:22:8")
            .unwrap()
            .expect("same watermark must repair the missing task");
        assert_eq!(task.partition, key);
        assert_eq!(task.shard_id, key.shard_id(3) as i32);
        assert_eq!(task.parameters, r#"{"confirmed_qts":8}"#);

        let stale = confirm_qts(&counter, key, 7, 3, 13, |task| store.save_task(task)).unwrap();
        assert_eq!(stale, 8);
        assert_eq!(store.pending_tasks(task.shard_id, 10).unwrap().len(), 1);
        counter.set_deleted_qts(key, 8).unwrap();
        store.delete_task(&task.id).unwrap();
        let done = confirm_qts(&counter, key, 8, 3, 14, |_| {
            panic!("completed watermark must not requeue")
        })
        .unwrap();
        assert_eq!(done, 8);
    }
}
