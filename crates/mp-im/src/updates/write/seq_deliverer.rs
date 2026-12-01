//! Seq 投递链路。

use im_protocol::protocol::{UkUpdate, UkUpdates};

#[cfg(feature = "postgres")]
use crate::updates::backends::diesel_unified_backend::DieselUpdatesBackend;
use crate::updates::computation::push_builder::{
    build_updates_combined_packet, build_updates_packet,
};
use crate::updates::traits::counters::DeliverySeqCounter;
use crate::updates::traits::event_bus::UpdatesEventProducer;
use crate::updates::traits::seq_queue::SeqQueueStore;
use crate::updates::types::{
    PushNotification, PushType, UpdateMessage, UpdatePartitionKey, UpdatesEvent,
    UpdatesStorageError,
};
use crate::updates::write::build_device_seq_event_id;

/// Seq 投递输出。
#[derive(Debug, Clone)]
pub struct SeqDeliverOutput {
    pub seq_start: i64,
    pub seq: i64,
    pub packet: UkUpdates,
    pub enqueued_messages: Vec<UpdateMessage>,
}

impl SeqDeliverOutput {
    /// Uses the first committed row and the last covered position for the online notification.
    pub(crate) fn notification(&self, app_id: i64, user_id: i64, device_id: i64) -> UpdatesEvent {
        UpdatesEvent::PushNotification(PushNotification {
            app_id,
            user_id,
            device_ids: vec![device_id],
            push_type: PushType::DeviceSeqUpdate,
            update_message: self.enqueued_messages.first().cloned(),
            seq: Some(self.seq),
        })
    }
}

/// Requires a nonempty batch representable by the device sequence counter.
pub(crate) fn device_seq_batch_len(updates: &[UkUpdate]) -> Result<i64, UpdatesStorageError> {
    if updates.is_empty() {
        return Err(UpdatesStorageError::QueryFailed("updates is empty".into()));
    }
    i64::try_from(updates.len())
        .map_err(|_| UpdatesStorageError::QueryFailed("too many updates in batch".into()))
}

/// Derives the first position of a nonempty reservation.
pub(crate) fn delivery_seq_start(seq: i64, count: i64) -> Option<i64> {
    seq.checked_sub(count - 1).filter(|start| *start > 0)
}

/// Builds the same packet and per-row metadata for every queue backend.
pub(crate) fn prepare_device_seq(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    date: i64,
    updates: Vec<UkUpdate>,
    seq_start: i64,
    seq: i64,
) -> SeqDeliverOutput {
    let protocol_seq = 0;
    let packet = if updates.len() == 1 {
        build_updates_packet(updates.clone(), date, protocol_seq)
    } else {
        build_updates_combined_packet(updates.clone(), date, protocol_seq, protocol_seq)
    };
    let enqueued_messages = updates
        .into_iter()
        .enumerate()
        .map(|(index, update)| {
            let position = seq_start + index as i64;
            UpdateMessage {
                app_id,
                channel_id: None,
                user_id,
                device_id,
                pts: 0,
                qts: 0,
                seq: position,
                pts_count: 0,
                qts_count: 0,
                target_device_id: Some(device_id),
                account_seq: None,
                delivery_seq: Some(position),
                event_id: Some(build_device_seq_event_id(
                    app_id, user_id, device_id, position,
                )),
                update,
            }
        })
        .collect();
    SeqDeliverOutput {
        seq_start,
        seq,
        packet,
        enqueued_messages,
    }
}

/// Seq 投递器。
#[derive(Debug, Clone)]
pub struct SeqDeliverer<SC, QS, EP> {
    seq_counter: SC,
    seq_queue_store: QS,
    event_producer: EP,
}

impl<SC, QS, EP> SeqDeliverer<SC, QS, EP>
where
    SC: DeliverySeqCounter,
    QS: SeqQueueStore,
    EP: UpdatesEventProducer,
{
    /// 构建 Seq 投递器。
    pub fn new(seq_counter: SC, seq_queue_store: QS, event_producer: EP) -> Self {
        Self {
            seq_counter,
            seq_queue_store,
            event_producer,
        }
    }

    /// Commits a direct device batch with its native counter, then publishes its notification.
    #[cfg(feature = "postgres")]
    pub fn deliver_on_postgres(
        &self,
        postgres: &DieselUpdatesBackend,
        key: UpdatePartitionKey,
        date: i64,
        updates: Vec<UkUpdate>,
    ) -> Result<SeqDeliverOutput, UpdatesStorageError> {
        let UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        } = key
        else {
            return Err(UpdatesStorageError::QueryFailed(
                "device sequence requires a device partition".into(),
            ));
        };
        let output = postgres
            .persist_device_seq(key, date, None, &updates)?
            .ok_or_else(|| {
                UpdatesStorageError::QueryFailed("direct device sequence was deduplicated".into())
            })?;
        self.event_producer
            .publish(output.notification(app_id, user_id, device_id))?;
        Ok(output)
    }

    /// 投递更新到设备 seq 队列并发布推送事件。
    ///
    /// 流程：
    /// 1. 分配连续 `seq` 区间；
    /// 2. 构建 `updates` 或 `updatesCombined` 协议包；
    /// 3. 写入 `seq_queue`；
    /// 4. 发布 `PushNotification(PushType::DeviceSeqUpdate)`。
    #[cfg_attr(
        feature = "otel",
        tracing::instrument(skip_all, fields(app_id, user_id, device_id))
    )]
    pub fn deliver(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        date: i64,
        updates: Vec<UkUpdate>,
    ) -> Result<SeqDeliverOutput, UpdatesStorageError> {
        let updates_len = device_seq_batch_len(&updates)?;
        let device_partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let seq = self
            .seq_counter
            .advance_delivery_seq(device_partition, updates_len)?;
        let seq_start = delivery_seq_start(seq, updates_len).ok_or_else(|| {
            UpdatesStorageError::QueryFailed("invalid delivery sequence range".into())
        })?;

        tracing::debug!(
            target: "updates.write.seq_deliverer",
            app_id,
            user_id,
            device_id,
            seq_start,
            seq,
            updates_count = updates_len,
            "deliver allocated seq range"
        );

        let output = prepare_device_seq(app_id, user_id, device_id, date, updates, seq_start, seq);
        for message in &output.enqueued_messages {
            self.seq_queue_store
                .enqueue(device_partition, message.clone())?;
        }

        self.event_producer
            .publish(output.notification(app_id, user_id, device_id))?;

        tracing::debug!(
            target: "updates.write.seq_deliverer",
            app_id,
            user_id,
            device_id,
            seq_start,
            seq,
            updates_count = updates_len,
            "deliver finished"
        );

        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::backends::memory::{MemorySeqCounter, MemorySeqQueueStore};
    use crate::updates::event_bus::InMemoryBasuEventBus;
    use crate::updates::traits::counters::{AccountSeqCounter, DeliverySeqCounter};
    use crate::updates::traits::event_bus::UpdatesEventConsumer;
    use crate::updates::types::UpdatesEvent;
    use im_protocol::protocol::{uk_update, uk_updates, UpdateUserTypingCtor};
    use std::sync::atomic::{AtomicI64, Ordering};

    /// Models a second writer taking the next ID after the first reservation.
    #[derive(Default)]
    struct InterleavedCounter {
        counter: MemorySeqCounter,
        competing_seq: AtomicI64,
    }

    impl DeliverySeqCounter for InterleavedCounter {
        fn next_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            let seq = self.counter.next_delivery_seq(key)?;
            if seq == 1 {
                self.competing_seq
                    .store(self.counter.next_delivery_seq(key)?, Ordering::Relaxed);
            }
            Ok(seq)
        }

        fn advance_delivery_seq(
            &self,
            key: UpdatePartitionKey,
            count: i64,
        ) -> Result<i64, UpdatesStorageError> {
            let end = self.counter.advance_delivery_seq(key, count)?;
            self.competing_seq
                .store(self.counter.next_delivery_seq(key)?, Ordering::Relaxed);
            Ok(end)
        }

        fn current_delivery_seq(
            &self,
            key: UpdatePartitionKey,
        ) -> Result<i64, UpdatesStorageError> {
            self.counter.current_delivery_seq(key)
        }

        fn reset_delivery_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
            self.counter.reset_delivery_seq(key)
        }
    }

    /// A batch cannot write a delivery sequence already reserved by a competing writer.
    #[test]
    fn should_reserve_the_batch_before_a_competing_device_writer() {
        let deliverer = SeqDeliverer::new(
            InterleavedCounter::default(),
            MemorySeqQueueStore::default(),
            InMemoryBasuEventBus::new(),
        );
        let output = deliverer
            .deliver(9, 42, 3, 100, vec![UkUpdate { kind: None }; 2])
            .unwrap();
        let competing = deliverer.seq_counter.competing_seq.load(Ordering::Relaxed);
        assert!(competing > 0);
        assert!(
            !(output.seq_start..=output.seq).contains(&competing),
            "batch range {}..={} overlaps competing sequence {competing}",
            output.seq_start,
            output.seq,
        );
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

    #[test]
    fn seq_deliverer_single_update_builds_updates_packet_and_enqueues_only_target_device() {
        let bus = InMemoryBasuEventBus::new();
        let deliverer = SeqDeliverer::new(
            MemorySeqCounter::default(),
            MemorySeqQueueStore::default(),
            bus.clone(),
        );

        let output = deliverer
            .deliver(9, 42, 3, 100, vec![UkUpdate { kind: None }])
            .expect("deliver should succeed");
        assert_eq!(output.seq_start, 1);
        assert_eq!(output.seq, 1);
        assert_eq!(output.enqueued_messages.len(), 1);
        assert_eq!(output.enqueued_messages[0].seq, 1);
        assert_eq!(
            output.enqueued_messages[0].event_id.as_deref(),
            Some("device_seq:9:42:3:1")
        );

        match output.packet.kind {
            Some(uk_updates::Kind::Updates(inner)) => {
                assert_eq!(inner.updates.len(), 1);
                assert_eq!(inner.date, 100);
                assert_eq!(inner.seq, 0);
            }
            other => panic!("unexpected packet kind: {:?}", other),
        }

        let user_partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target_device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        let other_device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 4,
        };
        let user_queued = deliverer
            .seq_queue_store
            .dequeue_batch(user_partition, 10)
            .unwrap();
        assert!(
            user_queued.is_empty(),
            "L1 device-directed updates must not be enqueued in the User partition"
        );
        let queued = deliverer
            .seq_queue_store
            .dequeue_batch(target_device_partition, 10)
            .unwrap();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].seq, 1);
        let other_queued = deliverer
            .seq_queue_store
            .dequeue_batch(other_device_partition, 10)
            .unwrap();
        assert!(
            other_queued.is_empty(),
            "L1 device-directed updates must not be visible to other devices"
        );

        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.device_ids, vec![3]);
                assert_eq!(notification.push_type, PushType::DeviceSeqUpdate);
            }
            other => panic!("unexpected event: {:?}", other),
        }
    }

    #[test]
    fn seq_deliverer_push_notification_carries_l1_payload() {
        let bus = InMemoryBasuEventBus::new();
        let deliverer = SeqDeliverer::new(
            MemorySeqCounter::default(),
            MemorySeqQueueStore::default(),
            bus.clone(),
        );
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                user_id: 42,
                top_msg_id: Some(7),
                action: None,
            })),
        };

        deliverer
            .deliver(9, 42, 3, 100, vec![update.clone()])
            .expect("deliver should succeed");

        let batch = bus.poll_batch(10).expect("poll generated push events");
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.device_ids, vec![3]);
                assert_eq!(notification.push_type, PushType::DeviceSeqUpdate);
                let message = notification
                    .update_message
                    .as_ref()
                    .expect("L1 push notification must carry real payload");
                assert_eq!(message.update.kind, update.kind);
                assert_eq!(message.target_device_id, Some(3));
                assert_eq!(message.delivery_seq, Some(1));
                assert_eq!(notification.seq, Some(1));
            }
            other => panic!("unexpected event: {:?}", other),
        }
    }

    #[test]
    fn seq_deliverer_packet_does_not_expose_delivery_seq_as_protocol_seq() {
        let bus = InMemoryBasuEventBus::new();
        let deliverer = SeqDeliverer::new(
            MemorySeqCounter::default(),
            MemorySeqQueueStore::default(),
            bus,
        );
        let output = deliverer
            .deliver(
                9,
                42,
                3,
                100,
                vec![UkUpdate {
                    kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                        user_id: 42,
                        top_msg_id: None,
                        action: None,
                    })),
                }],
            )
            .expect("deliver should succeed");

        assert_eq!(output.seq, 1, "delivery_seq is still allocated for L1 ACK");
        match output.packet.kind {
            Some(uk_updates::Kind::Updates(inner)) => {
                assert_eq!(inner.updates.len(), 1);
                assert_eq!(
                    inner.seq, 0,
                    "L1 delivery_seq must not be exposed as protocol Updates.seq"
                );
            }
            other => panic!("unexpected packet kind: {:?}", other),
        }
    }

    #[test]
    fn seq_deliverer_advances_delivery_seq_without_advancing_account_seq() {
        let deliverer = SeqDeliverer::new(
            MemorySeqCounter::default(),
            MemorySeqQueueStore::default(),
            InMemoryBasuEventBus::new(),
        );
        let account_partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let delivery_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };

        let output = deliverer
            .deliver(9, 42, 3, 100, vec![UkUpdate { kind: None }])
            .expect("deliver should succeed");

        assert_eq!(output.seq, 1);
        assert_eq!(
            deliverer
                .seq_counter
                .current_delivery_seq(delivery_partition)
                .unwrap(),
            1,
            "L1 delivery must allocate device-scoped DeliverySeqCounter"
        );
        assert_eq!(
            deliverer
                .seq_counter
                .current_delivery_seq(account_partition)
                .unwrap(),
            0,
            "L1 delivery must not allocate delivery seq on account partition"
        );
        assert_eq!(
            deliverer
                .seq_counter
                .current_account_seq(account_partition)
                .unwrap(),
            0,
            "L1 delivery must not advance protocol account_seq"
        );
    }

    #[test]
    fn seq_deliverer_multiple_updates_builds_combined_packet_and_enqueues_range() {
        let deliverer = SeqDeliverer::new(
            MemorySeqCounter::default(),
            MemorySeqQueueStore::default(),
            InMemoryBasuEventBus::new(),
        );

        let output = deliverer
            .deliver(
                9,
                42,
                3,
                100,
                vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
            )
            .expect("deliver should succeed");
        assert_eq!(output.seq_start, 1);
        assert_eq!(output.seq, 2);
        assert_eq!(output.enqueued_messages.len(), 2);
        assert_eq!(output.enqueued_messages[0].seq, 1);
        assert_eq!(output.enqueued_messages[1].seq, 2);

        match output.packet.kind {
            Some(uk_updates::Kind::UpdatesCombined(inner)) => {
                assert_eq!(inner.updates.len(), 2);
                assert_eq!(inner.date, 100);
                assert_eq!(inner.seq_start, 0);
                assert_eq!(inner.seq, 0);
            }
            other => panic!("unexpected packet kind: {:?}", other),
        }
    }

    #[test]
    fn seq_deliverer_rejects_empty_updates() {
        let deliverer = SeqDeliverer::new(
            MemorySeqCounter::default(),
            MemorySeqQueueStore::default(),
            InMemoryBasuEventBus::new(),
        );

        let error = deliverer
            .deliver(9, 42, 3, 100, Vec::new())
            .expect_err("empty updates should be rejected");
        assert!(matches!(error, UpdatesStorageError::QueryFailed(_)));
    }

    #[test]
    fn seq_deliverer_returns_error_when_event_publish_fails() {
        let deliverer = SeqDeliverer::new(
            MemorySeqCounter::default(),
            MemorySeqQueueStore::default(),
            FailingEventProducer,
        );

        let error = deliverer
            .deliver(9, 42, 3, 100, vec![UkUpdate { kind: None }])
            .expect_err("deliver should fail when publish fails");
        assert!(matches!(error, UpdatesStorageError::Unavailable(_)));
    }
}
