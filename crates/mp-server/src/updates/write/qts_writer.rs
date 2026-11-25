//! QTS 写入链路。

use im_protocol::protocol::{UkUpdate, UkUpdates};

use crate::updates::computation::push_builder::build_updates_packet;
use crate::updates::traits::counters::{AccountSeqCounter, QtsCounter};
use crate::updates::traits::event_bus::UpdatesEventProducer;
use crate::updates::traits::message_stores::QtsMessageStore;
use crate::updates::types::{
    PushNotification, PushType, UpdateMessage, UpdatePartitionKey, UpdatesEvent,
    UpdatesStorageError, WriteQtsResult,
};
use crate::updates::write::{build_qts_event_id, qts_count_for_update};

/// QTS 写入输出。
#[derive(Debug, Clone)]
pub struct QtsWriteOutput {
    pub result: WriteQtsResult,
    pub message: UpdateMessage,
    pub packet: UkUpdates,
}

/// QTS 写入器。
#[derive(Debug, Clone)]
pub struct QtsWriter<QC, SC, QS, EP> {
    qts_counter: QC,
    seq_counter: SC,
    qts_store: QS,
    event_producer: EP,
}

impl<QC, SC, QS, EP> QtsWriter<QC, SC, QS, EP>
where
    QC: QtsCounter,
    SC: AccountSeqCounter,
    QS: QtsMessageStore,
    EP: UpdatesEventProducer,
{
    /// 构建 QTS 写入器。
    pub fn new(qts_counter: QC, seq_counter: SC, qts_store: QS, event_producer: EP) -> Self {
        Self {
            qts_counter,
            seq_counter,
            qts_store,
            event_producer,
        }
    }

    /// 执行一次 QTS 写入。
    ///
    /// 流程：
    /// 1. 原子分配 `qts` 与 `seq`；
    /// 2. 写入 QTS 消息存储；
    /// 3. 构建 `updates` 协议包；
    /// 4. 发布 `PushNotification(PushType::QtsUpdate)`。
    #[cfg_attr(
        feature = "otel",
        tracing::instrument(skip_all, fields(app_id, user_id))
    )]
    pub fn write_qts_update(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        date: i64,
        update: UkUpdate,
    ) -> Result<QtsWriteOutput, UpdatesStorageError> {
        let qts_partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let account_partition = UpdatePartitionKey::User { app_id, user_id };
        let qts_count = qts_count_for_update(&update);
        if qts_count <= 0 {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "qts_count must be positive for QTS authority updates, got {qts_count}"
            )));
        }
        let qts = self.qts_counter.advance_qts(qts_partition, qts_count)?;
        let seq = self.seq_counter.next_account_seq(account_partition)?;

        tracing::debug!(
            target: "updates.write.qts_writer",
            app_id,
            user_id,
            device_id,
            qts,
            seq,
            "write_qts_update allocated counters"
        );

        let message = UpdateMessage {
            app_id,
            channel_id: None,
            user_id,
            device_id,
            pts: 0,
            qts,
            seq,
            pts_count: 0,
            qts_count,
            target_device_id: Some(device_id),
            account_seq: Some(seq),
            delivery_seq: None,
            event_id: Some(build_qts_event_id(app_id, user_id, device_id, qts, seq)),
            update: update.clone(),
        };
        self.qts_store
            .append_qts_message(qts_partition, message.clone())?;

        let packet = build_updates_packet(vec![update], date, seq);

        self.event_producer
            .publish(UpdatesEvent::PushNotification(PushNotification {
                app_id,
                user_id,
                device_ids: vec![device_id],
                push_type: PushType::QtsUpdate,
                update_message: None,
                seq: Some(seq),
            }))?;

        tracing::debug!(
            target: "updates.write.qts_writer",
            app_id,
            user_id,
            device_id,
            qts,
            seq,
            "write_qts_update finished"
        );

        Ok(QtsWriteOutput {
            result: WriteQtsResult {
                app_id,
                user_id,
                device_id,
                qts,
                seq,
            },
            message,
            packet,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messaging::update_state::UpdateStateManager;
    use crate::updates::backends::memory::{
        MemoryQtsCounter, MemoryQtsMessageStore, MemorySeqCounter,
    };
    use crate::updates::computation::{
        build_fetched_slice_fields, get_difference::compute_get_difference_with_fetchers,
    };
    use crate::updates::event_bus::InMemoryBasuEventBus;
    use crate::updates::manager::UpdatesManager;
    use crate::updates::traits::counters::SeqCounter;
    use crate::updates::traits::event_bus::UpdatesEventConsumer;
    use crate::updates::types::{CleanupTaskType, UpdatesEvent};
    use im_protocol::protocol::{
        uk_update, uk_updates, updates_difference, updates_state, UpdateNewEncryptedMessageCtor,
        UpdateUserTypingCtor, UpdatesGetDifferenceRequest,
    };
    use serde_json::Value;
    use std::sync::Arc;

    #[derive(Debug, Clone, Copy)]
    struct FailingEventProducer;

    impl UpdatesEventProducer for FailingEventProducer {
        fn publish(&self, _event: UpdatesEvent) -> Result<(), UpdatesStorageError> {
            Err(UpdatesStorageError::Unavailable(
                "publish failed".to_string(),
            ))
        }
    }

    fn task_confirmed_qts(task: &crate::updates::types::CleanupTask) -> Option<i64> {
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

    fn non_qts_update() -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                user_id: 7,
                top_msg_id: None,
                action: None,
            })),
        }
    }

    #[test]
    fn qts_writer_writes_device_message_without_l1_seq_queue_and_publishes_push_notification() {
        let bus = InMemoryBasuEventBus::new();
        let writer = QtsWriter::new(
            MemoryQtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryQtsMessageStore::default(),
            bus.clone(),
        );

        let output = writer
            .write_qts_update(9, 42, 3, 100, qts_update())
            .expect("write should succeed");
        assert_eq!(output.result.qts, 1);
        assert_eq!(output.result.seq, 1);

        match output.packet.kind {
            Some(uk_updates::Kind::Updates(inner)) => {
                assert_eq!(inner.updates.len(), 1);
                assert_eq!(inner.date, 100);
                assert_eq!(inner.seq, 1);
            }
            other => panic!("unexpected packet kind: {:?}", other),
        }

        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.app_id, 9);
                assert_eq!(notification.user_id, 42);
                assert_eq!(notification.device_ids, vec![3]);
                assert_eq!(notification.push_type, PushType::QtsUpdate);
            }
            other => panic!("unexpected event: {:?}", other),
        }

        let account_partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        let persisted = writer
            .qts_store
            .list_qts_messages_since(device_partition, 0)
            .unwrap();
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].qts, 1);
        assert_eq!(persisted[0].seq, 1);
        assert_eq!(persisted[0].event_id.as_deref(), Some("qts:9:42:3:1:1"));

        let user_persisted = writer
            .qts_store
            .list_qts_messages_since(account_partition, 0)
            .unwrap();
        assert!(
            user_persisted.is_empty(),
            "QTS updates must be persisted in the Device partition, not the User partition"
        );
    }

    #[test]
    fn qts_writer_uses_device_partition_and_does_not_write_l1_queue() {
        let bus = InMemoryBasuEventBus::new();
        let writer = QtsWriter::new(
            MemoryQtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryQtsMessageStore::default(),
            bus.clone(),
        );

        let output = writer
            .write_qts_update(9, 42, 3, 100, qts_update())
            .expect("write should succeed");
        assert_eq!(output.result.qts, 1);
        assert_eq!(output.result.seq, 1);

        let user_partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target_device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };

        let device_messages = writer
            .qts_store
            .list_qts_messages_since(target_device_partition, 0)
            .unwrap();
        assert_eq!(device_messages.len(), 1);
        assert_eq!(device_messages[0].qts, 1);
        assert_eq!(device_messages[0].seq, 1);

        let user_messages = writer
            .qts_store
            .list_qts_messages_since(user_partition, 0)
            .unwrap();
        assert!(
            user_messages.is_empty(),
            "QTS is a device-level timeline and must not be persisted in the User partition"
        );

        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.app_id, 9);
                assert_eq!(notification.user_id, 42);
                assert_eq!(notification.device_ids, vec![3]);
                assert_eq!(notification.push_type, PushType::QtsUpdate);
                assert_eq!(notification.seq, Some(1));
            }
            other => panic!("unexpected event: {:?}", other),
        }
    }

    #[test]
    fn qts_writer_allocates_monotonic_qts_and_seq() {
        let writer = QtsWriter::new(
            MemoryQtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryQtsMessageStore::default(),
            InMemoryBasuEventBus::new(),
        );

        let first = writer
            .write_qts_update(9, 42, 3, 100, qts_update())
            .expect("first write should succeed");
        let second = writer
            .write_qts_update(9, 42, 3, 101, qts_update())
            .expect("second write should succeed");

        assert_eq!(first.result.qts, 1);
        assert_eq!(first.result.seq, 1);
        assert_eq!(second.result.qts, 2);
        assert_eq!(second.result.seq, 2);
    }

    #[test]
    fn qts_writer_allocates_account_seq_for_online_container() {
        let writer = QtsWriter::new(
            MemoryQtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryQtsMessageStore::default(),
            InMemoryBasuEventBus::new(),
        );
        let account_partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };

        writer
            .seq_counter
            .next_seq(account_partition)
            .expect("legacy seq should advance");
        writer
            .seq_counter
            .next_seq(account_partition)
            .expect("legacy seq should advance again");

        let output = writer
            .write_qts_update(9, 42, 3, 100, qts_update())
            .expect("write should succeed");

        assert_eq!(output.result.seq, 1);
        assert_eq!(output.message.seq, 1);
        match output.packet.kind {
            Some(uk_updates::Kind::Updates(inner)) => {
                assert_eq!(inner.seq, 1);
            }
            other => panic!("unexpected packet kind: {:?}", other),
        }
        assert_eq!(
            writer.seq_counter.current_seq(account_partition).unwrap(),
            2
        );
        assert_eq!(
            writer
                .seq_counter
                .current_account_seq(account_partition)
                .expect("account seq should be readable"),
            1
        );
    }

    #[test]
    fn qts_writer_advances_qts_by_update_qts_count() {
        let writer = QtsWriter::new(
            MemoryQtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryQtsMessageStore::default(),
            InMemoryBasuEventBus::new(),
        );
        let device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };

        let output = writer
            .write_qts_update(9, 42, 3, 100, qts_update())
            .expect("write should succeed");

        assert_eq!(output.result.qts, 1);
        assert_eq!(output.message.qts, 1);
        assert_eq!(output.message.qts_count, 1);
        assert_eq!(writer.qts_counter.current_qts(device_partition).unwrap(), 1);
    }

    #[test]
    fn qts_writer_does_not_advance_qts_for_zero_count_update() {
        let writer = QtsWriter::new(
            MemoryQtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryQtsMessageStore::default(),
            InMemoryBasuEventBus::new(),
        );
        let device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };

        let error = writer
            .write_qts_update(9, 42, 3, 100, non_qts_update())
            .expect_err("non-QTS update must not be accepted as a QTS authority log");

        assert!(
            format!("{error}").contains("qts_count"),
            "error should explain invalid QTS count: {error}"
        );
        assert_eq!(writer.qts_counter.current_qts(device_partition).unwrap(), 0);
        assert!(writer
            .qts_store
            .list_qts_messages_since(device_partition, 0)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn qts_writer_returns_error_when_event_publish_fails() {
        let writer = QtsWriter::new(
            MemoryQtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryQtsMessageStore::default(),
            FailingEventProducer,
        );

        let error = writer
            .write_qts_update(9, 42, 3, 100, qts_update())
            .expect_err("write should fail when event publishing fails");
        assert!(matches!(error, UpdatesStorageError::Unavailable(_)));
    }

    #[test]
    fn qts_write_confirm_and_cleanup_task_stay_consistent() {
        let writer = QtsWriter::new(
            MemoryQtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryQtsMessageStore::default(),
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
            writer.qts_counter.current_qts(device_partition).unwrap(),
            101,
            writer
                .seq_counter
                .current_account_seq(account_partition)
                .unwrap(),
            |from_qts| {
                let messages = writer
                    .qts_store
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
}
