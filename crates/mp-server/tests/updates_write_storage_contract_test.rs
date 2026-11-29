//! Host integration contracts for Updates storage and write adapters.

use std::{sync::Arc, thread, time::Duration};

use im_protocol::protocol::{
    uk_update, updates_difference, updates_state, UkUpdate, UpdateNewEncryptedMessageCtor,
    UpdatesGetDifferenceRequest,
};
use mp_server::messaging::update_state::UpdateStateManager;
use mp_server::updates::{
    backends::memory::{
        MemoryDevicePushProgress, MemoryQtsCounter, MemoryQtsMessageStore, MemorySeqCounter,
        MemorySeqQueueStore,
    },
    cleanup::executor::{
        RetentionCleanupExecutor, RetentionCleanupTarget, RetentionCursorResolver,
    },
    computation::{
        build_fetched_slice_fields, get_difference::compute_get_difference_with_fetchers,
    },
    event_bus::InMemoryBasuEventBus,
    manager::UpdatesManager,
    traits::{
        counters::{AccountSeqCounter, QtsCounter},
        message_stores::QtsMessageStore,
        push_progress::DevicePushProgress,
        seq_queue::SeqQueueStore,
    },
    types::{CleanupTask, CleanupTaskType, TaskStatus, UpdateMessage, UpdatePartitionKey},
    write::qts_writer::QtsWriter,
};
use serde_json::Value;

fn user_key(app_id: i64, user_id: i64) -> UpdatePartitionKey {
    UpdatePartitionKey::User { app_id, user_id }
}

fn message_with(pts: i64, qts: i64, seq: i64) -> UpdateMessage {
    UpdateMessage {
        app_id: 9,
        channel_id: None,
        user_id: 42,
        device_id: 7,
        pts,
        qts,
        seq,
        event_id: None,
        update: UkUpdate { kind: None },
        pts_count: 0,
        qts_count: 0,
        target_device_id: None,
        account_seq: None,
        delivery_seq: None,
    }
}

fn test_cleanup_task(
    id: &str,
    partition: UpdatePartitionKey,
    task_type: CleanupTaskType,
    status: TaskStatus,
) -> CleanupTask {
    CleanupTask {
        id: id.to_string(),
        partition,
        task_type,
        status,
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

#[derive(Clone)]
struct LifecycleCleanupTarget {
    seq_queue: MemorySeqQueueStore,
    push_progress: MemoryDevicePushProgress,
}

impl RetentionCleanupTarget for LifecycleCleanupTarget {
    fn delete_pts_up_to(&self, _partition: UpdatePartitionKey, _max_pts: i64) -> usize {
        0
    }

    fn delete_pts_created_before(
        &self,
        _partition: UpdatePartitionKey,
        _cutoff_unix_seconds: i64,
    ) -> usize {
        0
    }

    fn delete_qts_up_to(&self, _partition: UpdatePartitionKey, _max_qts: i64) -> usize {
        0
    }

    fn update_deleted_pts(&self, _partition: UpdatePartitionKey, _deleted_pts: i64) {}

    fn update_deleted_qts(&self, _partition: UpdatePartitionKey, _deleted_qts: i64) {}

    fn delete_seq_queue(&self, partition: UpdatePartitionKey) {
        self.seq_queue.delete_partition(partition);
    }

    fn delete_seq_before(&self, partition: UpdatePartitionKey, before_seq: i64) -> usize {
        self.seq_queue
            .delete_before(partition, before_seq)
            .unwrap_or(0) as usize
    }

    fn clear_push_progress(&self, partition: UpdatePartitionKey) {
        self.push_progress.clear(partition);
    }

    fn delete_all_pts(&self, _partition: UpdatePartitionKey) -> usize {
        0
    }

    fn delete_all_qts(&self, _partition: UpdatePartitionKey) -> usize {
        0
    }

    fn delete_all_channel_messages(&self, _partition: UpdatePartitionKey) -> usize {
        0
    }

    fn delete_channel_before(&self, _partition: UpdatePartitionKey, _before_pts: i64) -> usize {
        0
    }
}

struct NoopRetentionCursorResolver;

impl RetentionCursorResolver for NoopRetentionCursorResolver {
    fn resolve_cutoff(&self, _partition: UpdatePartitionKey) -> Option<(i64, i64)> {
        None
    }
}

#[test]
fn memory_device_lifecycle_online_resume_offline_ttl_and_logout_cleanup() {
    let key = user_key(9, 42);
    let seq_queue = MemorySeqQueueStore::new(Duration::from_secs(60));
    let push_progress = MemoryDevicePushProgress::default();

    let mut first = message_with(0, 0, 1);
    first.delivery_seq = Some(1);
    let mut second = message_with(0, 0, 2);
    second.delivery_seq = Some(2);
    let mut third = message_with(0, 0, 3);
    third.delivery_seq = Some(3);
    seq_queue.enqueue(key, first).unwrap();
    seq_queue.enqueue(key, second).unwrap();
    seq_queue.enqueue(key, third).unwrap();

    push_progress.set_last_pushed_seq(key, 1).unwrap();
    seq_queue.persist(key);
    let resume_batch =
        seq_queue.list_after_seq(key, push_progress.get_last_pushed_seq(key).unwrap(), 10);
    let resumed_seqs: Vec<i64> = resume_batch
        .iter()
        .filter_map(|item| item.delivery_seq)
        .collect();
    assert_eq!(resumed_seqs, vec![2, 3]);
    push_progress.set_last_pushed_seq(key, 3).unwrap();

    seq_queue.set_ttl(key, Duration::from_millis(20));
    thread::sleep(Duration::from_millis(30));
    assert!(
        seq_queue.dequeue_batch(key, 10).unwrap().is_empty(),
        "offline TTL should expire seq queue"
    );

    let mut fourth = message_with(0, 0, 4);
    fourth.delivery_seq = Some(4);
    seq_queue.enqueue(key, fourth).unwrap();
    push_progress.set_last_pushed_seq(key, 4).unwrap();
    assert_eq!(seq_queue.list_after_seq(key, 0, 10).len(), 1);
    assert_eq!(push_progress.get_last_pushed_seq(key).unwrap(), 4);

    let cleanup_target = std::sync::Arc::new(LifecycleCleanupTarget {
        seq_queue: seq_queue.clone(),
        push_progress: push_progress.clone(),
    });
    let resolver = std::sync::Arc::new(NoopRetentionCursorResolver);
    let executor = RetentionCleanupExecutor::new(cleanup_target, resolver);
    let logout_task = test_cleanup_task(
        "device-logout-lifecycle",
        key,
        CleanupTaskType::QtsDeviceLogout,
        TaskStatus::Pending,
    );

    executor
        .execute_device_logout_task(&logout_task)
        .expect("device logout cleanup should succeed");

    assert!(
        seq_queue.list_after_seq(key, 0, 10).is_empty(),
        "logout cleanup should clear seq queue"
    );
    assert_eq!(
        push_progress.get_last_pushed_seq(key).unwrap(),
        0,
        "logout cleanup should clear push progress"
    );
}
fn task_confirmed_qts(task: &CleanupTask) -> Option<i64> {
    serde_json::from_str::<Value>(&task.parameters)
        .ok()
        .and_then(|value| value.get("confirmed_qts").and_then(Value::as_i64))
}

fn qts_update() -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
            UpdateNewEncryptedMessageCtor {
                message: None,
                qts: 0,
            },
        )),
    }
}

#[test]
fn qts_write_confirm_and_cleanup_task_stay_consistent() {
    let qts_counter = MemoryQtsCounter::default();
    let seq_counter = MemorySeqCounter::default();
    let qts_store = MemoryQtsMessageStore::default();
    let writer = QtsWriter::new(
        qts_counter.clone(),
        seq_counter.clone(),
        qts_store.clone(),
        InMemoryBasuEventBus::new(),
    );
    writer
        .write_qts_update(9, 42, 3, 100, qts_update())
        .expect("first write should succeed");
    writer
        .write_qts_update(9, 42, 3, 101, qts_update())
        .expect("second write should succeed");

    let account_partition = UpdatePartitionKey::User {
        app_id: 9,
        user_id: 42,
    };
    let device_partition = UpdatePartitionKey::Device {
        app_id: 9,
        user_id: 42,
        device_id: 3,
    };
    let request = UpdatesGetDifferenceRequest {
        pts: 0,
        pts_limit: Some(100),
        pts_total_limit: Some(100),
        date: 0,
        qts: 0,
        qts_limit: Some(100),
        ..Default::default()
    };
    let difference = compute_get_difference_with_fetchers(
        &request,
        0,
        qts_counter.current_qts(device_partition).unwrap(),
        101,
        seq_counter.current_account_seq(account_partition).unwrap(),
        |from_qts| {
            let messages = qts_store
                .list_qts_messages_since(device_partition, from_qts)
                .unwrap();
            let earliest_pts = messages.first().map(|message| message.qts);
            let has_gap = earliest_pts
                .map(|qts| qts > from_qts.saturating_add(1))
                .unwrap_or(false);
            let updates = messages.into_iter().map(|message| message.update).collect();
            build_fetched_slice_fields(earliest_pts, has_gap, updates)
        },
        |_from_pts| build_fetched_slice_fields(None, false, Vec::new()),
    )
    .expect("difference should succeed");

    match difference.kind {
        Some(updates_difference::Kind::UpdatesDifference(inner)) => {
            assert_eq!(inner.other_updates.len(), 2);
            let state = inner.state.expect("difference should carry final state");
            match state.kind {
                Some(updates_state::Kind::UpdatesState(value)) => {
                    assert_eq!(value.pts, 0);
                    assert_eq!(value.qts, 2);
                    assert_eq!(value.seq, 2);
                }
                other => panic!("unexpected state kind: {:?}", other),
            }
        }
        other => panic!("unexpected difference kind: {:?}", other),
    }

    let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
    manager
        .confirm_qts_for_app_device(9, 42, 3, 2)
        .expect("confirm qts should succeed");
    assert_eq!(manager.current_confirmed_qts_for_app_device(9, 42, 3), 2);
    assert_eq!(manager.current_confirmed_qts_for_app_user(9, 42), 0);
    let tasks = manager.pending_cleanup_tasks(10);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].task_type, CleanupTaskType::QtsConfirmedCleanup);
    assert_eq!(task_confirmed_qts(&tasks[0]), Some(2));
    assert_eq!(tasks[0].partition, device_partition);
}
