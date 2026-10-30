//! 频道 PTS 写入链路。

use im_protocol::protocol::UkUpdate;

use crate::updates::traits::counters::PtsCounter;
use crate::updates::traits::message_stores::ChannelMessageStore;
use crate::updates::types::{
    UpdateMessage, UpdatePartitionKey, UpdatesStorageError, WriteChannelResult,
};
use crate::updates::write::{build_channel_event_id, pts_count_for_update};

/// 超级群实时分发阈值（成员数 < 2000 走实时推送）。
pub const SUPERGROUP_REALTIME_THRESHOLD: usize = 2000;

/// 超级群分发模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupergroupDispatchMode {
    Realtime,
    Channel,
}

/// 超级群阈值切换决策（仅作用于新消息）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupergroupModeSwitchDecision {
    pub previous_mode: SupergroupDispatchMode,
    pub current_mode: SupergroupDispatchMode,
    pub crossed_threshold: bool,
    pub migrate_history: bool,
}

/// 频道写入输出。
#[derive(Debug, Clone)]
pub struct ChannelWriteOutput {
    pub result: WriteChannelResult,
    pub message: UpdateMessage,
}

/// 频道写入器。
#[derive(Debug, Clone)]
pub struct ChannelWriter<PC, CS> {
    pts_counter: PC,
    channel_store: CS,
}

impl<PC, CS> ChannelWriter<PC, CS>
where
    PC: PtsCounter,
    CS: ChannelMessageStore,
{
    /// 根据超级群成员数选择分发模式。
    pub fn select_supergroup_dispatch_mode(member_count: usize) -> SupergroupDispatchMode {
        Self::select_supergroup_dispatch_mode_with_threshold(
            member_count,
            SUPERGROUP_REALTIME_THRESHOLD,
        )
    }

    /// 根据配置阈值选择超级群分发模式。
    pub fn select_supergroup_dispatch_mode_with_threshold(
        member_count: usize,
        threshold: usize,
    ) -> SupergroupDispatchMode {
        if member_count < threshold.max(1) {
            SupergroupDispatchMode::Realtime
        } else {
            SupergroupDispatchMode::Channel
        }
    }

    /// 超级群跨阈值切换决策：
    /// - 新消息按当前成员数对应模式分发；
    /// - 历史消息不做迁移（`migrate_history=false`）。
    pub fn resolve_supergroup_mode_switch(
        previous_member_count: usize,
        current_member_count: usize,
    ) -> SupergroupModeSwitchDecision {
        Self::resolve_supergroup_mode_switch_with_threshold(
            previous_member_count,
            current_member_count,
            SUPERGROUP_REALTIME_THRESHOLD,
        )
    }

    /// 使用配置阈值计算超级群跨阈值切换决策。
    pub fn resolve_supergroup_mode_switch_with_threshold(
        previous_member_count: usize,
        current_member_count: usize,
        threshold: usize,
    ) -> SupergroupModeSwitchDecision {
        let previous_mode =
            Self::select_supergroup_dispatch_mode_with_threshold(previous_member_count, threshold);
        let current_mode =
            Self::select_supergroup_dispatch_mode_with_threshold(current_member_count, threshold);
        SupergroupModeSwitchDecision {
            previous_mode,
            current_mode,
            crossed_threshold: previous_mode != current_mode,
            migrate_history: false,
        }
    }

    /// 构建频道写入器。
    pub fn new(pts_counter: PC, channel_store: CS) -> Self {
        Self {
            pts_counter,
            channel_store,
        }
    }

    /// 执行一次频道写入。
    ///
    /// 流程：
    /// 1. 原子分配频道 `pts`；
    /// 2. 写入频道消息存储。
    #[cfg_attr(
        feature = "otel",
        tracing::instrument(skip_all, fields(app_id, channel_id))
    )]
    pub fn write_channel_update(
        &self,
        app_id: i64,
        channel_id: i64,
        device_id: i64,
        update: UkUpdate,
    ) -> Result<ChannelWriteOutput, UpdatesStorageError> {
        let partition = UpdatePartitionKey::Channel { app_id, channel_id };
        let pts_count = pts_count_for_update(&update);
        if pts_count <= 0 {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "pts_count must be positive for channel authority updates, got {pts_count}"
            )));
        }
        let pts = self.pts_counter.advance_pts(partition, pts_count)?;

        tracing::debug!(
            target: "updates.write.channel_writer",
            app_id,
            channel_id,
            device_id,
            pts,
            "write_channel_update allocated pts"
        );

        let message = UpdateMessage {
            app_id,
            channel_id: Some(channel_id),
            user_id: 0,
            device_id,
            pts,
            qts: 0,
            seq: 0,
            pts_count,
            qts_count: 0,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
            event_id: Some(build_channel_event_id(app_id, channel_id, device_id, pts)),
            update,
        };
        self.channel_store
            .append_channel_message(partition, message.clone())?;

        tracing::debug!(
            target: "updates.write.channel_writer",
            app_id,
            channel_id,
            device_id,
            pts,
            "write_channel_update finished"
        );

        Ok(ChannelWriteOutput {
            result: WriteChannelResult {
                app_id,
                channel_id,
                device_id,
                pts,
                seq: 0,
            },
            message,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::backends::memory::{MemoryChannelMessageStore, MemoryPtsCounter};
    use im_protocol::protocol::{uk_update, UpdateNewMessageCtor};

    fn channel_update_with_pts_count(pts_count: i32) -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                message: None,
                pts: 0,
                pts_count,
            })),
        }
    }

    #[test]
    fn channel_writer_allocates_monotonic_pts_and_persists_channel_messages() {
        let writer = ChannelWriter::new(
            MemoryPtsCounter::default(),
            MemoryChannelMessageStore::default(),
        );

        let first = writer
            .write_channel_update(9, 777, 3, channel_update_with_pts_count(1))
            .unwrap();
        let second = writer
            .write_channel_update(9, 777, 3, channel_update_with_pts_count(1))
            .unwrap();

        assert_eq!(first.result.pts, 1);
        assert_eq!(second.result.pts, 2);
        assert_eq!(first.result.seq, 0);
        assert_eq!(second.result.seq, 0);

        let partition = UpdatePartitionKey::Channel {
            app_id: 9,
            channel_id: 777,
        };
        let persisted = writer
            .channel_store
            .list_channel_messages_since(partition, 0)
            .unwrap();
        assert_eq!(persisted.len(), 2);
        assert_eq!(persisted[0].pts, 1);
        assert_eq!(persisted[1].pts, 2);
        assert_eq!(persisted[0].channel_id, Some(777));
        assert_eq!(persisted[1].channel_id, Some(777));
        assert_eq!(persisted[0].event_id.as_deref(), Some("channel:9:777:3:1"));
        assert_eq!(persisted[1].event_id.as_deref(), Some("channel:9:777:3:2"));
    }

    #[test]
    fn channel_writer_keeps_pts_isolated_between_channels() {
        let writer = ChannelWriter::new(
            MemoryPtsCounter::default(),
            MemoryChannelMessageStore::default(),
        );

        let a1 = writer
            .write_channel_update(9, 777, 3, channel_update_with_pts_count(1))
            .unwrap();
        let b1 = writer
            .write_channel_update(9, 888, 3, channel_update_with_pts_count(1))
            .unwrap();
        let a2 = writer
            .write_channel_update(9, 777, 3, channel_update_with_pts_count(1))
            .unwrap();

        assert_eq!(a1.result.pts, 1);
        assert_eq!(b1.result.pts, 1);
        assert_eq!(a2.result.pts, 2);
    }

    #[test]
    fn channel_writer_advances_channel_pts_by_update_pts_count() {
        let writer = ChannelWriter::new(
            MemoryPtsCounter::default(),
            MemoryChannelMessageStore::default(),
        );

        let output = writer
            .write_channel_update(9, 777, 3, channel_update_with_pts_count(3))
            .unwrap();

        assert_eq!(output.result.pts, 3);
        assert_eq!(output.message.pts, 3);
        assert_eq!(output.message.pts_count, 3);

        let partition = UpdatePartitionKey::Channel {
            app_id: 9,
            channel_id: 777,
        };
        let persisted = writer
            .channel_store
            .list_channel_messages_since(partition, 0)
            .unwrap();
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].pts, 3);
        assert_eq!(persisted[0].pts_count, 3);
    }

    #[test]
    fn supergroup_dispatch_mode_switches_at_threshold() {
        assert_eq!(
            ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::select_supergroup_dispatch_mode(1999),
            SupergroupDispatchMode::Realtime
        );
        assert_eq!(
            ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::select_supergroup_dispatch_mode(2000),
            SupergroupDispatchMode::Channel
        );
        assert_eq!(
            ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::select_supergroup_dispatch_mode(2500),
            SupergroupDispatchMode::Channel
        );
    }

    #[test]
    fn supergroup_dispatch_mode_consumes_configured_threshold() {
        assert_eq!(
            ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::select_supergroup_dispatch_mode_with_threshold(2, 3),
            SupergroupDispatchMode::Realtime
        );
        assert_eq!(
            ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::select_supergroup_dispatch_mode_with_threshold(3, 3),
            SupergroupDispatchMode::Channel
        );
    }

    #[test]
    fn supergroup_mode_switch_uses_new_mode_without_history_migration() {
        let up_switch =
            ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::resolve_supergroup_mode_switch(
                1999, 2000,
            );
        assert_eq!(up_switch.previous_mode, SupergroupDispatchMode::Realtime);
        assert_eq!(up_switch.current_mode, SupergroupDispatchMode::Channel);
        assert!(up_switch.crossed_threshold);
        assert!(!up_switch.migrate_history);

        let down_switch =
            ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::resolve_supergroup_mode_switch(
                2000, 1999,
            );
        assert_eq!(down_switch.previous_mode, SupergroupDispatchMode::Channel);
        assert_eq!(down_switch.current_mode, SupergroupDispatchMode::Realtime);
        assert!(down_switch.crossed_threshold);
        assert!(!down_switch.migrate_history);

        let no_switch =
            ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::resolve_supergroup_mode_switch(
                1500, 1600,
            );
        assert_eq!(no_switch.previous_mode, SupergroupDispatchMode::Realtime);
        assert_eq!(no_switch.current_mode, SupergroupDispatchMode::Realtime);
        assert!(!no_switch.crossed_threshold);
        assert!(!no_switch.migrate_history);
    }

    #[test]
    fn supergroup_threshold_switch_keeps_history_and_applies_current_mode() {
        let writer = ChannelWriter::new(
            MemoryPtsCounter::default(),
            MemoryChannelMessageStore::default(),
        );
        let partition = UpdatePartitionKey::Channel {
            app_id: 9,
            channel_id: 777,
        };

        let history = writer
            .write_channel_update(9, 777, 3, channel_update_with_pts_count(1))
            .unwrap();
        assert_eq!(history.result.pts, 1);

        let to_realtime =
            ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::resolve_supergroup_mode_switch(
                2000, 1999,
            );
        assert!(to_realtime.crossed_threshold);
        assert_eq!(to_realtime.current_mode, SupergroupDispatchMode::Realtime);
        assert!(!to_realtime.migrate_history);

        if matches!(to_realtime.current_mode, SupergroupDispatchMode::Channel) {
            writer
                .write_channel_update(9, 777, 3, channel_update_with_pts_count(1))
                .unwrap();
        }
        let after_realtime_switch = writer
            .channel_store
            .list_channel_messages_since(partition, 0)
            .unwrap();
        assert_eq!(after_realtime_switch.len(), 1);
        assert_eq!(after_realtime_switch[0].pts, 1);

        let to_channel =
            ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::resolve_supergroup_mode_switch(
                1999, 2000,
            );
        assert!(to_channel.crossed_threshold);
        assert_eq!(to_channel.current_mode, SupergroupDispatchMode::Channel);
        assert!(!to_channel.migrate_history);

        if matches!(to_channel.current_mode, SupergroupDispatchMode::Channel) {
            writer
                .write_channel_update(9, 777, 3, channel_update_with_pts_count(1))
                .unwrap();
        }
        let after_channel_switch = writer
            .channel_store
            .list_channel_messages_since(partition, 0)
            .unwrap();
        assert_eq!(after_channel_switch.len(), 2);
        assert_eq!(after_channel_switch[0].pts, 1);
        assert_eq!(after_channel_switch[1].pts, 2);
    }
}
