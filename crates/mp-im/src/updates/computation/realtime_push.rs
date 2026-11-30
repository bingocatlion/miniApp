//! 实时推送计算入口。

use im_protocol::protocol::{UkUpdate, UkUpdates};

use crate::updates::computation::push_builder::build_update_short_packet;
use crate::updates::types::{PushNotification, PushType, UpdateMessage, UpdatesEvent};

/// 实时推送计算输出。
#[derive(Debug, Clone)]
pub struct RealtimePushOutput {
    pub packet: UkUpdates,
    pub event: UpdatesEvent,
}

/// 构建实时推送事件（允许丢失，不落盘）。
pub fn build_realtime_push_event(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    update: UkUpdate,
) -> UpdatesEvent {
    UpdatesEvent::PushNotification(build_realtime_push_notification(
        app_id, user_id, device_id, update,
    ))
}

/// Builds the shared notification for an online-only delivery.
pub fn build_realtime_push_notification(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    update: UkUpdate,
) -> PushNotification {
    PushNotification {
        app_id,
        user_id,
        device_ids: vec![device_id],
        push_type: PushType::Realtime,
        update_message: Some(UpdateMessage {
            app_id,
            channel_id: None,
            user_id,
            device_id,
            pts: 0,
            qts: 0,
            seq: 0,
            event_id: None,
            update,

            pts_count: 0,
            qts_count: 0,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
        }),
        seq: None,
    }
}

/// 计算实时推送结果。
///
/// 语义：
/// 1. 构建 `updateShort` 协议包；
/// 2. 生成 `PushNotification(PushType::Realtime)`；
/// 3. 不涉及任何存储写入与序列号分配。
#[cfg_attr(
    feature = "otel",
    tracing::instrument(skip_all, fields(app_id, user_id, device_id))
)]
pub fn push_realtime(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    update: UkUpdate,
    date: i64,
) -> RealtimePushOutput {
    RealtimePushOutput {
        packet: build_update_short_packet(update.clone(), date),
        event: build_realtime_push_event(app_id, user_id, device_id, update),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::uk_updates;

    #[test]
    fn push_realtime_builds_update_short_packet_and_realtime_event() {
        let output = push_realtime(9, 42, 3, UkUpdate { kind: None }, 123);

        match output.packet.kind {
            Some(uk_updates::Kind::UpdateShort(inner)) => {
                assert_eq!(inner.date, 123);
                assert!(inner.update.is_some());
            }
            other => panic!("unexpected updates packet kind: {:?}", other),
        }

        match output.event {
            UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.app_id, 9);
                assert_eq!(notification.user_id, 42);
                assert_eq!(notification.device_ids, vec![3]);
                assert_eq!(notification.push_type, PushType::Realtime);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn build_realtime_push_event_populates_push_notification_fields() {
        let event = build_realtime_push_event(1, 2, 3, UkUpdate { kind: None });
        match event {
            UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.app_id, 1);
                assert_eq!(notification.user_id, 2);
                assert_eq!(notification.device_ids, vec![3]);
                assert_eq!(notification.push_type, PushType::Realtime);
                assert!(notification.update_message.is_some());
            }
            other => panic!("unexpected event: {:?}", other),
        }
    }

    #[test]
    fn realtime_push_event_uses_zero_counts_and_no_seq_fields() {
        let event = build_realtime_push_event(1, 2, 3, UkUpdate { kind: None });
        match event {
            UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.seq, None);
                let message = notification
                    .update_message
                    .expect("realtime push should carry update payload");
                assert_eq!(message.pts, 0);
                assert_eq!(message.qts, 0);
                assert_eq!(message.seq, 0);
                assert_eq!(message.pts_count, 0);
                assert_eq!(message.qts_count, 0);
                assert_eq!(message.account_seq, None);
                assert_eq!(message.delivery_seq, None);
            }
            other => panic!("unexpected event: {:?}", other),
        }
    }
}
