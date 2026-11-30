//! 外部推送白名单策略。
//!
//! 目标：
//! - 仅允许“用户可见消息”进入 APNS/FCM；
//! - Realtime / 输入中 / 在线状态等临时更新一律不外推；
//! - 将 `UpdatesCtor(UkUpdate[])` 里的可见消息更新映射为外推摘要。

use im_protocol::protocol::{uk_message, uk_update};

use crate::updates::types::{PushNotification, PushType};

/// Classification used by endpoint eligibility before provider delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushDeliveryClass {
    Visible,
    Muted,
}

impl PushDeliveryClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Visible => "visible",
            Self::Muted => "muted",
        }
    }
}

/// 外推可见消息摘要（平台无关）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleMessagePushSummary {
    pub message_scope: &'static str, // private | group
    /// 外推可见消息协议提示：仅允许两类短消息协议
    /// - update_short_message
    /// - update_short_chat_message
    pub external_push_ctor: &'static str,
    pub message_id: i32,
    pub peer_id: i64,
    pub sender_id: i64,
    pub preview_text: String,
}

/// 外推判定结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalPushDecision {
    AllowVisibleMessage(VisibleMessagePushSummary),
    /// A canonical v2 recipient update identified by its full-width account PTS.
    AllowPlainDm(i64),
    Skip(&'static str),
}

/// 根据通知内容判断是否允许外推。
pub fn evaluate_external_push(notification: &PushNotification) -> ExternalPushDecision {
    if super::delivery_bridge::push_targets(notification).is_err() {
        return ExternalPushDecision::Skip("invalid_device_seq_target");
    }
    if notification.push_type == PushType::Realtime {
        return ExternalPushDecision::Skip("realtime");
    }

    let Some(update_message) = notification.update_message.as_ref() else {
        return ExternalPushDecision::Skip("missing_update_message");
    };
    let Some(update_kind) = update_message.update.kind.as_ref() else {
        return ExternalPushDecision::Skip("missing_update_kind");
    };
    if matches!(update_kind, uk_update::Kind::UpdateMessage(_)) {
        if notification.push_type == PushType::PtsUpdate
            && update_message.app_id == notification.app_id
            && update_message.user_id == notification.user_id
            && super::plain_dm::incoming(
                &update_message.update,
                notification.user_id,
                update_message.pts,
            )
            .is_some()
        {
            return ExternalPushDecision::AllowPlainDm(update_message.pts);
        }
        return ExternalPushDecision::Skip("unsupported_v2_push");
    }

    // 临时状态更新，不允许外推。
    if matches!(
        update_kind,
        uk_update::Kind::UpdateUserTyping(_)
            | uk_update::Kind::UpdateChatUserTyping(_)
            | uk_update::Kind::UpdateChannelUserTyping(_)
            | uk_update::Kind::UpdateUserStatus(_)
    ) {
        return ExternalPushDecision::Skip("ephemeral_update");
    }

    if matches!(update_kind, uk_update::Kind::UpdateServiceNotification(_)) {
        return ExternalPushDecision::Skip("service_notification");
    }

    if is_bot_update(update_kind) {
        return ExternalPushDecision::Skip("bot_update");
    }

    // 白名单：可见消息更新（UpdateNewMessage -> MessageZymix）
    if let uk_update::Kind::UpdateNewMessage(inner) = update_kind {
        let Some(message) = inner.message.as_ref() else {
            return ExternalPushDecision::Skip("new_message_missing_message");
        };
        let Some(uk_message::Kind::MessageZymix(msg)) = message.kind.as_ref() else {
            return ExternalPushDecision::Skip("new_message_unsupported_message_kind");
        };

        let preview = msg.payload.trim();
        if preview.is_empty() {
            return ExternalPushDecision::Skip("empty_payload");
        }

        let from_id = msg
            .from_id
            .as_ref()
            .and_then(|peer| peer.kind.as_ref())
            .and_then(|kind| match kind {
                im_protocol::protocol::peer::Kind::PeerUser(user) => Some(user.user_id),
                _ => None,
            })
            .unwrap_or(0);

        let Some((message_scope, peer_id, external_push_ctor)) = msg
            .peer_id
            .as_ref()
            .and_then(|peer| peer.kind.as_ref())
            .and_then(|kind| match kind {
                im_protocol::protocol::peer::Kind::PeerUser(user) => {
                    Some(("private", user.user_id, "update_short_message"))
                }
                im_protocol::protocol::peer::Kind::PeerChat(chat) => {
                    Some(("group", chat.chat_id, "update_short_chat_message"))
                }
                _ => None,
            })
        else {
            return ExternalPushDecision::Skip("new_message_unsupported_peer");
        };

        return ExternalPushDecision::AllowVisibleMessage(VisibleMessagePushSummary {
            message_scope,
            external_push_ctor,
            message_id: msg.id,
            peer_id,
            sender_id: from_id,
            preview_text: preview.to_string(),
        });
    }

    ExternalPushDecision::Skip("not_whitelisted_update")
}

fn is_bot_update(update_kind: &uk_update::Kind) -> bool {
    matches!(
        update_kind,
        uk_update::Kind::UpdateBotInlineQuery(_)
            | uk_update::Kind::UpdateBotInlineSend(_)
            | uk_update::Kind::UpdateBotCallbackQuery(_)
            | uk_update::Kind::UpdateInlineBotCallbackQuery(_)
            | uk_update::Kind::UpdateBotWebhookJson(_)
            | uk_update::Kind::UpdateBotWebhookJsonQuery(_)
            | uk_update::Kind::UpdateBotShippingQuery(_)
            | uk_update::Kind::UpdateBotPrecheckoutQuery(_)
            | uk_update::Kind::UpdateBotStopped(_)
            | uk_update::Kind::UpdateBotCommands(_)
            | uk_update::Kind::UpdateBotChatInviteRequester(_)
            | uk_update::Kind::UpdateAttachMenuBots(_)
            | uk_update::Kind::UpdateBotMenuButton(_)
            | uk_update::Kind::UpdateBotChatBoost(_)
            | uk_update::Kind::UpdateBotMessageReaction(_)
            | uk_update::Kind::UpdateBotMessageReactions(_)
            | uk_update::Kind::UpdateBotBusinessConnect(_)
            | uk_update::Kind::UpdateBotNewBusinessMessage(_)
            | uk_update::Kind::UpdateBotEditBusinessMessage(_)
            | uk_update::Kind::UpdateBotDeleteBusinessMessage(_)
            | uk_update::Kind::UpdateBusinessBotCallbackQuery(_)
            | uk_update::Kind::UpdateBotPurchasedPaidMedia(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{
        message_media, peer, uk_message, uk_update, MessageMedia, MessageMediaEmptyCtor,
        MessageZymixCtor, Peer, PeerChatCtor, PeerUserCtor, UkMessage, UkUpdate,
        UpdateBotCommandsCtor, UpdateNewMessageCtor, UpdateServiceNotificationCtor,
        UpdateUserStatusCtor, UpdateUserTypingCtor,
    };

    use crate::updates::types::{PushNotification, UpdateMessage};

    fn build_base_notification(push_type: PushType, update: UkUpdate) -> PushNotification {
        PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: None,
                user_id: 42,
                device_id: 0,
                pts: 0,
                qts: 0,
                seq: 0,
                event_id: None,
                update,

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: None,
        }
    }

    /// A malformed device-only notification never reaches vendor token selection.
    #[test]
    fn evaluate_rejects_device_seq_with_invalid_targets() {
        let mut notification =
            build_base_notification(PushType::DeviceSeqUpdate, UkUpdate::default());
        assert_eq!(
            evaluate_external_push(&notification),
            ExternalPushDecision::Skip("invalid_device_seq_target")
        );

        notification.device_ids = vec![22, 23];
        notification
            .update_message
            .as_mut()
            .unwrap()
            .target_device_id = Some(22);
        assert_eq!(
            evaluate_external_push(&notification),
            ExternalPushDecision::Skip("invalid_device_seq_target")
        );
    }

    #[test]
    fn evaluate_skips_realtime_push_type() {
        let notification = build_base_notification(PushType::Realtime, UkUpdate { kind: None });
        assert_eq!(
            evaluate_external_push(&notification),
            ExternalPushDecision::Skip("realtime")
        );
    }

    #[test]
    fn evaluate_skips_typing_update() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                user_id: 1001,
                top_msg_id: None,
                action: None,
            })),
        };
        let notification = build_base_notification(PushType::PtsUpdate, update);
        assert_eq!(
            evaluate_external_push(&notification),
            ExternalPushDecision::Skip("ephemeral_update")
        );
    }

    #[test]
    fn evaluate_skips_user_status_update() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateUserStatus(UpdateUserStatusCtor {
                user_id: 1001,
                status: None,
            })),
        };
        let notification = build_base_notification(PushType::PtsUpdate, update);
        assert_eq!(
            evaluate_external_push(&notification),
            ExternalPushDecision::Skip("ephemeral_update")
        );
    }

    #[test]
    fn evaluate_classifies_service_notification_as_non_external_push() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateServiceNotification(
                UpdateServiceNotificationCtor {
                    popup: Some(false),
                    invert_media: None,
                    inbox_date: Some(123),
                    r#type: "e2ee.opk_low".to_string(),
                    message: "{\"event\":\"updateOPKLow\"}".to_string(),
                    media: Some(MessageMedia {
                        kind: Some(message_media::Kind::MessageMediaEmpty(
                            MessageMediaEmptyCtor {},
                        )),
                    }),
                    entities: Vec::new(),
                },
            )),
        };
        let notification = build_base_notification(PushType::QtsUpdate, update);
        assert_eq!(
            evaluate_external_push(&notification),
            ExternalPushDecision::Skip("service_notification")
        );
    }

    #[test]
    fn evaluate_classifies_bot_update_as_non_external_push() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateBotCommands(UpdateBotCommandsCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 42,
                        app_id: Some(9),
                    })),
                }),
                bot_id: 777000,
                commands: Vec::new(),
            })),
        };
        let notification = build_base_notification(PushType::PtsUpdate, update);
        assert_eq!(
            evaluate_external_push(&notification),
            ExternalPushDecision::Skip("bot_update")
        );
    }

    #[test]
    fn evaluate_allows_visible_private_message_from_update_new_message() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                message: Some(UkMessage {
                    kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
                        id: 7788,
                        from_id: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 1001,
                                app_id: Some(9),
                            })),
                        }),
                        peer_id: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 2002,
                                app_id: Some(9),
                            })),
                        }),
                        date: 123,
                        payload: "hello".to_string(),
                    })),
                }),
                pts: 1,
                pts_count: 1,
            })),
        };
        let notification = build_base_notification(PushType::PtsUpdate, update);
        assert_eq!(
            evaluate_external_push(&notification),
            ExternalPushDecision::AllowVisibleMessage(VisibleMessagePushSummary {
                message_scope: "private",
                external_push_ctor: "update_short_message",
                message_id: 7788,
                peer_id: 2002,
                sender_id: 1001,
                preview_text: "hello".to_string(),
            })
        );
    }

    #[test]
    fn evaluate_allows_visible_group_message_from_update_new_message() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                message: Some(UkMessage {
                    kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
                        id: 8899,
                        from_id: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 3003,
                                app_id: Some(9),
                            })),
                        }),
                        peer_id: Some(Peer {
                            kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                                chat_id: 4004,
                                app_id: Some(9),
                            })),
                        }),
                        date: 123,
                        payload: "group hi".to_string(),
                    })),
                }),
                pts: 1,
                pts_count: 1,
            })),
        };
        let notification = build_base_notification(PushType::PtsUpdate, update);
        assert_eq!(
            evaluate_external_push(&notification),
            ExternalPushDecision::AllowVisibleMessage(VisibleMessagePushSummary {
                message_scope: "group",
                external_push_ctor: "update_short_chat_message",
                message_id: 8899,
                peer_id: 4004,
                sender_id: 3003,
                preview_text: "group hi".to_string(),
            })
        );
    }

    #[test]
    fn evaluate_skips_visible_channel_message_for_external_push_whitelist() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                message: Some(UkMessage {
                    kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
                        id: 9900,
                        from_id: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 5005,
                                app_id: Some(9),
                            })),
                        }),
                        peer_id: Some(Peer {
                            kind: Some(peer::Kind::PeerChannel(
                                im_protocol::protocol::PeerChannelCtor {
                                    channel_id: 6006,
                                    app_id: Some(9),
                                },
                            )),
                        }),
                        date: 123,
                        payload: "channel hi".to_string(),
                    })),
                }),
                pts: 1,
                pts_count: 1,
            })),
        };
        let notification = build_base_notification(PushType::PtsUpdate, update);
        assert_eq!(
            evaluate_external_push(&notification),
            ExternalPushDecision::Skip("new_message_unsupported_peer")
        );
    }
}
