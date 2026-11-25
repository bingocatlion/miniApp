//! PTS 写入链路。

use im_protocol::protocol::{UkUpdate, UkUpdates};

use crate::updates::computation::push_builder::build_updates_packet;
use crate::updates::traits::counters::{AccountSeqCounter, PtsCounter};
use crate::updates::traits::event_bus::UpdatesEventProducer;
use crate::updates::traits::message_stores::PtsMessageStore;
use crate::updates::types::{
    PushNotification, PushType, UpdateMessage, UpdatePartitionKey, UpdatesEvent,
    UpdatesStorageError, WritePtsResult,
};
use crate::updates::write::{build_pts_event_id, pts_count_for_update};

/// PTS 写入输出。
#[derive(Debug, Clone)]
pub struct PtsWriteOutput {
    pub result: WritePtsResult,
    pub message: UpdateMessage,
    pub packet: UkUpdates,
}

/// PTS 写入器。
#[derive(Debug, Clone)]
pub struct PtsWriter<PC, SC, PS, EP> {
    pts_counter: PC,
    seq_counter: SC,
    pts_store: PS,
    event_producer: EP,
}

impl<PC, SC, PS, EP> PtsWriter<PC, SC, PS, EP>
where
    PC: PtsCounter,
    SC: AccountSeqCounter,
    PS: PtsMessageStore,
    EP: UpdatesEventProducer,
{
    /// 构建 PTS 写入器。
    pub fn new(pts_counter: PC, seq_counter: SC, pts_store: PS, event_producer: EP) -> Self {
        Self {
            pts_counter,
            seq_counter,
            pts_store,
            event_producer,
        }
    }

    /// 执行一次 PTS 写入。
    ///
    /// 流程：
    /// 1. 原子分配 `pts` 与 `seq`；
    /// 2. 写入 PTS 消息存储；
    /// 3. 构建 `updates` 协议包；
    /// 4. 发布 `PushNotification(PushType::PtsUpdate)`。
    #[cfg_attr(
        feature = "otel",
        tracing::instrument(skip_all, fields(app_id, user_id))
    )]
    pub fn write_pts_update(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        date: i64,
        update: UkUpdate,
    ) -> Result<PtsWriteOutput, UpdatesStorageError> {
        let partition = UpdatePartitionKey::User { app_id, user_id };
        let pts_count = pts_count_for_update(&update);
        if pts_count <= 0 {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "pts_count must be positive for PTS authority updates, got {pts_count}"
            )));
        }
        let pts = self.pts_counter.advance_pts(partition, pts_count)?;
        let seq = self.seq_counter.next_account_seq(partition)?;

        tracing::debug!(
            target: "updates.write.pts_writer",
            app_id,
            user_id,
            device_id,
            pts,
            seq,
            "write_pts_update allocated counters"
        );

        let message = UpdateMessage {
            app_id,
            channel_id: None,
            user_id,
            device_id,
            pts,
            qts: 0,
            seq,
            pts_count,
            qts_count: 0,
            target_device_id: None,
            account_seq: Some(seq),
            delivery_seq: None,
            event_id: Some(build_pts_event_id(app_id, user_id, device_id, pts, seq)),
            update: update.clone(),
        };
        self.pts_store
            .append_pts_message(partition, message.clone())?;

        let packet = build_updates_packet(vec![update], date, seq);
        self.event_producer
            .publish(UpdatesEvent::PushNotification(PushNotification {
                app_id,
                user_id,
                device_ids: Vec::new(),
                push_type: PushType::PtsUpdate,
                update_message: None,
                seq: Some(seq),
            }))?;

        tracing::debug!(
            target: "updates.write.pts_writer",
            app_id,
            user_id,
            device_id,
            pts,
            seq,
            "write_pts_update finished"
        );

        Ok(PtsWriteOutput {
            result: WritePtsResult {
                app_id,
                user_id,
                device_id,
                pts,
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
    use crate::updates::backends::memory::{
        MemoryPtsCounter, MemoryPtsMessageStore, MemorySeqCounter,
    };
    use crate::updates::computation::{
        build_fetched_slice_fields, get_difference::compute_get_difference_with_fetchers,
    };
    use crate::updates::event_bus::InMemoryBasuEventBus;
    use crate::updates::traits::counters::{AccountSeqCounter, SeqCounter};
    use crate::updates::traits::event_bus::UpdatesEventConsumer;
    use crate::updates::types::UpdatesEvent;
    use im_protocol::protocol::{
        uk_update, uk_updates, updates_difference, updates_state, UpdateDeleteMessagesCtor,
        UpdateNewMessageCtor, UpdateUserTypingCtor, UpdatesGetDifferenceRequest,
    };

    #[derive(Debug, Clone, Copy)]
    struct FailingEventProducer;

    impl UpdatesEventProducer for FailingEventProducer {
        fn publish(&self, _event: UpdatesEvent) -> Result<(), UpdatesStorageError> {
            Err(UpdatesStorageError::Unavailable(
                "publish failed".to_string(),
            ))
        }
    }

    fn pts_update_with_count(pts_count: i32) -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                message: None,
                pts: 0,
                pts_count,
            })),
        }
    }

    fn typing_update() -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                user_id: 7,
                top_msg_id: None,
                action: None,
            })),
        }
    }

    #[test]
    fn pts_writer_writes_message_without_l1_seq_queue_and_publishes_broadcast_notification() {
        let bus = InMemoryBasuEventBus::new();
        let writer = PtsWriter::new(
            MemoryPtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryPtsMessageStore::default(),
            bus.clone(),
        );

        let output = writer
            .write_pts_update(9, 42, 3, 100, pts_update_with_count(1))
            .expect("write should succeed");
        assert_eq!(output.result.pts, 1);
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
                assert_eq!(notification.device_ids, Vec::<i64>::new());
                assert_eq!(notification.push_type, PushType::PtsUpdate);
            }
            other => panic!("unexpected event: {:?}", other),
        }

        let user_partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let persisted = writer
            .pts_store
            .list_pts_messages_since(user_partition, 0)
            .unwrap();
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].pts, 1);
        assert_eq!(persisted[0].seq, 1);
        assert_eq!(persisted[0].event_id.as_deref(), Some("pts:9:42:3:1:1"));
    }

    #[test]
    fn pts_writer_allocates_monotonic_pts_and_seq() {
        let writer = PtsWriter::new(
            MemoryPtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryPtsMessageStore::default(),
            InMemoryBasuEventBus::new(),
        );

        let first = writer
            .write_pts_update(9, 42, 3, 100, pts_update_with_count(1))
            .expect("first write should succeed");
        let second = writer
            .write_pts_update(9, 42, 3, 101, pts_update_with_count(1))
            .expect("second write should succeed");

        assert_eq!(first.result.pts, 1);
        assert_eq!(first.result.seq, 1);
        assert_eq!(second.result.pts, 2);
        assert_eq!(second.result.seq, 2);
    }

    #[test]
    fn pts_writer_allocates_account_seq_for_online_container() {
        let writer = PtsWriter::new(
            MemoryPtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryPtsMessageStore::default(),
            InMemoryBasuEventBus::new(),
        );
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };

        writer
            .seq_counter
            .next_seq(partition)
            .expect("legacy seq should advance");
        writer
            .seq_counter
            .next_seq(partition)
            .expect("legacy seq should advance again");

        let output = writer
            .write_pts_update(9, 42, 3, 100, pts_update_with_count(1))
            .expect("write should succeed");

        assert_eq!(output.result.seq, 1);
        assert_eq!(output.message.seq, 1);
        match output.packet.kind {
            Some(uk_updates::Kind::Updates(inner)) => {
                assert_eq!(inner.seq, 1);
            }
            other => panic!("unexpected packet kind: {:?}", other),
        }
        assert_eq!(writer.seq_counter.current_seq(partition).unwrap(), 2);
        assert_eq!(
            writer
                .seq_counter
                .current_account_seq(partition)
                .expect("account seq should be readable"),
            1
        );
    }

    #[test]
    fn pts_writer_advances_pts_by_update_pts_count() {
        let writer = PtsWriter::new(
            MemoryPtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryPtsMessageStore::default(),
            InMemoryBasuEventBus::new(),
        );
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateDeleteMessages(
                UpdateDeleteMessagesCtor {
                    messages: vec![7, 8, 9],
                    pts: 0,
                    pts_count: 3,
                    app_id: Some(9),
                },
            )),
        };

        let output = writer
            .write_pts_update(9, 42, 3, 100, update)
            .expect("write should succeed");

        assert_eq!(output.result.pts, 3);
        assert_eq!(output.message.pts, 3);
        assert_eq!(output.message.pts_count, 3);
        assert_eq!(
            writer
                .pts_counter
                .current_pts(UpdatePartitionKey::User {
                    app_id: 9,
                    user_id: 42
                })
                .unwrap(),
            3
        );
    }

    #[test]
    fn pts_writer_does_not_advance_pts_for_zero_count_update() {
        let writer = PtsWriter::new(
            MemoryPtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryPtsMessageStore::default(),
            InMemoryBasuEventBus::new(),
        );
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };

        let error = writer
            .write_pts_update(9, 42, 3, 100, typing_update())
            .expect_err("typing update must not be accepted as a PTS authority log");

        assert!(
            format!("{error}").contains("pts_count"),
            "error should explain invalid PTS count: {error}"
        );
        assert_eq!(writer.pts_counter.current_pts(partition).unwrap(), 0);
        assert!(writer
            .pts_store
            .list_pts_messages_since(partition, 0)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn pts_writer_returns_error_when_event_publish_fails() {
        let writer = PtsWriter::new(
            MemoryPtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryPtsMessageStore::default(),
            FailingEventProducer,
        );

        let error = writer
            .write_pts_update(9, 42, 3, 100, pts_update_with_count(1))
            .expect_err("write should fail when event publishing fails");
        assert!(matches!(error, UpdatesStorageError::Unavailable(_)));
    }

    #[test]
    fn pts_writer_output_stays_consistent_with_get_difference() {
        let writer = PtsWriter::new(
            MemoryPtsCounter::default(),
            MemorySeqCounter::default(),
            MemoryPtsMessageStore::default(),
            InMemoryBasuEventBus::new(),
        );

        writer
            .write_pts_update(9, 42, 3, 100, pts_update_with_count(1))
            .expect("first write should succeed");
        writer
            .write_pts_update(9, 42, 3, 101, pts_update_with_count(1))
            .expect("second write should succeed");

        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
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
            writer.pts_counter.current_pts(partition).unwrap(),
            0,
            101,
            writer.seq_counter.current_account_seq(partition).unwrap(),
            |_from_qts| build_fetched_slice_fields(None, false, Vec::new()),
            |from_pts| {
                let messages = writer
                    .pts_store
                    .list_pts_messages_since(partition, from_pts)
                    .unwrap();
                let earliest_pts = messages.first().map(|message| message.pts);
                let has_gap = earliest_pts
                    .map(|pts| pts > from_pts.saturating_add(1))
                    .unwrap_or(false);
                let updates = messages.into_iter().map(|message| message.update).collect();
                build_fetched_slice_fields(earliest_pts, has_gap, updates)
            },
        )
        .expect("difference should succeed");

        match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(inner)) => {
                assert_eq!(inner.other_updates.len(), 2);
                let state = inner.state.expect("difference should carry final state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(value)) => {
                        assert_eq!(value.pts, 2);
                        assert_eq!(value.qts, 0);
                        assert_eq!(value.seq, 2);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }
}
