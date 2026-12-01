//! Updates 写入层基础逻辑。

pub mod account;
pub mod channel_writer;
pub mod committed;
pub mod delivery_acks;
pub mod device_seq_queue;
pub mod positions;
pub mod pts_writer;
pub mod qts_writer;
pub mod seq_deliverer;
pub mod seq_drain;
pub mod supergroup_member_cache;

use im_protocol::protocol::{uk_update, UkUpdate};

use crate::updates::types::{UpdateMessage, UpdatesEvent, WriteQtsResult};

/// 更新投递层分类。
///
/// 四层投递系统不是顺序流水线，而是按 update 语义选择写入 / 推送路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateDeliveryClass {
    /// 未显式分类的更新。调用方必须拒绝或保守转入持久层，禁止兜底 L0。
    Unknown,
    /// L0：实时临时状态，不存储，不恢复。
    RealtimeOnly,
    /// L2：账户 PTS 权威日志。
    AccountPts,
    /// L2：设备 QTS 权威日志。
    DeviceQts,
    /// L1：设备定向短期队列。
    DeviceSeq,
    /// L3：频道 / 超级群 PTS 权威日志。
    ChannelPts,
}

/// 按 TL update 语义选择四层投递路径。
pub fn delivery_class_for_update(update: &UkUpdate) -> UpdateDeliveryClass {
    match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateUserTyping(_))
        | Some(uk_update::Kind::UpdateChatUserTyping(_))
        | Some(uk_update::Kind::UpdateChannelUserTyping(_))
        | Some(uk_update::Kind::UpdateEncryptedChatTyping(_))
        | Some(uk_update::Kind::UpdateUserStatus(_)) => UpdateDeliveryClass::RealtimeOnly,
        Some(uk_update::Kind::UpdateNewEncryptedMessage(_)) => UpdateDeliveryClass::DeviceQts,
        Some(uk_update::Kind::UpdateDeleteChannelMessages(_))
        | Some(uk_update::Kind::UpdateNewChannelMessage(_))
        | Some(uk_update::Kind::UpdateReadChannelInbox(_))
        | Some(uk_update::Kind::UpdateChannelReadMessagesContents(_))
        | Some(uk_update::Kind::UpdateMessageReactions(_)) => UpdateDeliveryClass::ChannelPts,
        Some(uk_update::Kind::UpdateNewMessage(_))
        | Some(uk_update::Kind::UpdateMessage(_))
        | Some(uk_update::Kind::UpdateDeleteMessages(_))
        | Some(uk_update::Kind::UpdateReadHistoryInbox(_))
        | Some(uk_update::Kind::UpdateReadHistoryOutbox(_))
        | Some(uk_update::Kind::UpdateReadMessagesContents(_))
        | Some(uk_update::Kind::UpdateDialogState(_))
        | Some(uk_update::Kind::UpdateDialogUnreadMark(_))
        | Some(uk_update::Kind::UpdateDialogPinned(_))
        | Some(uk_update::Kind::UpdatePinnedDialogs(_))
        | Some(uk_update::Kind::UpdateFolderPeers(_)) => UpdateDeliveryClass::AccountPts,
        _ => UpdateDeliveryClass::Unknown,
    }
}

/// Compatibility updates that must be readable before asynchronous event consumption.
pub fn requires_immediate_difference_visibility(update: &UkUpdate) -> bool {
    matches!(
        update.kind,
        Some(uk_update::Kind::UpdateNewMessage(_))
            | Some(uk_update::Kind::UpdateDeleteMessages(_))
            | Some(uk_update::Kind::UpdateDeleteChannelMessages(_))
            | Some(uk_update::Kind::UpdateUserTyping(_))
            | Some(uk_update::Kind::UpdateChatUserTyping(_))
            | Some(uk_update::Kind::UpdateChannelUserTyping(_))
            | Some(uk_update::Kind::UpdateMessageReactions(_))
            | Some(uk_update::Kind::UpdateDialogUnreadMark(_))
            | Some(uk_update::Kind::UpdateDialogPinned(_))
            | Some(uk_update::Kind::UpdatePinnedDialogs(_))
            | Some(uk_update::Kind::UpdateFolderPeers(_))
            | Some(uk_update::Kind::UpdatePtsChanged(_))
    )
}

/// 从 TL update 中提取 PTS 推进步长。
///
/// 只有 PTS 权威日志更新会推进水位；typing、online 等实时更新返回 0。
pub fn pts_count_for_update(update: &UkUpdate) -> i32 {
    match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateNewMessage(inner)) => inner.pts_count.max(0),
        Some(uk_update::Kind::UpdateMessage(inner)) => inner.pts_count.max(0),
        Some(uk_update::Kind::UpdateDeleteMessages(inner)) => inner.pts_count.max(0),
        Some(uk_update::Kind::UpdateDeleteChannelMessages(inner)) => inner.pts_count.max(0),
        Some(uk_update::Kind::UpdateReadChannelInbox(_))
        | Some(uk_update::Kind::UpdateChannelReadMessagesContents(_))
        | Some(uk_update::Kind::UpdateMessageReactions(_)) => 1,
        Some(uk_update::Kind::UpdateReadHistoryInbox(inner)) => inner.pts_count.max(0),
        Some(uk_update::Kind::UpdateReadHistoryOutbox(inner)) => inner.pts_count.max(0),
        Some(uk_update::Kind::UpdateReadMessagesContents(inner)) => inner.pts_count.max(0),
        Some(uk_update::Kind::UpdateDialogState(_))
        | Some(uk_update::Kind::UpdateDialogUnreadMark(_))
        | Some(uk_update::Kind::UpdateDialogPinned(_))
        | Some(uk_update::Kind::UpdatePinnedDialogs(_)) => 1,
        Some(uk_update::Kind::UpdateFolderPeers(inner)) => inner.pts_count.max(0),
        _ => 0,
    }
}

/// 从 TL update 中提取 QTS 推进步长。
///
/// 当前协议中的加密消息更新只携带目标 `qts`，未携带 `qts_count`，因此保持单步推进。
pub fn qts_count_for_update(update: &UkUpdate) -> i32 {
    match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateNewEncryptedMessage(_)) => 1,
        _ => 0,
    }
}

/// 构建 PTS 写事件幂等 ID。
pub fn build_pts_event_id(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    pts: i64,
    account_seq: i64,
) -> String {
    format!("pts:{app_id}:{user_id}:{device_id}:{pts}:{account_seq}")
}

/// 构建 QTS 写事件幂等 ID。
pub fn build_qts_event_id(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    qts: i64,
    account_seq: i64,
) -> String {
    format!("qts:{app_id}:{user_id}:{device_id}:{qts}:{account_seq}")
}

/// 构建 Channel PTS 写事件幂等 ID。
pub fn build_channel_event_id(app_id: i64, channel_id: i64, device_id: i64, pts: i64) -> String {
    format!("channel:{app_id}:{channel_id}:{device_id}:{pts}")
}

/// 构建 L1 设备投递写事件幂等 ID。
pub fn build_device_seq_event_id(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    delivery_seq: i64,
) -> String {
    format!("device_seq:{app_id}:{user_id}:{device_id}:{delivery_seq}")
}

/// 构建用户维度 `WritePts` 事件。
pub fn build_write_pts_event(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    pts: i64,
    seq: i64,
    update: UkUpdate,
) -> UpdatesEvent {
    UpdatesEvent::WritePts(build_account_pts_message(
        app_id, user_id, device_id, pts, seq, update,
    ))
}

/// Builds the common repository and event representation of an account update.
pub(crate) fn build_account_pts_message(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    pts: i64,
    seq: i64,
    update: UkUpdate,
) -> UpdateMessage {
    let pts_count = pts_count_for_update(&update);
    UpdateMessage {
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
        account_seq: if seq > 0 { Some(seq) } else { None },
        delivery_seq: None,
        event_id: Some(build_pts_event_id(app_id, user_id, device_id, pts, seq)),
        update,
    }
}

/// 构建频道维度 `WriteChannel` 事件。
pub fn build_write_channel_event(
    app_id: i64,
    channel_id: i64,
    device_id: i64,
    pts: i64,
    seq: i64,
    update: UkUpdate,
) -> UpdatesEvent {
    UpdatesEvent::WriteChannel(build_channel_pts_message(
        app_id, channel_id, device_id, pts, seq, update,
    ))
}

/// Builds the common representation of a channel update at a known position.
pub(crate) fn build_channel_pts_message(
    app_id: i64,
    channel_id: i64,
    device_id: i64,
    pts: i64,
    seq: i64,
    update: UkUpdate,
) -> UpdateMessage {
    let pts_count = pts_count_for_update(&update);
    UpdateMessage {
        app_id,
        channel_id: Some(channel_id),
        user_id: 0,
        device_id,
        pts,
        qts: 0,
        seq,
        pts_count,
        qts_count: 0,
        target_device_id: None,
        account_seq: if seq > 0 { Some(seq) } else { None },
        delivery_seq: None,
        event_id: Some(build_channel_event_id(app_id, channel_id, device_id, pts)),
        update,
    }
}

/// 构建 QTS 维度 `WriteQts` 事件。
pub fn build_write_qts_event(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    qts: i64,
    seq: i64,
    update: UkUpdate,
) -> UpdatesEvent {
    let position = WriteQtsResult {
        app_id,
        user_id,
        device_id,
        qts,
        seq,
    };
    UpdatesEvent::WriteQts(build_device_qts_message(position, update))
}

/// Builds the stored and published representation of a positioned device update.
fn build_device_qts_message(position: WriteQtsResult, update: UkUpdate) -> UpdateMessage {
    let WriteQtsResult {
        app_id,
        user_id,
        device_id,
        qts,
        seq,
    } = position;
    let qts_count = qts_count_for_update(&update);
    UpdateMessage {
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
        account_seq: if seq > 0 { Some(seq) } else { None },
        delivery_seq: None,
        event_id: Some(build_qts_event_id(app_id, user_id, device_id, qts, seq)),
        update,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{
        uk_update, UpdateChannelReadMessagesContentsCtor, UpdateDeleteChannelMessagesCtor,
        UpdateDeleteMessagesCtor, UpdateDialogPinnedCtor, UpdateDialogStateCtor,
        UpdateDialogUnreadMarkCtor, UpdateFolderPeersCtor, UpdateMessageReactionsCtor,
        UpdateNewEncryptedMessageCtor, UpdatePinnedDialogsCtor, UpdatePtsChangedCtor,
        UpdateReadChannelInboxCtor, UpdateReadHistoryInboxCtor, UpdateUserTypingCtor,
    };

    fn user_typing_update() -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                user_id: 42,
                top_msg_id: None,
                action: None,
            })),
        }
    }

    #[test]
    fn build_write_pts_event_populates_fields() {
        let event = build_write_pts_event(9, 42, 3, 11, 21, UkUpdate { kind: None });
        match event {
            UpdatesEvent::WritePts(message) => {
                assert_eq!(message.app_id, 9);
                assert_eq!(message.channel_id, None);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 3);
                assert_eq!(message.pts, 11);
                assert_eq!(message.qts, 0);
                assert_eq!(message.seq, 21);
                assert_eq!(message.event_id.as_deref(), Some("pts:9:42:3:11:21"));
            }
            other => panic!("unexpected event: {:?}", other),
        }
    }

    #[test]
    fn build_write_pts_event_without_boxing_seq_has_no_account_seq() {
        let event = build_write_pts_event(9, 42, 3, 11, 0, UkUpdate { kind: None });
        match event {
            UpdatesEvent::WritePts(message) => {
                assert_eq!(message.seq, 0);
                assert_eq!(message.account_seq, None);
            }
            other => panic!("unexpected event: {:?}", other),
        }
    }

    #[test]
    fn pts_count_for_update_returns_zero_for_typing_update() {
        assert_eq!(pts_count_for_update(&user_typing_update()), 0);
    }

    #[test]
    fn pts_count_for_update_tracks_read_history_and_dialog_state_updates() {
        let read_update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateReadHistoryInbox(
                UpdateReadHistoryInboxCtor {
                    folder_id: None,
                    peer: None,
                    top_msg_id: None,
                    max_id: 16,
                    still_unread_count: 0,
                    pts: 17,
                    pts_count: 1,
                    ..Default::default()
                },
            )),
        };
        assert_eq!(pts_count_for_update(&read_update), 1);

        let dialog_update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateDialogState(UpdateDialogStateCtor {
                peer: None,
                top_message: 16,
                read_inbox_max: 16,
                read_outbox_max: 0,
                unread_count: 0,
                unread_mentions: 0,
                unread_reactions: 0,
                pts: 18,
                folder_id: 0,
                ttl_period: None,
                has_draft: false,
                pinned_order: 0,
                is_pinned: false,
                is_unread_mark: false,
                notify_mute_until: None,
                updated_at: 0,
            })),
        };
        assert_eq!(pts_count_for_update(&dialog_update), 1);
    }

    #[test]
    fn folder_peers_update_is_account_pts_and_uses_declared_pts_count() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateFolderPeers(UpdateFolderPeersCtor {
                folder_peers: vec![],
                pts: 7,
                pts_count: 3,
            })),
        };

        assert_eq!(
            delivery_class_for_update(&update),
            UpdateDeliveryClass::AccountPts
        );
        assert_eq!(pts_count_for_update(&update), 3);
    }

    #[test]
    fn dialog_metadata_updates_are_account_pts_single_step_updates() {
        let updates = vec![
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateDialogUnreadMark(
                    UpdateDialogUnreadMarkCtor {
                        unread: Some(true),
                        peer: None,
                        saved_peer_id: None,
                    },
                )),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateDialogPinned(
                    UpdateDialogPinnedCtor {
                        pinned: Some(true),
                        folder_id: None,
                        peer: None,
                    },
                )),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePinnedDialogs(
                    UpdatePinnedDialogsCtor {
                        folder_id: None,
                        order: vec![],
                    },
                )),
            },
        ];

        for update in updates {
            assert_eq!(
                delivery_class_for_update(&update),
                UpdateDeliveryClass::AccountPts
            );
            assert_eq!(pts_count_for_update(&update), 1);
        }
    }

    #[test]
    fn qts_count_for_update_returns_zero_for_non_qts_update() {
        assert_eq!(qts_count_for_update(&user_typing_update()), 0);
    }

    #[test]
    fn qts_count_for_update_returns_one_for_encrypted_message_update() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
                UpdateNewEncryptedMessageCtor {
                    message: None,
                    qts: 7,
                },
            )),
        };

        assert_eq!(qts_count_for_update(&update), 1);
    }

    #[test]
    fn delivery_class_marks_typing_as_realtime_only() {
        assert_eq!(
            delivery_class_for_update(&user_typing_update()),
            UpdateDeliveryClass::RealtimeOnly
        );
    }

    #[test]
    fn unclassified_update_kind_is_not_routed_to_l0_by_default() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
        };

        assert_ne!(
            delivery_class_for_update(&update),
            UpdateDeliveryClass::RealtimeOnly
        );
    }

    #[test]
    fn delivery_class_marks_delete_messages_as_account_pts() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateDeleteMessages(
                UpdateDeleteMessagesCtor {
                    messages: vec![7, 8, 9],
                    pts: 11,
                    pts_count: 3,
                    app_id: Some(9),
                },
            )),
        };

        assert_eq!(
            delivery_class_for_update(&update),
            UpdateDeliveryClass::AccountPts
        );
    }

    #[test]
    fn delivery_class_marks_encrypted_message_as_device_qts() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
                UpdateNewEncryptedMessageCtor {
                    message: None,
                    qts: 7,
                },
            )),
        };

        assert_eq!(
            delivery_class_for_update(&update),
            UpdateDeliveryClass::DeviceQts
        );
    }

    #[test]
    fn delivery_class_marks_channel_delete_as_channel_pts() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                UpdateDeleteChannelMessagesCtor {
                    channel_id: 777,
                    messages: vec![7, 8, 9],
                    pts: 11,
                    pts_count: 3,
                },
            )),
        };

        assert_eq!(
            delivery_class_for_update(&update),
            UpdateDeliveryClass::ChannelPts
        );
    }

    #[test]
    fn delivery_class_marks_channel_read_and_reaction_updates_as_channel_pts() {
        let updates = vec![
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateReadChannelInbox(
                    UpdateReadChannelInboxCtor {
                        folder_id: None,
                        channel_id: 777,
                        max_id: 11,
                        still_unread_count: 0,
                        pts: 12,
                    },
                )),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateChannelReadMessagesContents(
                    UpdateChannelReadMessagesContentsCtor {
                        channel_id: 777,
                        top_msg_id: Some(11),
                        saved_peer_id: None,
                        messages: vec![11],
                    },
                )),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateMessageReactions(
                    UpdateMessageReactionsCtor {
                        peer: None,
                        msg_id: 11,
                        top_msg_id: None,
                        saved_peer_id: None,
                        reactions: None,
                    },
                )),
            },
        ];

        for update in updates {
            assert_eq!(
                delivery_class_for_update(&update),
                UpdateDeliveryClass::ChannelPts
            );
            assert_eq!(pts_count_for_update(&update), 1);
        }
    }

    #[test]
    fn build_write_pts_event_uses_update_pts_count() {
        let event = build_write_pts_event(
            9,
            42,
            3,
            11,
            21,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateDeleteMessages(
                    UpdateDeleteMessagesCtor {
                        messages: vec![7, 8, 9],
                        pts: 11,
                        pts_count: 3,
                        app_id: Some(9),
                    },
                )),
            },
        );
        match event {
            UpdatesEvent::WritePts(message) => {
                assert_eq!(message.pts_count, 3);
                assert_eq!(message.qts_count, 0);
            }
            other => panic!("unexpected event: {:?}", other),
        }
    }

    #[test]
    fn build_write_channel_event_populates_fields() {
        let event = build_write_channel_event(9, 777, 3, 5, 0, UkUpdate { kind: None });
        match event {
            UpdatesEvent::WriteChannel(message) => {
                assert_eq!(message.app_id, 9);
                assert_eq!(message.channel_id, Some(777));
                assert_eq!(message.user_id, 0);
                assert_eq!(message.device_id, 3);
                assert_eq!(message.pts, 5);
                assert_eq!(message.qts, 0);
                assert_eq!(message.seq, 0);
            }
            other => panic!("unexpected event: {:?}", other),
        }
    }

    #[test]
    fn build_write_qts_event_populates_fields() {
        let event = build_write_qts_event(9, 42, 3, 7, 15, UkUpdate { kind: None });
        match event {
            UpdatesEvent::WriteQts(message) => {
                assert_eq!(message.app_id, 9);
                assert_eq!(message.channel_id, None);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 3);
                assert_eq!(message.pts, 0);
                assert_eq!(message.qts, 7);
                assert_eq!(message.seq, 15);
            }
            other => panic!("unexpected event: {:?}", other),
        }
    }
}
