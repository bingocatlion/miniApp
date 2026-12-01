//! QTS 写入链路。

use im_protocol::protocol::{UkUpdate, UkUpdates};

use crate::routing::update_state::UpdateStateManager;
#[cfg(feature = "postgres")]
use crate::updates::backends::diesel_unified_backend::DieselUpdatesBackend;
use crate::updates::backends::storage::UpdatesTraitBundle;
use crate::updates::computation::push_builder::build_updates_packet;
use crate::updates::traits::counters::{AccountSeqCounter, QtsCounter};
use crate::updates::traits::event_bus::UpdatesEventProducer;
use crate::updates::traits::message_stores::QtsMessageStore;
use crate::updates::types::{
    PushNotification, PushType, UpdateMessage, UpdatePartitionKey, UpdatesEvent,
    UpdatesStorageError, WriteQtsResult,
};

use super::{build_device_qts_message, qts_count_for_update};

/// Records positioned device updates through shared Updates storage.
pub struct DeviceQtsWriter<'a> {
    legacy: &'a UpdateStateManager,
    backend: Option<&'a UpdatesTraitBundle>,
    #[cfg(feature = "postgres")]
    postgres: Option<&'a DieselUpdatesBackend>,
}

impl<'a> DeviceQtsWriter<'a> {
    /// Borrows the storage selected by the caller's Updates reader.
    pub fn new(legacy: &'a UpdateStateManager, backend: Option<&'a UpdatesTraitBundle>) -> Self {
        Self {
            legacy,
            backend,
            #[cfg(feature = "postgres")]
            postgres: None,
        }
    }

    /// Uses native transactions when the journal and counter stores share PostgreSQL.
    #[cfg(feature = "postgres")]
    pub fn with_postgres(mut self, postgres: Option<&'a DieselUpdatesBackend>) -> Self {
        self.postgres = postgres;
        self
    }

    /// Preserves the device, QTS and account SEQ of an already positioned update.
    pub fn prepare(position: WriteQtsResult, update: UkUpdate) -> UpdateMessage {
        build_device_qts_message(position, update)
    }

    /// Records the positioned update for the direct compatibility path.
    pub fn record(&self, message: &UpdateMessage) -> Result<(), UpdatesStorageError> {
        let (app_id, user_id, device_id, qts) = (
            message.app_id,
            message.user_id,
            message.device_id,
            message.qts,
        );
        if let Some(backend) = self.backend {
            let partition = UpdatePartitionKey::Device {
                app_id,
                user_id,
                device_id,
            };
            #[cfg(feature = "postgres")]
            if let Some(postgres) = self.postgres {
                return postgres
                    .apply_fixed_update(partition, message, None)
                    .map(|_| ());
            }
            if let Err(error) = backend.qts_counter.advance_qts_to(partition, qts) {
                tracing::error!(app_id, user_id, device_id, qts, %error, "advance device QTS failed");
            }
            backend
                .qts_message_store
                .append_qts_message(partition, message.clone())?;
        } else {
            self.legacy.record_qts_update_for_app_device(
                app_id,
                user_id,
                device_id,
                qts,
                message.update.clone(),
            );
        }
        tracing::debug!(
            app_id,
            user_id,
            device_id,
            qts,
            "recorded device QTS update"
        );
        Ok(())
    }

    /// Converts a write event into the existing device-targeted online push shape.
    pub fn into_notification(mut message: UpdateMessage) -> PushNotification {
        message.pts_count = 1;
        message.qts_count = 0;
        message.target_device_id = None;
        message.account_seq = None;
        message.event_id = None;
        PushNotification {
            app_id: message.app_id,
            user_id: message.user_id,
            device_ids: vec![message.device_id],
            push_type: PushType::QtsUpdate,
            seq: Some(message.seq),
            update_message: Some(message),
        }
    }
}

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

        let result = WriteQtsResult {
            app_id,
            user_id,
            device_id,
            qts,
            seq,
        };
        let mut message = build_device_qts_message(result, update.clone());
        message.account_seq = Some(seq);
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
            result,
            message,
            packet,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::backends::memory::{
        MemoryQtsCounter, MemoryQtsMessageStore, MemorySeqCounter,
    };
    use crate::updates::backends::storage::UpdatesStorage;
    use crate::updates::config::{UpdatesConfig, UpdatesStorageBackend};
    use crate::updates::event_bus::InMemoryBasuEventBus;
    use crate::updates::traits::counters::SeqCounter;
    use crate::updates::traits::event_bus::UpdatesEventConsumer;
    use crate::updates::types::UpdatesEvent;
    use im_protocol::protocol::{
        uk_update, uk_updates, UpdateNewEncryptedMessageCtor, UpdateUserTypingCtor,
    };

    /// Direct persistence uses the full event and the device's exact scope.
    #[test]
    fn should_record_positioned_qts_without_the_platform_server() {
        let state = UpdateStateManager::new();
        let backend = UpdatesStorage::new(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            ..Default::default()
        })
        .build_trait_bundle()
        .unwrap();
        let writer = DeviceQtsWriter::new(&state, Some(&backend));
        let update = qts_update();
        let message = DeviceQtsWriter::prepare(
            WriteQtsResult {
                app_id: 9,
                user_id: 42,
                device_id: 7,
                qts: 1,
                seq: 15,
            },
            update.clone(),
        );
        let partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };

        writer.record(&message).unwrap();

        assert_eq!(backend.qts_counter.current_qts(partition).unwrap(), 1);
        let stored = backend
            .qts_message_store
            .list_qts_messages_since(partition, 0)
            .unwrap();
        assert_eq!(stored.len(), 1);
        let stored = &stored[0];
        assert_eq!((stored.qts, stored.seq, stored.qts_count), (1, 15, 1));
        assert_eq!(stored.target_device_id, Some(7));
        assert_eq!(stored.account_seq, Some(15));
        assert_eq!(stored.event_id.as_deref(), Some("qts:9:42:7:1:15"));
        assert_eq!(stored.update, update);

        let other = UpdatePartitionKey::Device {
            app_id: 10,
            user_id: 42,
            device_id: 7,
        };
        assert_eq!(backend.qts_counter.current_qts(other).unwrap(), 0);
        assert!(backend
            .qts_message_store
            .list_qts_messages_since(other, 0)
            .unwrap()
            .is_empty());

        let notification = DeviceQtsWriter::into_notification(message);
        assert_eq!(notification.push_type, PushType::QtsUpdate);
        assert_eq!(notification.device_ids, vec![7]);
        assert_eq!(notification.seq, Some(15));
        let payload = notification.update_message.unwrap();
        assert_eq!(
            (payload.qts, payload.pts_count, payload.qts_count),
            (1, 1, 0)
        );
        assert_eq!(payload.target_device_id, None);
        assert_eq!(payload.account_seq, None);
        assert_eq!(payload.event_id, None);
        assert_eq!(payload.update, update);
    }

    #[derive(Debug, Clone, Copy)]
    struct FailingEventProducer;

    impl UpdatesEventProducer for FailingEventProducer {
        fn publish(&self, _event: UpdatesEvent) -> Result<(), UpdatesStorageError> {
            Err(UpdatesStorageError::Unavailable(
                "publish failed".to_string(),
            ))
        }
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
}
