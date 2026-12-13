//! Unit tests for `update_applier` (moved out of the inline `mod tests` in `update_applier.rs`; Phase 2 refactor, no behavior change).

use super::{
    apply_channel_difference_data, apply_difference_data,
    apply_difference_data_with_context_and_report, apply_difference_data_with_report,
    apply_realtime_update, apply_typed_update, apply_updates_peer_data, DifferenceApplyContext,
};
use crate::updates::native_storage::RusqliteUpdatesStorage;
use crate::updates::storage::UpdatesStorage;
use crate::updates::types::{
    LocalChannel, LocalChat, LocalContact, LocalDialog, LocalMessage, LocalUser, SdkUpdate,
    UserStatus,
};
use im_protocol::protocol::{
    auth_sent_code, bot_business_connection, channel_participant, chat, chat_participants,
    data_json, dialog_peer, draft_message, encrypted_chat, encrypted_message, folder_peer,
    group_call_message, group_call_participant, input_group_call, lang_pack_difference,
    message_action, message_extended_media, message_media, message_reactions, messages_sticker_set,
    notify_peer, paid_reaction_privacy, peer, peer_located, peer_notify_settings, phone_call, poll,
    poll_results, privacy_key, privacy_rule, quick_reply, reaction, reaction_count,
    star_gift_auction_state, star_gift_auction_user_state, stars_amount, sticker_set,
    stories_stealth_mode, text_with_entities, theme, uk_message, uk_update, uk_updates,
    updates_channel_difference, updates_difference, user, user_status, username, web_page,
    ApiMethodId, AuthSentCode, AuthSentCodeCtor, BotBusinessConnection, BotBusinessConnectionCtor,
    ChannelForbiddenCtor, ChannelParticipant, ChannelParticipantCtor, Chat, ChatForbiddenCtor,
    ChatParticipants, ChatParticipantsCtor, DataJson, DataJsonCtor, DcOption, DcOptionCtor,
    DialogPeer, DialogPeerCtor, DraftMessage, DraftMessageCtor, DraftMessageEmptyCtor,
    EncryptedChat, EncryptedChatEmptyCtor, EncryptedMessage, EncryptedMessageCtor, FolderPeer,
    FolderPeerCtor, GroupCallMessage, GroupCallMessageCtor, GroupCallParticipant,
    GroupCallParticipantCtor, InputGroupCall, InputGroupCallCtor, InputPeer, InputPeerUserCtor,
    LangPackDifference, LangPackDifferenceCtor, MessageAction, MessageActionPhoneCallCtor,
    MessageCtor, MessageExtendedMedia, MessageExtendedMediaPreviewCtor, MessageMedia,
    MessageMediaEmptyCtor, MessageMediaPaidMediaCtor, MessageMediaPollCtor,
    MessageMediaWebPageCtor, MessageReactions, MessageReactionsCtor, MessageZymixCtor,
    MessagesSendMessageRequest, MessagesStickerSet, MessagesStickerSetCtor, NotifyForumTopicCtor,
    NotifyPeer, NotifyPeerCtor, PaidReactionPrivacy, PaidReactionPrivacyDefaultCtor, Peer,
    PeerChannelCtor, PeerChatCtor, PeerLocated, PeerLocatedCtor, PeerNotifySettings,
    PeerNotifySettingsCtor, PeerUserCtor, PhoneCall, PhoneCallAcceptedCtor, Poll, PollCtor,
    PollResults, PollResultsCtor, PrivacyKey, PrivacyKeyPhoneNumberCtor, PrivacyRule,
    PrivacyValueAllowAllCtor, QuickReply, QuickReplyCtor, Reaction, ReactionCount,
    ReactionCountCtor, ReactionEmojiCtor, StarGiftAuctionState, StarGiftAuctionStateCtor,
    StarGiftAuctionUserState, StarGiftAuctionUserStateCtor, StarsAmount, StarsAmountCtor,
    StickerSet, StickerSetCtor, StoriesStealthMode, StoriesStealthModeCtor, TextWithEntities,
    TextWithEntitiesCtor, Theme, ThemeCtor, UkMessage, UkUpdate, UkUpdates,
    UpdateAttachMenuBotsCtor, UpdateAutoSaveSettingsCtor, UpdateBotBusinessConnectCtor,
    UpdateBotCallbackQueryCtor, UpdateBotCommandsCtor, UpdateBotDeleteBusinessMessageCtor,
    UpdateBotEditBusinessMessageCtor, UpdateBotInlineQueryCtor, UpdateBotInlineSendCtor,
    UpdateBotMessageReactionCtor, UpdateBotMessageReactionsCtor, UpdateBotNewBusinessMessageCtor,
    UpdateBotPrecheckoutQueryCtor, UpdateBotShippingQueryCtor, UpdateBotStoppedCtor,
    UpdateBotWebhookJsonCtor, UpdateBotWebhookJsonQueryCtor, UpdateBusinessBotCallbackQueryCtor,
    UpdateChannelAvailableMessagesCtor, UpdateChannelCtor, UpdateChannelMessageForwardsCtor,
    UpdateChannelMessageViewsCtor, UpdateChannelParticipantCtor,
    UpdateChannelReadMessagesContentsCtor, UpdateChannelTooLongCtor, UpdateChannelUserTypingCtor,
    UpdateChannelViewForumAsMessagesCtor, UpdateChannelWebPageCtor, UpdateChatCtor,
    UpdateChatDefaultBannedRightsCtor, UpdateChatParticipantAddCtor, UpdateChatParticipantCtor,
    UpdateChatParticipantDeleteCtor, UpdateChatParticipantsCtor, UpdateConfigCtor,
    UpdateContactsResetCtor, UpdateDcOptionsCtor, UpdateDeleteChannelMessagesCtor,
    UpdateDeleteGroupCallMessagesCtor, UpdateDeleteMessagesCtor, UpdateDeleteQuickReplyCtor,
    UpdateDeleteQuickReplyMessagesCtor, UpdateDeleteScheduledMessagesCtor, UpdateDialogFilterCtor,
    UpdateDialogFilterOrderCtor, UpdateDialogFiltersCtor, UpdateDialogPinnedCtor,
    UpdateDialogStateCtor, UpdateDialogUnreadMarkCtor, UpdateDraftMessageCtor,
    UpdateEditMessageCtor, UpdateEncryptedChatTypingCtor, UpdateEncryptedMessagesReadCtor,
    UpdateEncryptionCtor, UpdateFolderPeersCtor, UpdateGeoLiveViewedCtor,
    UpdateGroupCallChainBlocksCtor, UpdateGroupCallConnectionCtor, UpdateGroupCallCtor,
    UpdateGroupCallEncryptedMessageCtor, UpdateGroupCallMessageCtor,
    UpdateGroupCallParticipantsCtor, UpdateInlineBotCallbackQueryCtor, UpdateLangPackCtor,
    UpdateLangPackTooLongCtor, UpdateLoginTokenCtor, UpdateMessageExtendedMediaCtor,
    UpdateMessageIdCtor, UpdateMessagePollCtor, UpdateMessagePollVoteCtor,
    UpdateMessageReactionsCtor, UpdateMonoForumNoPaidExceptionCtor, UpdateNewAuthorizationCtor,
    UpdateNewEncryptedMessageCtor, UpdateNewMessageCtor, UpdateNewQuickReplyCtor,
    UpdateNewScheduledMessageCtor, UpdateNewStickerSetCtor, UpdateNotifySettingsCtor,
    UpdatePaidReactionPrivacyCtor, UpdatePeerBlockedCtor, UpdatePeerHistoryTtlCtor,
    UpdatePeerLocatedCtor, UpdatePeerSettingsCtor, UpdatePhoneCallCtor,
    UpdatePhoneCallSignalingDataCtor, UpdatePinnedChannelMessagesCtor, UpdatePinnedDialogsCtor,
    UpdatePinnedMessagesCtor, UpdatePinnedSavedDialogsCtor, UpdatePrivacyCtor,
    UpdatePtsChangedCtor, UpdateQuickRepliesCtor, UpdateQuickReplyMessageCtor,
    UpdateReadChannelInboxCtor, UpdateReadChannelOutboxCtor, UpdateReadHistoryInboxCtor,
    UpdateReadHistoryOutboxCtor, UpdateReadMessagesContentsCtor, UpdateReadMonoForumOutboxCtor,
    UpdateSavedDialogPinnedCtor, UpdateSentPhoneCodeCtor, UpdateServiceNotificationCtor,
    UpdateSmsJobCtor, UpdateStarGiftAuctionStateCtor, UpdateStarGiftAuctionUserStateCtor,
    UpdateStarsBalanceCtor, UpdateStoriesStealthModeCtor, UpdateStoryCtor, UpdateStoryIdCtor,
    UpdateThemeCtor, UpdateTranscribedAudioCtor, UpdateUserCtor, UpdateUserEmojiStatusCtor,
    UpdateUserNameCtor, UpdateUserPhoneCtor, UpdateUserStatusCtor, UpdateUserTypingCtor,
    UpdateWebPageCtor, UpdateWebViewResultSentCtor, UpdatesChannelDifference,
    UpdatesChannelDifferenceCtor, UpdatesCombinedCtor, UpdatesDifference, UpdatesDifferenceCtor,
    User, UserCtor, UserStatus as UkUserStatus, UserStatusOfflineCtor, UserStatusOnlineCtor,
    Username, UsernameCtor, WebPage, WebPageCtor, WebPagePendingCtor,
};
use prost::Message;
use std::collections::BTreeMap;
use tempfile::tempdir;

fn make_uk_message(peer_id: i64, message_id: i32, text: &str) -> UkMessage {
    UkMessage {
        kind: Some(uk_message::Kind::Message(MessageCtor {
            id: message_id,
            peer_id: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: peer_id,
                    app_id: None,
                })),
            }),
            date: 1_700_000_000 + message_id,
            message: text.to_string(),
            ..Default::default()
        })),
    }
}

fn make_zymix_uk_message(peer_id: i64, message_id: i32, text: &str) -> UkMessage {
    UkMessage {
        kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
            id: message_id,
            from_id: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: 42,
                    app_id: None,
                })),
            }),
            peer_id: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: peer_id,
                    app_id: None,
                })),
            }),
            date: 1_700_000_000 + message_id,
            payload: text.to_string(),
        })),
    }
}

fn make_zymix_uk_message_from_sender(
    peer_id: i64,
    from_user_id: i64,
    message_id: i32,
    text: &str,
) -> UkMessage {
    UkMessage {
        kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
            id: message_id,
            from_id: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: from_user_id,
                    app_id: None,
                })),
            }),
            peer_id: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: peer_id,
                    app_id: None,
                })),
            }),
            date: 1_700_000_000 + message_id,
            payload: text.to_string(),
        })),
    }
}

fn make_quick_reply(shortcut_id: i32, top_message: i32, count: i32) -> QuickReply {
    QuickReply {
        kind: Some(quick_reply::Kind::QuickReply(QuickReplyCtor {
            shortcut_id,
            shortcut: format!("shortcut-{shortcut_id}"),
            top_message,
            count,
        })),
    }
}

fn attach_quick_reply_shortcut(mut message: LocalMessage, shortcut_id: i32) -> LocalMessage {
    let peer = match message.peer_type {
        1 => Peer {
            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                user_id: message.peer_id,
                app_id: None,
            })),
        },
        2 => Peer {
            kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                chat_id: message.peer_id,
                app_id: None,
            })),
        },
        3 => Peer {
            kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                channel_id: message.peer_id,
                app_id: None,
            })),
        },
        _ => Peer {
            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                user_id: message.peer_id,
                app_id: None,
            })),
        },
    };
    message.raw_data = Some(
        MessageCtor {
            id: i32::try_from(message.message_id).unwrap_or_default(),
            peer_id: Some(peer),
            date: i32::try_from(message.date).unwrap_or_default(),
            message: message.message_text.clone().unwrap_or_default(),
            quick_reply_shortcut_id: Some(shortcut_id),
            ..Default::default()
        }
        .encode_to_vec(),
    );
    message
}

fn open_storage() -> RusqliteUpdatesStorage {
    let dir = tempdir().expect("create temp dir");
    let db_path = dir.path().join("updates.db");
    RusqliteUpdatesStorage::open(db_path.to_str().expect("db path utf-8"))
        .expect("open native storage")
}

fn open_storage_with_app_id(app_id: i64) -> RusqliteUpdatesStorage {
    let dir = tempdir().expect("create temp dir");
    let db_path = dir.path().join("updates.db");
    RusqliteUpdatesStorage::open_with_app_id(db_path.to_str().expect("db path utf-8"), app_id)
        .expect("open native storage with app_id")
}

fn first_new_message(events: &[SdkUpdate]) -> LocalMessage {
    events
        .iter()
        .find_map(|event| match event {
            SdkUpdate::NewMessage { message } => Some(message.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected NewMessage event, got {:?}", events))
}

fn sample_channel_message(message_id: i64, channel_id: i64) -> LocalMessage {
    LocalMessage {
        app_id: 0,
        message_id,
        peer_type: 3,
        peer_id: channel_id,
        from_id_type: 1,
        from_id: 42,
        date: 1_700_000_000,
        message_text: Some("channel message".to_string()),
        media_type: 0,
        media_data: None,
        reply_to_msg_id: None,
        reply_to_peer_id: None,
        reply_to_type: None,
        fwd_from_data: None,
        entities_data: None,
        reply_markup_data: None,
        is_outgoing: false,
        is_mentioned: false,
        is_media_unread: false,
        is_silent: false,
        is_post: false,
        is_pinned: false,
        is_e2e: false,
        is_pending: false,
        is_service: false,
        edit_date: None,
        views: None,
        forwards: None,
        grouped_id: None,
        post_author: None,
        via_bot_id: None,
        ttl_period: None,
        reactions_data: None,
        replies_data: None,
        action_type: None,
        action_data: None,
        local_request_id: None,
        pending_request_status: None,
        raw_data: None,
        created_at: 1_700_000_000,
    }
}

fn sample_dialog(peer_type: i32, peer_id: i64) -> LocalDialog {
    LocalDialog {
        app_id: 0,
        peer_type,
        peer_id,
        top_message: 0,
        read_inbox_max: 0,
        read_outbox_max: 0,
        unread_count: 0,
        unread_mentions: 0,
        unread_reactions: 0,
        pts: 0,
        folder_id: 0,
        ttl_period: None,
        has_draft: false,
        pinned_order: 0,
        is_pinned: false,
        is_unread_mark: false,
        notify_mute_until: None,
        notify_settings: None,
        updated_at: 1_700_000_000,
    }
}

fn sample_user_message(message_id: i64, user_id: i64) -> LocalMessage {
    LocalMessage {
        app_id: 0,
        message_id,
        peer_type: 1,
        peer_id: user_id,
        from_id_type: 1,
        from_id: 9,
        date: 1_700_000_000,
        message_text: Some("user message".to_string()),
        media_type: 0,
        media_data: None,
        reply_to_msg_id: None,
        reply_to_peer_id: None,
        reply_to_type: None,
        fwd_from_data: None,
        entities_data: None,
        reply_markup_data: None,
        is_outgoing: false,
        is_mentioned: false,
        is_media_unread: false,
        is_silent: false,
        is_post: false,
        is_pinned: false,
        is_e2e: false,
        is_pending: false,
        is_service: false,
        edit_date: None,
        views: None,
        forwards: None,
        grouped_id: None,
        post_author: None,
        via_bot_id: None,
        ttl_period: None,
        reactions_data: None,
        replies_data: None,
        action_type: None,
        action_data: None,
        local_request_id: None,
        pending_request_status: None,
        raw_data: None,
        created_at: 1_700_000_000,
    }
}

fn sample_chat_message(message_id: i64, chat_id: i64) -> LocalMessage {
    LocalMessage {
        app_id: 0,
        message_id,
        peer_type: 2,
        peer_id: chat_id,
        from_id_type: 1,
        from_id: 42,
        date: 1_700_000_000,
        message_text: Some("chat message".to_string()),
        media_type: 0,
        media_data: None,
        reply_to_msg_id: None,
        reply_to_peer_id: None,
        reply_to_type: None,
        fwd_from_data: None,
        entities_data: None,
        reply_markup_data: None,
        is_outgoing: false,
        is_mentioned: false,
        is_media_unread: false,
        is_silent: false,
        is_post: false,
        is_pinned: false,
        is_e2e: true,
        is_pending: false,
        is_service: false,
        edit_date: None,
        views: None,
        forwards: None,
        grouped_id: None,
        post_author: None,
        via_bot_id: None,
        ttl_period: None,
        reactions_data: None,
        replies_data: None,
        action_type: None,
        action_data: None,
        local_request_id: None,
        pending_request_status: None,
        raw_data: None,
        created_at: 1_700_000_000,
    }
}

fn sample_chat(chat_id: i64, participants_count: i32, version: i32) -> LocalChat {
    LocalChat {
        app_id: 0,
        chat_id,
        title: "chat".to_string(),
        photo_id: None,
        photo_stripped: None,
        participants_count,
        date: 1_700_000_000,
        version,
        is_creator: false,
        is_left: false,
        is_deactivated: false,
        admin_rights: 0,
        default_banned_rights: 0,
        raw_data: None,
        updated_at: 1_700_000_000,
    }
}

fn sample_channel(channel_id: i64, default_banned_rights: i64) -> LocalChannel {
    LocalChannel {
        app_id: 0,
        channel_id,
        access_hash: 0,
        title: "channel".to_string(),
        username: None,
        photo_id: None,
        photo_stripped: None,
        date: 1_700_000_000,
        participants_count: Some(10),
        is_broadcast: false,
        is_megagroup: true,
        is_gigagroup: false,
        is_forum: false,
        is_creator: false,
        is_left: false,
        is_verified: false,
        is_restricted: false,
        admin_rights: 0,
        banned_rights: 0,
        default_banned_rights,
        raw_data: None,
        updated_at: 1_700_000_000,
    }
}

fn sample_user(user_id: i64) -> LocalUser {
    LocalUser {
        app_id: 0,
        user_id,
        access_hash: 0,
        first_name: "Old".to_string(),
        last_name: "User".to_string(),
        username: Some("old_username".to_string()),
        phone: Some("10086".to_string()),
        photo_id: None,
        photo_stripped: None,
        status: UserStatus::Empty,
        is_bot: false,
        is_verified: false,
        is_premium: false,
        is_scam: false,
        is_fake: false,
        is_deleted: false,
        is_restricted: false,
        raw_data: None,
        updated_at: 1_700_000_000,
    }
}

fn sample_contact(user_id: i64) -> LocalContact {
    LocalContact {
        app_id: 0,
        user_id,
        is_mutual: true,
        is_close_friend: false,
        added_at: 1_700_000_000,
    }
}

fn make_uk_user(user_id: i64, first_name: &str, username_text: &str) -> User {
    User {
        kind: Some(user::Kind::User(UserCtor {
            id: user_id,
            first_name: Some(first_name.to_string()),
            usernames: vec![Username {
                kind: Some(username::Kind::Username(UsernameCtor {
                    username: username_text.to_string(),
                    editable: Some(false),
                    active: Some(true),
                })),
            }],
            ..Default::default()
        })),
    }
}

fn make_uk_chat_forbidden(chat_id: i64, title: &str) -> Chat {
    Chat {
        kind: Some(chat::Kind::ChatForbidden(ChatForbiddenCtor {
            id: chat_id,
            title: title.to_string(),
        })),
    }
}

fn make_uk_channel_forbidden(channel_id: i64, title: &str) -> Chat {
    Chat {
        kind: Some(chat::Kind::ChannelForbidden(ChannelForbiddenCtor {
            broadcast: Some(false),
            megagroup: Some(true),
            id: channel_id,
            access_hash: 9_001_001,
            title: title.to_string(),
            until_date: None,
        })),
    }
}

fn make_channel_participant(user_id: i64) -> ChannelParticipant {
    ChannelParticipant {
        kind: Some(channel_participant::Kind::ChannelParticipant(
            ChannelParticipantCtor {
                user_id,
                date: 1_700_000_000,
                subscription_until_date: None,
            },
        )),
    }
}

fn reaction_emoji(emoticon: &str) -> Reaction {
    Reaction {
        kind: Some(reaction::Kind::ReactionEmoji(ReactionEmojiCtor {
            emoticon: emoticon.to_string(),
        })),
    }
}

fn reaction_count_entry(emoticon: &str, count: i32) -> ReactionCount {
    ReactionCount {
        kind: Some(reaction_count::Kind::ReactionCount(ReactionCountCtor {
            chosen_order: None,
            reaction: Some(reaction_emoji(emoticon)),
            count,
        })),
    }
}

fn extended_media_preview(w: i32, h: i32) -> MessageExtendedMedia {
    MessageExtendedMedia {
        kind: Some(message_extended_media::Kind::MessageExtendedMediaPreview(
            MessageExtendedMediaPreviewCtor {
                w: Some(w),
                h: Some(h),
                thumb: None,
                video_duration: None,
            },
        )),
    }
}

fn poll_value(poll_id: i64, question: &str) -> Poll {
    Poll {
        kind: Some(poll::Kind::Poll(PollCtor {
            id: poll_id,
            closed: Some(false),
            public_voters: Some(true),
            multiple_choice: Some(false),
            quiz: Some(false),
            question: Some(TextWithEntities {
                kind: Some(text_with_entities::Kind::TextWithEntities(
                    TextWithEntitiesCtor {
                        text: question.to_string(),
                        entities: Vec::new(),
                    },
                )),
            }),
            answers: Vec::new(),
            close_period: None,
            close_date: None,
        })),
    }
}

fn poll_results_value(total_voters: i32) -> PollResults {
    PollResults {
        kind: Some(poll_results::Kind::PollResults(PollResultsCtor {
            min: Some(false),
            results: Vec::new(),
            total_voters: Some(total_voters),
            recent_voters: Vec::new(),
            solution: None,
            solution_entities: Vec::new(),
        })),
    }
}

fn web_page_pending_value(id: i64, url: &str, date: i32) -> WebPage {
    WebPage {
        kind: Some(web_page::Kind::WebPagePending(WebPagePendingCtor {
            id,
            url: Some(url.to_string()),
            date,
        })),
    }
}

fn web_page_value(id: i64, url: &str, title: &str) -> WebPage {
    WebPage {
        kind: Some(web_page::Kind::WebPage(WebPageCtor {
            has_large_media: None,
            video_cover_photo: None,
            id,
            url: url.to_string(),
            display_url: url.to_string(),
            hash: 1,
            r#type: Some("article".to_string()),
            site_name: Some("example".to_string()),
            title: Some(title.to_string()),
            description: Some("preview".to_string()),
            photo: None,
            embed_url: None,
            embed_type: None,
            embed_width: None,
            embed_height: None,
            duration: None,
            author: None,
            document: None,
            cached_page: None,
            attributes: Vec::new(),
        })),
    }
}

fn decode_reaction_counts(payload: &[u8]) -> BTreeMap<String, i32> {
    let reactions = MessageReactions::decode(payload).expect("decode reactions payload");
    let Some(message_reactions::Kind::MessageReactions(value)) = reactions.kind else {
        return BTreeMap::new();
    };
    value
        .results
        .into_iter()
        .filter_map(|entry| {
            let inner = match entry.kind {
                Some(reaction_count::Kind::ReactionCount(inner)) => inner,
                None => return None,
            };
            let reaction = inner.reaction?;
            let key = match reaction.kind {
                Some(reaction::Kind::ReactionEmoji(value)) => {
                    format!("emoji:{}", value.emoticon)
                }
                Some(reaction::Kind::ReactionCustomEmoji(value)) => {
                    format!("custom:{}", value.document_id)
                }
                Some(reaction::Kind::ReactionPaid(_)) => "paid".to_string(),
                _ => return None,
            };
            Some((key, inner.count))
        })
        .collect()
}

#[tokio::test]
async fn apply_typed_update_handles_new_message() {
    let storage = open_storage();
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
            message: Some(make_uk_message(2001, 101, "hello")),
            pts: 1,
            pts_count: 1,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply typed update");
    assert!(storage
        .message_exists(1, 2001, 101)
        .await
        .expect("message exists"));
    assert!(matches!(events.first(), Some(SdkUpdate::NewMessage { .. })));
    let dialog = storage
        .get_dialog(1, 2001)
        .await
        .expect("load auto-created dialog")
        .expect("dialog should be auto-created for new message");
    assert_eq!(dialog.top_message, 101);
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
            if dialog.peer_type == 1 && dialog.peer_id == 2001 && dialog.top_message == 101
    )));
}

#[tokio::test]
async fn apply_typed_update_inbound_new_message_increments_unread_count() {
    let storage = open_storage();
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
            message: Some(make_zymix_uk_message_from_sender(
                2001,
                3001,
                102,
                "hello inbound",
            )),
            pts: 1,
            pts_count: 1,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply inbound new message");
    let dialog = storage
        .get_dialog(1, 2001)
        .await
        .expect("load dialog")
        .expect("dialog should exist");
    assert_eq!(dialog.top_message, 102);
    assert_eq!(dialog.unread_count, 1);
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
            if dialog.peer_type == 1
                && dialog.peer_id == 2001
                && dialog.top_message == 102
                && dialog.unread_count == 1
    )));
}

#[tokio::test]
async fn apply_typed_update_outgoing_new_message_does_not_increment_unread_count() {
    let storage = open_storage();
    let mut message = make_uk_message(2002, 103, "hello outbound");
    if let Some(uk_message::Kind::Message(ref mut inner)) = message.kind {
        inner.out = Some(true);
    }
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
            message: Some(message),
            pts: 1,
            pts_count: 1,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply outgoing new message");
    let dialog = storage
        .get_dialog(1, 2002)
        .await
        .expect("load dialog")
        .expect("dialog should exist");
    assert_eq!(dialog.top_message, 103);
    assert_eq!(dialog.unread_count, 0);
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
            if dialog.peer_type == 1
                && dialog.peer_id == 2002
                && dialog.top_message == 103
                && dialog.unread_count == 0
    )));
}

#[tokio::test]
async fn apply_typed_update_new_scheduled_message_persists_message() {
    let storage = open_storage();
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewScheduledMessage(
            UpdateNewScheduledMessageCtor {
                message: Some(make_uk_message(2002, 131, "scheduled hello")),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply new scheduled message");
    assert!(storage
        .message_exists(1, 2002, 131)
        .await
        .expect("scheduled message exists"));
    assert!(matches!(events.first(), Some(SdkUpdate::NewMessage { .. })));
}

#[tokio::test]
async fn apply_typed_update_quick_reply_message_persists_message() {
    let storage = open_storage();
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateQuickReplyMessage(
            UpdateQuickReplyMessageCtor {
                message: Some(make_uk_message(2003, 132, "quick reply message")),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply quick reply message");
    assert!(storage
        .message_exists(1, 2003, 132)
        .await
        .expect("quick reply message exists"));
    assert!(matches!(events.first(), Some(SdkUpdate::NewMessage { .. })));
}

#[tokio::test]
async fn apply_typed_update_delete_quick_reply_removes_messages_with_shortcut_id() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 5201))
        .await
        .expect("seed quick reply dialog");
    storage
        .upsert_messages(&[
            attach_quick_reply_shortcut(sample_user_message(1321, 5201), 71),
            attach_quick_reply_shortcut(sample_user_message(1322, 5201), 72),
        ])
        .await
        .expect("seed quick reply shortcut messages");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteQuickReply(
            UpdateDeleteQuickReplyCtor { shortcut_id: 71 },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply delete quick reply");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessagesDeleted {
            peer_type: 1,
            peer_id: 5201,
            message_ids,
        } if message_ids == &vec![1321]
    )));

    assert!(!storage
        .message_exists(1, 5201, 1321)
        .await
        .expect("shortcut 71 message removed"));
    assert!(storage
        .message_exists(1, 5201, 1322)
        .await
        .expect("other shortcut message remains"));
}

#[tokio::test]
async fn apply_typed_update_quick_replies_prunes_missing_or_empty_shortcuts() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 5202))
        .await
        .expect("seed quick replies dialog");
    storage
        .upsert_messages(&[
            attach_quick_reply_shortcut(sample_user_message(1331, 5202), 81),
            attach_quick_reply_shortcut(sample_user_message(1332, 5202), 82),
            attach_quick_reply_shortcut(sample_user_message(1333, 5202), 83),
        ])
        .await
        .expect("seed quick replies messages");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateQuickReplies(
            UpdateQuickRepliesCtor {
                quick_replies: vec![make_quick_reply(81, 1331, 1), make_quick_reply(83, 1333, 0)],
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply quick replies snapshot");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessagesDeleted {
            peer_type: 1,
            peer_id: 5202,
            message_ids,
        } if message_ids == &vec![1332, 1333]
    )));

    assert!(storage
        .message_exists(1, 5202, 1331)
        .await
        .expect("active shortcut message remains"));
    assert!(!storage
        .message_exists(1, 5202, 1332)
        .await
        .expect("missing shortcut message removed"));
    assert!(!storage
        .message_exists(1, 5202, 1333)
        .await
        .expect("empty shortcut message removed"));
}

#[tokio::test]
async fn apply_typed_update_new_quick_reply_with_zero_count_prunes_shortcut_messages() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 5203))
        .await
        .expect("seed new quick reply dialog");
    storage
        .upsert_messages(&[
            attach_quick_reply_shortcut(sample_user_message(1341, 5203), 91),
            attach_quick_reply_shortcut(sample_user_message(1342, 5203), 92),
        ])
        .await
        .expect("seed new quick reply messages");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewQuickReply(
            UpdateNewQuickReplyCtor {
                quick_reply: Some(make_quick_reply(91, 1341, 0)),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply new quick reply");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessagesDeleted {
            peer_type: 1,
            peer_id: 5203,
            message_ids,
        } if message_ids == &vec![1341]
    )));

    assert!(!storage
        .message_exists(1, 5203, 1341)
        .await
        .expect("shortcut 91 message removed"));
    assert!(storage
        .message_exists(1, 5203, 1342)
        .await
        .expect("other shortcut message remains"));
}

#[tokio::test]
async fn apply_typed_update_delete_quick_reply_scans_custom_folder_dialogs() {
    let storage = open_storage();
    let mut dialog = sample_dialog(1, 5204);
    dialog.folder_id = 9;
    storage
        .upsert_dialog(&dialog)
        .await
        .expect("seed custom-folder quick reply dialog");
    storage
        .upsert_message(&attach_quick_reply_shortcut(
            sample_user_message(1351, 5204),
            95,
        ))
        .await
        .expect("seed custom-folder quick reply message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteQuickReply(
            UpdateDeleteQuickReplyCtor { shortcut_id: 95 },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply delete quick reply in custom folder");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessagesDeleted {
            peer_type: 1,
            peer_id: 5204,
            message_ids,
        } if message_ids == &vec![1351]
    )));
    assert!(!storage
        .message_exists(1, 5204, 1351)
        .await
        .expect("custom-folder shortcut message removed"));
}

#[tokio::test]
async fn apply_typed_update_bot_new_business_message_persists_message() {
    let storage = open_storage();
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotNewBusinessMessage(
            UpdateBotNewBusinessMessageCtor {
                connection_id: "biz-conn-1".to_string(),
                message: Some(make_uk_message(2004, 133, "business inbound")),
                reply_to_message: None,
                qts: 1,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot new business message");
    assert!(storage
        .message_exists(1, 2004, 133)
        .await
        .expect("business message exists"));
    assert!(matches!(events.first(), Some(SdkUpdate::NewMessage { .. })));
}

#[tokio::test]
async fn apply_typed_update_new_encrypted_message_persists_message() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(2, 4601))
        .await
        .expect("seed encrypted dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
            UpdateNewEncryptedMessageCtor {
                message: Some(EncryptedMessage {
                    kind: Some(encrypted_message::Kind::EncryptedMessage(
                        EncryptedMessageCtor {
                            random_id: 910_001,
                            chat_id: 4601,
                            date: 1_700_000_333,
                            bytes: vec![1, 2, 3, 4],
                            file: None,
                        },
                    )),
                }),
                qts: 7,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply new encrypted message");

    let message = first_new_message(events.as_slice());
    assert_eq!(message.peer_type, 2);
    assert_eq!(message.peer_id, 4601);
    assert_eq!(
        message.message_text.as_deref(),
        Some("[encrypted:legacy:4 bytes]")
    );
    assert!(message.is_e2e);
    let stored_message_id = message.message_id;

    let stored = storage
        .get_messages_around(2, 4601, stored_message_id, 3)
        .await
        .expect("load encrypted message")
        .into_iter()
        .find(|message| message.message_id == stored_message_id)
        .expect("encrypted message should exist");
    assert_eq!(
        stored.message_text.as_deref(),
        Some("[encrypted:legacy:4 bytes]")
    );
    assert!(stored.raw_data.is_some());
}

#[tokio::test]
async fn apply_typed_update_group_call_message_persists_message() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(3, 8801))
        .await
        .expect("seed group call dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateGroupCallMessage(
            UpdateGroupCallMessageCtor {
                call: Some(InputGroupCall {
                    kind: Some(input_group_call::Kind::InputGroupCall(InputGroupCallCtor {
                        id: 8801,
                        access_hash: 1,
                    })),
                }),
                message: Some(GroupCallMessage {
                    kind: Some(group_call_message::Kind::GroupCallMessage(
                        GroupCallMessageCtor {
                            from_admin: None,
                            id: 331,
                            from_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 9801,
                                    app_id: None,
                                })),
                            }),
                            date: 1_700_000_444,
                            message: Some(TextWithEntities {
                                kind: Some(text_with_entities::Kind::TextWithEntities(
                                    TextWithEntitiesCtor {
                                        text: "group call hello".to_string(),
                                        entities: Vec::new(),
                                    },
                                )),
                            }),
                            paid_message_stars: None,
                        },
                    )),
                }),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply group call message");
    let message = first_new_message(events.as_slice());
    assert_eq!(message.peer_type, 3);
    assert_eq!(message.peer_id, 8801);
    assert_eq!(message.message_id, 331);
    assert_eq!(message.from_id_type, 1);
    assert_eq!(message.from_id, 9801);
    assert_eq!(message.message_text.as_deref(), Some("group call hello"));

    let stored = storage
        .get_messages_around(3, 8801, 331, 3)
        .await
        .expect("load group call message")
        .into_iter()
        .find(|message| message.message_id == 331)
        .expect("group call message should exist");
    assert_eq!(stored.message_text.as_deref(), Some("group call hello"));
}

#[tokio::test]
async fn apply_typed_update_group_call_encrypted_message_persists_message() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(3, 8802))
        .await
        .expect("seed encrypted group call dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateGroupCallEncryptedMessage(
            UpdateGroupCallEncryptedMessageCtor {
                call: Some(InputGroupCall {
                    kind: Some(input_group_call::Kind::InputGroupCall(InputGroupCallCtor {
                        id: 8802,
                        access_hash: 2,
                    })),
                }),
                from_id: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 9802,
                        app_id: None,
                    })),
                }),
                encrypted_message: vec![9, 8, 7, 6],
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply group call encrypted message");

    let message = first_new_message(events.as_slice());
    assert_eq!(message.peer_type, 3);
    assert_eq!(message.peer_id, 8802);
    assert_eq!(message.from_id_type, 1);
    assert_eq!(message.from_id, 9802);
    assert_eq!(
        message.message_text.as_deref(),
        Some("[group_call_encrypted:4 bytes]")
    );
    assert!(message.message_id > 0);
    let stored_message_id = message.message_id;

    let stored = storage
        .get_messages_around(3, 8802, stored_message_id, 3)
        .await
        .expect("load encrypted group call message")
        .into_iter()
        .find(|message| message.message_id == stored_message_id)
        .expect("encrypted group call message should exist");
    assert_eq!(stored.raw_data, Some(vec![9, 8, 7, 6]));
}

#[tokio::test]
async fn apply_typed_update_bot_edit_business_message_updates_message() {
    let storage = open_storage();
    storage
        .upsert_message(&sample_user_message(7111, 2011))
        .await
        .expect("seed user message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotEditBusinessMessage(
            UpdateBotEditBusinessMessageCtor {
                connection_id: "biz-conn-2".to_string(),
                message: Some(make_uk_message(2011, 7111, "business edited")),
                reply_to_message: None,
                qts: 2,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot edit business message");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessageEdited { message }
            if message.peer_type == 1
                && message.peer_id == 2011
                && message.message_id == 7111
                && message.message_text.as_deref() == Some("business edited")
    )));

    let stored = storage
        .get_messages_around(1, 2011, 7111, 3)
        .await
        .expect("query edited business message")
        .into_iter()
        .find(|message| message.message_id == 7111)
        .expect("edited business message exists");
    assert_eq!(stored.message_text.as_deref(), Some("business edited"));
}

#[tokio::test]
async fn apply_typed_update_message_id_maps_pending_local_message() {
    let storage = open_storage();
    let mut pending = sample_user_message(700001, 5501);
    pending.local_request_id = Some(9981);
    pending.is_pending = true;
    storage
        .upsert_message(&pending)
        .await
        .expect("seed pending message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateMessageId(UpdateMessageIdCtor {
            id: 888,
            random_id: 9981,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply message id update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessageSentSuccess {
            local_request_id: 9981,
            local_message_id: 700001,
            server_message
        } if server_message.message_id == 888 && !server_message.is_pending
    )));

    assert!(!storage
        .message_exists(1, 5501, 700001)
        .await
        .expect("old local message removed"));
    assert!(storage
        .message_exists(1, 5501, 888)
        .await
        .expect("server message inserted"));
}

#[tokio::test]
async fn apply_typed_update_message_id_resolves_local_request_id_via_pending_request_random_id() {
    let storage = open_storage();
    let random_id = 66_991;
    let send_request = MessagesSendMessageRequest {
        no_webpage: None,
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(InputPeer {
            kind: Some(im_protocol::protocol::input_peer::Kind::InputPeerUser(
                InputPeerUserCtor {
                    user_id: 5502,
                    access_hash: 0,
                    app_id: None,
                },
            )),
        }),
        reply_to: None,
        message: "pending req random id".to_string(),
        random_id,
        reply_markup: None,
        entities: Vec::new(),
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };
    let pending_request_id = storage
        .insert_pending_request(
            ApiMethodId::ApiMessagesSendmessage as i32,
            "messages.sendMessage",
            send_request.encode_to_vec().as_slice(),
            10,
            None,
        )
        .await
        .expect("insert pending sendMessage request");

    let mut pending_message = sample_user_message(700_002, 5502);
    pending_message.local_request_id = Some(pending_request_id);
    pending_message.is_pending = true;
    storage
        .upsert_message(&pending_message)
        .await
        .expect("seed pending message bound to local_request_id");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateMessageId(UpdateMessageIdCtor {
            id: 889,
            random_id,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply message id update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessageSentSuccess {
            local_request_id,
            local_message_id: 700_002,
            server_message
        } if *local_request_id == pending_request_id
            && server_message.message_id == 889
            && !server_message.is_pending
            && server_message.local_request_id == Some(pending_request_id)
    )));

    assert!(storage
        .message_exists(1, 5502, 889)
        .await
        .expect("server message inserted"));
    assert!(!storage
        .message_exists(1, 5502, 700_002)
        .await
        .expect("old local message removed"));
}

#[tokio::test]
async fn apply_typed_update_handles_edit_message() {
    let storage = open_storage();
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateEditMessage(UpdateEditMessageCtor {
            message: Some(make_uk_message(2001, 101, "edited")),
            pts: 2,
            pts_count: 1,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply edit message");
    let messages = storage
        .get_messages_forward(1, 2001, 0, 10)
        .await
        .expect("query messages");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].message_text.as_deref(), Some("edited"));
    assert!(matches!(
        events.first(),
        Some(SdkUpdate::MessageEdited { .. })
    ));
}

#[tokio::test]
async fn apply_typed_update_handles_delete_channel_messages() {
    let storage = open_storage();
    storage
        .upsert_messages(&[
            sample_channel_message(100, 9001),
            sample_channel_message(101, 9001),
        ])
        .await
        .expect("upsert channel messages");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
            UpdateDeleteChannelMessagesCtor {
                channel_id: 9001,
                messages: vec![100],
                pts: 2,
                pts_count: 1,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply delete channel messages");
    assert!(matches!(
        events.first(),
        Some(SdkUpdate::MessagesDeleted {
            peer_type: 3,
            peer_id: 9001,
            ..
        })
    ));
    assert!(!storage
        .message_exists(3, 9001, 100)
        .await
        .expect("deleted message should not exist"));
    assert!(storage
        .message_exists(3, 9001, 101)
        .await
        .expect("other message should remain"));
}

#[tokio::test]
async fn apply_typed_update_delete_channel_messages_emits_dialog_update() {
    let storage = open_storage();
    storage
        .upsert_dialog(&LocalDialog {
            top_message: 101,
            unread_count: 2,
            read_inbox_max: 0,
            ..sample_dialog(3, 9001)
        })
        .await
        .expect("seed channel dialog");
    storage
        .upsert_messages(&[
            sample_channel_message(100, 9001),
            sample_channel_message(101, 9001),
        ])
        .await
        .expect("upsert channel messages");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
            UpdateDeleteChannelMessagesCtor {
                channel_id: 9001,
                messages: vec![101],
                pts: 2,
                pts_count: 1,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply delete channel messages");
    assert!(matches!(
        events.first(),
        Some(SdkUpdate::MessagesDeleted {
            peer_type: 3,
            peer_id: 9001,
            message_ids
        }) if message_ids == &vec![101]
    ));
    assert!(matches!(
        events.get(1),
        Some(SdkUpdate::DialogUpdated { dialog })
            if dialog.peer_type == 3
                && dialog.peer_id == 9001
                && dialog.top_message == 100
                && dialog.unread_count == 1
    ));

    let repeated_events = apply_typed_update(&storage, &update)
        .await
        .expect("repeat delete channel messages");
    assert!(
        repeated_events.is_empty(),
        "repeated channel delete should be a no-op, got {repeated_events:?}"
    );
}

#[tokio::test]
async fn apply_typed_update_channel_available_messages_removes_messages_before_min_id() {
    let storage = open_storage();
    storage
        .upsert_dialog(&LocalDialog {
            top_message: 130,
            unread_count: 4,
            read_inbox_max: 0,
            ..sample_dialog(3, 9101)
        })
        .await
        .expect("seed channel dialog");
    storage
        .upsert_messages(&[
            sample_channel_message(100, 9101),
            sample_channel_message(120, 9101),
            sample_channel_message(121, 9101),
            sample_channel_message(130, 9101),
        ])
        .await
        .expect("seed channel messages");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelAvailableMessages(
            UpdateChannelAvailableMessagesCtor {
                channel_id: 9101,
                available_min_id: 121,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply channel available messages");
    assert!(matches!(
        events.first(),
        Some(SdkUpdate::MessagesDeleted {
            peer_type: 3,
            peer_id: 9101,
            message_ids
        }) if message_ids == &vec![100, 120]
    ));
    assert!(matches!(
        events.get(1),
        Some(SdkUpdate::DialogUpdated { dialog })
            if dialog.peer_type == 3
                && dialog.peer_id == 9101
                && dialog.top_message == 130
                && dialog.unread_count == 2
    ));

    assert!(!storage
        .message_exists(3, 9101, 100)
        .await
        .expect("message 100 removed"));
    assert!(!storage
        .message_exists(3, 9101, 120)
        .await
        .expect("message 120 removed"));
    assert!(storage
        .message_exists(3, 9101, 121)
        .await
        .expect("boundary message remains"));
    assert!(storage
        .message_exists(3, 9101, 130)
        .await
        .expect("newer message remains"));

    let repeated_events = apply_typed_update(&storage, &update)
        .await
        .expect("repeat channel available messages");
    assert!(
        repeated_events.is_empty(),
        "repeated channel available cleanup should be a no-op, got {repeated_events:?}"
    );
}

#[tokio::test]
async fn apply_typed_update_channel_too_long_cleans_channel_and_updates_pts() {
    let storage = open_storage();
    storage
        .upsert_messages(&[
            sample_channel_message(801, 9401),
            sample_channel_message(802, 9401),
            sample_channel_message(901, 9402),
        ])
        .await
        .expect("seed channel messages");
    storage
        .save_channel_pts(9401, 12)
        .await
        .expect("seed channel pts");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelTooLong(
            UpdateChannelTooLongCtor {
                channel_id: 9401,
                pts: Some(345),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply channel too long update");
    assert!(events.is_empty());

    assert!(!storage
        .message_exists(3, 9401, 801)
        .await
        .expect("channel message 801 removed"));
    assert!(!storage
        .message_exists(3, 9401, 802)
        .await
        .expect("channel message 802 removed"));
    assert!(storage
        .message_exists(3, 9402, 901)
        .await
        .expect("other channel message remains"));
    assert_eq!(
        storage
            .get_channel_pts(9401)
            .await
            .expect("load channel pts"),
        345
    );
}

#[tokio::test]
async fn apply_typed_update_channel_message_views_updates_existing_message() {
    let storage = open_storage();
    storage
        .upsert_message(&sample_channel_message(210, 9301))
        .await
        .expect("seed channel message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelMessageViews(
            UpdateChannelMessageViewsCtor {
                channel_id: 9301,
                id: 210,
                views: 321,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply channel views update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessageEdited { message }
            if message.peer_type == 3
                && message.peer_id == 9301
                && message.message_id == 210
                && message.views == Some(321)
    )));

    let stored = storage
        .get_messages_around(3, 9301, 210, 3)
        .await
        .expect("load channel messages")
        .into_iter()
        .find(|message| message.message_id == 210)
        .expect("message exists");
    assert_eq!(stored.views, Some(321));
}

#[tokio::test]
async fn apply_typed_update_channel_message_views_is_idempotent_for_repeated_count() {
    let storage = open_storage();
    storage
        .upsert_message(&sample_channel_message(212, 9302))
        .await
        .expect("seed channel message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelMessageViews(
            UpdateChannelMessageViewsCtor {
                channel_id: 9302,
                id: 212,
                views: 322,
            },
        )),
    };

    let first_events = apply_typed_update(&storage, &update)
        .await
        .expect("apply channel views update");
    assert!(matches!(
        first_events.as_slice(),
        [SdkUpdate::MessageEdited { message }]
            if message.peer_type == 3
                && message.peer_id == 9302
                && message.message_id == 212
                && message.views == Some(322)
    ));

    let repeated_events = apply_typed_update(&storage, &update)
        .await
        .expect("replay same channel views update");
    assert!(
        repeated_events.is_empty(),
        "replayed identical channel views update must not emit duplicate MessageEdited"
    );

    let stored = storage
        .get_messages_around(3, 9302, 212, 3)
        .await
        .expect("load channel messages")
        .into_iter()
        .find(|message| message.message_id == 212)
        .expect("message exists");
    assert_eq!(stored.views, Some(322));
}

#[tokio::test]
async fn apply_typed_update_channel_message_forwards_updates_existing_message() {
    let storage = open_storage();
    storage
        .upsert_message(&sample_channel_message(211, 9301))
        .await
        .expect("seed channel message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelMessageForwards(
            UpdateChannelMessageForwardsCtor {
                channel_id: 9301,
                id: 211,
                forwards: 27,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply channel forwards update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessageEdited { message }
            if message.peer_type == 3
                && message.peer_id == 9301
                && message.message_id == 211
                && message.forwards == Some(27)
    )));

    let stored = storage
        .get_messages_around(3, 9301, 211, 3)
        .await
        .expect("load channel messages")
        .into_iter()
        .find(|message| message.message_id == 211)
        .expect("message exists");
    assert_eq!(stored.forwards, Some(27));
}

#[tokio::test]
async fn apply_typed_update_handles_delete_messages_via_lookup() {
    let storage = open_storage();
    storage
        .upsert_messages(&[
            sample_user_message(701, 5001),
            sample_channel_message(702, 9003),
            sample_channel_message(703, 9003),
        ])
        .await
        .expect("seed mixed messages");
    let mut user_dialog = sample_dialog(1, 5001);
    user_dialog.top_message = 701;
    user_dialog.unread_count = 1;
    storage
        .upsert_dialog(&user_dialog)
        .await
        .expect("seed user dialog");
    let mut channel_dialog = sample_dialog(3, 9003);
    channel_dialog.top_message = 703;
    channel_dialog.unread_count = 2;
    storage
        .upsert_dialog(&channel_dialog)
        .await
        .expect("seed channel dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteMessages(
            UpdateDeleteMessagesCtor {
                messages: vec![701, 702],
                pts: 6,
                pts_count: 2,
                app_id: None,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply delete messages with lookup");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessagesDeleted {
            peer_type: 1,
            peer_id: 5001,
            message_ids
        } if message_ids == &vec![701]
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessagesDeleted {
            peer_type: 3,
            peer_id: 9003,
            message_ids
        } if message_ids == &vec![702]
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
            if dialog.peer_type == 1
                && dialog.peer_id == 5001
                && dialog.top_message == 0
                && dialog.unread_count == 0
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
            if dialog.peer_type == 3
                && dialog.peer_id == 9003
                && dialog.top_message == 703
                && dialog.unread_count == 1
    )));

    assert!(!storage
        .message_exists(1, 5001, 701)
        .await
        .expect("user message should be deleted"));
    assert!(!storage
        .message_exists(3, 9003, 702)
        .await
        .expect("channel message should be deleted"));
    assert!(storage
        .message_exists(3, 9003, 703)
        .await
        .expect("untouched message should remain"));
}

#[tokio::test]
async fn apply_typed_update_delete_messages_is_idempotent_for_repeated_update() {
    let storage = open_storage();
    storage
        .upsert_messages(&[
            sample_user_message(711, 5011),
            sample_user_message(712, 5011),
        ])
        .await
        .expect("seed messages");
    let mut dialog = sample_dialog(1, 5011);
    dialog.top_message = 712;
    dialog.unread_count = 2;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteMessages(
            UpdateDeleteMessagesCtor {
                messages: vec![712],
                pts: 9,
                pts_count: 1,
                app_id: None,
            },
        )),
    };

    let first_events = apply_typed_update(&storage, &update)
        .await
        .expect("first delete apply");
    assert!(first_events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessagesDeleted {
            peer_type: 1,
            peer_id: 5011,
            message_ids
        } if message_ids == &vec![712]
    )));
    assert!(first_events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
            if dialog.peer_type == 1
                && dialog.peer_id == 5011
                && dialog.top_message == 711
                && dialog.unread_count == 1
    )));

    let second_events = apply_typed_update(&storage, &update)
        .await
        .expect("second delete apply");
    assert!(
        second_events.is_empty(),
        "repeated delete update must not emit duplicate app-facing events: {second_events:?}"
    );
    let dialog = storage
        .get_dialog(1, 5011)
        .await
        .expect("load dialog")
        .expect("dialog should remain");
    assert_eq!(dialog.top_message, 711);
    assert_eq!(dialog.unread_count, 1);
    assert!(storage
        .message_exists(1, 5011, 711)
        .await
        .expect("remaining message should exist"));
    assert!(!storage
        .message_exists(1, 5011, 712)
        .await
        .expect("deleted message should stay deleted"));
}

#[tokio::test]
async fn apply_typed_update_delete_quick_reply_messages_uses_lookup() {
    let storage = open_storage();
    storage
        .upsert_messages(&[
            sample_user_message(731, 5011),
            sample_channel_message(732, 9013),
            sample_channel_message(733, 9013),
        ])
        .await
        .expect("seed quick reply messages");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteQuickReplyMessages(
            UpdateDeleteQuickReplyMessagesCtor {
                shortcut_id: 42,
                messages: vec![731, 732],
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply delete quick reply messages");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessagesDeleted {
            peer_type: 1,
            peer_id: 5011,
            message_ids,
        } if message_ids == &vec![731]
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessagesDeleted {
            peer_type: 3,
            peer_id: 9013,
            message_ids,
        } if message_ids == &vec![732]
    )));

    assert!(!storage
        .message_exists(1, 5011, 731)
        .await
        .expect("quick reply user message removed"));
    assert!(!storage
        .message_exists(3, 9013, 732)
        .await
        .expect("quick reply channel message removed"));
    assert!(storage
        .message_exists(3, 9013, 733)
        .await
        .expect("unrelated message remains"));
}

#[tokio::test]
async fn apply_typed_update_bot_delete_business_message_uses_peer_coords() {
    let storage = open_storage();
    storage
        .upsert_messages(&[
            sample_user_message(741, 5602),
            sample_user_message(742, 5602),
        ])
        .await
        .expect("seed business peer messages");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotDeleteBusinessMessage(
            UpdateBotDeleteBusinessMessageCtor {
                connection_id: "biz-conn-3".to_string(),
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 5602,
                        app_id: None,
                    })),
                }),
                messages: vec![741, 742, 742],
                qts: 10,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot delete business message");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessagesDeleted {
            peer_type: 1,
            peer_id: 5602,
            message_ids,
        } if message_ids == &vec![741, 742]
    )));
    assert!(!storage
        .message_exists(1, 5602, 741)
        .await
        .expect("business message 741 removed"));
    assert!(!storage
        .message_exists(1, 5602, 742)
        .await
        .expect("business message 742 removed"));
}

#[tokio::test]
async fn apply_typed_update_delete_group_call_messages_uses_call_hint() {
    let storage = open_storage();
    storage
        .upsert_messages(&[
            sample_channel_message(751, 77001),
            sample_channel_message(752, 77001),
            sample_channel_message(753, 77001),
        ])
        .await
        .expect("seed group call messages");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteGroupCallMessages(
            UpdateDeleteGroupCallMessagesCtor {
                call: Some(InputGroupCall {
                    kind: Some(input_group_call::Kind::InputGroupCall(InputGroupCallCtor {
                        id: 77001,
                        access_hash: 1,
                    })),
                }),
                messages: vec![751, 752, 752],
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply delete group call messages");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessagesDeleted {
            peer_type: 3,
            peer_id: 77001,
            message_ids,
        } if message_ids == &vec![751, 752]
    )));
    assert!(!storage
        .message_exists(3, 77001, 751)
        .await
        .expect("group call message 751 removed"));
    assert!(!storage
        .message_exists(3, 77001, 752)
        .await
        .expect("group call message 752 removed"));
    assert!(storage
        .message_exists(3, 77001, 753)
        .await
        .expect("group call message 753 remains"));
}

#[tokio::test]
async fn apply_typed_update_delete_scheduled_messages_merges_sent_messages() {
    let storage = open_storage();
    storage
        .upsert_messages(&[
            sample_user_message(811, 5601),
            sample_user_message(812, 5601),
            sample_user_message(813, 5601),
        ])
        .await
        .expect("seed scheduled messages");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteScheduledMessages(
            UpdateDeleteScheduledMessagesCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 5601,
                        app_id: None,
                    })),
                }),
                messages: vec![811, 812],
                sent_messages: vec![812, 813],
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply delete scheduled messages");
    assert!(matches!(
        events.first(),
        Some(SdkUpdate::MessagesDeleted {
            peer_type: 1,
            peer_id: 5601,
            message_ids
        }) if message_ids == &vec![811, 812, 813]
    ));

    assert!(!storage
        .message_exists(1, 5601, 811)
        .await
        .expect("message 811 removed"));
    assert!(!storage
        .message_exists(1, 5601, 812)
        .await
        .expect("message 812 removed"));
    assert!(!storage
        .message_exists(1, 5601, 813)
        .await
        .expect("message 813 removed"));
}

#[tokio::test]
async fn apply_typed_update_pinned_messages_updates_existing_message() {
    let storage = open_storage();
    storage
        .upsert_message(&sample_user_message(510, 5001))
        .await
        .expect("seed user message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePinnedMessages(
            UpdatePinnedMessagesCtor {
                pinned: Some(true),
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 5001,
                        app_id: None,
                    })),
                }),
                messages: vec![510],
                pts: 11,
                pts_count: 1,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply pinned messages");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessageEdited { message } if message.message_id == 510 && message.is_pinned
    )));

    let stored = storage
        .get_messages_around(1, 5001, 510, 3)
        .await
        .expect("load messages around")
        .into_iter()
        .find(|message| message.message_id == 510)
        .expect("message exists");
    assert!(stored.is_pinned);
}

#[tokio::test]
async fn apply_typed_update_pinned_messages_is_idempotent_for_repeated_update() {
    let storage = open_storage();
    storage
        .upsert_message(&sample_user_message(511, 5002))
        .await
        .expect("seed user message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePinnedMessages(
            UpdatePinnedMessagesCtor {
                pinned: Some(true),
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 5002,
                        app_id: None,
                    })),
                }),
                messages: vec![511],
                pts: 12,
                pts_count: 1,
            },
        )),
    };

    let first_events = apply_typed_update(&storage, &update)
        .await
        .expect("apply pinned messages");
    assert!(matches!(
        first_events.as_slice(),
        [SdkUpdate::MessageEdited { message }]
            if message.message_id == 511 && message.is_pinned
    ));

    let repeated_events = apply_typed_update(&storage, &update)
        .await
        .expect("replay same pinned messages update");
    assert!(
        repeated_events.is_empty(),
        "replayed pinned messages update must not emit duplicate MessageEdited"
    );

    let stored = storage
        .get_messages_around(1, 5002, 511, 3)
        .await
        .expect("load messages around")
        .into_iter()
        .find(|message| message.message_id == 511)
        .expect("message exists");
    assert!(stored.is_pinned);
}

#[tokio::test]
async fn apply_typed_update_pinned_channel_messages_updates_existing_message() {
    let storage = open_storage();
    storage
        .upsert_message(&sample_channel_message(711, 9007))
        .await
        .expect("seed channel message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePinnedChannelMessages(
            UpdatePinnedChannelMessagesCtor {
                pinned: Some(true),
                channel_id: 9007,
                messages: vec![711],
                pts: 12,
                pts_count: 1,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply pinned channel messages");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessageEdited { message } if message.message_id == 711 && message.is_pinned
    )));

    let stored = storage
        .get_messages_around(3, 9007, 711, 3)
        .await
        .expect("load messages around")
        .into_iter()
        .find(|message| message.message_id == 711)
        .expect("message exists");
    assert!(stored.is_pinned);
}

#[tokio::test]
async fn apply_typed_update_message_reactions_updates_message_payload() {
    let storage = open_storage();
    storage
        .upsert_message(&sample_user_message(612, 6002))
        .await
        .expect("seed user message");

    let reactions_payload = MessageReactions {
        kind: Some(message_reactions::Kind::MessageReactions(
            MessageReactionsCtor {
                min: Some(false),
                can_see_list: Some(true),
                reactions_as_tags: Some(false),
                results: Vec::new(),
                recent_reactions: Vec::new(),
                top_reactors: Vec::new(),
            },
        )),
    };

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateMessageReactions(
            UpdateMessageReactionsCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 6002,
                        app_id: None,
                    })),
                }),
                msg_id: 612,
                top_msg_id: None,
                saved_peer_id: None,
                reactions: Some(reactions_payload.clone()),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply message reactions");
    assert!(events.iter().any(|event| matches!(
            event,
            SdkUpdate::MessageEdited { message } if message.message_id == 612 && message.reactions_data.is_some()
        )));

    let stored = storage
        .get_messages_around(1, 6002, 612, 3)
        .await
        .expect("load messages around")
        .into_iter()
        .find(|message| message.message_id == 612)
        .expect("message exists");
    assert_eq!(
        stored.reactions_data,
        Some(reactions_payload.encode_to_vec())
    );
}

#[tokio::test]
async fn apply_typed_update_message_reactions_also_refreshes_dialog() {
    let storage = open_storage();
    storage
        .upsert_message(&sample_user_message(614, 6004))
        .await
        .expect("seed user message");
    storage
        .upsert_dialog(&LocalDialog {
            top_message: 614,
            updated_at: 1_700_000_001,
            ..sample_dialog(1, 6004)
        })
        .await
        .expect("seed dialog");

    let reactions_payload = MessageReactions {
        kind: Some(message_reactions::Kind::MessageReactions(
            MessageReactionsCtor {
                min: Some(false),
                can_see_list: Some(true),
                reactions_as_tags: Some(false),
                results: Vec::new(),
                recent_reactions: Vec::new(),
                top_reactors: Vec::new(),
            },
        )),
    };

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateMessageReactions(
            UpdateMessageReactionsCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 6004,
                        app_id: None,
                    })),
                }),
                msg_id: 614,
                top_msg_id: None,
                saved_peer_id: None,
                reactions: Some(reactions_payload),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply message reactions");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessageEdited { message } if message.message_id == 614
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
            if dialog.peer_type == 1 && dialog.peer_id == 6004 && dialog.top_message == 614
    )));

    let stored = storage
        .get_dialog(1, 6004)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert_eq!(stored.top_message, 614);
}

#[tokio::test]
async fn apply_typed_update_message_reactions_is_idempotent_for_repeated_payload() {
    let storage = open_storage();
    storage
        .upsert_message(&sample_user_message(613, 6003))
        .await
        .expect("seed user message");

    let reactions_payload = MessageReactions {
        kind: Some(message_reactions::Kind::MessageReactions(
            MessageReactionsCtor {
                min: Some(false),
                can_see_list: Some(true),
                reactions_as_tags: Some(false),
                results: Vec::new(),
                recent_reactions: Vec::new(),
                top_reactors: Vec::new(),
            },
        )),
    };

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateMessageReactions(
            UpdateMessageReactionsCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 6003,
                        app_id: None,
                    })),
                }),
                msg_id: 613,
                top_msg_id: None,
                saved_peer_id: None,
                reactions: Some(reactions_payload.clone()),
            },
        )),
    };

    let first_events = apply_typed_update(&storage, &update)
        .await
        .expect("apply message reactions");
    assert!(matches!(
        first_events.as_slice(),
        [SdkUpdate::MessageEdited { message }]
            if message.message_id == 613 && message.reactions_data.is_some()
    ));

    let repeated_events = apply_typed_update(&storage, &update)
        .await
        .expect("replay same message reactions");
    assert!(
        repeated_events.is_empty(),
        "replayed identical reactions payload must not emit duplicate MessageEdited"
    );

    let stored = storage
        .get_messages_around(1, 6003, 613, 3)
        .await
        .expect("load messages around")
        .into_iter()
        .find(|message| message.message_id == 613)
        .expect("message exists");
    assert_eq!(
        stored.reactions_data,
        Some(reactions_payload.encode_to_vec())
    );
}

#[tokio::test]
async fn apply_typed_update_message_extended_media_updates_paid_media_payload() {
    let storage = open_storage();
    let mut message = sample_user_message(645, 6003);
    let original_media = MessageMedia {
        kind: Some(message_media::Kind::MessageMediaPaidMedia(
            MessageMediaPaidMediaCtor {
                stars_amount: 15,
                extended_media: vec![extended_media_preview(40, 40)],
            },
        )),
    };
    message.media_data = Some(original_media.clone().encode_to_vec());
    message.raw_data = Some(
        MessageCtor {
            id: i32::try_from(message.message_id).unwrap_or_default(),
            peer_id: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: message.peer_id,
                    app_id: None,
                })),
            }),
            date: i32::try_from(message.date).unwrap_or_default(),
            media: Some(original_media),
            message: message.message_text.clone().unwrap_or_default(),
            ..Default::default()
        }
        .encode_to_vec(),
    );
    storage
        .upsert_message(&message)
        .await
        .expect("seed message");

    let next_extended = vec![
        extended_media_preview(80, 60),
        extended_media_preview(96, 96),
    ];
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateMessageExtendedMedia(
            UpdateMessageExtendedMediaCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 6003,
                        app_id: None,
                    })),
                }),
                msg_id: 645,
                extended_media: next_extended.clone(),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply extended media update");
    assert!(matches!(
        events.as_slice(),
        [SdkUpdate::MessageEdited { message }] if message.message_id == 645
    ));

    let stored = storage
        .get_messages_around(1, 6003, 645, 3)
        .await
        .expect("load message")
        .into_iter()
        .find(|message| message.message_id == 645)
        .expect("message exists");
    let media = MessageMedia::decode(
        stored
            .media_data
            .as_ref()
            .expect("media payload should exist")
            .as_slice(),
    )
    .expect("decode media payload");
    match media.kind.expect("media kind") {
        message_media::Kind::MessageMediaPaidMedia(value) => {
            assert_eq!(value.extended_media, next_extended);
        }
        other => panic!("unexpected media kind after patch: {:?}", other),
    }
}

#[tokio::test]
async fn apply_typed_update_message_extended_media_ignores_non_extended_media_messages() {
    let storage = open_storage();
    storage
        .upsert_message(&sample_user_message(646, 6004))
        .await
        .expect("seed plain text message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateMessageExtendedMedia(
            UpdateMessageExtendedMediaCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 6004,
                        app_id: None,
                    })),
                }),
                msg_id: 646,
                extended_media: vec![extended_media_preview(32, 32)],
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply extended media update");
    assert!(events.is_empty());
}

#[tokio::test]
async fn apply_typed_update_transcribed_audio_updates_message_text() {
    let storage = open_storage();
    let mut message = sample_user_message(648, 6006);
    message.message_text = Some("before transcript".to_string());
    storage
        .upsert_message(&message)
        .await
        .expect("seed transcribed message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateTranscribedAudio(
            UpdateTranscribedAudioCtor {
                pending: Some(false),
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 6006,
                        app_id: None,
                    })),
                }),
                msg_id: 648,
                transcription_id: 77_001,
                text: "after transcript".to_string(),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply transcribed audio update");
    assert!(matches!(
        events.as_slice(),
        [SdkUpdate::MessageEdited { message }]
            if message.peer_type == 1
                && message.peer_id == 6006
                && message.message_id == 648
                && message.message_text.as_deref() == Some("after transcript")
    ));

    let stored = storage
        .get_messages_around(1, 6006, 648, 3)
        .await
        .expect("load message")
        .into_iter()
        .find(|message| message.message_id == 648)
        .expect("message exists");
    assert_eq!(stored.message_text.as_deref(), Some("after transcript"));
}

#[tokio::test]
async fn apply_typed_update_transcribed_audio_is_idempotent_for_repeated_text() {
    let storage = open_storage();
    let mut message = sample_user_message(651, 6009);
    message.message_text = Some("before transcript".to_string());
    storage
        .upsert_message(&message)
        .await
        .expect("seed transcribed message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateTranscribedAudio(
            UpdateTranscribedAudioCtor {
                pending: Some(false),
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 6009,
                        app_id: None,
                    })),
                }),
                msg_id: 651,
                transcription_id: 77_003,
                text: "final transcript".to_string(),
            },
        )),
    };

    let first_events = apply_typed_update(&storage, &update)
        .await
        .expect("apply transcribed audio update");
    assert!(matches!(
        first_events.as_slice(),
        [SdkUpdate::MessageEdited { message }]
            if message.peer_type == 1
                && message.peer_id == 6009
                && message.message_id == 651
                && message.message_text.as_deref() == Some("final transcript")
    ));

    let repeated_events = apply_typed_update(&storage, &update)
        .await
        .expect("replay same transcribed audio update");
    assert!(
        repeated_events.is_empty(),
        "replayed identical transcription text must not emit duplicate MessageEdited"
    );

    let stored = storage
        .get_messages_around(1, 6009, 651, 3)
        .await
        .expect("load message")
        .into_iter()
        .find(|message| message.message_id == 651)
        .expect("message exists");
    assert_eq!(stored.message_text.as_deref(), Some("final transcript"));
}

#[tokio::test]
async fn apply_typed_update_transcribed_audio_ignores_empty_text() {
    let storage = open_storage();
    let mut message = sample_user_message(649, 6007);
    message.message_text = Some("before transcript".to_string());
    storage
        .upsert_message(&message)
        .await
        .expect("seed transcribed message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateTranscribedAudio(
            UpdateTranscribedAudioCtor {
                pending: Some(true),
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 6007,
                        app_id: None,
                    })),
                }),
                msg_id: 649,
                transcription_id: 77_002,
                text: "   ".to_string(),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply transcribed audio update with empty text");
    assert!(events.is_empty());

    let stored = storage
        .get_messages_around(1, 6007, 649, 3)
        .await
        .expect("load message")
        .into_iter()
        .find(|message| message.message_id == 649)
        .expect("message exists");
    assert_eq!(stored.message_text.as_deref(), Some("before transcript"));
}

#[tokio::test]
async fn apply_typed_update_web_page_updates_matching_media_payload() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 6008))
        .await
        .expect("seed dialog");

    let mut message = sample_user_message(650, 6008);
    message.media_data = Some(
        MessageMedia {
            kind: Some(message_media::Kind::MessageMediaWebPage(
                MessageMediaWebPageCtor {
                    force_large_media: None,
                    force_small_media: None,
                    manual: None,
                    safe: None,
                    webpage: Some(web_page_pending_value(
                        91_001,
                        "https://example.com/a",
                        1_700_000_001,
                    )),
                },
            )),
        }
        .encode_to_vec(),
    );
    storage
        .upsert_message(&message)
        .await
        .expect("seed web page message");

    let next_web_page = web_page_value(91_001, "https://example.com/a", "updated title");
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateWebPage(UpdateWebPageCtor {
            webpage: Some(next_web_page.clone()),
            pts: 1,
            pts_count: 1,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply web page update");
    assert!(matches!(
        events.as_slice(),
        [SdkUpdate::MessageEdited { message }] if message.message_id == 650
    ));

    let stored = storage
        .get_messages_around(1, 6008, 650, 3)
        .await
        .expect("load message")
        .into_iter()
        .find(|message| message.message_id == 650)
        .expect("message exists");
    let media = MessageMedia::decode(
        stored
            .media_data
            .as_ref()
            .expect("media payload should exist")
            .as_slice(),
    )
    .expect("decode media payload");
    match media.kind.expect("media kind") {
        message_media::Kind::MessageMediaWebPage(value) => {
            let webpage = value.webpage.expect("webpage should exist");
            match webpage.kind.expect("webpage kind") {
                web_page::Kind::WebPage(inner) => {
                    assert_eq!(inner.id, 91_001);
                    assert_eq!(inner.title.as_deref(), Some("updated title"));
                }
                other => panic!("unexpected webpage kind after update: {:?}", other),
            }
        }
        other => panic!("unexpected media kind after web page update: {:?}", other),
    }
}

#[tokio::test]
async fn apply_typed_update_web_page_ignores_non_matching_webpage_id() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 6009))
        .await
        .expect("seed dialog");

    let mut message = sample_user_message(651, 6009);
    message.media_data = Some(
        MessageMedia {
            kind: Some(message_media::Kind::MessageMediaWebPage(
                MessageMediaWebPageCtor {
                    force_large_media: None,
                    force_small_media: None,
                    manual: None,
                    safe: None,
                    webpage: Some(web_page_pending_value(
                        91_002,
                        "https://example.com/b",
                        1_700_000_002,
                    )),
                },
            )),
        }
        .encode_to_vec(),
    );
    storage
        .upsert_message(&message)
        .await
        .expect("seed web page message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateWebPage(UpdateWebPageCtor {
            webpage: Some(web_page_value(
                91_999,
                "https://example.com/other",
                "other title",
            )),
            pts: 2,
            pts_count: 1,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply non-matching web page update");
    assert!(events.is_empty());

    let stored = storage
        .get_messages_around(1, 6009, 651, 3)
        .await
        .expect("load message")
        .into_iter()
        .find(|message| message.message_id == 651)
        .expect("message exists");
    let media = MessageMedia::decode(
        stored
            .media_data
            .as_ref()
            .expect("media payload should exist")
            .as_slice(),
    )
    .expect("decode media payload");
    match media.kind.expect("media kind") {
        message_media::Kind::MessageMediaWebPage(value) => {
            let webpage = value.webpage.expect("webpage should exist");
            match webpage.kind.expect("webpage kind") {
                web_page::Kind::WebPagePending(inner) => {
                    assert_eq!(inner.id, 91_002);
                }
                other => panic!("unexpected webpage kind after no-op update: {:?}", other),
            }
        }
        other => panic!("unexpected media kind after no-op update: {:?}", other),
    }
}

#[tokio::test]
async fn apply_typed_update_service_notification_creates_dialog_and_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateServiceNotification(
            UpdateServiceNotificationCtor {
                popup: Some(true),
                invert_media: None,
                inbox_date: Some(1_700_123_456),
                r#type: "promo".to_string(),
                message: "service notification".to_string(),
                media: Some(MessageMedia {
                    kind: Some(message_media::Kind::MessageMediaEmpty(
                        MessageMediaEmptyCtor {},
                    )),
                }),
                entities: Vec::new(),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply service notification update");
    let message = first_new_message(events.as_slice());

    assert_eq!(message.peer_type, 1);
    assert_eq!(message.peer_id, 777_000);
    assert_eq!(message.from_id_type, 1);
    assert_eq!(message.from_id, 777_000);
    assert!(message.is_service);
    assert_eq!(
        message.message_text.as_deref(),
        Some("service notification")
    );
    assert_eq!(message.date, 1_700_123_456);
    assert!(message.media_data.is_some());

    let dialog = storage
        .get_dialog(1, 777_000)
        .await
        .expect("load dialog")
        .expect("service dialog exists");
    assert_eq!(dialog.top_message, message.message_id);

    let stored = storage
        .get_messages_around(1, 777_000, message.message_id, 3)
        .await
        .expect("load message")
        .into_iter()
        .find(|candidate| candidate.message_id == message.message_id)
        .expect("stored message exists");
    assert_eq!(stored.message_text.as_deref(), Some("service notification"));
}

#[tokio::test]
async fn apply_typed_update_service_notification_creates_dialog_with_storage_app_id() {
    let storage = open_storage_with_app_id(1001);

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateServiceNotification(
            UpdateServiceNotificationCtor {
                inbox_date: Some(1_700_000_123),
                message: "tenant scoped service".to_string(),
                ..Default::default()
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply tenant scoped service notification");
    assert!(events
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let dialog = storage
        .get_dialog(1, 777_000)
        .await
        .expect("load service dialog")
        .expect("service dialog exists");
    assert_eq!(dialog.app_id, 1001);
}

#[tokio::test]
async fn apply_typed_update_auto_created_dialog_uses_storage_app_id() {
    let storage = open_storage_with_app_id(2026);

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply tenant scoped pts update");
    assert!(events
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let dialog = storage
        .get_dialog(1, 777_000)
        .await
        .expect("load auto-created dialog")
        .expect("auto-created dialog exists");
    assert_eq!(dialog.app_id, 2026);
}

#[tokio::test]
async fn apply_typed_update_service_notification_deduplicates_same_payload() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateServiceNotification(
            UpdateServiceNotificationCtor {
                popup: Some(false),
                invert_media: None,
                inbox_date: Some(1_700_123_999),
                r#type: "notice".to_string(),
                message: "same payload".to_string(),
                media: Some(MessageMedia {
                    kind: Some(message_media::Kind::MessageMediaEmpty(
                        MessageMediaEmptyCtor {},
                    )),
                }),
                entities: Vec::new(),
            },
        )),
    };

    let first_events = apply_typed_update(&storage, &update)
        .await
        .expect("apply first service notification");
    assert!(first_events
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));
    assert!(first_events
        .iter()
        .any(|event| matches!(event, SdkUpdate::DialogUpdated { .. })));

    let second_events = apply_typed_update(&storage, &update)
        .await
        .expect("apply second service notification");
    assert!(second_events.is_empty());

    let messages = storage
        .get_messages_forward(1, 777_000, 0, 32)
        .await
        .expect("list service messages");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].message_text.as_deref(), Some("same payload"));
}

#[tokio::test]
async fn apply_typed_update_new_authorization_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewAuthorization(
            UpdateNewAuthorizationCtor {
                unconfirmed: Some(true),
                hash: 998_877,
                date: Some(1_700_222_333),
                device: Some("iPhone 15 Pro".to_string()),
                location: Some("London".to_string()),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply new authorization update");
    let message = first_new_message(events.as_slice());

    assert_eq!(message.peer_type, 1);
    assert_eq!(message.peer_id, 777_000);
    assert_eq!(message.from_id_type, 1);
    assert_eq!(message.from_id, 777_000);
    assert!(message.is_service);
    assert_eq!(message.date, 1_700_222_333);
    let text = message
        .message_text
        .as_deref()
        .expect("message text should exist");
    assert!(text.contains("new authorization"));
    assert!(text.contains("hash=998877"));
    assert!(text.contains("device=iPhone 15 Pro"));
    assert!(text.contains("location=London"));
    assert!(text.contains("unconfirmed=true"));

    let dialog = storage
        .get_dialog(1, 777_000)
        .await
        .expect("load system dialog")
        .expect("system dialog exists");
    assert_eq!(dialog.top_message, message.message_id);
}

#[tokio::test]
async fn apply_typed_update_new_authorization_deduplicates_same_payload() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewAuthorization(
            UpdateNewAuthorizationCtor {
                unconfirmed: Some(false),
                hash: 1_000_123,
                date: Some(1_700_223_000),
                device: Some("MacBook Pro".to_string()),
                location: Some("Berlin".to_string()),
            },
        )),
    };

    let first = apply_typed_update(&storage, &update)
        .await
        .expect("apply first new authorization update");
    assert!(first
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let second = apply_typed_update(&storage, &update)
        .await
        .expect("apply second new authorization update");
    assert!(second.is_empty());

    let messages = storage
        .get_messages_forward(1, 777_000, 0, 32)
        .await
        .expect("list system messages");
    assert_eq!(messages.len(), 1);
}

#[tokio::test]
async fn apply_typed_update_privacy_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePrivacy(UpdatePrivacyCtor {
            key: Some(PrivacyKey {
                kind: Some(privacy_key::Kind::PrivacyKeyPhoneNumber(
                    PrivacyKeyPhoneNumberCtor {},
                )),
            }),
            rules: vec![PrivacyRule {
                kind: Some(privacy_rule::Kind::PrivacyValueAllowAll(
                    PrivacyValueAllowAllCtor {},
                )),
            }],
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply privacy update");
    let message = first_new_message(events.as_slice());
    assert_eq!(message.peer_type, 1);
    assert_eq!(message.peer_id, 777_000);
    assert!(message.is_service);
    let text = message
        .message_text
        .as_deref()
        .expect("privacy message text should exist");
    assert!(text.contains("privacy settings updated"));
    assert!(text.contains("key=phone_number"));
    assert!(text.contains("rules=1"));

    let dialog = storage
        .get_dialog(1, 777_000)
        .await
        .expect("load system dialog")
        .expect("system dialog exists");
    assert_eq!(dialog.top_message, message.message_id);
}

#[tokio::test]
async fn apply_typed_update_privacy_deduplicates_same_payload() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePrivacy(UpdatePrivacyCtor {
            key: Some(PrivacyKey {
                kind: Some(privacy_key::Kind::PrivacyKeyPhoneNumber(
                    PrivacyKeyPhoneNumberCtor {},
                )),
            }),
            rules: vec![PrivacyRule {
                kind: Some(privacy_rule::Kind::PrivacyValueAllowAll(
                    PrivacyValueAllowAllCtor {},
                )),
            }],
        })),
    };

    let first = apply_typed_update(&storage, &update)
        .await
        .expect("apply first privacy update");
    assert!(first
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let second = apply_typed_update(&storage, &update)
        .await
        .expect("apply second privacy update");
    assert!(second.is_empty());

    let messages = storage
        .get_messages_forward(1, 777_000, 0, 32)
        .await
        .expect("list system messages");
    assert_eq!(messages.len(), 1);
}

#[tokio::test]
async fn apply_typed_update_theme_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateTheme(UpdateThemeCtor {
            theme: Some(Theme {
                kind: Some(theme::Kind::Theme(ThemeCtor {
                    id: 88_001,
                    access_hash: 66_001,
                    slug: "ocean-blue".to_string(),
                    title: "Ocean Blue".to_string(),
                    ..Default::default()
                })),
            }),
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply theme update");
    let message = first_new_message(events.as_slice());
    assert_eq!(message.peer_type, 1);
    assert_eq!(message.peer_id, 777_000);
    assert!(message.is_service);
    let text = message
        .message_text
        .as_deref()
        .expect("theme message text should exist");
    assert!(text.contains("theme updated"));
    assert!(text.contains("id=88001"));
    assert!(text.contains("slug=ocean-blue"));
    assert!(text.contains("title=Ocean Blue"));
}

#[tokio::test]
async fn apply_typed_update_theme_deduplicates_same_payload() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateTheme(UpdateThemeCtor {
            theme: Some(Theme {
                kind: Some(theme::Kind::Theme(ThemeCtor {
                    id: 88_002,
                    access_hash: 66_002,
                    slug: "minimal".to_string(),
                    title: "Minimal".to_string(),
                    ..Default::default()
                })),
            }),
        })),
    };

    let first = apply_typed_update(&storage, &update)
        .await
        .expect("apply first theme update");
    assert!(first
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let second = apply_typed_update(&storage, &update)
        .await
        .expect("apply second theme update");
    assert!(second.is_empty());

    let messages = storage
        .get_messages_forward(1, 777_000, 0, 32)
        .await
        .expect("list system messages");
    assert_eq!(messages.len(), 1);
}

#[tokio::test]
async fn apply_typed_update_auto_save_settings_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateAutoSaveSettings(
            UpdateAutoSaveSettingsCtor {},
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply auto save settings update");
    let message = first_new_message(events.as_slice());
    assert_eq!(message.peer_type, 1);
    assert_eq!(message.peer_id, 777_000);
    assert!(message.is_service);
    assert_eq!(
        message.message_text.as_deref(),
        Some("auto-save settings updated")
    );
}

#[tokio::test]
async fn apply_typed_update_dialog_filter_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDialogFilter(
            UpdateDialogFilterCtor {
                id: 17,
                filter: None,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply dialog filter update");
    let message = first_new_message(events.as_slice());
    let text = message
        .message_text
        .as_deref()
        .expect("dialog filter message text should exist");
    assert!(text.contains("dialog filter updated"));
    assert!(text.contains("id=17"));
    assert!(text.contains("has_filter=false"));
}

#[tokio::test]
async fn apply_typed_update_dialog_filter_order_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDialogFilterOrder(
            UpdateDialogFilterOrderCtor {
                order: vec![3, 9, 12],
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply dialog filter order update");
    let message = first_new_message(events.as_slice());
    let text = message
        .message_text
        .as_deref()
        .expect("dialog filter order message text should exist");
    assert!(text.contains("dialog filter order updated"));
    assert!(text.contains("count=3"));
    assert!(text.contains("first_id=3"));
}

#[tokio::test]
async fn apply_typed_update_dialog_filters_deduplicates_same_payload() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDialogFilters(
            UpdateDialogFiltersCtor {},
        )),
    };

    let first = apply_typed_update(&storage, &update)
        .await
        .expect("apply first dialog filters update");
    assert!(first
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let second = apply_typed_update(&storage, &update)
        .await
        .expect("apply second dialog filters update");
    assert!(second.is_empty());

    let messages = storage
        .get_messages_forward(1, 777_000, 0, 32)
        .await
        .expect("list system messages");
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0].message_text.as_deref(),
        Some("dialog filters refreshed")
    );
}

#[tokio::test]
async fn apply_typed_update_stories_stealth_mode_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateStoriesStealthMode(
            UpdateStoriesStealthModeCtor {
                stealth_mode: Some(StoriesStealthMode {
                    kind: Some(stories_stealth_mode::Kind::StoriesStealthMode(
                        StoriesStealthModeCtor {
                            active_until_date: Some(1_700_334_400),
                            cooldown_until_date: Some(1_700_338_000),
                        },
                    )),
                }),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply stories stealth mode update");
    let message = first_new_message(events.as_slice());
    let text = message
        .message_text
        .as_deref()
        .expect("stories stealth mode message text should exist");
    assert!(text.contains("stories stealth mode updated"));
    assert!(text.contains("active_until=1700334400"));
    assert!(text.contains("cooldown_until=1700338000"));
}

#[tokio::test]
async fn apply_typed_update_story_id_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateStoryId(UpdateStoryIdCtor {
            id: 123,
            random_id: 9_876_543_210,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply story id update");
    let message = first_new_message(events.as_slice());
    assert!(message.is_service);
    assert_eq!(message.peer_type, 1);
    assert_eq!(message.peer_id, 777_000);
    let text = message
        .message_text
        .as_deref()
        .expect("story id message text should exist");
    assert!(text.contains("story id updated"));
    assert!(text.contains("id=123"));
    assert!(text.contains("random_id=9876543210"));
}

#[tokio::test]
async fn apply_typed_update_story_id_deduplicates_same_payload() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateStoryId(UpdateStoryIdCtor {
            id: 124,
            random_id: 9_876_543_211,
        })),
    };

    let first = apply_typed_update(&storage, &update)
        .await
        .expect("apply first story id update");
    assert!(first
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let second = apply_typed_update(&storage, &update)
        .await
        .expect("apply second story id update");
    assert!(second.is_empty());

    let messages = storage
        .get_messages_forward(1, 777_000, 0, 32)
        .await
        .expect("list system messages");
    assert_eq!(messages.len(), 1);
}

#[tokio::test]
async fn apply_typed_update_sent_phone_code_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateSentPhoneCode(
            UpdateSentPhoneCodeCtor {
                sent_code: Some(AuthSentCode {
                    kind: Some(auth_sent_code::Kind::AuthSentCode(AuthSentCodeCtor {
                        r#type: None,
                        phone_code_hash: "hash_v1".to_string(),
                        next_type: None,
                        timeout: Some(90),
                    })),
                }),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply sent phone code update");
    let message = first_new_message(events.as_slice());
    assert!(message.is_service);
    assert_eq!(message.peer_type, 1);
    assert_eq!(message.peer_id, 777_000);
    assert_eq!(
        message.message_text.as_deref(),
        Some("sent phone code updated kind=sent_code")
    );
}

#[tokio::test]
async fn apply_typed_update_attach_menu_bots_deduplicates_same_payload() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateAttachMenuBots(
            UpdateAttachMenuBotsCtor {},
        )),
    };

    let first = apply_typed_update(&storage, &update)
        .await
        .expect("apply first attach menu bots update");
    assert!(first
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let second = apply_typed_update(&storage, &update)
        .await
        .expect("apply second attach menu bots update");
    assert!(second.is_empty());

    let messages = storage
        .get_messages_forward(1, 777_000, 0, 32)
        .await
        .expect("list system messages");
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0].message_text.as_deref(),
        Some("attach menu bots updated")
    );
}

#[tokio::test]
async fn apply_typed_update_sms_job_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateSmsJob(UpdateSmsJobCtor {
            job_id: "sms_job_001".to_string(),
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply sms job update");
    let message = first_new_message(events.as_slice());
    assert_eq!(message.peer_type, 1);
    assert_eq!(message.peer_id, 777_000);
    assert!(message.is_service);
    assert_eq!(
        message.message_text.as_deref(),
        Some("sms job updated job_id=sms_job_001")
    );
}

#[tokio::test]
async fn apply_typed_update_web_view_result_sent_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateWebViewResultSent(
            UpdateWebViewResultSentCtor {
                query_id: 7_777_888_999,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply web view result sent update");
    let message = first_new_message(events.as_slice());
    assert_eq!(message.peer_type, 1);
    assert_eq!(message.peer_id, 777_000);
    assert!(message.is_service);
    assert_eq!(
        message.message_text.as_deref(),
        Some("webview result sent query_id=7777888999")
    );
}

#[tokio::test]
async fn apply_typed_update_sticker_sets_order_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateStickerSetsOrder(
            im_protocol::protocol::UpdateStickerSetsOrderCtor {
                masks: Some(false),
                emojis: Some(true),
                order: vec![1001, 1002, 1003],
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply sticker sets order update");
    let message = first_new_message(events.as_slice());
    assert_eq!(message.peer_type, 1);
    assert_eq!(message.peer_id, 777_000);
    let text = message
        .message_text
        .as_deref()
        .expect("sticker sets order message text should exist");
    assert!(text.contains("sticker sets order updated"));
    assert!(text.contains("count=3"));
    assert!(text.contains("first_id=1001"));
    assert!(text.contains("masks=false"));
    assert!(text.contains("emojis=true"));
}

#[tokio::test]
async fn apply_typed_update_move_sticker_set_to_top_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateMoveStickerSetToTop(
            im_protocol::protocol::UpdateMoveStickerSetToTopCtor {
                masks: Some(true),
                emojis: Some(false),
                stickerset: 900_001,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply move sticker set to top update");
    let message = first_new_message(events.as_slice());
    assert_eq!(message.peer_type, 1);
    assert_eq!(message.peer_id, 777_000);
    assert_eq!(
        message.message_text.as_deref(),
        Some("sticker set moved to top id=900001 masks=true emojis=false")
    );
}

#[tokio::test]
async fn apply_typed_update_recent_and_saved_updates_do_not_cross_deduplicate() {
    let storage = open_storage();

    let updates = vec![
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateSavedGifs(
                im_protocol::protocol::UpdateSavedGifsCtor {},
            )),
        },
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateRecentStickers(
                im_protocol::protocol::UpdateRecentStickersCtor {},
            )),
        },
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateFavedStickers(
                im_protocol::protocol::UpdateFavedStickersCtor {},
            )),
        },
    ];

    for update in &updates {
        let events = apply_typed_update(&storage, update)
            .await
            .expect("apply recent/saved sticker update");
        assert!(events
            .iter()
            .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));
    }

    let messages = storage
        .get_messages_forward(1, 777_000, 0, 64)
        .await
        .expect("list system messages");
    assert_eq!(messages.len(), 3);
    let mut texts: Vec<String> = messages
        .into_iter()
        .map(|message| message.message_text.unwrap_or_default())
        .collect();
    texts.sort();
    assert_eq!(
        texts,
        vec![
            "faved stickers updated".to_string(),
            "recent stickers updated".to_string(),
            "saved gifs updated".to_string(),
        ]
    );
}

#[tokio::test]
async fn apply_typed_update_read_featured_stickers_creates_system_service_messages() {
    let storage = open_storage();

    let featured_stickers = UkUpdate {
        kind: Some(uk_update::Kind::UpdateReadFeaturedStickers(
            im_protocol::protocol::UpdateReadFeaturedStickersCtor {},
        )),
    };
    let featured_emoji = UkUpdate {
        kind: Some(uk_update::Kind::UpdateReadFeaturedEmojiStickers(
            im_protocol::protocol::UpdateReadFeaturedEmojiStickersCtor {},
        )),
    };

    let first = apply_typed_update(&storage, &featured_stickers)
        .await
        .expect("apply read featured stickers update");
    assert!(first
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let second = apply_typed_update(&storage, &featured_emoji)
        .await
        .expect("apply read featured emoji stickers update");
    assert!(second
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let messages = storage
        .get_messages_forward(1, 777_000, 0, 32)
        .await
        .expect("list system messages");
    let mut texts: Vec<String> = messages
        .into_iter()
        .map(|message| message.message_text.unwrap_or_default())
        .collect();
    texts.sort();
    assert_eq!(
        texts,
        vec![
            "featured emoji stickers marked as read".to_string(),
            "featured stickers marked as read".to_string(),
        ]
    );
}

#[tokio::test]
async fn apply_typed_update_empty_system_updates_do_not_cross_deduplicate() {
    let storage = open_storage();

    let attach_menu_update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateAttachMenuBots(
            UpdateAttachMenuBotsCtor {},
        )),
    };
    let dialog_filters_update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDialogFilters(
            UpdateDialogFiltersCtor {},
        )),
    };

    let first = apply_typed_update(&storage, &attach_menu_update)
        .await
        .expect("apply attach menu update");
    assert!(first
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let second = apply_typed_update(&storage, &dialog_filters_update)
        .await
        .expect("apply dialog filters update");
    assert!(second
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let messages = storage
        .get_messages_forward(1, 777_000, 0, 32)
        .await
        .expect("list system messages");
    assert_eq!(messages.len(), 2);
    let mut texts: Vec<String> = messages
        .into_iter()
        .map(|message| message.message_text.unwrap_or_default())
        .collect();
    texts.sort();
    assert_eq!(
        texts,
        vec![
            "attach menu bots updated".to_string(),
            "dialog filters refreshed".to_string()
        ]
    );
}

#[tokio::test]
async fn apply_typed_update_bot_webhook_json_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotWebhookJson(
            UpdateBotWebhookJsonCtor {
                data: Some(DataJson {
                    kind: Some(data_json::Kind::DataJson(DataJsonCtor {
                        data: r#"{"event":"sync","version":1}"#.to_string(),
                    })),
                }),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot webhook json update");
    let message = first_new_message(events.as_slice());
    assert_eq!(message.peer_type, 1);
    assert_eq!(message.peer_id, 777_000);
    assert!(message.is_service);
    let text = message
        .message_text
        .as_deref()
        .expect("bot webhook json message text should exist");
    assert!(text.contains("bot webhook json updated"));
    assert!(text.contains("bytes="));
}

#[tokio::test]
async fn apply_typed_update_bot_webhook_json_query_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotWebhookJsonQuery(
            UpdateBotWebhookJsonQueryCtor {
                query_id: 9_900_888,
                data: Some(DataJson {
                    kind: Some(data_json::Kind::DataJson(DataJsonCtor {
                        data: r#"{"query":"q1"}"#.to_string(),
                    })),
                }),
                timeout: 30,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot webhook json query update");
    let message = first_new_message(events.as_slice());
    assert_eq!(message.peer_type, 1);
    assert_eq!(message.peer_id, 777_000);
    assert!(message.is_service);
    let text = message
        .message_text
        .as_deref()
        .expect("bot webhook json query message text should exist");
    assert!(text.contains("bot webhook json query updated"));
    assert!(text.contains("query_id=9900888"));
    assert!(text.contains("timeout=30"));
}

#[tokio::test]
async fn apply_typed_update_config_pts_and_login_token_do_not_cross_deduplicate() {
    let storage = open_storage();

    let updates = vec![
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateConfig(UpdateConfigCtor {})),
        },
        UkUpdate {
            kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
        },
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateLoginToken(UpdateLoginTokenCtor {})),
        },
    ];

    for update in &updates {
        let events = apply_typed_update(&storage, update)
            .await
            .expect("apply empty system update");
        assert!(events
            .iter()
            .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));
    }

    let messages = storage
        .get_messages_forward(1, 777_000, 0, 32)
        .await
        .expect("list system messages");
    assert_eq!(messages.len(), 3);
    let mut texts: Vec<String> = messages
        .into_iter()
        .map(|message| message.message_text.unwrap_or_default())
        .collect();
    texts.sort();
    assert_eq!(
        texts,
        vec![
            "config updated".to_string(),
            "login token updated".to_string(),
            "pts changed".to_string()
        ]
    );
}

#[tokio::test]
async fn apply_typed_update_dc_options_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDcOptions(UpdateDcOptionsCtor {
            dc_options: vec![DcOption {
                kind: Some(im_protocol::protocol::dc_option::Kind::DcOption(
                    DcOptionCtor {
                        id: 5,
                        ip_address: "149.154.167.51".to_string(),
                        port: 443,
                        ..Default::default()
                    },
                )),
            }],
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply dc options update");
    let message = first_new_message(events.as_slice());
    assert_eq!(message.peer_type, 1);
    assert_eq!(message.peer_id, 777_000);
    let text = message
        .message_text
        .as_deref()
        .expect("dc options message text should exist");
    assert!(text.contains("dc options updated"));
    assert!(text.contains("count=1"));
    assert!(text.contains("first_id=5"));
}

#[tokio::test]
async fn apply_typed_update_lang_pack_updates_create_system_service_messages() {
    let storage = open_storage();

    let lang_pack_update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateLangPack(UpdateLangPackCtor {
            difference: Some(LangPackDifference {
                kind: Some(lang_pack_difference::Kind::LangPackDifference(
                    LangPackDifferenceCtor {
                        lang_code: "zh-hans".to_string(),
                        from_version: 10,
                        version: 11,
                        strings: Vec::new(),
                    },
                )),
            }),
        })),
    };
    let too_long_update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateLangPackTooLong(
            UpdateLangPackTooLongCtor {
                lang_code: "zh-hans".to_string(),
            },
        )),
    };

    let first = apply_typed_update(&storage, &lang_pack_update)
        .await
        .expect("apply lang pack update");
    assert!(first
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let second = apply_typed_update(&storage, &too_long_update)
        .await
        .expect("apply lang pack too long update");
    assert!(second
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let messages = storage
        .get_messages_forward(1, 777_000, 0, 32)
        .await
        .expect("list system messages");
    assert_eq!(messages.len(), 2);
    let mut texts: Vec<String> = messages
        .into_iter()
        .map(|message| message.message_text.unwrap_or_default())
        .collect();
    texts.sort();
    assert_eq!(
        texts,
        vec![
            "lang pack too long lang_code=zh-hans".to_string(),
            "lang pack updated (lang_code=zh-hans from_version=10 version=11 strings=0)"
                .to_string(),
        ]
    );
}

#[tokio::test]
async fn apply_typed_update_new_sticker_set_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewStickerSet(
            UpdateNewStickerSetCtor {
                stickerset: Some(MessagesStickerSet {
                    kind: Some(messages_sticker_set::Kind::MessagesStickerSet(
                        MessagesStickerSetCtor {
                            set: Some(StickerSet {
                                kind: Some(sticker_set::Kind::StickerSet(StickerSetCtor {
                                    id: 900_001,
                                    access_hash: 1_100_220,
                                    title: "Funny Pack".to_string(),
                                    short_name: "funny_pack".to_string(),
                                    count: 0,
                                    hash: 0,
                                    ..Default::default()
                                })),
                            }),
                            packs: Vec::new(),
                            keywords: Vec::new(),
                            documents: Vec::new(),
                        },
                    )),
                }),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply new sticker set update");
    let message = first_new_message(events.as_slice());
    let text = message
        .message_text
        .as_deref()
        .expect("new sticker set message text should exist");
    assert!(text.contains("new sticker set updated"));
    assert!(text.contains("id=900001"));
    assert!(text.contains("short_name=funny_pack"));
}

#[tokio::test]
async fn apply_typed_update_paid_reaction_privacy_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePaidReactionPrivacy(
            UpdatePaidReactionPrivacyCtor {
                r#private: Some(PaidReactionPrivacy {
                    kind: Some(paid_reaction_privacy::Kind::PaidReactionPrivacyDefault(
                        PaidReactionPrivacyDefaultCtor {},
                    )),
                }),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply paid reaction privacy update");
    let message = first_new_message(events.as_slice());
    assert_eq!(
        message.message_text.as_deref(),
        Some("paid reaction privacy updated mode=default")
    );
}

#[tokio::test]
async fn apply_typed_update_stars_balance_creates_system_service_message() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateStarsBalance(
            UpdateStarsBalanceCtor {
                balance: Some(StarsAmount {
                    kind: Some(stars_amount::Kind::StarsAmount(StarsAmountCtor {
                        amount: 55_500,
                        nanos: 42,
                    })),
                }),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply stars balance update");
    let message = first_new_message(events.as_slice());
    assert_eq!(
        message.message_text.as_deref(),
        Some("stars balance updated (amount=55500 nanos=42)")
    );
    assert_eq!(
        message.action_type,
        Some(crate::updates::types::SYSTEM_SERVICE_STRUCTURED_ACTION_TYPE)
    );
    let action_data = message
        .action_data
        .as_ref()
        .expect("structured action data should exist");
    let action_json: serde_json::Value =
        serde_json::from_slice(action_data.as_slice()).expect("decode structured action data");
    assert_eq!(action_json["schema_version"], 1);
    assert_eq!(action_json["source"], "update_applier.system_service");
}

#[tokio::test]
async fn apply_typed_update_star_gift_auction_updates_create_system_service_messages() {
    let storage = open_storage();

    let state_update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateStarGiftAuctionState(
            UpdateStarGiftAuctionStateCtor {
                gift_id: 7_001,
                state: Some(StarGiftAuctionState {
                    kind: Some(star_gift_auction_state::Kind::StarGiftAuctionState(
                        StarGiftAuctionStateCtor {
                            version: 3,
                            start_date: 1_700_500_000,
                            end_date: 1_700_600_000,
                            min_bid_amount: 100,
                            bid_levels: Vec::new(),
                            top_bidders: Vec::new(),
                            next_round_at: 1_700_555_555,
                            last_gift_num: 10,
                            gifts_left: 4,
                            current_round: 1,
                            total_rounds: 5,
                            rounds: Vec::new(),
                        },
                    )),
                }),
            },
        )),
    };
    let user_state_update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateStarGiftAuctionUserState(
            UpdateStarGiftAuctionUserStateCtor {
                gift_id: 7_001,
                user_state: Some(StarGiftAuctionUserState {
                    kind: Some(
                        star_gift_auction_user_state::Kind::StarGiftAuctionUserState(
                            StarGiftAuctionUserStateCtor {
                                returned: Some(true),
                                bid_amount: Some(345),
                                bid_date: Some(1_700_501_111),
                                min_bid_amount: Some(300),
                                bid_peer: None,
                                acquired_count: 2,
                            },
                        ),
                    ),
                }),
            },
        )),
    };

    let first = apply_typed_update(&storage, &state_update)
        .await
        .expect("apply star gift auction state update");
    assert!(first
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let second = apply_typed_update(&storage, &user_state_update)
        .await
        .expect("apply star gift auction user state update");
    assert!(second
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));

    let messages = storage
        .get_messages_forward(1, 777_000, 0, 32)
        .await
        .expect("list system messages");
    assert_eq!(messages.len(), 2);
    let mut texts: Vec<String> = messages
        .into_iter()
        .map(|message| message.message_text.unwrap_or_default())
        .collect();
    texts.sort();
    assert_eq!(
            texts,
            vec![
                "star gift auction state updated gift_id=7001 (state=active version=3 current_round=1 total_rounds=5 gifts_left=4)".to_string(),
                "star gift auction user state updated gift_id=7001 (acquired_count=2, returned=true, bid_amount=345, min_bid_amount=300, bid_date=1700501111)".to_string(),
            ]
        );
}

#[tokio::test]
async fn apply_typed_update_message_poll_updates_matching_media_payload() {
    let storage = open_storage();
    let mut dialog = sample_dialog(1, 6005);
    dialog.folder_id = 0;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let original_poll = poll_value(99_001, "old question");
    let original_results = poll_results_value(1);
    let mut message = sample_user_message(647, 6005);
    message.media_data = Some(
        MessageMedia {
            kind: Some(message_media::Kind::MessageMediaPoll(
                MessageMediaPollCtor {
                    poll: Some(original_poll.clone()),
                    results: Some(original_results.clone()),
                },
            )),
        }
        .encode_to_vec(),
    );
    storage
        .upsert_message(&message)
        .await
        .expect("seed poll message");

    let next_poll = poll_value(99_001, "new question");
    let next_results = poll_results_value(88);
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateMessagePoll(UpdateMessagePollCtor {
            poll_id: 99_001,
            poll: Some(next_poll.clone()),
            results: Some(next_results.clone()),
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply message poll update");
    assert!(matches!(
        events.as_slice(),
        [SdkUpdate::MessageEdited { message }] if message.message_id == 647
    ));

    let stored = storage
        .get_messages_around(1, 6005, 647, 3)
        .await
        .expect("load message")
        .into_iter()
        .find(|message| message.message_id == 647)
        .expect("message exists");
    let media = MessageMedia::decode(
        stored
            .media_data
            .as_ref()
            .expect("media payload should exist")
            .as_slice(),
    )
    .expect("decode media payload");
    match media.kind.expect("media kind") {
        message_media::Kind::MessageMediaPoll(value) => {
            assert_eq!(value.poll, Some(next_poll));
            assert_eq!(value.results, Some(next_results));
        }
        other => panic!("unexpected media kind after poll update: {:?}", other),
    }
}

#[tokio::test]
async fn apply_typed_update_message_poll_ignores_non_matching_poll_id() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 6006))
        .await
        .expect("seed dialog");

    let mut message = sample_user_message(648, 6006);
    message.media_data = Some(
        MessageMedia {
            kind: Some(message_media::Kind::MessageMediaPoll(
                MessageMediaPollCtor {
                    poll: Some(poll_value(99_002, "question")),
                    results: Some(poll_results_value(3)),
                },
            )),
        }
        .encode_to_vec(),
    );
    storage
        .upsert_message(&message)
        .await
        .expect("seed poll message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateMessagePoll(UpdateMessagePollCtor {
            poll_id: 99_999,
            poll: Some(poll_value(99_999, "question changed")),
            results: Some(poll_results_value(9)),
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply message poll update");
    assert!(events.is_empty());
}

#[tokio::test]
async fn apply_typed_update_message_poll_vote_adds_recent_voter() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 6007))
        .await
        .expect("seed dialog");

    let mut message = sample_user_message(649, 6007);
    message.media_data = Some(
        MessageMedia {
            kind: Some(message_media::Kind::MessageMediaPoll(
                MessageMediaPollCtor {
                    poll: Some(poll_value(99_003, "vote question")),
                    results: Some(poll_results_value(4)),
                },
            )),
        }
        .encode_to_vec(),
    );
    storage
        .upsert_message(&message)
        .await
        .expect("seed poll message");

    let voter_peer = Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id: 7_001,
            app_id: None,
        })),
    };
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateMessagePollVote(
            UpdateMessagePollVoteCtor {
                poll_id: 99_003,
                peer: Some(voter_peer.clone()),
                options: vec![b"A".to_vec()],
                qts: 9,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply poll vote update");
    assert!(matches!(
        events.as_slice(),
        [SdkUpdate::MessageEdited { message }] if message.message_id == 649
    ));

    let stored = storage
        .get_messages_around(1, 6007, 649, 3)
        .await
        .expect("load message")
        .into_iter()
        .find(|message| message.message_id == 649)
        .expect("message exists");
    let media = MessageMedia::decode(
        stored
            .media_data
            .as_ref()
            .expect("media payload should exist")
            .as_slice(),
    )
    .expect("decode media payload");
    let message_media::Kind::MessageMediaPoll(value) = media.kind.expect("media kind") else {
        panic!("expected message_media_poll")
    };
    let results = value.results.expect("results should exist");
    let poll_results::Kind::PollResults(inner) = results.kind.expect("poll_results kind");
    assert!(inner.recent_voters.iter().any(|peer| peer == &voter_peer));
}

#[tokio::test]
async fn apply_typed_update_message_poll_vote_empty_options_remove_recent_voter() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 6008))
        .await
        .expect("seed dialog");

    let voter_peer = Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id: 7_002,
            app_id: None,
        })),
    };
    let mut initial_results = poll_results_value(5);
    if let Some(poll_results::Kind::PollResults(inner)) = initial_results.kind.as_mut() {
        inner.recent_voters.push(voter_peer.clone());
    }

    let mut message = sample_user_message(650, 6008);
    message.media_data = Some(
        MessageMedia {
            kind: Some(message_media::Kind::MessageMediaPoll(
                MessageMediaPollCtor {
                    poll: Some(poll_value(99_004, "vote question")),
                    results: Some(initial_results),
                },
            )),
        }
        .encode_to_vec(),
    );
    storage
        .upsert_message(&message)
        .await
        .expect("seed poll message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateMessagePollVote(
            UpdateMessagePollVoteCtor {
                poll_id: 99_004,
                peer: Some(voter_peer.clone()),
                options: Vec::new(),
                qts: 10,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply poll vote update");
    assert!(matches!(
        events.as_slice(),
        [SdkUpdate::MessageEdited { message }] if message.message_id == 650
    ));

    let stored = storage
        .get_messages_around(1, 6008, 650, 3)
        .await
        .expect("load message")
        .into_iter()
        .find(|message| message.message_id == 650)
        .expect("message exists");
    let media = MessageMedia::decode(
        stored
            .media_data
            .as_ref()
            .expect("media payload should exist")
            .as_slice(),
    )
    .expect("decode media payload");
    let message_media::Kind::MessageMediaPoll(value) = media.kind.expect("media kind") else {
        panic!("expected message_media_poll")
    };
    let results = value.results.expect("results should exist");
    let poll_results::Kind::PollResults(inner) = results.kind.expect("poll_results kind");
    assert!(!inner.recent_voters.iter().any(|peer| peer == &voter_peer));
}

#[tokio::test]
async fn apply_typed_update_chat_participants_updates_cached_chat() {
    let storage = open_storage();
    storage
        .upsert_chats(&[sample_chat(91001, 2, 4)])
        .await
        .expect("seed chat");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChatParticipants(
            UpdateChatParticipantsCtor {
                participants: Some(ChatParticipants {
                    kind: Some(chat_participants::Kind::ChatParticipants(
                        ChatParticipantsCtor {
                            chat_id: 91001,
                            participants: vec![
                                Default::default(),
                                Default::default(),
                                Default::default(),
                            ],
                            version: 6,
                        },
                    )),
                }),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply chat participants update");
    assert!(matches!(
        events.as_slice(),
        [SdkUpdate::ChatUpdated { chat }] if chat.chat_id == 91001 && chat.participants_count == 3 && chat.version == 6
    ));

    let stored = storage
        .get_chat(91001)
        .await
        .expect("load chat")
        .expect("chat should exist");
    assert_eq!(stored.participants_count, 3);
    assert_eq!(stored.version, 6);
}

#[tokio::test]
async fn apply_typed_update_chat_participant_add_increments_count_and_version() {
    let storage = open_storage();
    storage
        .upsert_chats(&[sample_chat(91002, 5, 8)])
        .await
        .expect("seed chat");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChatParticipantAdd(
            UpdateChatParticipantAddCtor {
                chat_id: 91002,
                user_id: 101,
                inviter_id: 201,
                date: 1_700_000_000,
                version: 9,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply chat participant add update");
    assert!(matches!(
        events.as_slice(),
        [SdkUpdate::ChatUpdated { chat }] if chat.chat_id == 91002 && chat.participants_count == 6 && chat.version == 9
    ));

    let stored = storage
        .get_chat(91002)
        .await
        .expect("load chat")
        .expect("chat should exist");
    assert_eq!(stored.participants_count, 6);
    assert_eq!(stored.version, 9);
}

#[tokio::test]
async fn apply_typed_update_chat_participant_delete_saturates_count_to_zero() {
    let storage = open_storage();
    storage
        .upsert_chats(&[sample_chat(91003, 0, 10)])
        .await
        .expect("seed chat");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChatParticipantDelete(
            UpdateChatParticipantDeleteCtor {
                chat_id: 91003,
                user_id: 101,
                version: 11,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply chat participant delete update");
    assert!(matches!(
        events.as_slice(),
        [SdkUpdate::ChatUpdated { chat }] if chat.chat_id == 91003 && chat.version == 11
    ));

    let stored = storage
        .get_chat(91003)
        .await
        .expect("load chat")
        .expect("chat should exist");
    assert_eq!(stored.participants_count, 0);
    assert_eq!(stored.version, 11);
}

#[tokio::test]
async fn apply_typed_update_chat_participant_delta_from_prev_to_none_decrements_count() {
    let storage = open_storage();
    storage
        .upsert_chats(&[sample_chat(91004, 3, 2)])
        .await
        .expect("seed chat");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChatParticipant(
            UpdateChatParticipantCtor {
                chat_id: 91004,
                date: 1_700_000_000,
                actor_id: 77,
                user_id: 88,
                prev_participant: Some(Default::default()),
                new_participant: None,
                invite: None,
                qts: 12,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply chat participant delta update");
    assert!(matches!(
        events.as_slice(),
        [SdkUpdate::ChatUpdated { chat }] if chat.chat_id == 91004 && chat.participants_count == 2
    ));

    let stored = storage
        .get_chat(91004)
        .await
        .expect("load chat")
        .expect("chat should exist");
    assert_eq!(stored.participants_count, 2);
    assert_eq!(stored.version, 2);
}

#[tokio::test]
async fn apply_typed_update_channel_participant_add_increments_count() {
    let storage = open_storage();
    storage
        .upsert_channels(&[sample_channel(92011, 0)])
        .await
        .expect("seed channel");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelParticipant(
            UpdateChannelParticipantCtor {
                via_chatlist: Some(false),
                channel_id: 92011,
                date: 1_700_000_000,
                actor_id: 7001,
                user_id: 8001,
                prev_participant: None,
                new_participant: Some(make_channel_participant(8001)),
                invite: None,
                qts: 13,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply channel participant add update");
    assert!(events.is_empty());

    let stored = storage
        .get_channel(92011)
        .await
        .expect("load channel")
        .expect("channel should exist");
    assert_eq!(stored.participants_count, Some(11));
}

#[tokio::test]
async fn apply_typed_update_channel_participant_delete_saturates_count_to_zero() {
    let storage = open_storage();
    let mut channel = sample_channel(92012, 0);
    channel.participants_count = Some(0);
    storage
        .upsert_channels(&[channel])
        .await
        .expect("seed channel");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelParticipant(
            UpdateChannelParticipantCtor {
                via_chatlist: Some(false),
                channel_id: 92012,
                date: 1_700_000_000,
                actor_id: 7002,
                user_id: 8002,
                prev_participant: Some(make_channel_participant(8002)),
                new_participant: None,
                invite: None,
                qts: 14,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply channel participant delete update");
    assert!(events.is_empty());

    let stored = storage
        .get_channel(92012)
        .await
        .expect("load channel")
        .expect("channel should exist");
    assert_eq!(stored.participants_count, Some(0));
}

#[tokio::test]
async fn apply_typed_update_chat_updates_cached_chat_and_emits_event() {
    let storage = open_storage();
    let seeded = sample_chat(91005, 8, 3);
    let seeded_updated_at = seeded.updated_at;
    storage.upsert_chats(&[seeded]).await.expect("seed chat");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChat(UpdateChatCtor {
            chat_id: 91005,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply chat update");
    assert!(matches!(
        events.as_slice(),
        [SdkUpdate::ChatUpdated { chat }] if chat.chat_id == 91005 && chat.updated_at > seeded_updated_at
    ));

    let stored = storage
        .get_chat(91005)
        .await
        .expect("load chat")
        .expect("chat should exist");
    assert!(stored.updated_at > seeded_updated_at);
}

#[tokio::test]
async fn apply_typed_update_channel_updates_cached_channel_without_events() {
    let storage = open_storage();
    let seeded = sample_channel(92001, 0);
    let seeded_updated_at = seeded.updated_at;
    storage
        .upsert_channels(&[seeded])
        .await
        .expect("seed channel");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannel(UpdateChannelCtor {
            channel_id: 92001,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply channel update");
    assert!(events.is_empty());

    let stored = storage
        .get_channel(92001)
        .await
        .expect("load channel")
        .expect("channel should exist");
    assert_eq!(stored.default_banned_rights, 0);
    assert!(stored.updated_at > seeded_updated_at);
}

#[tokio::test]
async fn apply_typed_update_chat_default_banned_rights_updates_chat_state() {
    let storage = open_storage();
    storage
        .upsert_chats(&[sample_chat(91006, 4, 2)])
        .await
        .expect("seed chat");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChatDefaultBannedRights(
            UpdateChatDefaultBannedRightsCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                        chat_id: 91006,
                        app_id: None,
                    })),
                }),
                version: 7,
                ..Default::default()
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply chat default banned rights update");
    assert!(matches!(
        events.as_slice(),
        [SdkUpdate::ChatUpdated { chat }] if chat.chat_id == 91006 && chat.default_banned_rights == 1 && chat.version == 7
    ));

    let stored = storage
        .get_chat(91006)
        .await
        .expect("load chat")
        .expect("chat should exist");
    assert_eq!(stored.default_banned_rights, 1);
    assert_eq!(stored.version, 7);
}

#[tokio::test]
async fn apply_typed_update_chat_default_banned_rights_updates_channel_state() {
    let storage = open_storage();
    storage
        .upsert_channels(&[sample_channel(92002, 0)])
        .await
        .expect("seed channel");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChatDefaultBannedRights(
            UpdateChatDefaultBannedRightsCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                        channel_id: 92002,
                        app_id: None,
                    })),
                }),
                version: 12,
                ..Default::default()
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply channel default banned rights update");
    assert!(events.is_empty());

    let stored = storage
        .get_channel(92002)
        .await
        .expect("load channel")
        .expect("channel should exist");
    assert_eq!(stored.default_banned_rights, 1);
}

#[tokio::test]
async fn apply_typed_update_dialog_pinned_updates_existing_dialog() {
    let storage = open_storage();
    let mut dialog = sample_dialog(1, 5101);
    dialog.is_pinned = false;
    dialog.pinned_order = 0;
    dialog.folder_id = 0;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDialogPinned(
            UpdateDialogPinnedCtor {
                pinned: Some(true),
                folder_id: Some(9),
                peer: Some(DialogPeer {
                    kind: Some(dialog_peer::Kind::DialogPeer(DialogPeerCtor {
                        peer: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 5101,
                                app_id: None,
                            })),
                        }),
                    })),
                }),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply dialog pinned update");
    assert!(events.iter().any(|event| matches!(
            event,
            SdkUpdate::DialogUpdated { dialog }
                if dialog.peer_type == 1 && dialog.peer_id == 5101 && dialog.is_pinned && dialog.folder_id == 9
        )));

    let stored = storage
        .get_dialog(1, 5101)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert!(stored.is_pinned);
    assert!(stored.pinned_order >= 1);
    assert_eq!(stored.folder_id, 9);
}

#[tokio::test]
async fn apply_typed_update_dialog_state_upserts_final_dialog_snapshot() {
    let storage = open_storage_with_app_id(2026);
    let mut existing = sample_dialog(1, 5151);
    existing.top_message = 10;
    existing.unread_count = 5;
    existing.folder_id = 0;
    existing.is_pinned = false;
    existing.pinned_order = 0;
    storage.upsert_dialog(&existing).await.expect("seed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDialogState(UpdateDialogStateCtor {
            peer: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: 5151,
                    app_id: Some(2026),
                })),
            }),
            top_message: 88,
            read_inbox_max: 80,
            read_outbox_max: 77,
            unread_count: 3,
            unread_mentions: 2,
            unread_reactions: 1,
            pts: 901,
            folder_id: 4,
            ttl_period: Some(3600),
            has_draft: true,
            pinned_order: 12,
            is_pinned: true,
            is_unread_mark: true,
            notify_mute_until: Some(1_800_000_000),
            updated_at: 1_700_100_000,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply dialog state update");
    assert!(matches!(
        events.as_slice(),
        [SdkUpdate::DialogUpdated { dialog }]
            if dialog.app_id == 2026
                && dialog.peer_type == 1
                && dialog.peer_id == 5151
                && dialog.top_message == 88
                && dialog.read_inbox_max == 80
                && dialog.read_outbox_max == 77
                && dialog.unread_count == 3
                && dialog.unread_mentions == 2
                && dialog.unread_reactions == 1
                && dialog.pts == 901
                && dialog.folder_id == 4
                && dialog.ttl_period == Some(3600)
                && dialog.has_draft
                && dialog.pinned_order == 12
                && dialog.is_pinned
                && dialog.is_unread_mark
                && dialog.notify_mute_until == Some(1_800_000_000)
                && dialog.updated_at == 1_700_100_000
    ));

    let stored = storage
        .get_dialog(1, 5151)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert_eq!(stored.app_id, 2026);
    assert_eq!(stored.top_message, 88);
    assert_eq!(stored.read_inbox_max, 80);
    assert_eq!(stored.read_outbox_max, 77);
    assert_eq!(stored.unread_count, 3);
    assert_eq!(stored.unread_mentions, 2);
    assert_eq!(stored.unread_reactions, 1);
    assert_eq!(stored.pts, 901);
    assert_eq!(stored.folder_id, 4);
    assert_eq!(stored.ttl_period, Some(3600));
    assert!(stored.has_draft);
    assert_eq!(stored.pinned_order, 12);
    assert!(stored.is_pinned);
    assert!(stored.is_unread_mark);
    assert_eq!(stored.notify_mute_until, Some(1_800_000_000));
    assert_eq!(stored.updated_at, 1_700_100_000);
}

#[tokio::test]
async fn apply_typed_update_dialog_state_is_idempotent_for_repeated_snapshot() {
    let storage = open_storage_with_app_id(2026);
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDialogState(UpdateDialogStateCtor {
            peer: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: 5152,
                    app_id: Some(2026),
                })),
            }),
            top_message: 99,
            read_inbox_max: 91,
            read_outbox_max: 90,
            unread_count: 4,
            unread_mentions: 1,
            unread_reactions: 2,
            pts: 1001,
            folder_id: 5,
            ttl_period: Some(7200),
            has_draft: true,
            pinned_order: 15,
            is_pinned: true,
            is_unread_mark: true,
            notify_mute_until: Some(1_800_000_100),
            updated_at: 1_700_200_000,
        })),
    };

    let first_events = apply_typed_update(&storage, &update)
        .await
        .expect("apply first dialog state update");
    assert!(matches!(
        first_events.as_slice(),
        [SdkUpdate::DialogUpdated { dialog }]
            if dialog.peer_type == 1
                && dialog.peer_id == 5152
                && dialog.updated_at == 1_700_200_000
    ));

    let first_stored = storage
        .get_dialog(1, 5152)
        .await
        .expect("load dialog after first update")
        .expect("dialog exists after first update");

    let repeated_events = apply_typed_update(&storage, &update)
        .await
        .expect("replay same dialog state update");
    assert!(
        repeated_events.is_empty(),
        "replayed final dialog snapshot must not emit duplicate DialogUpdated"
    );

    let repeated_stored = storage
        .get_dialog(1, 5152)
        .await
        .expect("load dialog after replay")
        .expect("dialog exists after replay");
    assert_eq!(repeated_stored.updated_at, first_stored.updated_at);
    assert_eq!(repeated_stored.top_message, first_stored.top_message);
    assert_eq!(repeated_stored.unread_count, first_stored.unread_count);
    assert_eq!(repeated_stored.pinned_order, first_stored.pinned_order);
}

#[tokio::test]
async fn apply_typed_update_saved_dialog_pinned_updates_existing_dialog() {
    let storage = open_storage();
    let mut dialog = sample_dialog(1, 5102);
    dialog.is_pinned = false;
    dialog.pinned_order = 0;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateSavedDialogPinned(
            UpdateSavedDialogPinnedCtor {
                pinned: Some(true),
                peer: Some(DialogPeer {
                    kind: Some(dialog_peer::Kind::DialogPeer(DialogPeerCtor {
                        peer: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 5102,
                                app_id: None,
                            })),
                        }),
                    })),
                }),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply saved dialog pinned update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
            if dialog.peer_type == 1 && dialog.peer_id == 5102 && dialog.is_pinned
    )));

    let stored = storage
        .get_dialog(1, 5102)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert!(stored.is_pinned);
    assert!(stored.pinned_order >= 1);
}

#[tokio::test]
async fn apply_typed_update_pinned_dialogs_updates_order_and_unpins_missing() {
    let storage = open_storage();

    let mut first = sample_dialog(1, 5501);
    first.folder_id = 0;
    first.is_pinned = false;
    first.pinned_order = 0;
    storage
        .upsert_dialog(&first)
        .await
        .expect("seed first dialog");

    let mut second = sample_dialog(2, 5502);
    second.folder_id = 0;
    second.is_pinned = false;
    second.pinned_order = 0;
    storage
        .upsert_dialog(&second)
        .await
        .expect("seed second dialog");

    let mut removed = sample_dialog(3, 5503);
    removed.folder_id = 0;
    removed.is_pinned = true;
    removed.pinned_order = 9;
    storage
        .upsert_dialog(&removed)
        .await
        .expect("seed removed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePinnedDialogs(
            UpdatePinnedDialogsCtor {
                folder_id: Some(0),
                order: vec![
                    DialogPeer {
                        kind: Some(dialog_peer::Kind::DialogPeer(DialogPeerCtor {
                            peer: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 5501,
                                    app_id: None,
                                })),
                            }),
                        })),
                    },
                    DialogPeer {
                        kind: Some(dialog_peer::Kind::DialogPeer(DialogPeerCtor {
                            peer: Some(Peer {
                                kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                                    chat_id: 5502,
                                    app_id: None,
                                })),
                            }),
                        })),
                    },
                ],
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply pinned dialogs update");
    assert!(events.len() >= 3);

    let first_stored = storage
        .get_dialog(1, 5501)
        .await
        .expect("load first")
        .expect("first exists");
    let second_stored = storage
        .get_dialog(2, 5502)
        .await
        .expect("load second")
        .expect("second exists");
    let removed_stored = storage
        .get_dialog(3, 5503)
        .await
        .expect("load removed")
        .expect("removed exists");

    assert!(first_stored.is_pinned);
    assert!(second_stored.is_pinned);
    assert!(first_stored.pinned_order > second_stored.pinned_order);
    assert!(!removed_stored.is_pinned);
    assert_eq!(removed_stored.pinned_order, 0);
}

#[tokio::test]
async fn apply_typed_update_pinned_dialogs_scopes_unpin_by_folder() {
    let storage = open_storage();

    let mut global_dialog = sample_dialog(1, 5601);
    global_dialog.folder_id = 0;
    global_dialog.is_pinned = true;
    global_dialog.pinned_order = 5;
    storage
        .upsert_dialog(&global_dialog)
        .await
        .expect("seed global dialog");

    let mut folder_dialog = sample_dialog(1, 5602);
    folder_dialog.folder_id = 9;
    folder_dialog.is_pinned = true;
    folder_dialog.pinned_order = 4;
    storage
        .upsert_dialog(&folder_dialog)
        .await
        .expect("seed folder dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePinnedDialogs(
            UpdatePinnedDialogsCtor {
                folder_id: Some(9),
                order: Vec::new(),
            },
        )),
    };

    let _events = apply_typed_update(&storage, &update)
        .await
        .expect("apply folder pinned dialogs update");

    let global_stored = storage
        .get_dialog(1, 5601)
        .await
        .expect("load global")
        .expect("global exists");
    let folder_stored = storage
        .get_dialog(1, 5602)
        .await
        .expect("load folder")
        .expect("folder exists");

    assert!(global_stored.is_pinned);
    assert!(global_stored.pinned_order > 0);
    assert!(!folder_stored.is_pinned);
    assert_eq!(folder_stored.pinned_order, 0);
}

#[tokio::test]
async fn apply_typed_update_pinned_dialogs_is_idempotent_for_repeated_update() {
    let storage = open_storage();

    let mut first = sample_dialog(1, 5611);
    first.folder_id = 0;
    first.is_pinned = false;
    first.pinned_order = 0;
    storage
        .upsert_dialog(&first)
        .await
        .expect("seed first dialog");

    let mut second = sample_dialog(2, 5612);
    second.folder_id = 0;
    second.is_pinned = false;
    second.pinned_order = 0;
    storage
        .upsert_dialog(&second)
        .await
        .expect("seed second dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePinnedDialogs(
            UpdatePinnedDialogsCtor {
                folder_id: Some(0),
                order: vec![
                    DialogPeer {
                        kind: Some(dialog_peer::Kind::DialogPeer(DialogPeerCtor {
                            peer: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 5611,
                                    app_id: None,
                                })),
                            }),
                        })),
                    },
                    DialogPeer {
                        kind: Some(dialog_peer::Kind::DialogPeer(DialogPeerCtor {
                            peer: Some(Peer {
                                kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                                    chat_id: 5612,
                                    app_id: None,
                                })),
                            }),
                        })),
                    },
                ],
            },
        )),
    };

    let first_events = apply_typed_update(&storage, &update)
        .await
        .expect("apply pinned dialogs update");
    assert_eq!(
        first_events
            .iter()
            .filter(|event| matches!(event, SdkUpdate::DialogUpdated { .. }))
            .count(),
        2
    );
    let first_after_apply = storage
        .get_dialog(1, 5611)
        .await
        .expect("load first")
        .expect("first exists");

    let second_events = apply_typed_update(&storage, &update)
        .await
        .expect("reapply pinned dialogs update");
    assert!(
        second_events.is_empty(),
        "replayed pinned dialog order must not emit duplicate dialog events"
    );
    let first_after_replay = storage
        .get_dialog(1, 5611)
        .await
        .expect("load first after replay")
        .expect("first exists after replay");
    assert_eq!(
        first_after_replay.updated_at, first_after_apply.updated_at,
        "replayed pinned dialog order must not refresh dialog ordering timestamp"
    );
}

#[tokio::test]
async fn apply_typed_update_pinned_saved_dialogs_updates_order() {
    let storage = open_storage();

    let mut first = sample_dialog(1, 5651);
    first.is_pinned = false;
    first.pinned_order = 0;
    storage
        .upsert_dialog(&first)
        .await
        .expect("seed first saved dialog");

    let mut second = sample_dialog(2, 5652);
    second.is_pinned = false;
    second.pinned_order = 0;
    storage
        .upsert_dialog(&second)
        .await
        .expect("seed second saved dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePinnedSavedDialogs(
            UpdatePinnedSavedDialogsCtor {
                order: vec![
                    DialogPeer {
                        kind: Some(dialog_peer::Kind::DialogPeer(DialogPeerCtor {
                            peer: Some(Peer {
                                kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                                    chat_id: 5652,
                                    app_id: None,
                                })),
                            }),
                        })),
                    },
                    DialogPeer {
                        kind: Some(dialog_peer::Kind::DialogPeer(DialogPeerCtor {
                            peer: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 5651,
                                    app_id: None,
                                })),
                            }),
                        })),
                    },
                ],
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply pinned saved dialogs update");
    assert_eq!(events.len(), 2);

    let first_stored = storage
        .get_dialog(1, 5651)
        .await
        .expect("load first dialog")
        .expect("first dialog exists");
    let second_stored = storage
        .get_dialog(2, 5652)
        .await
        .expect("load second dialog")
        .expect("second dialog exists");

    assert!(first_stored.is_pinned);
    assert!(second_stored.is_pinned);
    assert!(second_stored.pinned_order > first_stored.pinned_order);
}

#[tokio::test]
async fn apply_typed_update_dialog_unread_mark_updates_dialog() {
    let storage = open_storage();
    let mut dialog = sample_dialog(1, 6101);
    dialog.is_unread_mark = false;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDialogUnreadMark(
            UpdateDialogUnreadMarkCtor {
                unread: Some(true),
                peer: Some(DialogPeer {
                    kind: Some(dialog_peer::Kind::DialogPeer(DialogPeerCtor {
                        peer: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 6101,
                                app_id: None,
                            })),
                        }),
                    })),
                }),
                saved_peer_id: None,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply dialog unread mark");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
            if dialog.peer_type == 1 && dialog.peer_id == 6101 && dialog.is_unread_mark
    )));

    let stored = storage
        .get_dialog(1, 6101)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert!(stored.is_unread_mark);
}

#[tokio::test]
async fn apply_typed_update_dialog_unread_mark_prefers_saved_peer() {
    let storage = open_storage();
    let mut saved_peer_dialog = sample_dialog(1, 6202);
    saved_peer_dialog.is_unread_mark = false;
    storage
        .upsert_dialog(&saved_peer_dialog)
        .await
        .expect("seed saved peer dialog");
    let mut fallback_dialog = sample_dialog(3, 9202);
    fallback_dialog.is_unread_mark = false;
    storage
        .upsert_dialog(&fallback_dialog)
        .await
        .expect("seed fallback dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDialogUnreadMark(
            UpdateDialogUnreadMarkCtor {
                unread: Some(true),
                peer: Some(DialogPeer {
                    kind: Some(dialog_peer::Kind::DialogPeer(DialogPeerCtor {
                        peer: Some(Peer {
                            kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                                channel_id: 9202,
                                app_id: None,
                            })),
                        }),
                    })),
                }),
                saved_peer_id: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 6202,
                        app_id: None,
                    })),
                }),
            },
        )),
    };

    apply_typed_update(&storage, &update)
        .await
        .expect("apply dialog unread mark with saved peer");

    let saved_peer_dialog = storage
        .get_dialog(1, 6202)
        .await
        .expect("load saved peer dialog")
        .expect("saved peer dialog exists");
    assert!(saved_peer_dialog.is_unread_mark);

    let fallback_dialog = storage
        .get_dialog(3, 9202)
        .await
        .expect("load fallback dialog")
        .expect("fallback dialog exists");
    assert!(!fallback_dialog.is_unread_mark);
}

#[tokio::test]
async fn apply_typed_update_notify_settings_updates_dialog_fields() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 6251))
        .await
        .expect("seed dialog");

    let notify_settings = PeerNotifySettings {
        kind: Some(peer_notify_settings::Kind::PeerNotifySettings(
            PeerNotifySettingsCtor {
                show_previews: Some(true),
                silent: Some(false),
                mute_until: Some(1_700_123_456),
                ios_sound: None,
                android_sound: None,
                other_sound: None,
                stories_muted: None,
                stories_hide_sender: None,
                stories_ios_sound: None,
                stories_android_sound: None,
                stories_other_sound: None,
            },
        )),
    };

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNotifySettings(
            UpdateNotifySettingsCtor {
                peer: Some(NotifyPeer {
                    kind: Some(notify_peer::Kind::NotifyPeer(NotifyPeerCtor {
                        peer: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 6251,
                                app_id: None,
                            })),
                        }),
                    })),
                }),
                notify_settings: Some(notify_settings.clone()),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply notify settings");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
            if dialog.peer_type == 1
                && dialog.peer_id == 6251
                && dialog.notify_mute_until == Some(1_700_123_456)
    )));

    let dialog = storage
        .get_dialog(1, 6251)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert_eq!(dialog.notify_mute_until, Some(1_700_123_456));
    assert_eq!(
        dialog.notify_settings,
        Some(notify_settings.encode_to_vec())
    );
}

#[tokio::test]
async fn apply_typed_update_notify_settings_is_idempotent_for_repeated_update() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 6252))
        .await
        .expect("seed dialog");

    let notify_settings = PeerNotifySettings {
        kind: Some(peer_notify_settings::Kind::PeerNotifySettings(
            PeerNotifySettingsCtor {
                show_previews: Some(true),
                silent: Some(false),
                mute_until: Some(1_700_123_457),
                ios_sound: None,
                android_sound: None,
                other_sound: None,
                stories_muted: None,
                stories_hide_sender: None,
                stories_ios_sound: None,
                stories_android_sound: None,
                stories_other_sound: None,
            },
        )),
    };

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNotifySettings(
            UpdateNotifySettingsCtor {
                peer: Some(NotifyPeer {
                    kind: Some(notify_peer::Kind::NotifyPeer(NotifyPeerCtor {
                        peer: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 6252,
                                app_id: None,
                            })),
                        }),
                    })),
                }),
                notify_settings: Some(notify_settings.clone()),
            },
        )),
    };

    let first_events = apply_typed_update(&storage, &update)
        .await
        .expect("apply notify settings");
    assert!(matches!(
        first_events.as_slice(),
        [SdkUpdate::DialogUpdated { dialog }]
            if dialog.peer_type == 1
                && dialog.peer_id == 6252
                && dialog.notify_mute_until == Some(1_700_123_457)
    ));

    let first_stored = storage
        .get_dialog(1, 6252)
        .await
        .expect("load dialog after first update")
        .expect("dialog exists after first update");

    let repeated_events = apply_typed_update(&storage, &update)
        .await
        .expect("replay same notify settings");
    assert!(
        repeated_events.is_empty(),
        "replayed identical notify settings must not emit duplicate DialogUpdated"
    );

    let repeated_stored = storage
        .get_dialog(1, 6252)
        .await
        .expect("load dialog after replay")
        .expect("dialog exists after replay");
    assert_eq!(repeated_stored.updated_at, first_stored.updated_at);
    assert_eq!(
        repeated_stored.notify_settings,
        Some(notify_settings.encode_to_vec())
    );
}

#[tokio::test]
async fn apply_typed_update_notify_settings_forum_topic_uses_peer() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(3, 9304))
        .await
        .expect("seed channel dialog");

    let notify_settings = PeerNotifySettings {
        kind: Some(peer_notify_settings::Kind::PeerNotifySettings(
            PeerNotifySettingsCtor {
                show_previews: None,
                silent: Some(true),
                mute_until: Some(1_700_222_333),
                ios_sound: None,
                android_sound: None,
                other_sound: None,
                stories_muted: None,
                stories_hide_sender: None,
                stories_ios_sound: None,
                stories_android_sound: None,
                stories_other_sound: None,
            },
        )),
    };

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNotifySettings(
            UpdateNotifySettingsCtor {
                peer: Some(NotifyPeer {
                    kind: Some(notify_peer::Kind::NotifyForumTopic(NotifyForumTopicCtor {
                        peer: Some(Peer {
                            kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                                channel_id: 9304,
                                app_id: None,
                            })),
                        }),
                        top_msg_id: 123,
                    })),
                }),
                notify_settings: Some(notify_settings),
            },
        )),
    };

    apply_typed_update(&storage, &update)
        .await
        .expect("apply forum-topic notify settings");
    let dialog = storage
        .get_dialog(3, 9304)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert_eq!(dialog.notify_mute_until, Some(1_700_222_333));
}

#[tokio::test]
async fn apply_typed_update_peer_history_ttl_updates_dialog_field() {
    let storage = open_storage();
    let mut dialog = sample_dialog(1, 9401);
    dialog.ttl_period = None;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePeerHistoryTtl(
            UpdatePeerHistoryTtlCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 9401,
                        app_id: None,
                    })),
                }),
                ttl_period: Some(3600),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply peer history ttl");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
            if dialog.peer_type == 1 && dialog.peer_id == 9401 && dialog.ttl_period == Some(3600)
    )));

    let stored = storage
        .get_dialog(1, 9401)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert_eq!(stored.ttl_period, Some(3600));
}

#[tokio::test]
async fn apply_typed_update_peer_history_ttl_can_clear_dialog_field() {
    let storage = open_storage();
    let mut dialog = sample_dialog(1, 9402);
    dialog.ttl_period = Some(7200);
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePeerHistoryTtl(
            UpdatePeerHistoryTtlCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 9402,
                        app_id: None,
                    })),
                }),
                ttl_period: None,
            },
        )),
    };

    apply_typed_update(&storage, &update)
        .await
        .expect("apply peer history ttl clear");

    let stored = storage
        .get_dialog(1, 9402)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert_eq!(stored.ttl_period, None);
}

#[tokio::test]
async fn apply_typed_update_read_messages_contents_updates_dialogs_by_lookup() {
    let storage = open_storage();

    let mut user_dialog = sample_dialog(1, 9501);
    user_dialog.read_inbox_max = 3;
    storage
        .upsert_dialog(&user_dialog)
        .await
        .expect("seed user dialog");

    let mut channel_dialog = sample_dialog(3, 9502);
    channel_dialog.read_inbox_max = 4;
    storage
        .upsert_dialog(&channel_dialog)
        .await
        .expect("seed channel dialog");

    storage
        .upsert_message(&sample_user_message(18, 9501))
        .await
        .expect("seed user message 18");
    storage
        .upsert_message(&sample_user_message(22, 9501))
        .await
        .expect("seed user message 22");
    storage
        .upsert_message(&sample_channel_message(33, 9502))
        .await
        .expect("seed channel message 33");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateReadMessagesContents(
            UpdateReadMessagesContentsCtor {
                messages: vec![18, 22, 33],
                pts: 10,
                pts_count: 3,
                date: Some(1_700_333_222),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply read messages contents");
    let read_events = events
        .iter()
        .filter_map(|event| match event {
            SdkUpdate::ReadHistoryUpdated {
                peer_type,
                peer_id,
                max_id,
                is_outbox,
            } => Some((*peer_type, *peer_id, *max_id, *is_outbox)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(read_events.contains(&(1, 9501, 22, false)));
    assert!(read_events.contains(&(3, 9502, 33, false)));

    let user_stored = storage
        .get_dialog(1, 9501)
        .await
        .expect("load user dialog")
        .expect("user dialog exists");
    assert_eq!(user_stored.read_inbox_max, 22);

    let channel_stored = storage
        .get_dialog(3, 9502)
        .await
        .expect("load channel dialog")
        .expect("channel dialog exists");
    assert_eq!(channel_stored.read_inbox_max, 33);
}

#[tokio::test]
async fn apply_typed_update_read_messages_contents_ignores_unknown_messages() {
    let storage = open_storage();
    let mut dialog = sample_dialog(1, 9601);
    dialog.read_inbox_max = 9;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateReadMessagesContents(
            UpdateReadMessagesContentsCtor {
                messages: vec![99991, 99992],
                pts: 11,
                pts_count: 2,
                date: None,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply read messages contents");
    assert!(events.is_empty());

    let stored = storage
        .get_dialog(1, 9601)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert_eq!(stored.read_inbox_max, 9);
}

#[tokio::test]
async fn apply_typed_update_folder_peers_updates_existing_dialogs() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 6201))
        .await
        .expect("seed user dialog");
    storage
        .upsert_dialog(&sample_dialog(3, 9202))
        .await
        .expect("seed channel dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateFolderPeers(UpdateFolderPeersCtor {
            folder_peers: vec![
                FolderPeer {
                    kind: Some(folder_peer::Kind::FolderPeer(FolderPeerCtor {
                        peer: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 6201,
                                app_id: None,
                            })),
                        }),
                        folder_id: 2,
                    })),
                },
                FolderPeer {
                    kind: Some(folder_peer::Kind::FolderPeer(FolderPeerCtor {
                        peer: Some(Peer {
                            kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                                channel_id: 9202,
                                app_id: None,
                            })),
                        }),
                        folder_id: 4,
                    })),
                },
            ],
            pts: 21,
            pts_count: 2,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply folder peers update");
    let dialog_updated_count = events
        .iter()
        .filter(|event| matches!(event, SdkUpdate::DialogUpdated { .. }))
        .count();
    assert_eq!(dialog_updated_count, 2);

    let user_dialog = storage
        .get_dialog(1, 6201)
        .await
        .expect("load user dialog")
        .expect("user dialog exists");
    assert_eq!(user_dialog.folder_id, 2);
    let channel_dialog = storage
        .get_dialog(3, 9202)
        .await
        .expect("load channel dialog")
        .expect("channel dialog exists");
    assert_eq!(channel_dialog.folder_id, 4);
}

#[tokio::test]
async fn apply_typed_update_draft_message_prefers_saved_peer() {
    let storage = open_storage();
    let mut saved_peer_dialog = sample_dialog(1, 7301);
    saved_peer_dialog.has_draft = false;
    saved_peer_dialog.top_message = 7;
    storage
        .upsert_dialog(&saved_peer_dialog)
        .await
        .expect("seed saved peer dialog");
    let mut channel_dialog = sample_dialog(3, 8301);
    channel_dialog.has_draft = false;
    storage
        .upsert_dialog(&channel_dialog)
        .await
        .expect("seed channel dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDraftMessage(
            UpdateDraftMessageCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                        channel_id: 8301,
                        app_id: None,
                    })),
                }),
                top_msg_id: Some(66),
                saved_peer_id: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 7301,
                        app_id: None,
                    })),
                }),
                draft: Some(DraftMessage {
                    kind: Some(draft_message::Kind::DraftMessage(DraftMessageCtor {
                        no_webpage: None,
                        invert_media: None,
                        reply_to: None,
                        message: "draft body".to_string(),
                        entities: Vec::new(),
                        media: None,
                        date: 1_700_002_345,
                        effect: None,
                        suggested_post: None,
                    })),
                }),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply draft message update");
    assert!(events.iter().any(|event| matches!(
            event,
            SdkUpdate::DialogUpdated { dialog }
                if dialog.peer_type == 1 && dialog.peer_id == 7301 && dialog.has_draft && dialog.top_message == 66
        )));

    let saved_peer_dialog = storage
        .get_dialog(1, 7301)
        .await
        .expect("load saved peer dialog")
        .expect("saved peer dialog exists");
    assert!(saved_peer_dialog.has_draft);
    assert_eq!(saved_peer_dialog.top_message, 66);

    let channel_dialog = storage
        .get_dialog(3, 8301)
        .await
        .expect("load channel dialog")
        .expect("channel dialog exists");
    assert!(!channel_dialog.has_draft);
}

#[tokio::test]
async fn apply_typed_update_draft_message_empty_clears_has_draft() {
    let storage = open_storage();
    let mut dialog = sample_dialog(1, 7401);
    dialog.has_draft = true;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDraftMessage(
            UpdateDraftMessageCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 7401,
                        app_id: None,
                    })),
                }),
                top_msg_id: None,
                saved_peer_id: None,
                draft: Some(DraftMessage {
                    kind: Some(draft_message::Kind::DraftMessageEmpty(
                        DraftMessageEmptyCtor {
                            date: Some(1_700_002_678),
                        },
                    )),
                }),
            },
        )),
    };

    apply_typed_update(&storage, &update)
        .await
        .expect("apply draft message empty update");

    let dialog = storage
        .get_dialog(1, 7401)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert!(!dialog.has_draft);
}

#[tokio::test]
async fn apply_typed_update_draft_message_is_idempotent_for_repeated_update() {
    let storage = open_storage();
    let mut dialog = sample_dialog(1, 7402);
    dialog.has_draft = false;
    dialog.top_message = 8;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDraftMessage(
            UpdateDraftMessageCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 7402,
                        app_id: None,
                    })),
                }),
                top_msg_id: Some(68),
                saved_peer_id: None,
                draft: Some(DraftMessage {
                    kind: Some(draft_message::Kind::DraftMessage(DraftMessageCtor {
                        no_webpage: None,
                        invert_media: None,
                        reply_to: None,
                        message: "draft body".to_string(),
                        entities: Vec::new(),
                        media: None,
                        date: 1_700_002_346,
                        effect: None,
                        suggested_post: None,
                    })),
                }),
            },
        )),
    };

    let first_events = apply_typed_update(&storage, &update)
        .await
        .expect("apply draft message update");
    assert!(matches!(
        first_events.as_slice(),
        [SdkUpdate::DialogUpdated { dialog }]
            if dialog.peer_type == 1
                && dialog.peer_id == 7402
                && dialog.has_draft
                && dialog.top_message == 68
    ));

    let first_stored = storage
        .get_dialog(1, 7402)
        .await
        .expect("load dialog after first update")
        .expect("dialog exists after first update");

    let repeated_events = apply_typed_update(&storage, &update)
        .await
        .expect("replay same draft message update");
    assert!(
        repeated_events.is_empty(),
        "replayed identical draft message must not emit duplicate DialogUpdated"
    );

    let repeated_stored = storage
        .get_dialog(1, 7402)
        .await
        .expect("load dialog after replay")
        .expect("dialog exists after replay");
    assert_eq!(repeated_stored.updated_at, first_stored.updated_at);
    assert!(repeated_stored.has_draft);
    assert_eq!(repeated_stored.top_message, 68);
}

#[tokio::test]
async fn apply_typed_update_bot_message_reactions_updates_message_payload() {
    let storage = open_storage();
    storage
        .upsert_message(&sample_user_message(804, 8404))
        .await
        .expect("seed user message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotMessageReactions(
            UpdateBotMessageReactionsCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 8404,
                        app_id: None,
                    })),
                }),
                msg_id: 804,
                date: 1_700_003_001,
                reactions: vec![reaction_count_entry("🔥", 3), reaction_count_entry("👍", 1)],
                qts: 1,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot message reactions");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessageEdited { message } if message.message_id == 804
    )));

    let stored = storage
        .get_messages_around(1, 8404, 804, 3)
        .await
        .expect("load message")
        .into_iter()
        .find(|message| message.message_id == 804)
        .expect("message exists");
    let counts = decode_reaction_counts(
        stored
            .reactions_data
            .as_deref()
            .expect("reactions payload should be present"),
    );
    assert_eq!(counts.get("emoji:🔥"), Some(&3));
    assert_eq!(counts.get("emoji:👍"), Some(&1));
}

#[tokio::test]
async fn apply_typed_update_bot_message_reactions_is_idempotent_for_repeated_snapshot() {
    let storage = open_storage();
    storage
        .upsert_message(&sample_user_message(806, 8406))
        .await
        .expect("seed user message");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotMessageReactions(
            UpdateBotMessageReactionsCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 8406,
                        app_id: None,
                    })),
                }),
                msg_id: 806,
                date: 1_700_003_003,
                reactions: vec![reaction_count_entry("🔥", 5), reaction_count_entry("👍", 2)],
                qts: 3,
            },
        )),
    };

    let first_events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot message reactions");
    assert!(matches!(
        first_events.as_slice(),
        [SdkUpdate::MessageEdited { message }] if message.message_id == 806
    ));

    let repeated_events = apply_typed_update(&storage, &update)
        .await
        .expect("replay same bot message reactions");
    assert!(
        repeated_events.is_empty(),
        "replayed identical bot reaction snapshot must not emit duplicate MessageEdited"
    );

    let stored = storage
        .get_messages_around(1, 8406, 806, 3)
        .await
        .expect("load message")
        .into_iter()
        .find(|message| message.message_id == 806)
        .expect("message exists");
    let counts = decode_reaction_counts(
        stored
            .reactions_data
            .as_deref()
            .expect("reactions payload should be present"),
    );
    assert_eq!(counts.get("emoji:🔥"), Some(&5));
    assert_eq!(counts.get("emoji:👍"), Some(&2));
}

#[tokio::test]
async fn apply_typed_update_bot_message_reaction_applies_delta_to_existing_counts() {
    let storage = open_storage();
    let mut message = sample_user_message(805, 8405);
    message.reactions_data = Some(
        MessageReactions {
            kind: Some(message_reactions::Kind::MessageReactions(
                MessageReactionsCtor {
                    min: None,
                    can_see_list: None,
                    reactions_as_tags: None,
                    results: vec![reaction_count_entry("🔥", 2)],
                    recent_reactions: Vec::new(),
                    top_reactors: Vec::new(),
                },
            )),
        }
        .encode_to_vec(),
    );
    storage
        .upsert_message(&message)
        .await
        .expect("seed message with reactions");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotMessageReaction(
            UpdateBotMessageReactionCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 8405,
                        app_id: None,
                    })),
                }),
                msg_id: 805,
                date: 1_700_003_222,
                actor: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 9009,
                        app_id: None,
                    })),
                }),
                old_reactions: vec![reaction_emoji("🔥")],
                new_reactions: vec![reaction_emoji("👍")],
                qts: 1,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot message reaction delta");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessageEdited { message } if message.message_id == 805
    )));

    let stored = storage
        .get_messages_around(1, 8405, 805, 3)
        .await
        .expect("load message")
        .into_iter()
        .find(|message| message.message_id == 805)
        .expect("message exists");
    let counts = decode_reaction_counts(
        stored
            .reactions_data
            .as_deref()
            .expect("reactions payload should be present"),
    );
    assert_eq!(counts.get("emoji:🔥"), Some(&1));
    assert_eq!(counts.get("emoji:👍"), Some(&1));
}

#[tokio::test]
async fn apply_typed_update_updates_dialog_read_state_for_history_inbox() {
    let storage = open_storage();
    let mut dialog = sample_dialog(1, 2001);
    dialog.read_inbox_max = 10;
    dialog.unread_count = 8;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateReadHistoryInbox(
            UpdateReadHistoryInboxCtor {
                folder_id: None,
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 2001,
                        app_id: None,
                    })),
                }),
                top_msg_id: None,
                max_id: 88,
                still_unread_count: 2,
                pts: 3,
                pts_count: 1,
                ..Default::default()
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply read history inbox");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::ReadHistoryUpdated {
            peer_type: 1,
            peer_id: 2001,
            max_id: 88,
            is_outbox: false
        }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
            if dialog.peer_type == 1
                && dialog.peer_id == 2001
                && dialog.read_inbox_max == 88
                && dialog.unread_count == 2
    )));

    let dialog = storage
        .get_dialog(1, 2001)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert_eq!(dialog.read_inbox_max, 88);
    assert_eq!(dialog.unread_count, 2);
}

async fn assert_repeated_read_update_is_idempotent(
    update: UkUpdate,
    peer_type: i32,
    peer_id: i64,
    is_outbox: bool,
    max_id: i64,
    unread_count: Option<i32>,
) {
    let storage = open_storage();
    let mut dialog = sample_dialog(peer_type, peer_id);
    if is_outbox {
        dialog.read_outbox_max = 10;
    } else {
        dialog.read_inbox_max = 10;
    }
    dialog.unread_count = 8;
    dialog.updated_at = 1_700_000_100;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let first_events = apply_typed_update(&storage, &update)
        .await
        .expect("first read update apply");
    assert!(first_events.iter().any(|event| matches!(
        event,
        SdkUpdate::ReadHistoryUpdated {
            peer_type: actual_peer_type,
            peer_id: actual_peer_id,
            max_id: actual_max_id,
            is_outbox: actual_is_outbox,
        } if *actual_peer_type == peer_type
            && *actual_peer_id == peer_id
            && *actual_max_id == max_id
            && *actual_is_outbox == is_outbox
    )));
    assert!(first_events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
            if dialog.peer_type == peer_type
                && dialog.peer_id == peer_id
                && (if is_outbox {
                    dialog.read_outbox_max == max_id
                } else {
                    dialog.read_inbox_max == max_id
                })
                && unread_count
                    .map(|value| dialog.unread_count == value)
                    .unwrap_or(true)
    )));
    let after_first = storage
        .get_dialog(peer_type, peer_id)
        .await
        .expect("load after first apply")
        .expect("dialog exists");

    let second_events = apply_typed_update(&storage, &update)
        .await
        .expect("second read update apply");
    assert!(
        second_events.is_empty(),
        "repeated read update must not emit duplicate app-facing events: {second_events:?}"
    );
    let after_second = storage
        .get_dialog(peer_type, peer_id)
        .await
        .expect("load after second apply")
        .expect("dialog exists");
    if is_outbox {
        assert_eq!(after_second.read_outbox_max, max_id);
    } else {
        assert_eq!(after_second.read_inbox_max, max_id);
    }
    if let Some(unread_count) = unread_count {
        assert_eq!(after_second.unread_count, unread_count);
    }
    assert_eq!(after_second.updated_at, after_first.updated_at);
}

#[tokio::test]
async fn apply_typed_update_read_history_inbox_is_idempotent_for_repeated_update() {
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateReadHistoryInbox(
            UpdateReadHistoryInboxCtor {
                folder_id: None,
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 2011,
                        app_id: None,
                    })),
                }),
                top_msg_id: None,
                max_id: 88,
                still_unread_count: 2,
                pts: 3,
                pts_count: 1,
                ..Default::default()
            },
        )),
    };

    assert_repeated_read_update_is_idempotent(update, 1, 2011, false, 88, Some(2)).await;
}

#[tokio::test]
async fn apply_typed_update_read_history_outbox_is_idempotent_for_repeated_update() {
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateReadHistoryOutbox(
            UpdateReadHistoryOutboxCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 2012,
                        app_id: None,
                    })),
                }),
                max_id: 89,
                pts: 4,
                pts_count: 1,
                ..Default::default()
            },
        )),
    };

    assert_repeated_read_update_is_idempotent(update, 1, 2012, true, 89, None).await;
}

#[tokio::test]
async fn apply_typed_update_read_channel_inbox_is_idempotent_for_repeated_update() {
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateReadChannelInbox(
            UpdateReadChannelInboxCtor {
                folder_id: None,
                channel_id: 3013,
                max_id: 90,
                still_unread_count: 3,
                pts: 5,
            },
        )),
    };

    assert_repeated_read_update_is_idempotent(update, 3, 3013, false, 90, Some(3)).await;
}

#[tokio::test]
async fn apply_typed_update_read_channel_outbox_is_idempotent_for_repeated_update() {
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateReadChannelOutbox(
            UpdateReadChannelOutboxCtor {
                channel_id: 3014,
                max_id: 91,
            },
        )),
    };

    assert_repeated_read_update_is_idempotent(update, 3, 3014, true, 91, None).await;
}

#[tokio::test]
async fn apply_typed_update_bot_callback_query_updates_dialog_read_state() {
    let storage = open_storage();
    let mut dialog = sample_dialog(1, 9101);
    dialog.read_inbox_max = 3;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotCallbackQuery(
            UpdateBotCallbackQueryCtor {
                query_id: 7001,
                user_id: 801,
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 9101,
                        app_id: None,
                    })),
                }),
                msg_id: 95,
                chat_instance: 1,
                data: None,
                game_short_name: None,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot callback query");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::ReadHistoryUpdated {
            peer_type: 1,
            peer_id: 9101,
            max_id: 95,
            is_outbox: false
        }
    )));

    let dialog = storage
        .get_dialog(1, 9101)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert_eq!(dialog.read_inbox_max, 95);
}

#[tokio::test]
async fn apply_typed_update_business_bot_callback_query_uses_message_coords() {
    let storage = open_storage();
    let mut dialog = sample_dialog(1, 9201);
    dialog.read_inbox_max = 7;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBusinessBotCallbackQuery(
            UpdateBusinessBotCallbackQueryCtor {
                query_id: 8001,
                user_id: 901,
                connection_id: "biz-cb-1".to_string(),
                message: Some(make_uk_message(9201, 104, "business callback message")),
                reply_to_message: None,
                chat_instance: 2,
                data: None,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply business bot callback query");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::ReadHistoryUpdated {
            peer_type: 1,
            peer_id: 9201,
            max_id: 104,
            is_outbox: false
        }
    )));

    let dialog = storage
        .get_dialog(1, 9201)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert_eq!(dialog.read_inbox_max, 104);
}

#[tokio::test]
async fn apply_typed_update_encrypted_messages_read_updates_dialog_by_max_date() {
    let storage = open_storage();
    let mut dialog = sample_dialog(2, 9801);
    dialog.read_inbox_max = 1;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let mut first = sample_chat_message(51, 9801);
    first.date = 100;
    let mut second = sample_chat_message(52, 9801);
    second.date = 200;
    let mut third = sample_chat_message(53, 9801);
    third.date = 300;
    storage
        .upsert_messages(&[first, second, third])
        .await
        .expect("seed encrypted chat messages");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateEncryptedMessagesRead(
            UpdateEncryptedMessagesReadCtor {
                chat_id: 9801,
                max_date: 250,
                date: 251,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply encrypted messages read");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::ReadHistoryUpdated {
            peer_type: 2,
            peer_id: 9801,
            max_id: 52,
            is_outbox: false
        }
    )));

    let dialog = storage
        .get_dialog(2, 9801)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert_eq!(dialog.read_inbox_max, 52);
}

#[tokio::test]
async fn apply_typed_update_encrypted_messages_read_ignores_unknown_chat() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(2, 9901))
        .await
        .expect("seed unrelated dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateEncryptedMessagesRead(
            UpdateEncryptedMessagesReadCtor {
                chat_id: 9902,
                max_date: 120,
                date: 121,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply encrypted messages read");
    assert!(events.is_empty());

    let dialog = storage
        .get_dialog(2, 9901)
        .await
        .expect("load unrelated dialog")
        .expect("unrelated dialog exists");
    assert_eq!(dialog.read_inbox_max, 0);
}

#[tokio::test]
async fn apply_typed_update_encrypted_chat_typing_touches_chat_dialog() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(2, 9903))
        .await
        .expect("seed encrypted chat dialog");
    let before = storage
        .get_dialog(2, 9903)
        .await
        .expect("load dialog before")
        .expect("dialog exists")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateEncryptedChatTyping(
            UpdateEncryptedChatTypingCtor { chat_id: 9903 },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply encrypted chat typing");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 2 && dialog.peer_id == 9903
    )));

    let after = storage
        .get_dialog(2, 9903)
        .await
        .expect("load dialog after")
        .expect("dialog exists")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_encrypted_chat_typing_ignores_non_positive_chat_id() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(2, 9904))
        .await
        .expect("seed unrelated dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateEncryptedChatTyping(
            UpdateEncryptedChatTypingCtor { chat_id: 0 },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply encrypted chat typing with invalid chat id");
    assert!(events.is_empty());
}

#[tokio::test]
async fn apply_typed_update_encryption_touches_chat_dialog() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(2, 9905))
        .await
        .expect("seed encrypted chat dialog");
    let before = storage
        .get_dialog(2, 9905)
        .await
        .expect("load dialog before")
        .expect("dialog exists")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateEncryption(UpdateEncryptionCtor {
            chat: Some(EncryptedChat {
                kind: Some(encrypted_chat::Kind::EncryptedChatEmpty(
                    EncryptedChatEmptyCtor { id: 9905 },
                )),
            }),
            date: 1_700_000_111,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply encryption update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 2 && dialog.peer_id == 9905
    )));

    let after = storage
        .get_dialog(2, 9905)
        .await
        .expect("load dialog after")
        .expect("dialog exists")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_encryption_ignores_non_positive_chat_id() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(2, 9906))
        .await
        .expect("seed unrelated encrypted chat dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateEncryption(UpdateEncryptionCtor {
            chat: Some(EncryptedChat {
                kind: Some(encrypted_chat::Kind::EncryptedChatEmpty(
                    EncryptedChatEmptyCtor { id: 0 },
                )),
            }),
            date: 1_700_000_112,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply encryption update with invalid chat id");
    assert!(events.is_empty());
}

#[tokio::test]
async fn apply_typed_update_channel_read_messages_contents_prefers_saved_peer() {
    let storage = open_storage();
    let mut channel_dialog = sample_dialog(3, 7006);
    channel_dialog.read_inbox_max = 11;
    storage
        .upsert_dialog(&sample_dialog(1, 9106))
        .await
        .expect("seed saved peer dialog");
    storage
        .upsert_dialog(&channel_dialog)
        .await
        .expect("seed channel dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelReadMessagesContents(
            UpdateChannelReadMessagesContentsCtor {
                channel_id: 7006,
                top_msg_id: None,
                saved_peer_id: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 9106,
                        app_id: None,
                    })),
                }),
                messages: vec![96],
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply channel read contents");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::ReadHistoryUpdated {
            peer_type: 1,
            peer_id: 9106,
            max_id: 96,
            is_outbox: false
        }
    )));

    let saved_peer_dialog = storage
        .get_dialog(1, 9106)
        .await
        .expect("load saved peer dialog")
        .expect("saved peer dialog exists");
    assert_eq!(saved_peer_dialog.read_inbox_max, 96);

    let channel_dialog = storage
        .get_dialog(3, 7006)
        .await
        .expect("load channel dialog")
        .expect("channel dialog exists");
    assert_eq!(channel_dialog.read_inbox_max, 11);
}

#[tokio::test]
async fn apply_typed_update_read_mono_forum_outbox_updates_saved_peer_dialog() {
    let storage = open_storage();
    let mut dialog = sample_dialog(1, 9201);
    dialog.read_outbox_max = 5;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateReadMonoForumOutbox(
            UpdateReadMonoForumOutboxCtor {
                channel_id: 8801,
                saved_peer_id: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 9201,
                        app_id: None,
                    })),
                }),
                read_max_id: 77,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply mono forum outbox");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::ReadHistoryUpdated {
            peer_type: 1,
            peer_id: 9201,
            max_id: 77,
            is_outbox: true
        }
    )));

    let dialog = storage
        .get_dialog(1, 9201)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert_eq!(dialog.read_outbox_max, 77);
}

#[tokio::test]
async fn apply_updates_peer_data_maps_users_and_chats_from_updates_combined() {
    let storage = open_storage();
    let updates = UkUpdates {
        kind: Some(uk_updates::Kind::UpdatesCombined(UpdatesCombinedCtor {
            updates: Vec::new(),
            users: vec![make_uk_user(9301, "Alice", "alice_active")],
            chats: vec![
                make_uk_chat_forbidden(8301, "Legacy Chat"),
                make_uk_channel_forbidden(9303, "News Channel"),
            ],
            date: 1_700_100_001,
            seq_start: 10,
            seq: 10,
        })),
    };

    apply_updates_peer_data(&storage, &updates)
        .await
        .expect("apply updates peer data");

    let user = storage
        .get_user(9301)
        .await
        .expect("get user")
        .expect("user exists");
    assert_eq!(user.first_name, "Alice");
    assert_eq!(user.username.as_deref(), Some("alice_active"));
    assert!(storage.chat_exists(2, 8301).await.expect("chat exists"));
    assert!(storage.chat_exists(3, 9303).await.expect("channel exists"));
}

#[tokio::test]
async fn apply_difference_data_upserts_users_and_chats() {
    let storage = open_storage();
    let diff = UpdatesDifference {
        kind: Some(updates_difference::Kind::UpdatesDifference(
            UpdatesDifferenceCtor {
                new_messages: vec![],
                new_encrypted_messages: vec![],
                other_updates: vec![],
                chats: vec![
                    make_uk_chat_forbidden(8401, "Diff Chat"),
                    make_uk_channel_forbidden(9401, "Diff Channel"),
                ],
                users: vec![make_uk_user(9402, "Bob", "bob_active")],
                state: None,
                ..Default::default()
            },
        )),
    };

    let events = apply_difference_data(&storage, &diff)
        .await
        .expect("apply difference with peer data");
    assert!(events.is_empty());

    let user = storage
        .get_user(9402)
        .await
        .expect("get user")
        .expect("user exists");
    assert_eq!(user.first_name, "Bob");
    assert!(storage.chat_exists(2, 8401).await.expect("chat exists"));
    assert!(storage.chat_exists(3, 9401).await.expect("channel exists"));
}

#[tokio::test]
async fn apply_difference_data_maps_new_messages() {
    let storage = open_storage();
    let diff = UpdatesDifference {
        kind: Some(updates_difference::Kind::UpdatesDifference(
            UpdatesDifferenceCtor {
                new_messages: vec![make_uk_message(3001, 301, "from difference")],
                new_encrypted_messages: vec![],
                other_updates: vec![],
                chats: vec![],
                users: vec![],
                state: None,
                ..Default::default()
            },
        )),
    };

    let events = apply_difference_data(&storage, &diff)
        .await
        .expect("apply difference data");
    assert!(storage
        .message_exists(1, 3001, 301)
        .await
        .expect("difference message should exist"));
    assert!(matches!(events.first(), Some(SdkUpdate::NewMessage { .. })));
}

#[tokio::test]
async fn apply_difference_data_closes_message_holes_for_new_messages() {
    let storage = open_storage();
    storage
        .create_first_holes(1, 3002, 10)
        .await
        .expect("seed message holes");
    let diff = UpdatesDifference {
        kind: Some(updates_difference::Kind::UpdatesDifference(
            UpdatesDifferenceCtor {
                new_messages: vec![make_uk_message(3002, 6, "fills difference hole")],
                new_encrypted_messages: vec![],
                other_updates: vec![],
                chats: vec![],
                users: vec![],
                state: None,
                ..Default::default()
            },
        )),
    };

    let events = apply_difference_data(&storage, &diff)
        .await
        .expect("apply difference data");
    assert!(matches!(events.first(), Some(SdkUpdate::NewMessage { .. })));
    assert!(storage
        .message_exists(1, 3002, 6)
        .await
        .expect("difference message should exist"));

    let holes = storage.get_holes(1, 3002).await.expect("load holes");
    let hole_ranges: Vec<(i64, i64)> = holes
        .iter()
        .map(|hole| (hole.hole_start, hole.hole_end))
        .collect();
    assert_eq!(
        hole_ranges,
        vec![(1, 5), (7, 9)],
        "difference apply must close exactly the recovered message id and keep residual holes",
    );
}

#[tokio::test]
async fn apply_difference_data_closes_message_holes_for_zymix_new_messages() {
    let storage = open_storage();
    storage
        .create_first_holes(1, 3003, 10)
        .await
        .expect("seed message holes");
    let diff = UpdatesDifference {
        kind: Some(updates_difference::Kind::UpdatesDifference(
            UpdatesDifferenceCtor {
                new_messages: vec![make_zymix_uk_message(
                    3003,
                    6,
                    "fills zymix difference hole",
                )],
                new_encrypted_messages: vec![],
                other_updates: vec![],
                chats: vec![],
                users: vec![],
                state: None,
                ..Default::default()
            },
        )),
    };

    let report = apply_difference_data_with_report(&storage, &diff)
        .await
        .expect("apply zymix difference data");
    assert_eq!(report.closed_message_holes, 1);
    assert!(matches!(
        report.events.first(),
        Some(SdkUpdate::NewMessage { message })
            if message.peer_type == 1
                && message.peer_id == 3003
                && message.message_id == 6
                && message.message_text.as_deref() == Some("fills zymix difference hole")
    ));
    assert!(storage
        .message_exists(1, 3003, 6)
        .await
        .expect("zymix difference message should exist"));

    let holes = storage.get_holes(1, 3003).await.expect("load holes");
    let hole_ranges: Vec<(i64, i64)> = holes
        .iter()
        .map(|hole| (hole.hole_start, hole.hole_end))
        .collect();
    assert_eq!(
        hole_ranges,
        vec![(1, 5), (7, 9)],
        "MessageZymix difference apply must close exactly the recovered message id",
    );
}

#[tokio::test]
async fn apply_difference_data_reports_hole_close_for_zymix_other_update() {
    let storage = open_storage();
    storage
        .create_first_holes(1, 3004, 10)
        .await
        .expect("seed message holes");
    let diff = UpdatesDifference {
        kind: Some(updates_difference::Kind::UpdatesDifference(
            UpdatesDifferenceCtor {
                new_messages: vec![],
                new_encrypted_messages: vec![],
                other_updates: vec![UkUpdate {
                    kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                        message: Some(make_zymix_uk_message(
                            3004,
                            6,
                            "fills zymix other update hole",
                        )),
                        pts: 6,
                        pts_count: 1,
                    })),
                }],
                chats: vec![],
                users: vec![],
                state: None,
                ..Default::default()
            },
        )),
    };

    let report = apply_difference_data_with_report(&storage, &diff)
        .await
        .expect("apply zymix other update difference");
    assert_eq!(
        report.closed_message_holes, 1,
        "difference report must count holes closed by UpdateNewMessage other_updates"
    );
    assert!(storage
        .message_exists(1, 3004, 6)
        .await
        .expect("zymix other update message should exist"));

    let holes = storage.get_holes(1, 3004).await.expect("load holes");
    let hole_ranges: Vec<(i64, i64)> = holes
        .iter()
        .map(|hole| (hole.hole_start, hole.hole_end))
        .collect();
    assert_eq!(hole_ranges, vec![(1, 5), (7, 9)]);
}

#[tokio::test]
async fn apply_difference_data_context_maps_incoming_private_zymix_to_sender_dialog() {
    let storage = open_storage();
    let current_user_id = 42002;
    let sender_user_id = 42001;
    storage
        .create_first_holes(1, sender_user_id, 14)
        .await
        .expect("seed sender dialog holes");
    let diff = UpdatesDifference {
        kind: Some(updates_difference::Kind::UpdatesDifference(
            UpdatesDifferenceCtor {
                new_messages: vec![],
                new_encrypted_messages: vec![],
                other_updates: vec![UkUpdate {
                    kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                        message: Some(make_zymix_uk_message_from_sender(
                            current_user_id,
                            sender_user_id,
                            13,
                            "incoming app send",
                        )),
                        pts: 13,
                        pts_count: 1,
                    })),
                }],
                chats: vec![],
                users: vec![],
                state: None,
                ..Default::default()
            },
        )),
    };

    let report = apply_difference_data_with_context_and_report(
        &storage,
        &diff,
        DifferenceApplyContext {
            current_user_id: Some(current_user_id),
        },
    )
    .await
    .expect("apply incoming private zymix difference");

    assert_eq!(report.closed_message_holes, 1);
    assert!(matches!(
        report.events.first(),
        Some(SdkUpdate::NewMessage { message })
            if message.peer_type == 1
                && message.peer_id == sender_user_id
                && message.from_id == sender_user_id
                && message.message_id == 13
    ));
    assert!(storage
        .message_exists(1, sender_user_id, 13)
        .await
        .expect("incoming message should be stored under sender dialog"));
    assert!(!storage
        .message_exists(1, current_user_id, 13)
        .await
        .expect("incoming message should not be stored under self dialog"));
    let messages = storage
        .get_messages_backward(1, sender_user_id, i64::MAX, 20)
        .await
        .expect("load sender dialog history");
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0].message_text.as_deref(),
        Some("incoming app send")
    );
}

#[tokio::test]
async fn apply_difference_data_maps_new_encrypted_messages_without_creating_holes() {
    let storage = open_storage();
    let encrypted = EncryptedMessage {
        kind: Some(encrypted_message::Kind::EncryptedMessage(
            EncryptedMessageCtor {
                random_id: 910_002,
                chat_id: 4602,
                date: 1_700_000_444,
                bytes: vec![0xE2, 1, 2, 3, 4],
                file: None,
            },
        )),
    };
    let expected_message_id = 910_002;
    let diff = UpdatesDifference {
        kind: Some(updates_difference::Kind::UpdatesDifference(
            UpdatesDifferenceCtor {
                new_messages: vec![],
                new_encrypted_messages: vec![encrypted],
                other_updates: vec![],
                chats: vec![],
                users: vec![],
                state: None,
                ..Default::default()
            },
        )),
    };

    let events = apply_difference_data(&storage, &diff)
        .await
        .expect("apply difference encrypted data");

    let stored = storage
        .get_messages_around(2, 4602, expected_message_id, 3)
        .await
        .expect("load encrypted difference message")
        .into_iter()
        .find(|message| message.message_id == expected_message_id)
        .expect("encrypted difference message should exist");
    assert!(stored.is_e2e);
    assert_eq!(
        stored.message_text.as_deref(),
        Some("[encrypted:new_e2ee:5 bytes]")
    );
    assert!(stored.raw_data.is_some());
    assert!(matches!(events.first(), Some(SdkUpdate::NewMessage { .. })));

    let holes = storage.get_holes(2, 4602).await.expect("load holes");
    assert!(
        holes.is_empty(),
        "E2EE difference sync must not create local message holes"
    );
}

#[tokio::test]
async fn apply_difference_data_reconciles_outgoing_message_with_pending_local_message() {
    let storage = open_storage();
    let random_id = 55_001;
    let send_request = MessagesSendMessageRequest {
        no_webpage: None,
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(InputPeer {
            kind: Some(im_protocol::protocol::input_peer::Kind::InputPeerUser(
                InputPeerUserCtor {
                    user_id: 9601,
                    access_hash: 0,
                    app_id: None,
                },
            )),
        }),
        reply_to: None,
        message: "diff reconcile message".to_string(),
        random_id,
        reply_markup: None,
        entities: Vec::new(),
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };
    let pending_request_id = storage
        .insert_pending_request(
            ApiMethodId::ApiMessagesSendmessage as i32,
            "messages.sendMessage",
            send_request.encode_to_vec().as_slice(),
            10,
            None,
        )
        .await
        .expect("insert pending request");

    let mut pending_local = sample_user_message(700_003, 9601);
    pending_local.message_text = Some("diff reconcile message".to_string());
    pending_local.local_request_id = Some(pending_request_id);
    pending_local.is_pending = true;
    storage
        .upsert_message(&pending_local)
        .await
        .expect("seed local pending message");

    let diff = UpdatesDifference {
        kind: Some(updates_difference::Kind::UpdatesDifference(
            UpdatesDifferenceCtor {
                new_messages: vec![UkMessage {
                    kind: Some(uk_message::Kind::Message(MessageCtor {
                        id: 910,
                        out: Some(true),
                        peer_id: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 9601,
                                app_id: None,
                            })),
                        }),
                        from_id: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 9601,
                                app_id: None,
                            })),
                        }),
                        date: 1_700_010_910,
                        message: "diff reconcile message".to_string(),
                        ..Default::default()
                    })),
                }],
                new_encrypted_messages: vec![],
                other_updates: vec![],
                chats: vec![],
                users: vec![],
                state: None,
                ..Default::default()
            },
        )),
    };

    let events = apply_difference_data(&storage, &diff)
        .await
        .expect("apply difference data");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessageSentSuccess {
            local_request_id,
            local_message_id: 700_003,
            server_message
        } if *local_request_id == pending_request_id
            && server_message.message_id == 910
            && !server_message.is_pending
            && server_message.local_request_id == Some(pending_request_id)
    )));

    assert!(storage
        .message_exists(1, 9601, 910)
        .await
        .expect("server message should exist"));
    assert!(!storage
        .message_exists(1, 9601, 700_003)
        .await
        .expect("local pending message should be removed"));
}

#[tokio::test]
async fn apply_difference_data_maps_other_updates_and_messages_together() {
    let storage = open_storage();
    let diff = UpdatesDifference {
        kind: Some(updates_difference::Kind::UpdatesDifference(
            UpdatesDifferenceCtor {
                new_messages: vec![make_uk_message(4001, 401, "mixed")],
                new_encrypted_messages: vec![],
                other_updates: vec![UkUpdate {
                    kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                        UpdateDeleteChannelMessagesCtor {
                            channel_id: 9002,
                            messages: vec![9, 10],
                            pts: 10,
                            pts_count: 2,
                        },
                    )),
                }],
                chats: vec![],
                users: vec![],
                state: None,
                ..Default::default()
            },
        )),
    };

    storage
        .upsert_messages(&[
            sample_channel_message(9, 9002),
            sample_channel_message(10, 9002),
            sample_channel_message(11, 9002),
        ])
        .await
        .expect("seed channel messages");

    let events = apply_difference_data(&storage, &diff)
        .await
        .expect("apply mixed difference");
    assert!(events
        .iter()
        .any(|event| matches!(event, SdkUpdate::NewMessage { .. })));
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessagesDeleted {
            peer_type: 3,
            peer_id: 9002,
            ..
        }
    )));
    assert!(storage
        .message_exists(1, 4001, 401)
        .await
        .expect("difference message exists"));
    assert!(!storage
        .message_exists(3, 9002, 9)
        .await
        .expect("deleted message 9"));
    assert!(!storage
        .message_exists(3, 9002, 10)
        .await
        .expect("deleted message 10"));
    assert!(storage
        .message_exists(3, 9002, 11)
        .await
        .expect("remaining message 11"));
}

#[tokio::test]
async fn apply_difference_data_recovers_delete_read_and_final_dialog_state() {
    let storage = open_storage_with_app_id(2026);
    storage
        .upsert_messages(&[
            sample_user_message(411, 4011),
            sample_user_message(412, 4011),
            sample_user_message(413, 4011),
        ])
        .await
        .expect("seed dialog messages");
    let mut dialog = sample_dialog(1, 4011);
    dialog.app_id = 2026;
    dialog.top_message = 413;
    dialog.read_inbox_max = 410;
    dialog.unread_count = 3;
    dialog.pts = 20;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let diff = UpdatesDifference {
        kind: Some(updates_difference::Kind::UpdatesDifference(
            UpdatesDifferenceCtor {
                new_messages: vec![],
                new_encrypted_messages: vec![],
                other_updates: vec![
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateDeleteMessages(
                            UpdateDeleteMessagesCtor {
                                messages: vec![413],
                                pts: 21,
                                pts_count: 1,
                                app_id: Some(2026),
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateReadHistoryInbox(
                            UpdateReadHistoryInboxCtor {
                                folder_id: None,
                                peer: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 4011,
                                        app_id: Some(2026),
                                    })),
                                }),
                                top_msg_id: None,
                                max_id: 412,
                                still_unread_count: 0,
                                pts: 22,
                                pts_count: 1,
                                ..Default::default()
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateDialogState(UpdateDialogStateCtor {
                            peer: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 4011,
                                    app_id: Some(2026),
                                })),
                            }),
                            top_message: 412,
                            read_inbox_max: 412,
                            read_outbox_max: 0,
                            unread_count: 0,
                            unread_mentions: 0,
                            unread_reactions: 0,
                            pts: 22,
                            folder_id: 7,
                            ttl_period: None,
                            has_draft: false,
                            pinned_order: 3,
                            is_pinned: true,
                            is_unread_mark: false,
                            notify_mute_until: None,
                            updated_at: 1_700_400_000,
                        })),
                    },
                ],
                chats: vec![],
                users: vec![],
                state: None,
                ..Default::default()
            },
        )),
    };

    let report = apply_difference_data_with_report(&storage, &diff)
        .await
        .expect("apply delete/read/dialog-state difference");

    assert!(report.events.iter().any(|event| matches!(
        event,
        SdkUpdate::MessagesDeleted {
            peer_type: 1,
            peer_id: 4011,
            message_ids
        } if message_ids == &vec![413]
    )));
    assert!(report.events.iter().any(|event| matches!(
        event,
        SdkUpdate::ReadHistoryUpdated {
            peer_type: 1,
            peer_id: 4011,
            max_id: 412,
            is_outbox: false,
        }
    )));
    assert!(matches!(
        report.events.last(),
        Some(SdkUpdate::DialogUpdated { dialog })
            if dialog.app_id == 2026
                && dialog.peer_type == 1
                && dialog.peer_id == 4011
                && dialog.top_message == 412
                && dialog.read_inbox_max == 412
                && dialog.unread_count == 0
                && dialog.pts == 22
                && dialog.folder_id == 7
                && dialog.is_pinned
                && dialog.pinned_order == 3
                && dialog.updated_at == 1_700_400_000
    ));

    assert!(!storage
        .message_exists(1, 4011, 413)
        .await
        .expect("deleted top message should be gone"));
    assert!(storage
        .message_exists(1, 4011, 412)
        .await
        .expect("fallback top message should remain"));
    let stored_dialog = storage
        .get_dialog(1, 4011)
        .await
        .expect("load restored dialog")
        .expect("dialog should remain");
    assert_eq!(stored_dialog.app_id, 2026);
    assert_eq!(stored_dialog.top_message, 412);
    assert_eq!(stored_dialog.read_inbox_max, 412);
    assert_eq!(stored_dialog.unread_count, 0);
    assert_eq!(stored_dialog.pts, 22);
    assert_eq!(stored_dialog.folder_id, 7);
    assert!(stored_dialog.is_pinned);
    assert_eq!(stored_dialog.pinned_order, 3);
    assert_eq!(stored_dialog.updated_at, 1_700_400_000);
}

#[tokio::test]
async fn apply_channel_difference_data_upserts_users_and_chats() {
    let storage = open_storage();
    let diff = UpdatesChannelDifference {
        kind: Some(updates_channel_difference::Kind::UpdatesChannelDifference(
            UpdatesChannelDifferenceCtor {
                r#final: Some(true),
                pts: 8,
                timeout: None,
                new_messages: vec![],
                other_updates: vec![],
                chats: vec![
                    make_uk_chat_forbidden(8501, "ChannelDiff Chat"),
                    make_uk_channel_forbidden(9502, "ChannelDiff Channel"),
                ],
                users: vec![make_uk_user(9503, "Carol", "carol_active")],
            },
        )),
    };

    let events = apply_channel_difference_data(&storage, &diff)
        .await
        .expect("apply channel difference with peer data");
    assert!(events.is_empty());

    let user = storage
        .get_user(9503)
        .await
        .expect("get user")
        .expect("user exists");
    assert_eq!(user.first_name, "Carol");
    assert!(storage.chat_exists(2, 8501).await.expect("chat exists"));
    assert!(storage.chat_exists(3, 9502).await.expect("channel exists"));
}

#[tokio::test]
async fn apply_channel_difference_data_maps_new_messages() {
    let storage = open_storage();
    let diff = UpdatesChannelDifference {
        kind: Some(updates_channel_difference::Kind::UpdatesChannelDifference(
            UpdatesChannelDifferenceCtor {
                r#final: Some(true),
                pts: 7,
                timeout: None,
                new_messages: vec![UkMessage {
                    kind: Some(uk_message::Kind::Message(MessageCtor {
                        id: 901,
                        peer_id: Some(Peer {
                            kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                                channel_id: 9501,
                                app_id: None,
                            })),
                        }),
                        from_id: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 7,
                                app_id: None,
                            })),
                        }),
                        date: 1_700_000_111,
                        message: "channel diff".to_string(),
                        ..Default::default()
                    })),
                }],
                other_updates: vec![],
                chats: vec![],
                users: vec![],
            },
        )),
    };

    let events = apply_channel_difference_data(&storage, &diff)
        .await
        .expect("apply channel difference data");
    assert!(storage
        .message_exists(3, 9501, 901)
        .await
        .expect("channel message should exist"));
    assert!(events
            .iter()
            .any(|event| matches!(event, SdkUpdate::NewMessage { message } if message.peer_type == 3 && message.peer_id == 9501)));
}

#[tokio::test]
async fn apply_channel_difference_too_long_cleans_channel_before_rebuild() {
    let storage = open_storage();
    storage
        .upsert_message(&sample_channel_message(801, 9601))
        .await
        .expect("seed stale channel message");
    storage
        .save_channel_pts(9601, 12)
        .await
        .expect("seed stale channel pts");

    let diff = UpdatesChannelDifference {
        kind: Some(
            updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(
                im_protocol::protocol::UpdatesChannelDifferenceTooLongCtor {
                    r#final: Some(true),
                    timeout: None,
                    dialog: Some(im_protocol::protocol::Dialog {
                        kind: Some(im_protocol::protocol::dialog::Kind::Dialog(
                            im_protocol::protocol::DialogCtor {
                                peer: Some(Peer {
                                    kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                                        channel_id: 9601,
                                        app_id: None,
                                    })),
                                }),
                                pts: Some(77),
                                ..Default::default()
                            },
                        )),
                    }),
                    messages: vec![UkMessage {
                        kind: Some(uk_message::Kind::Message(MessageCtor {
                            id: 802,
                            peer_id: Some(Peer {
                                kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                                    channel_id: 9601,
                                    app_id: None,
                                })),
                            }),
                            from_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 7,
                                    app_id: None,
                                })),
                            }),
                            date: 1_700_000_222,
                            message: "rebuilt message".to_string(),
                            ..Default::default()
                        })),
                    }],
                    chats: vec![],
                    users: vec![],
                },
            ),
        ),
    };

    let events = apply_channel_difference_data(&storage, &diff)
        .await
        .expect("apply channel difference too long");
    assert!(events
            .iter()
            .any(|event| matches!(event, SdkUpdate::NewMessage { message } if message.peer_type == 3 && message.peer_id == 9601 && message.message_id == 802)));
    assert!(!storage
        .message_exists(3, 9601, 801)
        .await
        .expect("stale channel message should be cleaned"));
    assert!(storage
        .message_exists(3, 9601, 802)
        .await
        .expect("rebuilt channel message should exist"));
    assert_eq!(
        storage
            .get_channel_pts(9601)
            .await
            .expect("channel pts should be updated"),
        77
    );
}

#[tokio::test]
async fn apply_realtime_update_maps_user_status_changes() {
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateUserStatus(UpdateUserStatusCtor {
            user_id: 7001,
            status: Some(UkUserStatus {
                kind: Some(user_status::Kind::UserStatusOnline(UserStatusOnlineCtor {
                    expires: 12345,
                })),
            }),
        })),
    };

    let events = apply_realtime_update(&update)
        .await
        .expect("apply realtime update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::UserStatusChanged {
            user_id: 7001,
            status: crate::updates::UserStatus::Online { expires: 12345 }
        }
    )));
}

#[tokio::test]
async fn apply_typed_update_falls_back_to_realtime_typing_mapping() {
    let storage = open_storage();
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelUserTyping(
            UpdateChannelUserTypingCtor {
                channel_id: 9901,
                top_msg_id: None,
                from_id: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 77,
                        app_id: None,
                    })),
                }),
                action: None,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply typed update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::UserTyping {
            peer_type: 3,
            peer_id: 9901,
            user_id: 77,
            is_typing: None
        }
    )));
}

#[tokio::test]
async fn apply_realtime_update_skips_non_user_typing_actor() {
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelUserTyping(
            UpdateChannelUserTypingCtor {
                channel_id: 9902,
                top_msg_id: None,
                from_id: Some(Peer {
                    kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                        chat_id: 5,
                        app_id: None,
                    })),
                }),
                action: None,
            },
        )),
    };

    let events = apply_realtime_update(&update)
        .await
        .expect("apply realtime update");
    assert!(events.is_empty(), "non-user typing actor should be ignored");
}

#[tokio::test]
async fn apply_realtime_update_maps_user_typing_event() {
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
            user_id: 8801,
            top_msg_id: None,
            action: None,
        })),
    };

    let events = apply_realtime_update(&update)
        .await
        .expect("apply realtime update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::UserTyping {
            peer_type: 1,
            peer_id: 8801,
            user_id: 8801,
            is_typing: None
        }
    )));
}

/// Keeps start and cancellation distinct on the real-time event path.
#[tokio::test]
async fn apply_realtime_update_preserves_private_typing_actions() {
    use im_protocol::protocol::{
        send_message_action::Kind, SendMessageAction, SendMessageCancelActionCtor,
        SendMessageTypingActionCtor,
    };

    const USER: i64 = 9_007_199_254_740_993;
    for (action, expected) in [
        (
            Kind::SendMessageTypingAction(SendMessageTypingActionCtor {}),
            true,
        ),
        (
            Kind::SendMessageCancelAction(SendMessageCancelActionCtor {}),
            false,
        ),
    ] {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                user_id: USER,
                top_msg_id: None,
                action: Some(SendMessageAction { kind: Some(action) }),
            })),
        };
        let events = apply_realtime_update(&update)
            .await
            .expect("apply typing update");
        assert!(
            matches!(
                events.as_slice(),
                [SdkUpdate::UserTyping {
                    peer_type: 1, peer_id: USER, user_id: USER, is_typing: Some(active)
                }] if *active == expected
            ),
            "expected typing state {expected}: {events:?}"
        );
    }
}

#[tokio::test]
async fn apply_typed_update_user_name_upserts_missing_user_with_active_username() {
    let storage = open_storage();

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateUserName(UpdateUserNameCtor {
            user_id: 9101,
            first_name: "Alice".to_string(),
            last_name: "Smith".to_string(),
            usernames: vec![
                Username {
                    kind: Some(username::Kind::Username(UsernameCtor {
                        editable: Some(true),
                        active: Some(false),
                        username: "alice_old".to_string(),
                    })),
                },
                Username {
                    kind: Some(username::Kind::Username(UsernameCtor {
                        editable: Some(true),
                        active: Some(true),
                        username: "alice_active".to_string(),
                    })),
                },
            ],
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply user name update");
    assert!(events.is_empty());

    let user = storage
        .get_user(9101)
        .await
        .expect("load user")
        .expect("user exists");
    assert_eq!(user.first_name, "Alice");
    assert_eq!(user.last_name, "Smith");
    assert_eq!(user.username.as_deref(), Some("alice_active"));
}

#[tokio::test]
async fn apply_typed_update_user_phone_updates_existing_user() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9102)])
        .await
        .expect("seed user");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateUserPhone(UpdateUserPhoneCtor {
            user_id: 9102,
            phone: "18800001111".to_string(),
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply user phone update");
    assert!(events.is_empty());

    let user = storage
        .get_user(9102)
        .await
        .expect("load user")
        .expect("user exists");
    assert_eq!(user.phone.as_deref(), Some("18800001111"));
}

#[tokio::test]
async fn apply_typed_update_contacts_reset_clears_cached_contacts() {
    let storage = open_storage();
    storage
        .upsert_contacts(&[sample_contact(9151), sample_contact(9152)])
        .await
        .expect("seed contacts");
    assert_eq!(
        storage
            .get_contacts()
            .await
            .expect("load contacts before")
            .len(),
        2
    );

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateContactsReset(
            UpdateContactsResetCtor {},
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply contacts reset");
    assert!(events.is_empty());
    assert!(
        storage
            .get_contacts()
            .await
            .expect("load contacts after")
            .is_empty(),
        "contacts should be cleared"
    );
}

#[tokio::test]
async fn apply_typed_update_peer_blocked_removes_blocked_user_contact() {
    let storage = open_storage();
    storage
        .upsert_contacts(&[sample_contact(9153), sample_contact(9154)])
        .await
        .expect("seed contacts");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePeerBlocked(UpdatePeerBlockedCtor {
            blocked: Some(true),
            blocked_my_stories_from: None,
            peer_id: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: 9153,
                    app_id: None,
                })),
            }),
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply peer blocked");
    assert!(events.is_empty());

    let contacts = storage.get_contacts().await.expect("load contacts");
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].user_id, 9154);
}

#[tokio::test]
async fn apply_typed_update_user_status_updates_storage_and_emits_event() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9103)])
        .await
        .expect("seed user");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateUserStatus(UpdateUserStatusCtor {
            user_id: 9103,
            status: Some(UkUserStatus {
                kind: Some(user_status::Kind::UserStatusOnline(UserStatusOnlineCtor {
                    expires: 9988,
                })),
            }),
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply user status update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::UserStatusChanged {
            user_id: 9103,
            status: UserStatus::Online { expires: 9988 }
        }
    )));

    let user = storage
        .get_user(9103)
        .await
        .expect("load user")
        .expect("user exists");
    assert_eq!(user.status, UserStatus::Online { expires: 9988 });
}

#[tokio::test]
async fn apply_typed_update_user_status_is_idempotent_for_repeated_status() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9106)])
        .await
        .expect("seed user");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateUserStatus(UpdateUserStatusCtor {
            user_id: 9106,
            status: Some(UkUserStatus {
                kind: Some(user_status::Kind::UserStatusOnline(UserStatusOnlineCtor {
                    expires: 12_345,
                })),
            }),
        })),
    };

    let first_events = apply_typed_update(&storage, &update)
        .await
        .expect("apply user status update");
    assert!(matches!(
        first_events.as_slice(),
        [SdkUpdate::UserStatusChanged {
            user_id: 9106,
            status: UserStatus::Online { expires: 12_345 }
        }]
    ));

    let first_user = storage
        .get_user(9106)
        .await
        .expect("load user after first update")
        .expect("user exists after first update");

    let repeated_events = apply_typed_update(&storage, &update)
        .await
        .expect("replay same user status update");
    assert!(
        repeated_events.is_empty(),
        "replayed identical user status must not emit duplicate UserStatusChanged"
    );

    let repeated_user = storage
        .get_user(9106)
        .await
        .expect("load user after replay")
        .expect("user exists after replay");
    assert_eq!(repeated_user.status, UserStatus::Online { expires: 12_345 });
    assert_eq!(repeated_user.updated_at, first_user.updated_at);
}

#[tokio::test]
async fn apply_typed_update_user_name_is_idempotent_for_repeated_profile() {
    let storage = open_storage();
    let mut user = sample_user(9107);
    user.first_name = "Alice".to_string();
    user.last_name = "Stone".to_string();
    user.username = Some("alice_stone".to_string());
    user.updated_at = 1_700_000_000;
    storage.upsert_users(&[user]).await.expect("seed user");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateUserName(UpdateUserNameCtor {
            user_id: 9107,
            first_name: "Alice".to_string(),
            last_name: "Stone".to_string(),
            usernames: vec![im_protocol::protocol::Username {
                kind: Some(im_protocol::protocol::username::Kind::Username(
                    im_protocol::protocol::UsernameCtor {
                        username: "alice_stone".to_string(),
                        editable: Some(true),
                        active: Some(true),
                    },
                )),
            }],
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply user name update");
    assert!(events.is_empty());

    let stored_user = storage
        .get_user(9107)
        .await
        .expect("load user after replay")
        .expect("user exists after replay");
    assert_eq!(stored_user.first_name, "Alice");
    assert_eq!(stored_user.last_name, "Stone");
    assert_eq!(stored_user.username.as_deref(), Some("alice_stone"));
    assert_eq!(stored_user.updated_at, 1_700_000_000);
}

#[tokio::test]
async fn apply_typed_update_user_phone_is_idempotent_for_repeated_phone() {
    let storage = open_storage();
    let mut user = sample_user(9108);
    user.phone = Some("18800001111".to_string());
    user.updated_at = 1_700_000_000;
    storage.upsert_users(&[user]).await.expect("seed user");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateUserPhone(UpdateUserPhoneCtor {
            user_id: 9108,
            phone: "18800001111".to_string(),
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply user phone update");
    assert!(events.is_empty());

    let stored_user = storage
        .get_user(9108)
        .await
        .expect("load user after replay")
        .expect("user exists after replay");
    assert_eq!(stored_user.phone.as_deref(), Some("18800001111"));
    assert_eq!(stored_user.updated_at, 1_700_000_000);
}

#[tokio::test]
async fn apply_typed_update_user_touches_existing_user_timestamp() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9104)])
        .await
        .expect("seed user");
    let before = storage
        .get_user(9104)
        .await
        .expect("load user before")
        .expect("user exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateUser(UpdateUserCtor {
            user_id: 9104,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply user touch update");
    assert!(events.is_empty());

    let after = storage
        .get_user(9104)
        .await
        .expect("load user after")
        .expect("user exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_user_emoji_status_touches_existing_user_timestamp() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9105)])
        .await
        .expect("seed user");
    let before = storage
        .get_user(9105)
        .await
        .expect("load user before")
        .expect("user exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateUserEmojiStatus(
            UpdateUserEmojiStatusCtor {
                user_id: 9105,
                emoji_status: None,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply user emoji status update");
    assert!(events.is_empty());

    let after = storage
        .get_user(9105)
        .await
        .expect("load user after")
        .expect("user exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_bot_stopped_touches_existing_user_timestamp() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9106)])
        .await
        .expect("seed user");
    let before = storage
        .get_user(9106)
        .await
        .expect("load user before")
        .expect("user exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotStopped(UpdateBotStoppedCtor {
            user_id: 9106,
            date: 1_700_000_001,
            stopped: true,
            qts: 1,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot stopped update");
    assert!(events.is_empty());

    let after = storage
        .get_user(9106)
        .await
        .expect("load user after")
        .expect("user exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_peer_settings_touches_existing_dialog_timestamp() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 9201))
        .await
        .expect("seed dialog");
    let before = storage
        .get_dialog(1, 9201)
        .await
        .expect("load dialog before")
        .expect("dialog exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePeerSettings(
            UpdatePeerSettingsCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 9201,
                        app_id: None,
                    })),
                }),
                settings: None,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply peer settings update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 1 && dialog.peer_id == 9201
    )));

    let after = storage
        .get_dialog(1, 9201)
        .await
        .expect("load dialog after")
        .expect("dialog exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_channel_view_forum_as_messages_touches_channel_dialog() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(3, 9202))
        .await
        .expect("seed channel dialog");
    let before = storage
        .get_dialog(3, 9202)
        .await
        .expect("load dialog before")
        .expect("dialog exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelViewForumAsMessages(
            UpdateChannelViewForumAsMessagesCtor {
                channel_id: 9202,
                enabled: true,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply channel view forum update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 3 && dialog.peer_id == 9202
    )));

    let after = storage
        .get_dialog(3, 9202)
        .await
        .expect("load dialog after")
        .expect("dialog exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_mono_forum_no_paid_exception_prefers_saved_peer_dialog() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 9303))
        .await
        .expect("seed saved peer dialog");
    storage
        .upsert_dialog(&sample_dialog(3, 9203))
        .await
        .expect("seed channel dialog");
    let saved_peer_before = storage
        .get_dialog(1, 9303)
        .await
        .expect("load saved peer dialog before")
        .expect("saved peer dialog exists")
        .updated_at;
    let channel_before = storage
        .get_dialog(3, 9203)
        .await
        .expect("load channel dialog before")
        .expect("channel dialog exists")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateMonoForumNoPaidException(
            UpdateMonoForumNoPaidExceptionCtor {
                exception: Some(true),
                channel_id: 9203,
                saved_peer_id: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 9303,
                        app_id: None,
                    })),
                }),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply mono forum no paid exception update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 1 && dialog.peer_id == 9303
    )));

    let saved_peer_after = storage
        .get_dialog(1, 9303)
        .await
        .expect("load saved peer dialog after")
        .expect("saved peer dialog exists")
        .updated_at;
    let channel_after = storage
        .get_dialog(3, 9203)
        .await
        .expect("load channel dialog after")
        .expect("channel dialog exists")
        .updated_at;
    assert!(saved_peer_after >= saved_peer_before);
    assert_eq!(channel_after, channel_before);
}

#[tokio::test]
async fn apply_typed_update_bot_business_connect_touches_connection_user_timestamp() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9204)])
        .await
        .expect("seed user");
    let before = storage
        .get_user(9204)
        .await
        .expect("load user before")
        .expect("user exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotBusinessConnect(
            UpdateBotBusinessConnectCtor {
                connection: Some(BotBusinessConnection {
                    kind: Some(bot_business_connection::Kind::BotBusinessConnection(
                        BotBusinessConnectionCtor {
                            disabled: None,
                            connection_id: "conn_1".to_string(),
                            user_id: 9204,
                            dc_id: 1,
                            date: 1_700_000_001,
                            rights: None,
                        },
                    )),
                }),
                qts: 1,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot business connect update");
    assert!(events.is_empty());

    let after = storage
        .get_user(9204)
        .await
        .expect("load user after")
        .expect("user exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_bot_commands_touch_bot_user_and_peer_dialog() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9205)])
        .await
        .expect("seed bot user");
    storage
        .upsert_dialog(&sample_dialog(2, 9206))
        .await
        .expect("seed peer dialog");
    let user_before = storage
        .get_user(9205)
        .await
        .expect("load user before")
        .expect("user exists before")
        .updated_at;
    let dialog_before = storage
        .get_dialog(2, 9206)
        .await
        .expect("load dialog before")
        .expect("dialog exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotCommands(UpdateBotCommandsCtor {
            peer: Some(Peer {
                kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                    chat_id: 9206,
                    app_id: None,
                })),
            }),
            bot_id: 9205,
            commands: Vec::new(),
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot commands update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 2 && dialog.peer_id == 9206
    )));

    let user_after = storage
        .get_user(9205)
        .await
        .expect("load user after")
        .expect("user exists after")
        .updated_at;
    let dialog_after = storage
        .get_dialog(2, 9206)
        .await
        .expect("load dialog after")
        .expect("dialog exists after")
        .updated_at;
    assert!(user_after >= user_before);
    assert!(dialog_after >= dialog_before);
}

#[tokio::test]
async fn apply_typed_update_bot_inline_query_touches_existing_user_timestamp() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9210)])
        .await
        .expect("seed user");
    let before = storage
        .get_user(9210)
        .await
        .expect("load user before")
        .expect("user exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotInlineQuery(
            UpdateBotInlineQueryCtor {
                query_id: 1,
                user_id: 9210,
                query: "hello".to_string(),
                geo: None,
                peer_type: None,
                offset: String::new(),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot inline query update");
    assert!(events.is_empty());

    let after = storage
        .get_user(9210)
        .await
        .expect("load user after")
        .expect("user exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_bot_inline_send_touches_existing_user_timestamp() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9220)])
        .await
        .expect("seed user");
    let before = storage
        .get_user(9220)
        .await
        .expect("load user before")
        .expect("user exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotInlineSend(
            UpdateBotInlineSendCtor {
                user_id: 9220,
                query: "inline".to_string(),
                geo: None,
                id: "inline-id".to_string(),
                msg_id: None,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot inline send update");
    assert!(events.is_empty());

    let after = storage
        .get_user(9220)
        .await
        .expect("load user after")
        .expect("user exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_inline_bot_callback_query_touches_existing_user_timestamp() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9221)])
        .await
        .expect("seed user");
    let before = storage
        .get_user(9221)
        .await
        .expect("load user before")
        .expect("user exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateInlineBotCallbackQuery(
            UpdateInlineBotCallbackQueryCtor {
                query_id: 9,
                user_id: 9221,
                msg_id: None,
                chat_instance: 100,
                data: None,
                game_short_name: None,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply inline bot callback query update");
    assert!(events.is_empty());

    let after = storage
        .get_user(9221)
        .await
        .expect("load user after")
        .expect("user exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_bot_shipping_query_touches_existing_user_timestamp() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9222)])
        .await
        .expect("seed user");
    let before = storage
        .get_user(9222)
        .await
        .expect("load user before")
        .expect("user exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotShippingQuery(
            UpdateBotShippingQueryCtor {
                query_id: 11,
                user_id: 9222,
                payload: vec![1, 2, 3],
                shipping_address: None,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot shipping query update");
    assert!(events.is_empty());

    let after = storage
        .get_user(9222)
        .await
        .expect("load user after")
        .expect("user exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_bot_precheckout_query_touches_existing_user_timestamp() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9223)])
        .await
        .expect("seed user");
    let before = storage
        .get_user(9223)
        .await
        .expect("load user before")
        .expect("user exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateBotPrecheckoutQuery(
            UpdateBotPrecheckoutQueryCtor {
                query_id: 12,
                user_id: 9223,
                payload: vec![7, 8, 9],
                info: None,
                shipping_option_id: None,
                currency: "USD".to_string(),
                total_amount: 1000,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply bot precheckout query update");
    assert!(events.is_empty());

    let after = storage
        .get_user(9223)
        .await
        .expect("load user after")
        .expect("user exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_group_call_touches_peer_dialog() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(3, 9224))
        .await
        .expect("seed channel dialog");
    let before = storage
        .get_dialog(3, 9224)
        .await
        .expect("load dialog before")
        .expect("dialog exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateGroupCall(UpdateGroupCallCtor {
            live_story: None,
            peer: Some(Peer {
                kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                    channel_id: 9224,
                    app_id: None,
                })),
            }),
            call: None,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply group call update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 3 && dialog.peer_id == 9224
    )));

    let after = storage
        .get_dialog(3, 9224)
        .await
        .expect("load dialog after")
        .expect("dialog exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_group_call_chain_blocks_touches_call_dialog() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(3, 9324))
        .await
        .expect("seed call dialog");
    let before = storage
        .get_dialog(3, 9324)
        .await
        .expect("load dialog before")
        .expect("dialog exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateGroupCallChainBlocks(
            UpdateGroupCallChainBlocksCtor {
                call: Some(InputGroupCall {
                    kind: Some(input_group_call::Kind::InputGroupCall(InputGroupCallCtor {
                        id: 9324,
                        access_hash: 11,
                    })),
                }),
                sub_chain_id: 7,
                blocks: vec![vec![1, 2, 3]],
                next_offset: 9,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply group call chain blocks update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 3 && dialog.peer_id == 9324
    )));

    let after = storage
        .get_dialog(3, 9324)
        .await
        .expect("load dialog after")
        .expect("dialog exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_group_call_chain_blocks_ignores_missing_call_hint() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(3, 9325))
        .await
        .expect("seed unrelated dialog");

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateGroupCallChainBlocks(
            UpdateGroupCallChainBlocksCtor {
                call: None,
                sub_chain_id: 3,
                blocks: Vec::new(),
                next_offset: 0,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply group call chain blocks without call");
    assert!(events.is_empty());
}

#[tokio::test]
async fn apply_typed_update_group_call_connection_touches_call_dialog_from_params() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(3, 9326))
        .await
        .expect("seed call dialog");
    let before = storage
        .get_dialog(3, 9326)
        .await
        .expect("load dialog before")
        .expect("dialog exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateGroupCallConnection(
            UpdateGroupCallConnectionCtor {
                presentation: Some(true),
                params: Some(DataJson {
                    kind: Some(data_json::Kind::DataJson(DataJsonCtor {
                        data: r#"{"transport":{"call_id":9326}}"#.to_string(),
                    })),
                }),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply group call connection update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 3 && dialog.peer_id == 9326
    )));

    let after = storage
        .get_dialog(3, 9326)
        .await
        .expect("load dialog after")
        .expect("dialog exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_group_call_connection_ignores_params_without_call_id() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(3, 9327))
        .await
        .expect("seed dialog");
    let before = storage
        .get_dialog(3, 9327)
        .await
        .expect("load dialog before")
        .expect("dialog exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateGroupCallConnection(
            UpdateGroupCallConnectionCtor {
                presentation: Some(false),
                params: Some(DataJson {
                    kind: Some(data_json::Kind::DataJson(DataJsonCtor {
                        data: r#"{"transport":{"endpoint":"wss://example.com"}}"#.to_string(),
                    })),
                }),
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply group call connection update without call_id");
    assert!(events.is_empty());

    let after = storage
        .get_dialog(3, 9327)
        .await
        .expect("load dialog after")
        .expect("dialog exists after")
        .updated_at;
    assert_eq!(after, before);
}

#[tokio::test]
async fn apply_typed_update_channel_web_page_touches_channel_dialog() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(3, 9211))
        .await
        .expect("seed channel dialog");
    let before = storage
        .get_dialog(3, 9211)
        .await
        .expect("load dialog before")
        .expect("dialog exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelWebPage(
            UpdateChannelWebPageCtor {
                channel_id: 9211,
                webpage: None,
                pts: 1,
                pts_count: 1,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply channel web page update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 3 && dialog.peer_id == 9211
    )));

    let after = storage
        .get_dialog(3, 9211)
        .await
        .expect("load dialog after")
        .expect("dialog exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_geo_live_viewed_touches_peer_dialog() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(2, 9212))
        .await
        .expect("seed chat dialog");
    let before = storage
        .get_dialog(2, 9212)
        .await
        .expect("load dialog before")
        .expect("dialog exists before")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateGeoLiveViewed(
            UpdateGeoLiveViewedCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                        chat_id: 9212,
                        app_id: None,
                    })),
                }),
                msg_id: 10,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply geo live viewed update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 2 && dialog.peer_id == 9212
    )));

    let after = storage
        .get_dialog(2, 9212)
        .await
        .expect("load dialog after")
        .expect("dialog exists after")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_peer_located_touches_each_located_dialog() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 9213))
        .await
        .expect("seed user dialog");
    storage
        .upsert_dialog(&sample_dialog(2, 9214))
        .await
        .expect("seed chat dialog");
    let user_before = storage
        .get_dialog(1, 9213)
        .await
        .expect("load user dialog before")
        .expect("user dialog exists")
        .updated_at;
    let chat_before = storage
        .get_dialog(2, 9214)
        .await
        .expect("load chat dialog before")
        .expect("chat dialog exists")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePeerLocated(UpdatePeerLocatedCtor {
            peers: vec![
                PeerLocated {
                    kind: Some(peer_located::Kind::PeerLocated(PeerLocatedCtor {
                        peer: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 9213,
                                app_id: None,
                            })),
                        }),
                        expires: 100,
                        distance: 1,
                    })),
                },
                PeerLocated {
                    kind: Some(peer_located::Kind::PeerLocated(PeerLocatedCtor {
                        peer: Some(Peer {
                            kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                                chat_id: 9214,
                                app_id: None,
                            })),
                        }),
                        expires: 101,
                        distance: 2,
                    })),
                },
            ],
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply peer located update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 1 && dialog.peer_id == 9213
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 2 && dialog.peer_id == 9214
    )));

    let user_after = storage
        .get_dialog(1, 9213)
        .await
        .expect("load user dialog after")
        .expect("user dialog exists")
        .updated_at;
    let chat_after = storage
        .get_dialog(2, 9214)
        .await
        .expect("load chat dialog after")
        .expect("chat dialog exists")
        .updated_at;
    assert!(user_after >= user_before);
    assert!(chat_after >= chat_before);
}

#[tokio::test]
async fn apply_typed_update_group_call_participants_touch_user_and_peer_dialogs() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9215)])
        .await
        .expect("seed user");
    storage
        .upsert_dialog(&sample_dialog(1, 9215))
        .await
        .expect("seed user dialog");
    storage
        .upsert_dialog(&sample_dialog(2, 9216))
        .await
        .expect("seed chat dialog");
    let user_before = storage
        .get_user(9215)
        .await
        .expect("load user before")
        .expect("user exists")
        .updated_at;
    let user_dialog_before = storage
        .get_dialog(1, 9215)
        .await
        .expect("load user dialog before")
        .expect("user dialog exists")
        .updated_at;
    let chat_dialog_before = storage
        .get_dialog(2, 9216)
        .await
        .expect("load chat dialog before")
        .expect("chat dialog exists")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateGroupCallParticipants(
            UpdateGroupCallParticipantsCtor {
                call: Some(InputGroupCall {
                    kind: Some(input_group_call::Kind::InputGroupCall(InputGroupCallCtor {
                        id: 9001,
                        access_hash: 1001,
                    })),
                }),
                participants: vec![
                    GroupCallParticipant {
                        kind: Some(group_call_participant::Kind::GroupCallParticipant(
                            GroupCallParticipantCtor {
                                muted: None,
                                left: None,
                                can_self_unmute: None,
                                just_joined: None,
                                versioned: None,
                                min: None,
                                muted_by_you: None,
                                volume_by_admin: None,
                                self_: None,
                                video_joined: None,
                                peer: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 9215,
                                        app_id: None,
                                    })),
                                }),
                                date: 1_700_000_001,
                                active_date: None,
                                source: 11,
                                volume: None,
                                about: None,
                                raise_hand_rating: None,
                                video: None,
                                presentation: None,
                                paid_stars_total: None,
                            },
                        )),
                    },
                    GroupCallParticipant {
                        kind: Some(group_call_participant::Kind::GroupCallParticipant(
                            GroupCallParticipantCtor {
                                muted: None,
                                left: None,
                                can_self_unmute: None,
                                just_joined: None,
                                versioned: None,
                                min: None,
                                muted_by_you: None,
                                volume_by_admin: None,
                                self_: None,
                                video_joined: None,
                                peer: Some(Peer {
                                    kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                                        chat_id: 9216,
                                        app_id: None,
                                    })),
                                }),
                                date: 1_700_000_002,
                                active_date: None,
                                source: 12,
                                volume: None,
                                about: None,
                                raise_hand_rating: None,
                                video: None,
                                presentation: None,
                                paid_stars_total: None,
                            },
                        )),
                    },
                ],
                version: 1,
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply group call participants update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 1 && dialog.peer_id == 9215
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 2 && dialog.peer_id == 9216
    )));

    let user_after = storage
        .get_user(9215)
        .await
        .expect("load user after")
        .expect("user exists")
        .updated_at;
    let user_dialog_after = storage
        .get_dialog(1, 9215)
        .await
        .expect("load user dialog after")
        .expect("user dialog exists")
        .updated_at;
    let chat_dialog_after = storage
        .get_dialog(2, 9216)
        .await
        .expect("load chat dialog after")
        .expect("chat dialog exists")
        .updated_at;
    assert!(user_after >= user_before);
    assert!(user_dialog_after >= user_dialog_before);
    assert!(chat_dialog_after >= chat_dialog_before);
}

#[tokio::test]
async fn apply_typed_update_phone_call_touches_call_users_timestamp() {
    let storage = open_storage();
    storage
        .upsert_users(&[sample_user(9217), sample_user(9218)])
        .await
        .expect("seed users");
    let admin_before = storage
        .get_user(9217)
        .await
        .expect("load admin before")
        .expect("admin exists")
        .updated_at;
    let participant_before = storage
        .get_user(9218)
        .await
        .expect("load participant before")
        .expect("participant exists")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePhoneCall(UpdatePhoneCallCtor {
            phone_call: Some(PhoneCall {
                kind: Some(phone_call::Kind::PhoneCallAccepted(PhoneCallAcceptedCtor {
                    video: None,
                    id: 1100,
                    access_hash: 2200,
                    date: 1_700_000_003,
                    admin_id: 9217,
                    participant_id: 9218,
                    g_b: Vec::new(),
                    protocol: None,
                })),
            }),
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply phone call update");
    assert!(events.is_empty());

    let admin_after = storage
        .get_user(9217)
        .await
        .expect("load admin after")
        .expect("admin exists")
        .updated_at;
    let participant_after = storage
        .get_user(9218)
        .await
        .expect("load participant after")
        .expect("participant exists")
        .updated_at;
    assert!(admin_after >= admin_before);
    assert!(participant_after >= participant_before);
}

#[tokio::test]
async fn apply_typed_update_phone_call_signaling_data_touches_matching_dialog() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 9226))
        .await
        .expect("seed dialog");

    let mut service_message = sample_user_message(9301, 9226);
    service_message.is_service = true;
    service_message.action_type = Some(1);
    service_message.action_data = Some(
        MessageAction {
            kind: Some(message_action::Kind::MessageActionPhoneCall(
                MessageActionPhoneCallCtor {
                    video: None,
                    call_id: 77_001,
                    reason: None,
                    duration: None,
                },
            )),
        }
        .encode_to_vec(),
    );
    storage
        .upsert_message(&service_message)
        .await
        .expect("seed call service message");

    let before = storage
        .get_dialog(1, 9226)
        .await
        .expect("load dialog before")
        .expect("dialog exists")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePhoneCallSignalingData(
            UpdatePhoneCallSignalingDataCtor {
                phone_call_id: 77_001,
                data: vec![1, 2, 3],
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply phone call signaling data update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 1 && dialog.peer_id == 9226
    )));

    let after = storage
        .get_dialog(1, 9226)
        .await
        .expect("load dialog after")
        .expect("dialog exists")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn apply_typed_update_phone_call_signaling_data_ignores_unknown_call_id() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 9227))
        .await
        .expect("seed dialog");

    let mut service_message = sample_user_message(9302, 9227);
    service_message.is_service = true;
    service_message.action_type = Some(1);
    service_message.action_data = Some(
        MessageAction {
            kind: Some(message_action::Kind::MessageActionPhoneCall(
                MessageActionPhoneCallCtor {
                    video: None,
                    call_id: 77_002,
                    reason: None,
                    duration: None,
                },
            )),
        }
        .encode_to_vec(),
    );
    storage
        .upsert_message(&service_message)
        .await
        .expect("seed unrelated call service message");

    let before = storage
        .get_dialog(1, 9227)
        .await
        .expect("load dialog before")
        .expect("dialog exists")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePhoneCallSignalingData(
            UpdatePhoneCallSignalingDataCtor {
                phone_call_id: 99_999,
                data: vec![9, 9],
            },
        )),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply non-matching phone call signaling update");
    assert!(events.is_empty());

    let after = storage
        .get_dialog(1, 9227)
        .await
        .expect("load dialog after")
        .expect("dialog exists")
        .updated_at;
    assert_eq!(after, before);
}

#[tokio::test]
async fn apply_typed_update_story_touches_peer_dialog() {
    let storage = open_storage();
    storage
        .upsert_dialog(&sample_dialog(1, 9219))
        .await
        .expect("seed user dialog");
    let before = storage
        .get_dialog(1, 9219)
        .await
        .expect("load dialog before")
        .expect("dialog exists")
        .updated_at;

    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateStory(UpdateStoryCtor {
            peer: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: 9219,
                    app_id: None,
                })),
            }),
            story: None,
        })),
    };

    let events = apply_typed_update(&storage, &update)
        .await
        .expect("apply story update");
    assert!(events.iter().any(|event| matches!(
        event,
        SdkUpdate::DialogUpdated { dialog }
        if dialog.peer_type == 1 && dialog.peer_id == 9219
    )));

    let after = storage
        .get_dialog(1, 9219)
        .await
        .expect("load dialog after")
        .expect("dialog exists")
        .updated_at;
    assert!(after >= before);
}

#[tokio::test]
async fn user_status_helper_maps_offline() {
    let status = UkUserStatus {
        kind: Some(user_status::Kind::UserStatusOffline(
            UserStatusOfflineCtor { was_online: 321 },
        )),
    };
    let local = super::user_status_from_proto(&status);
    assert_eq!(
        local,
        crate::updates::UserStatus::Offline { was_online: 321 }
    );
}

#[test]
fn helper_builds_channel_peer_type_for_delete_test() {
    let peer = Peer {
        kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
            channel_id: 9001,
            app_id: None,
        })),
    };
    let coords = super::extract_peer_coords(Some(&peer)).expect("coords");
    assert_eq!(coords, (3, 9001));
}
