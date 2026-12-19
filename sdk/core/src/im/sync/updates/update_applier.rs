//! Update 数据写入层 — protobuf → Local* 转换 + 数据库写入
//!
//! 对应需求文档 §2.2.8.1 applySingleUpdate / §2.2.8.2 applyTypedUpdate /
//! §2.2.8.3 applyRealtimeUpdate / §2.2.9 applyDifferenceData

use super::envelope_sync::{CanonicalAccountUpdate, EnvelopeDifferencePage, PlainDifferenceUpdate};
use super::storage::{
    commit_owned_batch_then, ensure_dialog_exists_for_peer, UpdatesStorage, UpdatesWriteBatch,
};
use super::types::*;
use crate::errors::SdkError;
use crate::update_state::UpdatesStateSnapshot;
use crate::wire2_config::EnvelopeSyncScope;
use im_protocol::protocol::{
    auth_sent_code, bot_business_connection, chat, chat_participants, data_json, dialog,
    dialog_peer, draft_message, encrypted_chat, encrypted_message, folder_peer, group_call_message,
    group_call_participant, input_group_call, input_peer, lang_pack_difference, message_action,
    message_media, message_reactions, messages_sticker_set, notify_peer, paid_reaction_privacy,
    peer, peer_located, peer_notify_settings, phone_call, poll, poll_results, privacy_key,
    quick_reply, reaction_count, star_gift_auction_state, star_gift_auction_user_state,
    stars_amount, sticker_set, stories_stealth_mode, text_with_entities, theme, uk_message,
    uk_update, uk_updates, updates_channel_difference, updates_difference, user, user_status,
    username, web_page, ApiMethodId, Chat, ChatParticipants, DataJson, DialogPeer, DraftMessage,
    EncryptedMessage, FolderPeer, MessageAction, MessageMedia, MessageReactions,
    MessageReactionsCtor, MessageServiceCtor, MessagesForwardMessagesRequest,
    MessagesSendMediaRequest, MessagesSendMessageRequest, NotifyPeer, Poll, PollResults,
    PollResultsCtor, QuickReply, Reaction, ReactionCount, ReactionCountCtor, UkMessage, UkUpdate,
    UkUpdates, UpdatesChannelDifference, UpdatesDifference, User, Username,
};
use prost::Message;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use tracing::{debug, warn};

mod typed_handlers;
use typed_handlers::*;

/// getDifference 批量应用结果。
#[derive(Debug, Clone, Default)]
pub struct DifferenceApplyReport {
    pub events: Vec<SdkUpdate>,
    pub closed_message_holes: usize,
}

/// getDifference 应用时的账号上下文。
#[derive(Debug, Clone, Copy, Default)]
pub struct DifferenceApplyContext {
    pub current_user_id: Option<i64>,
}

impl DifferenceApplyContext {
    fn normalize_private_message(self, mut message: LocalMessage) -> LocalMessage {
        let Some(current_user_id) = self.current_user_id.filter(|id| *id > 0) else {
            return message;
        };
        if message.peer_type == 1
            && message.peer_id == current_user_id
            && message.from_id > 0
            && message.from_id != current_user_id
        {
            message.peer_id = message.from_id;
            message.is_outgoing = false;
        }
        message
    }
}

/// 处理单条新消息写入（§2.2.8.1）
///
/// 去重 → INSERT messages → closeHoles → 更新 dialogs → 通知
pub async fn apply_single_update(
    storage: &dyn UpdatesStorage,
    message: &LocalMessage,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if message.peer_type <= 0 || message.peer_id <= 0 || message.message_id <= 0 {
        return Err(SdkError::invalid_input(
            "invalid message coordinates for apply_single_update",
        ));
    }

    let exists = storage
        .message_exists(message.peer_type, message.peer_id, message.message_id)
        .await?;
    if exists {
        debug!(
            peer_type = message.peer_type,
            peer_id = message.peer_id,
            message_id = message.message_id,
            "skip duplicated message in apply_single_update"
        );
        return Ok(Vec::new());
    }

    storage.upsert_message(message).await?;
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    let should_increment_unread = if message.is_outgoing {
        false
    } else {
        match storage
            .get_dialog(message.peer_type, message.peer_id)
            .await?
        {
            Some(dialog) => dialog.read_inbox_max < message.message_id,
            None => true,
        }
    };
    storage
        .close_holes_in_table(
            message.peer_type,
            message.peer_id,
            message.message_id,
            message.message_id,
        )
        .await?;
    storage
        .update_dialog_top_message(
            message.peer_type,
            message.peer_id,
            message.message_id,
            message.date,
        )
        .await?;
    if should_increment_unread {
        if let Some(dialog) = storage
            .get_dialog(message.peer_type, message.peer_id)
            .await?
        {
            storage
                .update_dialog_read_state(
                    message.peer_type,
                    message.peer_id,
                    None,
                    None,
                    Some(dialog.unread_count.saturating_add(1)),
                )
                .await?;
        }
    }

    let mut events = vec![SdkUpdate::NewMessage {
        message: message.clone(),
    }];
    if let Some(dialog) = storage
        .get_dialog(message.peer_type, message.peer_id)
        .await?
    {
        events.push(SdkUpdate::DialogUpdated { dialog });
    }
    Ok(events)
}

/// 处理有序列号的 Update 逐类型分发（§2.2.8.2）
///
/// 150+ UkUpdate 变体 → 对应数据库操作 → SdkUpdate 通知
pub async fn apply_typed_update(
    storage: &dyn UpdatesStorage,
    update: &UkUpdate,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateNewMessage(value)) => {
            apply_uk_message_as_new(storage, value.message.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateNewScheduledMessage(value)) => {
            apply_uk_message_as_new(storage, value.message.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateQuickReplyMessage(value)) => {
            apply_uk_message_as_new(storage, value.message.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateBotNewBusinessMessage(value)) => {
            apply_uk_message_as_new(storage, value.message.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateNewEncryptedMessage(value)) => {
            apply_encrypted_message_as_new(storage, value.message.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateGroupCallMessage(value)) => {
            apply_group_call_message_as_new(storage, value).await?
        }
        Some(uk_update::Kind::UpdateGroupCallEncryptedMessage(value)) => {
            apply_group_call_encrypted_message_as_new(storage, value).await?
        }
        Some(uk_update::Kind::UpdateMessageId(value)) => {
            apply_update_message_id(storage, value).await?
        }
        Some(uk_update::Kind::UpdateNewChannelMessage(value)) => {
            apply_uk_message_as_new(storage, value.message.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateChannelTooLong(value)) => {
            apply_channel_too_long_update(storage, value.channel_id, value.pts).await?
        }
        Some(uk_update::Kind::UpdateChannel(value)) => {
            apply_channel_update(storage, value.channel_id).await?
        }
        Some(uk_update::Kind::UpdateEditMessage(value)) => {
            apply_uk_message_as_edit(storage, value.message.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateBotEditBusinessMessage(value)) => {
            apply_uk_message_as_edit(storage, value.message.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateEditChannelMessage(value)) => {
            apply_uk_message_as_edit(storage, value.message.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateDeleteChannelMessages(value)) => {
            let message_ids: Vec<i64> = value.messages.iter().copied().map(i64::from).collect();
            apply_delete_messages_for_peer(storage, 3, value.channel_id, message_ids.as_slice())
                .await?
        }
        Some(uk_update::Kind::UpdateChannelAvailableMessages(value)) => {
            apply_update_channel_available_messages(storage, value).await?
        }
        Some(uk_update::Kind::UpdateChannelMessageViews(value)) => {
            apply_update_channel_message_views(storage, value).await?
        }
        Some(uk_update::Kind::UpdateChannelMessageForwards(value)) => {
            apply_update_channel_message_forwards(storage, value).await?
        }
        Some(uk_update::Kind::UpdateDeleteMessages(value)) => {
            let message_ids: Vec<i64> = value.messages.iter().copied().map(i64::from).collect();
            apply_delete_messages_by_lookup(storage, message_ids.as_slice()).await?
        }
        Some(uk_update::Kind::UpdateChat(value)) => {
            apply_chat_update(storage, value.chat_id).await?
        }
        Some(uk_update::Kind::UpdateChatParticipants(value)) => {
            apply_chat_participants_update(storage, value.participants.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateChatParticipantAdd(value)) => {
            apply_chat_participant_delta_update(storage, value.chat_id, 1, Some(value.version))
                .await?
        }
        Some(uk_update::Kind::UpdateChatParticipantDelete(value)) => {
            apply_chat_participant_delta_update(storage, value.chat_id, -1, Some(value.version))
                .await?
        }
        Some(uk_update::Kind::UpdateChatParticipantAdmin(value)) => {
            apply_chat_participant_delta_update(storage, value.chat_id, 0, Some(value.version))
                .await?
        }
        Some(uk_update::Kind::UpdateChatParticipant(value)) => {
            apply_update_chat_participant(storage, value).await?
        }
        Some(uk_update::Kind::UpdateChannelParticipant(value)) => {
            apply_update_channel_participant(storage, value).await?
        }
        Some(uk_update::Kind::UpdateChatDefaultBannedRights(value)) => {
            apply_chat_default_banned_rights_update(storage, value.peer.as_ref(), value.version)
                .await?
        }
        Some(uk_update::Kind::UpdateDeleteQuickReplyMessages(value)) => {
            let message_ids: Vec<i64> = value.messages.iter().copied().map(i64::from).collect();
            apply_delete_messages_by_lookup(storage, message_ids.as_slice()).await?
        }
        Some(uk_update::Kind::UpdateDeleteQuickReply(value)) => {
            apply_delete_quick_reply_update(storage, value.shortcut_id).await?
        }
        Some(uk_update::Kind::UpdateQuickReplies(value)) => {
            apply_quick_replies_snapshot_update(storage, value.quick_replies.as_slice()).await?
        }
        Some(uk_update::Kind::UpdateNewQuickReply(value)) => {
            apply_new_quick_reply_update(storage, value.quick_reply.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateDeleteGroupCallMessages(value)) => {
            apply_update_delete_group_call_messages(storage, value).await?
        }
        Some(uk_update::Kind::UpdateDeleteScheduledMessages(value)) => {
            apply_update_delete_scheduled_messages(storage, value).await?
        }
        Some(uk_update::Kind::UpdateBotDeleteBusinessMessage(value)) => {
            apply_update_bot_delete_business_message(storage, value).await?
        }
        Some(uk_update::Kind::UpdatePinnedMessages(value)) => {
            apply_update_pinned_messages(storage, value).await?
        }
        Some(uk_update::Kind::UpdatePinnedChannelMessages(value)) => {
            apply_update_pinned_channel_messages(storage, value).await?
        }
        Some(uk_update::Kind::UpdateFolderPeers(value)) => {
            apply_update_folder_peers(storage, value).await?
        }
        Some(uk_update::Kind::UpdateDialogPinned(value)) => {
            apply_update_dialog_pinned(storage, value).await?
        }
        Some(uk_update::Kind::UpdateDialogState(value)) => {
            apply_dialog_state_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateSavedDialogPinned(value)) => {
            apply_update_saved_dialog_pinned(storage, value).await?
        }
        Some(uk_update::Kind::UpdatePinnedSavedDialogs(value)) => {
            apply_pinned_saved_dialogs_update(storage, value.order.as_slice()).await?
        }
        Some(uk_update::Kind::UpdatePinnedDialogs(value)) => {
            apply_pinned_dialogs_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateDialogUnreadMark(value)) => {
            apply_update_dialog_unread_mark(storage, value).await?
        }
        Some(uk_update::Kind::UpdateDraftMessage(value)) => {
            apply_update_draft_message(storage, value).await?
        }
        Some(uk_update::Kind::UpdateMessageReactions(value)) => {
            apply_update_message_reactions(storage, value).await?
        }
        Some(uk_update::Kind::UpdateMessageExtendedMedia(value)) => {
            apply_update_message_extended_media(storage, value).await?
        }
        Some(uk_update::Kind::UpdateTranscribedAudio(value)) => {
            apply_update_transcribed_audio(storage, value).await?
        }
        Some(uk_update::Kind::UpdateMessagePoll(value)) => {
            apply_update_message_poll(storage, value).await?
        }
        Some(uk_update::Kind::UpdateMessagePollVote(value)) => {
            apply_update_message_poll_vote(storage, value).await?
        }
        Some(uk_update::Kind::UpdateWebPage(value)) => {
            apply_update_web_page(storage, value).await?
        }
        Some(uk_update::Kind::UpdateServiceNotification(value)) => {
            apply_service_notification_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateNewAuthorization(value)) => {
            apply_new_authorization_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdatePrivacy(value)) => apply_privacy_update(storage, value).await?,
        Some(uk_update::Kind::UpdateTheme(value)) => apply_theme_update(storage, value).await?,
        Some(uk_update::Kind::UpdateAutoSaveSettings(value)) => {
            apply_auto_save_settings_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateDialogFilter(value)) => {
            apply_dialog_filter_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateDialogFilterOrder(value)) => {
            apply_dialog_filter_order_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateDialogFilters(value)) => {
            apply_dialog_filters_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateStoriesStealthMode(value)) => {
            apply_stories_stealth_mode_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateStoryId(value)) => {
            apply_story_id_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateSentPhoneCode(value)) => {
            apply_sent_phone_code_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateAttachMenuBots(value)) => {
            apply_attach_menu_bots_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateSmsJob(value)) => apply_sms_job_update(storage, value).await?,
        Some(uk_update::Kind::UpdateWebViewResultSent(value)) => {
            apply_web_view_result_sent_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateFavedStickers(value)) => {
            apply_faved_stickers_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateReadFeaturedEmojiStickers(value)) => {
            apply_read_featured_emoji_stickers_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateReadFeaturedStickers(value)) => {
            apply_read_featured_stickers_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateRecentEmojiStatuses(value)) => {
            apply_recent_emoji_statuses_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateRecentReactions(value)) => {
            apply_recent_reactions_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateRecentStickers(value)) => {
            apply_recent_stickers_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateSavedGifs(value)) => {
            apply_saved_gifs_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateSavedReactionTags(value)) => {
            apply_saved_reaction_tags_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateSavedRingtones(value)) => {
            apply_saved_ringtones_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateStickerSets(value)) => {
            apply_sticker_sets_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateStickerSetsOrder(value)) => {
            apply_sticker_sets_order_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateMoveStickerSetToTop(value)) => {
            apply_move_sticker_set_to_top_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateBotWebhookJson(value)) => {
            apply_bot_webhook_json_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateBotWebhookJsonQuery(value)) => {
            apply_bot_webhook_json_query_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateConfig(value)) => apply_config_update(storage, value).await?,
        Some(uk_update::Kind::UpdateDcOptions(value)) => {
            apply_dc_options_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateLangPack(value)) => {
            apply_lang_pack_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateLangPackTooLong(value)) => {
            apply_lang_pack_too_long_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateLoginToken(value)) => {
            apply_login_token_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateNewStickerSet(value)) => {
            apply_new_sticker_set_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdatePaidReactionPrivacy(value)) => {
            apply_paid_reaction_privacy_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdatePtsChanged(value)) => {
            apply_pts_changed_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateStarGiftAuctionState(value)) => {
            apply_star_gift_auction_state_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateStarGiftAuctionUserState(value)) => {
            apply_star_gift_auction_user_state_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateStarsBalance(value)) => {
            apply_stars_balance_update(storage, value).await?
        }
        Some(uk_update::Kind::UpdateBotMessageReactions(value)) => {
            apply_update_bot_message_reactions(storage, value).await?
        }
        Some(uk_update::Kind::UpdateBotMessageReaction(value)) => {
            apply_update_bot_message_reaction(storage, value).await?
        }
        Some(uk_update::Kind::UpdateBotInlineQuery(value)) => {
            apply_user_touch_update(storage, value.user_id).await?
        }
        Some(uk_update::Kind::UpdateBotInlineSend(value)) => {
            apply_user_touch_update(storage, value.user_id).await?
        }
        Some(uk_update::Kind::UpdateInlineBotCallbackQuery(value)) => {
            apply_user_touch_update(storage, value.user_id).await?
        }
        Some(uk_update::Kind::UpdateBotShippingQuery(value)) => {
            apply_user_touch_update(storage, value.user_id).await?
        }
        Some(uk_update::Kind::UpdateBotPrecheckoutQuery(value)) => {
            apply_user_touch_update(storage, value.user_id).await?
        }
        Some(uk_update::Kind::UpdateGeoLiveViewed(value)) => {
            apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?
        }
        Some(uk_update::Kind::UpdatePeerLocated(value)) => {
            apply_peer_located_touch_update(storage, value.peers.as_slice()).await?
        }
        Some(uk_update::Kind::UpdateChannelWebPage(value)) => {
            apply_dialog_touch_update(storage, 3, value.channel_id).await?
        }
        Some(uk_update::Kind::UpdateGroupCall(value)) => {
            apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateGroupCallChainBlocks(value)) => {
            apply_update_group_call_chain_blocks(storage, value).await?
        }
        Some(uk_update::Kind::UpdateGroupCallConnection(value)) => {
            apply_group_call_connection_update(storage, value.params.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateGroupCallParticipants(value)) => {
            apply_group_call_participants_touch_update(storage, value.participants.as_slice())
                .await?
        }
        Some(uk_update::Kind::UpdatePhoneCall(value)) => {
            apply_phone_call_user_touch_update(storage, value.phone_call.as_ref()).await?
        }
        Some(uk_update::Kind::UpdatePhoneCallSignalingData(value)) => {
            apply_phone_call_signaling_data_update(storage, value.phone_call_id).await?
        }
        Some(uk_update::Kind::UpdateStory(value)) => {
            apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateContactsReset(_)) => {
            storage.clear_contacts().await?;
            Vec::new()
        }
        Some(uk_update::Kind::UpdatePeerBlocked(value)) => {
            apply_update_peer_blocked(storage, value).await?
        }
        Some(uk_update::Kind::UpdatePeerSettings(value)) => {
            apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?
        }
        Some(uk_update::Kind::UpdatePeerWallpaper(value)) => {
            apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?
        }
        Some(uk_update::Kind::UpdatePendingJoinRequests(value)) => {
            apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateChannelViewForumAsMessages(value)) => {
            apply_dialog_touch_update(storage, 3, value.channel_id).await?
        }
        Some(uk_update::Kind::UpdatePinnedForumTopic(value)) => {
            apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?
        }
        Some(uk_update::Kind::UpdatePinnedForumTopics(value)) => {
            apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateMonoForumNoPaidException(value)) => {
            apply_update_mono_forum_no_paid_exception(storage, value).await?
        }
        Some(uk_update::Kind::UpdateReadStories(value)) => {
            apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateSentStoryReaction(value)) => {
            apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateNewStoryReaction(value)) => {
            apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateStarsRevenueStatus(value)) => {
            apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateBotMenuButton(value)) => {
            apply_user_touch_update(storage, value.bot_id).await?
        }
        Some(uk_update::Kind::UpdateBotCommands(value)) => {
            let mut events = apply_user_touch_update(storage, value.bot_id).await?;
            events.extend(apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?);
            events
        }
        Some(uk_update::Kind::UpdateBotChatInviteRequester(value)) => {
            let mut events = apply_user_touch_update(storage, value.user_id).await?;
            events.extend(apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?);
            events
        }
        Some(uk_update::Kind::UpdateBotChatBoost(value)) => {
            apply_dialog_touch_from_peer(storage, value.peer.as_ref()).await?
        }
        Some(uk_update::Kind::UpdateBotBusinessConnect(value)) => {
            apply_update_bot_business_connect(storage, value).await?
        }
        Some(uk_update::Kind::UpdateBotPurchasedPaidMedia(value)) => {
            apply_user_touch_update(storage, value.user_id).await?
        }
        Some(uk_update::Kind::UpdateUserName(value)) => {
            apply_update_user_name(storage, value).await?
        }
        Some(uk_update::Kind::UpdateUser(value)) => {
            apply_user_touch_update(storage, value.user_id).await?
        }
        Some(uk_update::Kind::UpdateUserEmojiStatus(value)) => {
            apply_user_touch_update(storage, value.user_id).await?
        }
        Some(uk_update::Kind::UpdateBotStopped(value)) => {
            apply_user_touch_update(storage, value.user_id).await?
        }
        Some(uk_update::Kind::UpdateUserPhone(value)) => {
            apply_update_user_phone(storage, value).await?
        }
        Some(uk_update::Kind::UpdateUserStatus(value)) => {
            apply_update_user_status(storage, value).await?
        }
        Some(uk_update::Kind::UpdateNotifySettings(value)) => {
            apply_update_notify_settings(storage, value).await?
        }
        Some(uk_update::Kind::UpdatePeerHistoryTtl(value)) => {
            apply_update_peer_history_ttl(storage, value).await?
        }
        Some(uk_update::Kind::UpdateEncryptedChatTyping(value)) => {
            apply_dialog_touch_update(storage, 2, i64::from(value.chat_id)).await?
        }
        Some(uk_update::Kind::UpdateEncryption(value)) => {
            apply_update_encryption(storage, value).await?
        }
        Some(uk_update::Kind::UpdateEncryptedMessagesRead(read)) => {
            apply_update_encrypted_messages_read(storage, read).await?
        }
        Some(uk_update::Kind::UpdateReadMessagesContents(read)) => {
            let message_ids: Vec<i64> = read.messages.iter().copied().map(i64::from).collect();
            apply_read_messages_contents_by_lookup(storage, message_ids.as_slice()).await?
        }
        Some(uk_update::Kind::UpdateBotCallbackQuery(value)) => {
            apply_update_bot_callback_query(storage, value).await?
        }
        Some(uk_update::Kind::UpdateBusinessBotCallbackQuery(value)) => {
            apply_update_business_bot_callback_query(storage, value).await?
        }
        Some(uk_update::Kind::UpdateReadHistoryInbox(read)) => {
            apply_update_read_history_inbox(storage, read).await?
        }
        Some(uk_update::Kind::UpdateReadHistoryOutbox(read)) => {
            apply_update_read_history_outbox(storage, read).await?
        }
        Some(uk_update::Kind::UpdateReadChannelInbox(read)) => {
            apply_update_read_channel_inbox(storage, read).await?
        }
        Some(uk_update::Kind::UpdateReadChannelOutbox(read)) => {
            apply_update_read_channel_outbox(storage, read).await?
        }
        Some(uk_update::Kind::UpdateReadChannelDiscussionInbox(read)) => {
            apply_update_read_channel_discussion_inbox(storage, read).await?
        }
        Some(uk_update::Kind::UpdateReadChannelDiscussionOutbox(read)) => {
            apply_update_read_channel_discussion_outbox(storage, read).await?
        }
        Some(uk_update::Kind::UpdateReadMonoForumInbox(read)) => {
            apply_update_read_mono_forum_inbox(storage, read).await?
        }
        Some(uk_update::Kind::UpdateReadMonoForumOutbox(read)) => {
            apply_update_read_mono_forum_outbox(storage, read).await?
        }
        Some(uk_update::Kind::UpdateChannelReadMessagesContents(read)) => {
            apply_update_channel_read_messages_contents(storage, read).await?
        }
        Some(uk_update::Kind::UpdateUserTyping(_))
        | Some(uk_update::Kind::UpdateChatUserTyping(_))
        | Some(uk_update::Kind::UpdateChannelUserTyping(_)) => {
            apply_realtime_update(update).await?
        }
        _ => apply_realtime_update(update).await?,
    };

    Ok(events)
}

/// 处理 `UkUpdates` 中伴随下发的 users/chats 缓存数据。
///
/// `Updates/UpdatesCombined` 会携带用户与会话实体，本地应优先落库以保证后续
/// update 处理与 UI 查询命中最新缓存。
pub async fn apply_updates_peer_data(
    storage: &dyn UpdatesStorage,
    updates: &UkUpdates,
) -> std::result::Result<(), SdkError> {
    match updates.kind.as_ref() {
        Some(uk_updates::Kind::Updates(value)) => {
            apply_users_and_chats(storage, value.users.as_slice(), value.chats.as_slice()).await?;
        }
        Some(uk_updates::Kind::UpdatesCombined(value)) => {
            apply_users_and_chats(storage, value.users.as_slice(), value.chats.as_slice()).await?;
        }
        _ => {}
    }
    Ok(())
}

async fn apply_pinned_dialogs_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdatePinnedDialogsCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let folder_id = update.folder_id.unwrap_or(0);
    let mut desired_order: BTreeMap<(i32, i64), i32> = BTreeMap::new();
    let total = i32::try_from(update.order.len()).unwrap_or(i32::MAX);
    for (index, dialog_peer) in update.order.iter().enumerate() {
        let Some((peer_type, peer_id)) = extract_dialog_peer_coords(Some(dialog_peer)) else {
            continue;
        };
        let rank = total.saturating_sub(i32::try_from(index).unwrap_or(i32::MAX));
        desired_order
            .entry((peer_type, peer_id))
            .or_insert(rank.max(1));
    }

    let mut events = Vec::new();
    for (&(peer_type, peer_id), &pinned_order) in &desired_order {
        if let Some(dialog) =
            mutate_dialog_by_coords_if_changed(storage, peer_type, peer_id, |dialog| {
                if dialog.is_pinned
                    && dialog.pinned_order == pinned_order
                    && dialog.folder_id == folder_id
                {
                    return false;
                }
                dialog.is_pinned = true;
                dialog.pinned_order = pinned_order;
                dialog.folder_id = folder_id;
                dialog.updated_at = now_seconds();
                true
            })
            .await?
        {
            events.push(SdkUpdate::DialogUpdated { dialog });
        }
    }

    let mut offset = 0usize;
    let page_size = 200usize;
    loop {
        let dialogs = storage.get_dialogs(folder_id, page_size, offset).await?;
        if dialogs.is_empty() {
            break;
        }

        for dialog in &dialogs {
            if !dialog.is_pinned || desired_order.contains_key(&(dialog.peer_type, dialog.peer_id))
            {
                continue;
            }
            if let Some(updated_dialog) = mutate_dialog_by_coords_if_changed(
                storage,
                dialog.peer_type,
                dialog.peer_id,
                |dialog| {
                    if !dialog.is_pinned && dialog.pinned_order == 0 {
                        return false;
                    }
                    dialog.is_pinned = false;
                    dialog.pinned_order = 0;
                    dialog.updated_at = now_seconds();
                    true
                },
            )
            .await?
            {
                events.push(SdkUpdate::DialogUpdated {
                    dialog: updated_dialog,
                });
            }
        }

        offset += dialogs.len();
        if dialogs.len() < page_size {
            break;
        }
    }

    Ok(events)
}

async fn apply_pinned_saved_dialogs_update(
    storage: &dyn UpdatesStorage,
    order: &[DialogPeer],
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let mut desired_order: BTreeMap<(i32, i64), i32> = BTreeMap::new();
    let total = i32::try_from(order.len()).unwrap_or(i32::MAX);
    for (index, dialog_peer) in order.iter().enumerate() {
        let Some((peer_type, peer_id)) = extract_dialog_peer_coords(Some(dialog_peer)) else {
            continue;
        };
        let rank = total.saturating_sub(i32::try_from(index).unwrap_or(i32::MAX));
        desired_order
            .entry((peer_type, peer_id))
            .or_insert(rank.max(1));
    }

    let mut events = Vec::new();
    for (&(peer_type, peer_id), &pinned_order) in &desired_order {
        if let Some(dialog) =
            mutate_dialog_by_coords_if_changed(storage, peer_type, peer_id, |dialog| {
                if dialog.is_pinned && dialog.pinned_order == pinned_order {
                    return false;
                }
                dialog.is_pinned = true;
                dialog.pinned_order = pinned_order;
                dialog.updated_at = now_seconds();
                true
            })
            .await?
        {
            events.push(SdkUpdate::DialogUpdated { dialog });
        }
    }

    Ok(events)
}

async fn apply_delete_messages_by_lookup(
    storage: &dyn UpdatesStorage,
    message_ids: &[i64],
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if message_ids.is_empty() {
        return Ok(Vec::new());
    }

    let coords = storage.lookup_message_coords_by_ids(message_ids).await?;
    if coords.is_empty() {
        warn!(
            count = message_ids.len(),
            "UpdateDeleteMessages lookup found no local message coordinates"
        );
        return Ok(Vec::new());
    }

    let mut grouped: BTreeMap<(i32, i64), Vec<i64>> = BTreeMap::new();
    for (peer_type, peer_id, message_id) in coords {
        grouped
            .entry((peer_type, peer_id))
            .or_default()
            .push(message_id);
    }

    let mut events = Vec::new();
    for ((peer_type, peer_id), mut ids) in grouped {
        ids.sort_unstable();
        ids.dedup();
        storage
            .delete_messages(peer_type, peer_id, ids.as_slice())
            .await?;
        events.push(SdkUpdate::MessagesDeleted {
            peer_type,
            peer_id,
            message_ids: ids,
        });
        if let Some(dialog) = storage.get_dialog(peer_type, peer_id).await? {
            events.push(SdkUpdate::DialogUpdated { dialog });
        }
    }

    Ok(events)
}

async fn apply_delete_messages_for_peer(
    storage: &dyn UpdatesStorage,
    peer_type: i32,
    peer_id: i64,
    message_ids: &[i64],
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if message_ids.is_empty() {
        return Ok(Vec::new());
    }

    let coords = storage.lookup_message_coords_by_ids(message_ids).await?;
    let mut existing_ids: Vec<i64> = coords
        .into_iter()
        .filter_map(|(found_peer_type, found_peer_id, message_id)| {
            (found_peer_type == peer_type && found_peer_id == peer_id && message_id > 0)
                .then_some(message_id)
        })
        .collect();

    if existing_ids.is_empty() {
        return Ok(Vec::new());
    }

    existing_ids.sort_unstable();
    existing_ids.dedup();
    storage
        .delete_messages(peer_type, peer_id, existing_ids.as_slice())
        .await?;

    let mut events = vec![SdkUpdate::MessagesDeleted {
        peer_type,
        peer_id,
        message_ids: existing_ids,
    }];
    if let Some(dialog) = storage.get_dialog(peer_type, peer_id).await? {
        events.push(SdkUpdate::DialogUpdated { dialog });
    }

    Ok(events)
}

async fn apply_delete_quick_reply_update(
    storage: &dyn UpdatesStorage,
    shortcut_id: i32,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if shortcut_id <= 0 {
        return Ok(Vec::new());
    }

    let grouped =
        collect_quick_reply_messages_for_deletion(storage, |candidate| candidate == shortcut_id)
            .await?;
    delete_grouped_messages(storage, grouped).await
}

async fn apply_quick_replies_snapshot_update(
    storage: &dyn UpdatesStorage,
    quick_replies: &[QuickReply],
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let shortcut_counts: BTreeMap<i32, i32> = quick_replies
        .iter()
        .filter_map(extract_quick_reply_summary)
        .collect();

    if shortcut_counts.is_empty() {
        let grouped = collect_quick_reply_messages_for_deletion(storage, |_| true).await?;
        return delete_grouped_messages(storage, grouped).await;
    }

    let grouped = collect_quick_reply_messages_for_deletion(storage, |candidate| {
        match shortcut_counts.get(&candidate) {
            Some(count) => *count <= 0,
            None => true,
        }
    })
    .await?;
    delete_grouped_messages(storage, grouped).await
}

async fn apply_new_quick_reply_update(
    storage: &dyn UpdatesStorage,
    quick_reply: Option<&QuickReply>,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let Some((shortcut_id, count)) = quick_reply.and_then(extract_quick_reply_summary) else {
        return Ok(Vec::new());
    };
    if count > 0 {
        return Ok(Vec::new());
    }

    let grouped =
        collect_quick_reply_messages_for_deletion(storage, |candidate| candidate == shortcut_id)
            .await?;
    delete_grouped_messages(storage, grouped).await
}

async fn collect_quick_reply_messages_for_deletion<F>(
    storage: &dyn UpdatesStorage,
    should_delete: F,
) -> std::result::Result<BTreeMap<(i32, i64), Vec<i64>>, SdkError>
where
    F: Fn(i32) -> bool,
{
    let dialog_coords = collect_dialog_coords_for_scan(storage).await?;
    if dialog_coords.is_empty() {
        return Ok(BTreeMap::new());
    }

    let mut grouped: BTreeMap<(i32, i64), Vec<i64>> = BTreeMap::new();
    for (peer_type, peer_id) in dialog_coords {
        let page_size = 200usize;
        let mut cursor = 0_i64;

        loop {
            let messages = storage
                .get_messages_forward(peer_type, peer_id, cursor, page_size)
                .await?;
            if messages.is_empty() {
                break;
            }

            for message in &messages {
                let Some(shortcut_id) = extract_quick_reply_shortcut_id(message) else {
                    continue;
                };
                if !should_delete(shortcut_id) {
                    continue;
                }
                grouped
                    .entry((peer_type, peer_id))
                    .or_default()
                    .push(message.message_id);
            }

            cursor = messages
                .last()
                .map(|message| message.message_id)
                .unwrap_or(cursor);
            if messages.len() < page_size {
                break;
            }
        }
    }

    for ids in grouped.values_mut() {
        ids.sort_unstable();
        ids.dedup();
    }

    Ok(grouped)
}

async fn delete_grouped_messages(
    storage: &dyn UpdatesStorage,
    grouped: BTreeMap<(i32, i64), Vec<i64>>,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if grouped.is_empty() {
        return Ok(Vec::new());
    }

    let mut events = Vec::new();
    for ((peer_type, peer_id), message_ids) in grouped {
        if message_ids.is_empty() {
            continue;
        }
        storage
            .delete_messages(peer_type, peer_id, message_ids.as_slice())
            .await?;
        events.push(SdkUpdate::MessagesDeleted {
            peer_type,
            peer_id,
            message_ids,
        });
    }
    Ok(events)
}

fn extract_quick_reply_summary(quick_reply_value: &QuickReply) -> Option<(i32, i32)> {
    let quick_reply::Kind::QuickReply(quick_reply) = quick_reply_value.kind.as_ref()?;
    if quick_reply.shortcut_id <= 0 {
        return None;
    }
    Some((quick_reply.shortcut_id, quick_reply.count))
}

fn extract_quick_reply_shortcut_id(message_value: &LocalMessage) -> Option<i32> {
    let raw_data = message_value.raw_data.as_ref()?;
    let message_value = im_protocol::protocol::MessageCtor::decode(raw_data.as_slice()).ok()?;
    message_value.quick_reply_shortcut_id.filter(|id| *id > 0)
}

async fn apply_chat_update(
    storage: &dyn UpdatesStorage,
    chat_id: i64,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if chat_id <= 0 {
        return Ok(Vec::new());
    }
    let Some(mut chat) = storage.get_chat(chat_id).await? else {
        return Ok(Vec::new());
    };
    chat.updated_at = now_seconds();
    storage.upsert_chats(std::slice::from_ref(&chat)).await?;
    Ok(vec![SdkUpdate::ChatUpdated { chat }])
}

async fn apply_channel_update(
    storage: &dyn UpdatesStorage,
    channel_id: i64,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if channel_id <= 0 {
        return Ok(Vec::new());
    }
    let Some(mut channel) = storage.get_channel(channel_id).await? else {
        return Ok(Vec::new());
    };
    channel.updated_at = now_seconds();
    storage
        .upsert_channels(std::slice::from_ref(&channel))
        .await?;
    Ok(Vec::new())
}

async fn apply_channel_too_long_update(
    storage: &dyn UpdatesStorage,
    channel_id: i64,
    pts: Option<i32>,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if channel_id <= 0 {
        return Ok(Vec::new());
    }
    storage.cleanup_channel_for_too_long(channel_id).await?;
    if let Some(pts) = pts {
        storage.save_channel_pts(channel_id, pts).await?;
    }
    Ok(Vec::new())
}

async fn apply_chat_default_banned_rights_update(
    storage: &dyn UpdatesStorage,
    peer: Option<&im_protocol::protocol::Peer>,
    version: i32,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let Some((peer_type, peer_id)) = extract_peer_coords(peer) else {
        return Ok(Vec::new());
    };
    match peer_type {
        2 => {
            let Some(mut chat) = storage.get_chat(peer_id).await? else {
                return Ok(Vec::new());
            };
            let mut changed = false;
            if chat.default_banned_rights != 1 {
                chat.default_banned_rights = 1;
                changed = true;
            }
            if chat.version != version {
                chat.version = version;
                changed = true;
            }
            if !changed {
                return Ok(Vec::new());
            }
            chat.updated_at = now_seconds();
            storage.upsert_chats(std::slice::from_ref(&chat)).await?;
            Ok(vec![SdkUpdate::ChatUpdated { chat }])
        }
        3 => {
            let Some(mut channel) = storage.get_channel(peer_id).await? else {
                return Ok(Vec::new());
            };
            if channel.default_banned_rights == 1 {
                return Ok(Vec::new());
            }
            channel.default_banned_rights = 1;
            channel.updated_at = now_seconds();
            storage
                .upsert_channels(std::slice::from_ref(&channel))
                .await?;
            Ok(Vec::new())
        }
        _ => Ok(Vec::new()),
    }
}

async fn apply_chat_participants_update(
    storage: &dyn UpdatesStorage,
    participants: Option<&ChatParticipants>,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let Some((chat_id, participants_count, version)) =
        extract_chat_participants_snapshot(participants)
    else {
        return Ok(Vec::new());
    };

    let Some(mut chat) = storage.get_chat(chat_id).await? else {
        return Ok(Vec::new());
    };

    let mut changed = false;
    if chat.participants_count != participants_count {
        chat.participants_count = participants_count;
        changed = true;
    }
    if let Some(version_value) = version {
        if chat.version != version_value {
            chat.version = version_value;
            changed = true;
        }
    }
    if !changed {
        return Ok(Vec::new());
    }

    chat.updated_at = now_seconds();
    storage.upsert_chats(std::slice::from_ref(&chat)).await?;
    Ok(vec![SdkUpdate::ChatUpdated { chat }])
}

async fn apply_chat_participant_delta_update(
    storage: &dyn UpdatesStorage,
    chat_id: i64,
    participant_delta: i32,
    version: Option<i32>,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if chat_id <= 0 {
        return Ok(Vec::new());
    }
    let Some(mut chat) = storage.get_chat(chat_id).await? else {
        return Ok(Vec::new());
    };

    let mut changed = false;
    if participant_delta != 0 {
        let next_count = chat
            .participants_count
            .saturating_add(participant_delta)
            .max(0);
        if chat.participants_count != next_count {
            chat.participants_count = next_count;
            changed = true;
        }
    }
    if let Some(version_value) = version {
        if chat.version != version_value {
            chat.version = version_value;
            changed = true;
        }
    }
    if !changed {
        return Ok(Vec::new());
    }

    chat.updated_at = now_seconds();
    storage.upsert_chats(std::slice::from_ref(&chat)).await?;
    Ok(vec![SdkUpdate::ChatUpdated { chat }])
}

async fn apply_channel_participant_delta_update(
    storage: &dyn UpdatesStorage,
    channel_id: i64,
    participant_delta: i32,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if channel_id <= 0 || participant_delta == 0 {
        return Ok(Vec::new());
    }
    let Some(mut channel) = storage.get_channel(channel_id).await? else {
        return Ok(Vec::new());
    };

    let next_count = channel
        .participants_count
        .unwrap_or_default()
        .saturating_add(participant_delta)
        .max(0);
    if channel.participants_count == Some(next_count) {
        return Ok(Vec::new());
    }

    channel.participants_count = Some(next_count);
    channel.updated_at = now_seconds();
    storage
        .upsert_channels(std::slice::from_ref(&channel))
        .await?;
    Ok(Vec::new())
}

fn extract_chat_participants_snapshot(
    participants: Option<&ChatParticipants>,
) -> Option<(i64, i32, Option<i32>)> {
    let participants = participants?;
    match participants.kind.as_ref()? {
        chat_participants::Kind::ChatParticipants(value) => Some((
            value.chat_id,
            i32::try_from(value.participants.len()).unwrap_or(i32::MAX),
            Some(value.version),
        )),
        chat_participants::Kind::ChatParticipantsForbidden(value) => Some((
            value.chat_id,
            if value.self_participant.is_some() {
                1
            } else {
                0
            },
            None,
        )),
    }
}

async fn collect_channel_message_ids_before(
    storage: &dyn UpdatesStorage,
    channel_id: i64,
    available_min_id: i64,
) -> std::result::Result<Vec<i64>, SdkError> {
    if available_min_id <= 0 {
        return Ok(Vec::new());
    }

    let page_size = 200usize;
    let mut cursor = 0_i64;
    let mut message_ids = Vec::new();

    loop {
        let messages = storage
            .get_messages_forward(3, channel_id, cursor, page_size)
            .await?;
        if messages.is_empty() {
            break;
        }

        let mut reached_cutoff = false;
        for message in &messages {
            if message.message_id < available_min_id {
                message_ids.push(message.message_id);
            } else {
                reached_cutoff = true;
                break;
            }
        }
        if reached_cutoff {
            break;
        }

        cursor = messages
            .last()
            .map(|message| message.message_id)
            .unwrap_or(cursor);
        if messages.len() < page_size {
            break;
        }
    }

    Ok(message_ids)
}

async fn collect_peer_max_message_id_before_date(
    storage: &dyn UpdatesStorage,
    peer_type: i32,
    peer_id: i64,
    max_date: i64,
) -> std::result::Result<Option<i64>, SdkError> {
    let page_size = 200usize;
    let mut cursor = 0_i64;
    let mut max_message_id = None;

    loop {
        let messages = storage
            .get_messages_forward(peer_type, peer_id, cursor, page_size)
            .await?;
        if messages.is_empty() {
            break;
        }

        for message in &messages {
            if message.date <= max_date {
                max_message_id = Some(
                    max_message_id
                        .map(|value: i64| value.max(message.message_id))
                        .unwrap_or(message.message_id),
                );
            }
        }

        cursor = messages
            .last()
            .map(|message| message.message_id)
            .unwrap_or(cursor);
        if messages.len() < page_size {
            break;
        }
    }

    Ok(max_message_id)
}

fn rewrite_message_extended_media(
    message: &mut LocalMessage,
    extended_media: &[im_protocol::protocol::MessageExtendedMedia],
) -> bool {
    let Some(media_data) = message.media_data.as_ref() else {
        return false;
    };
    let Ok(mut media) = MessageMedia::decode(media_data.as_slice()) else {
        return false;
    };

    let changed = match media.kind.as_mut() {
        Some(message_media::Kind::MessageMediaPaidMedia(value)) => {
            if value.extended_media == extended_media {
                false
            } else {
                value.extended_media = extended_media.to_vec();
                true
            }
        }
        Some(message_media::Kind::MessageMediaInvoice(value)) => {
            let next = extended_media.first().cloned().map(Box::new);
            if value.extended_media == next {
                false
            } else {
                value.extended_media = next;
                true
            }
        }
        _ => false,
    };

    if !changed {
        return false;
    }

    message.media_data = Some(media.encode_to_vec());
    true
}

async fn apply_message_poll_update(
    storage: &dyn UpdatesStorage,
    poll_id: i64,
    poll: Option<&Poll>,
    results: &PollResults,
) -> std::result::Result<Vec<LocalMessage>, SdkError> {
    if poll_id <= 0 {
        return Ok(Vec::new());
    }

    let dialog_coords = collect_dialog_coords_for_scan(storage).await?;
    if dialog_coords.is_empty() {
        return Ok(Vec::new());
    }

    let mut updated_messages = Vec::new();
    for (peer_type, peer_id) in dialog_coords {
        let page_size = 200usize;
        let mut cursor = 0_i64;

        loop {
            let messages = storage
                .get_messages_forward(peer_type, peer_id, cursor, page_size)
                .await?;
            if messages.is_empty() {
                break;
            }

            for mut message in messages.iter().cloned() {
                if !rewrite_message_poll_media(&mut message, poll_id, poll, results) {
                    continue;
                }
                storage.upsert_message(&message).await?;
                updated_messages.push(message);
            }

            cursor = messages
                .last()
                .map(|message| message.message_id)
                .unwrap_or(cursor);
            if messages.len() < page_size {
                break;
            }
        }
    }

    Ok(updated_messages)
}

async fn apply_message_poll_vote_update(
    storage: &dyn UpdatesStorage,
    poll_id: i64,
    voter_peer: &im_protocol::protocol::Peer,
    voted: bool,
) -> std::result::Result<Vec<LocalMessage>, SdkError> {
    if poll_id <= 0 {
        return Ok(Vec::new());
    }

    let dialog_coords = collect_dialog_coords_for_scan(storage).await?;
    if dialog_coords.is_empty() {
        return Ok(Vec::new());
    }

    let mut updated_messages = Vec::new();
    for (peer_type, peer_id) in dialog_coords {
        let page_size = 200usize;
        let mut cursor = 0_i64;

        loop {
            let messages = storage
                .get_messages_forward(peer_type, peer_id, cursor, page_size)
                .await?;
            if messages.is_empty() {
                break;
            }

            for mut message in messages.iter().cloned() {
                if !rewrite_message_poll_vote_media(&mut message, poll_id, voter_peer, voted) {
                    continue;
                }
                storage.upsert_message(&message).await?;
                updated_messages.push(message);
            }

            cursor = messages
                .last()
                .map(|message| message.message_id)
                .unwrap_or(cursor);
            if messages.len() < page_size {
                break;
            }
        }
    }

    Ok(updated_messages)
}

async fn apply_web_page_update(
    storage: &dyn UpdatesStorage,
    web_page: Option<&im_protocol::protocol::WebPage>,
) -> std::result::Result<Vec<LocalMessage>, SdkError> {
    let Some(web_page) = web_page else {
        return Ok(Vec::new());
    };
    let Some(target_web_page_id) = extract_web_page_id(web_page) else {
        return Ok(Vec::new());
    };
    if target_web_page_id <= 0 {
        return Ok(Vec::new());
    }

    let dialog_coords = collect_dialog_coords_for_scan(storage).await?;
    if dialog_coords.is_empty() {
        return Ok(Vec::new());
    }

    let mut updated_messages = Vec::new();
    for (peer_type, peer_id) in dialog_coords {
        let page_size = 200usize;
        let mut cursor = 0_i64;

        loop {
            let messages = storage
                .get_messages_forward(peer_type, peer_id, cursor, page_size)
                .await?;
            if messages.is_empty() {
                break;
            }

            for mut message in messages.iter().cloned() {
                if !rewrite_message_web_page_media(&mut message, target_web_page_id, web_page) {
                    continue;
                }
                storage.upsert_message(&message).await?;
                updated_messages.push(message);
            }

            cursor = messages
                .last()
                .map(|message| message.message_id)
                .unwrap_or(cursor);
            if messages.len() < page_size {
                break;
            }
        }
    }

    Ok(updated_messages)
}

async fn apply_service_notification_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateServiceNotificationCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_service_notification(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_new_authorization_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateNewAuthorizationCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_new_authorization(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_privacy_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdatePrivacyCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_privacy_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_theme_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateThemeCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_theme_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_auto_save_settings_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateAutoSaveSettingsCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_auto_save_settings_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_dialog_filter_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateDialogFilterCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_dialog_filter_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_dialog_filter_order_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateDialogFilterOrderCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_dialog_filter_order_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_dialog_filters_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateDialogFiltersCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_dialog_filters_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_stories_stealth_mode_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateStoriesStealthModeCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_stories_stealth_mode_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_story_id_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateStoryIdCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_story_id_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_sent_phone_code_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateSentPhoneCodeCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_sent_phone_code_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_attach_menu_bots_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateAttachMenuBotsCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_attach_menu_bots_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_sms_job_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateSmsJobCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_sms_job_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_web_view_result_sent_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateWebViewResultSentCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_web_view_result_sent_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_faved_stickers_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateFavedStickersCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_faved_stickers_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_read_featured_emoji_stickers_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateReadFeaturedEmojiStickersCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_read_featured_emoji_stickers_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_read_featured_stickers_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateReadFeaturedStickersCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_read_featured_stickers_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_recent_emoji_statuses_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateRecentEmojiStatusesCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_recent_emoji_statuses_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_recent_reactions_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateRecentReactionsCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_recent_reactions_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_recent_stickers_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateRecentStickersCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_recent_stickers_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_saved_gifs_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateSavedGifsCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_saved_gifs_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_saved_reaction_tags_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateSavedReactionTagsCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_saved_reaction_tags_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_saved_ringtones_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateSavedRingtonesCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_saved_ringtones_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_sticker_sets_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateStickerSetsCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_sticker_sets_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_sticker_sets_order_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateStickerSetsOrderCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_sticker_sets_order_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_move_sticker_set_to_top_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateMoveStickerSetToTopCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_move_sticker_set_to_top_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_bot_webhook_json_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateBotWebhookJsonCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_bot_webhook_json_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_bot_webhook_json_query_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateBotWebhookJsonQueryCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_bot_webhook_json_query_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_config_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateConfigCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_config_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_dc_options_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateDcOptionsCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_dc_options_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_lang_pack_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateLangPackCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_lang_pack_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_lang_pack_too_long_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateLangPackTooLongCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_lang_pack_too_long_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_login_token_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateLoginTokenCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_login_token_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_new_sticker_set_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateNewStickerSetCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_new_sticker_set_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_paid_reaction_privacy_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdatePaidReactionPrivacyCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_paid_reaction_privacy_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_pts_changed_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdatePtsChangedCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_pts_changed_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_star_gift_auction_state_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateStarGiftAuctionStateCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_star_gift_auction_state_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_star_gift_auction_user_state_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateStarGiftAuctionUserStateCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_star_gift_auction_user_state_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn apply_stars_balance_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateStarsBalanceCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let message = local_message_from_stars_balance_update(update);
    ensure_dialog_exists_for_peer(storage, message.peer_type, message.peer_id, message.date)
        .await?;
    apply_single_update(storage, &message).await
}

async fn collect_dialog_coords_for_scan(
    storage: &dyn UpdatesStorage,
) -> std::result::Result<Vec<(i32, i64)>, SdkError> {
    let mut coords = BTreeSet::new();
    // Dialog folder_id is open-ended int32. We scan a bounded range that
    // covers default folders and common custom folders to avoid missing updates
    // (e.g. poll/quick-reply rewrites) for non-default folders.
    const MAX_FOLDER_ID_TO_SCAN: i32 = 32;
    for folder_id in 0_i32..=MAX_FOLDER_ID_TO_SCAN {
        let mut offset = 0usize;
        let page_size = 200usize;
        loop {
            let dialogs = storage.get_dialogs(folder_id, page_size, offset).await?;
            if dialogs.is_empty() {
                break;
            }
            for dialog in &dialogs {
                coords.insert((dialog.peer_type, dialog.peer_id));
            }
            offset += dialogs.len();
            if dialogs.len() < page_size {
                break;
            }
        }
    }
    Ok(coords.into_iter().collect())
}

fn rewrite_message_poll_media(
    message: &mut LocalMessage,
    target_poll_id: i64,
    poll: Option<&Poll>,
    results: &PollResults,
) -> bool {
    let Some(media_data) = message.media_data.as_ref() else {
        return false;
    };
    let Ok(mut media) = MessageMedia::decode(media_data.as_slice()) else {
        return false;
    };
    let Some(message_media::Kind::MessageMediaPoll(value)) = media.kind.as_mut() else {
        return false;
    };
    let Some(existing_poll_id) = value.poll.as_ref().and_then(extract_poll_id) else {
        return false;
    };
    if existing_poll_id != target_poll_id {
        return false;
    }

    let mut changed = false;
    if let Some(poll) = poll {
        if value.poll.as_ref() != Some(poll) {
            value.poll = Some(poll.clone());
            changed = true;
        }
    }
    if value.results.as_ref() != Some(results) {
        value.results = Some(results.clone());
        changed = true;
    }
    if !changed {
        return false;
    }

    message.media_data = Some(media.encode_to_vec());
    true
}

fn rewrite_message_poll_vote_media(
    message: &mut LocalMessage,
    target_poll_id: i64,
    voter_peer: &im_protocol::protocol::Peer,
    voted: bool,
) -> bool {
    let Some(media_data) = message.media_data.as_ref() else {
        return false;
    };
    let Ok(mut media) = MessageMedia::decode(media_data.as_slice()) else {
        return false;
    };
    let Some(message_media::Kind::MessageMediaPoll(value)) = media.kind.as_mut() else {
        return false;
    };
    let Some(existing_poll_id) = value.poll.as_ref().and_then(extract_poll_id) else {
        return false;
    };
    if existing_poll_id != target_poll_id {
        return false;
    }

    if value.results.is_none() {
        value.results = Some(PollResults {
            kind: Some(poll_results::Kind::PollResults(PollResultsCtor {
                min: Some(false),
                results: Vec::new(),
                total_voters: None,
                recent_voters: Vec::new(),
                solution: None,
                solution_entities: Vec::new(),
            })),
        });
    }
    let Some(results) = value.results.as_mut() else {
        return false;
    };
    let Some(poll_results::Kind::PollResults(inner)) = results.kind.as_mut() else {
        return false;
    };

    let voter_coords = extract_peer_coords(Some(voter_peer));
    let contains_voter = inner
        .recent_voters
        .iter()
        .any(|peer| extract_peer_coords(Some(peer)) == voter_coords);
    let changed = if voted {
        if contains_voter {
            false
        } else {
            inner.recent_voters.push(voter_peer.clone());
            true
        }
    } else if contains_voter {
        inner
            .recent_voters
            .retain(|peer| extract_peer_coords(Some(peer)) != voter_coords);
        true
    } else {
        false
    };
    if !changed {
        return false;
    }

    message.media_data = Some(media.encode_to_vec());
    true
}

fn rewrite_message_web_page_media(
    message: &mut LocalMessage,
    target_web_page_id: i64,
    web_page: &im_protocol::protocol::WebPage,
) -> bool {
    let Some(media_data) = message.media_data.as_ref() else {
        return false;
    };
    let Ok(mut media) = MessageMedia::decode(media_data.as_slice()) else {
        return false;
    };
    let Some(message_media::Kind::MessageMediaWebPage(value)) = media.kind.as_mut() else {
        return false;
    };
    let Some(existing_web_page_id) = value.webpage.as_ref().and_then(extract_web_page_id) else {
        return false;
    };
    if existing_web_page_id != target_web_page_id {
        return false;
    }
    if value.webpage.as_ref() == Some(web_page) {
        return false;
    }

    value.webpage = Some(web_page.clone());
    message.media_data = Some(media.encode_to_vec());
    true
}

fn extract_poll_id(poll_value: &Poll) -> Option<i64> {
    match poll_value.kind.as_ref()? {
        poll::Kind::Poll(value) => Some(value.id),
    }
}

fn extract_web_page_id(web_page_value: &im_protocol::protocol::WebPage) -> Option<i64> {
    match web_page_value.kind.as_ref()? {
        web_page::Kind::WebPage(value) => Some(value.id),
        web_page::Kind::WebPagePending(value) => Some(value.id),
        web_page::Kind::WebPageEmpty(value) => Some(value.id),
        web_page::Kind::WebPageNotModified(_) => None,
    }
}

fn local_message_from_service_notification(
    update: &im_protocol::protocol::UpdateServiceNotificationCtor,
) -> LocalMessage {
    const SERVICE_NOTIFICATION_PEER_TYPE: i32 = 1;
    const SERVICE_NOTIFICATION_PEER_ID: i64 = 777_000;

    let raw_data = update.encode_to_vec();
    let message_id =
        synthesize_positive_message_id(SERVICE_NOTIFICATION_PEER_ID, raw_data.as_slice());
    let date = update.inbox_date.map(i64::from).unwrap_or_else(now_seconds);
    let message_text = if update.message.trim().is_empty() {
        None
    } else {
        Some(update.message.clone())
    };
    let entities_data = if update.entities.is_empty() {
        None
    } else {
        let mut payload = Vec::new();
        for entity in &update.entities {
            payload.extend(entity.encode_to_vec());
        }
        Some(payload)
    };
    let action_data = system_service_action_data(
        raw_data.as_slice(),
        message_text.as_deref().unwrap_or("service notification"),
    );

    LocalMessage {
        app_id: 0,
        message_id,
        peer_type: SERVICE_NOTIFICATION_PEER_TYPE,
        peer_id: SERVICE_NOTIFICATION_PEER_ID,
        from_id_type: SERVICE_NOTIFICATION_PEER_TYPE,
        from_id: SERVICE_NOTIFICATION_PEER_ID,
        date,
        message_text,
        media_type: if update.media.is_some() { 1 } else { 0 },
        media_data: update.media.as_ref().map(Message::encode_to_vec),
        reply_to_msg_id: None,
        reply_to_peer_id: None,
        reply_to_type: None,
        fwd_from_data: None,
        entities_data,
        reply_markup_data: None,
        is_outgoing: false,
        is_mentioned: false,
        is_media_unread: false,
        is_silent: false,
        is_post: false,
        is_pinned: false,
        is_e2e: false,
        is_pending: false,
        is_service: true,
        edit_date: None,
        views: None,
        forwards: None,
        grouped_id: None,
        post_author: None,
        via_bot_id: None,
        ttl_period: None,
        reactions_data: None,
        replies_data: None,
        action_type: Some(SYSTEM_SERVICE_STRUCTURED_ACTION_TYPE),
        action_data,
        local_request_id: None,
        pending_request_status: None,
        raw_data: Some(raw_data),
        created_at: now_seconds(),
    }
}

fn local_message_from_new_authorization(
    update: &im_protocol::protocol::UpdateNewAuthorizationCtor,
) -> LocalMessage {
    const SYSTEM_PEER_TYPE: i32 = 1;
    const SYSTEM_PEER_ID: i64 = 777_000;

    let raw_data = update.encode_to_vec();
    let message_id = synthesize_positive_message_id(SYSTEM_PEER_ID, raw_data.as_slice());
    let date = update.date.map(i64::from).unwrap_or_else(now_seconds);

    let mut details = Vec::new();
    if let Some(device) = update
        .device
        .as_ref()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        details.push(format!("device={}", device));
    }
    if let Some(location) = update
        .location
        .as_ref()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        details.push(format!("location={}", location));
    }
    if update.unconfirmed.unwrap_or(false) {
        details.push("unconfirmed=true".to_string());
    }

    let mut text = format!("new authorization hash={}", update.hash);
    if !details.is_empty() {
        text.push_str(" (");
        text.push_str(details.join(", ").as_str());
        text.push(')');
    }
    let action_data = system_service_action_data(raw_data.as_slice(), text.as_str());

    LocalMessage {
        app_id: 0,
        message_id,
        peer_type: SYSTEM_PEER_TYPE,
        peer_id: SYSTEM_PEER_ID,
        from_id_type: SYSTEM_PEER_TYPE,
        from_id: SYSTEM_PEER_ID,
        date,
        message_text: Some(text),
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
        is_service: true,
        edit_date: None,
        views: None,
        forwards: None,
        grouped_id: None,
        post_author: None,
        via_bot_id: None,
        ttl_period: None,
        reactions_data: None,
        replies_data: None,
        action_type: Some(SYSTEM_SERVICE_STRUCTURED_ACTION_TYPE),
        action_data,
        local_request_id: None,
        pending_request_status: None,
        raw_data: Some(raw_data),
        created_at: now_seconds(),
    }
}

fn local_message_from_privacy_update(
    update: &im_protocol::protocol::UpdatePrivacyCtor,
) -> LocalMessage {
    const SYSTEM_PEER_TYPE: i32 = 1;
    const SYSTEM_PEER_ID: i64 = 777_000;

    let raw_data = update.encode_to_vec();
    let message_id = synthesize_positive_message_id(SYSTEM_PEER_ID, raw_data.as_slice());
    let date = now_seconds();
    let text = format!(
        "privacy settings updated key={} rules={}",
        privacy_key_label(update.key.as_ref()),
        update.rules.len()
    );
    let action_data = system_service_action_data(raw_data.as_slice(), text.as_str());

    LocalMessage {
        app_id: 0,
        message_id,
        peer_type: SYSTEM_PEER_TYPE,
        peer_id: SYSTEM_PEER_ID,
        from_id_type: SYSTEM_PEER_TYPE,
        from_id: SYSTEM_PEER_ID,
        date,
        message_text: Some(text),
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
        is_service: true,
        edit_date: None,
        views: None,
        forwards: None,
        grouped_id: None,
        post_author: None,
        via_bot_id: None,
        ttl_period: None,
        reactions_data: None,
        replies_data: None,
        action_type: Some(SYSTEM_SERVICE_STRUCTURED_ACTION_TYPE),
        action_data,
        local_request_id: None,
        pending_request_status: None,
        raw_data: Some(raw_data),
        created_at: now_seconds(),
    }
}

fn local_message_from_theme_update(
    update: &im_protocol::protocol::UpdateThemeCtor,
) -> LocalMessage {
    const SYSTEM_PEER_TYPE: i32 = 1;
    const SYSTEM_PEER_ID: i64 = 777_000;

    let raw_data = update.encode_to_vec();
    let message_id = synthesize_positive_message_id(SYSTEM_PEER_ID, raw_data.as_slice());
    let date = now_seconds();

    let mut details = Vec::new();
    if let Some(theme::Kind::Theme(value)) =
        update.theme.as_ref().and_then(|value| value.kind.as_ref())
    {
        details.push(format!("id={}", value.id));
        if let Some(slug) = (!value.slug.trim().is_empty()).then_some(value.slug.trim()) {
            details.push(format!("slug={}", slug));
        }
        if let Some(title) = (!value.title.trim().is_empty()).then_some(value.title.trim()) {
            details.push(format!("title={}", title));
        }
    }

    let text = if details.is_empty() {
        "theme updated".to_string()
    } else {
        format!("theme updated ({})", details.join(", "))
    };
    let action_data = system_service_action_data(raw_data.as_slice(), text.as_str());

    LocalMessage {
        app_id: 0,
        message_id,
        peer_type: SYSTEM_PEER_TYPE,
        peer_id: SYSTEM_PEER_ID,
        from_id_type: SYSTEM_PEER_TYPE,
        from_id: SYSTEM_PEER_ID,
        date,
        message_text: Some(text),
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
        is_service: true,
        edit_date: None,
        views: None,
        forwards: None,
        grouped_id: None,
        post_author: None,
        via_bot_id: None,
        ttl_period: None,
        reactions_data: None,
        replies_data: None,
        action_type: Some(SYSTEM_SERVICE_STRUCTURED_ACTION_TYPE),
        action_data,
        local_request_id: None,
        pending_request_status: None,
        raw_data: Some(raw_data),
        created_at: now_seconds(),
    }
}

fn local_message_from_auto_save_settings_update(
    update: &im_protocol::protocol::UpdateAutoSaveSettingsCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "auto-save settings updated".to_string(),
    )
}

fn local_message_from_dialog_filter_update(
    update: &im_protocol::protocol::UpdateDialogFilterCtor,
) -> LocalMessage {
    let text = format!(
        "dialog filter updated id={} has_filter={}",
        update.id,
        update.filter.is_some()
    );
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_dialog_filter_order_update(
    update: &im_protocol::protocol::UpdateDialogFilterOrderCtor,
) -> LocalMessage {
    let text = match update.order.first().copied() {
        Some(first_id) => format!(
            "dialog filter order updated count={} first_id={}",
            update.order.len(),
            first_id
        ),
        None => "dialog filter order cleared".to_string(),
    };
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_dialog_filters_update(
    update: &im_protocol::protocol::UpdateDialogFiltersCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "dialog filters refreshed".to_string(),
    )
}

fn local_message_from_stories_stealth_mode_update(
    update: &im_protocol::protocol::UpdateStoriesStealthModeCtor,
) -> LocalMessage {
    let (active_until, cooldown_until) = stories_stealth_mode_window(update.stealth_mode.as_ref());
    let mut details = Vec::new();
    if let Some(active_until) = active_until {
        details.push(format!("active_until={}", active_until));
    }
    if let Some(cooldown_until) = cooldown_until {
        details.push(format!("cooldown_until={}", cooldown_until));
    }
    let text = if details.is_empty() {
        "stories stealth mode updated".to_string()
    } else {
        format!("stories stealth mode updated ({})", details.join(", "))
    };
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_story_id_update(
    update: &im_protocol::protocol::UpdateStoryIdCtor,
) -> LocalMessage {
    let text = format!(
        "story id updated id={} random_id={}",
        update.id, update.random_id
    );
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_sent_phone_code_update(
    update: &im_protocol::protocol::UpdateSentPhoneCodeCtor,
) -> LocalMessage {
    let text = format!(
        "sent phone code updated kind={}",
        auth_sent_code_kind_label(update.sent_code.as_ref())
    );
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_attach_menu_bots_update(
    update: &im_protocol::protocol::UpdateAttachMenuBotsCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "attach menu bots updated".to_string(),
    )
}

fn local_message_from_sms_job_update(
    update: &im_protocol::protocol::UpdateSmsJobCtor,
) -> LocalMessage {
    let text = if update.job_id.trim().is_empty() {
        "sms job updated".to_string()
    } else {
        format!("sms job updated job_id={}", update.job_id.trim())
    };
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_web_view_result_sent_update(
    update: &im_protocol::protocol::UpdateWebViewResultSentCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        format!("webview result sent query_id={}", update.query_id),
    )
}

fn local_message_from_faved_stickers_update(
    update: &im_protocol::protocol::UpdateFavedStickersCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "faved stickers updated".to_string(),
    )
}

fn local_message_from_read_featured_emoji_stickers_update(
    update: &im_protocol::protocol::UpdateReadFeaturedEmojiStickersCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "featured emoji stickers marked as read".to_string(),
    )
}

fn local_message_from_read_featured_stickers_update(
    update: &im_protocol::protocol::UpdateReadFeaturedStickersCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "featured stickers marked as read".to_string(),
    )
}

fn local_message_from_recent_emoji_statuses_update(
    update: &im_protocol::protocol::UpdateRecentEmojiStatusesCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "recent emoji statuses updated".to_string(),
    )
}

fn local_message_from_recent_reactions_update(
    update: &im_protocol::protocol::UpdateRecentReactionsCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "recent reactions updated".to_string(),
    )
}

fn local_message_from_recent_stickers_update(
    update: &im_protocol::protocol::UpdateRecentStickersCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "recent stickers updated".to_string(),
    )
}

fn local_message_from_saved_gifs_update(
    update: &im_protocol::protocol::UpdateSavedGifsCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "saved gifs updated".to_string(),
    )
}

fn local_message_from_saved_reaction_tags_update(
    update: &im_protocol::protocol::UpdateSavedReactionTagsCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "saved reaction tags updated".to_string(),
    )
}

fn local_message_from_saved_ringtones_update(
    update: &im_protocol::protocol::UpdateSavedRingtonesCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "saved ringtones updated".to_string(),
    )
}

fn local_message_from_sticker_sets_update(
    update: &im_protocol::protocol::UpdateStickerSetsCtor,
) -> LocalMessage {
    let text = format!(
        "sticker sets updated masks={} emojis={}",
        update.masks.unwrap_or(false),
        update.emojis.unwrap_or(false)
    );
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_sticker_sets_order_update(
    update: &im_protocol::protocol::UpdateStickerSetsOrderCtor,
) -> LocalMessage {
    let text = match update.order.first().copied() {
        Some(first_id) => format!(
            "sticker sets order updated count={} first_id={} masks={} emojis={}",
            update.order.len(),
            first_id,
            update.masks.unwrap_or(false),
            update.emojis.unwrap_or(false)
        ),
        None => format!(
            "sticker sets order cleared masks={} emojis={}",
            update.masks.unwrap_or(false),
            update.emojis.unwrap_or(false)
        ),
    };
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_move_sticker_set_to_top_update(
    update: &im_protocol::protocol::UpdateMoveStickerSetToTopCtor,
) -> LocalMessage {
    let text = format!(
        "sticker set moved to top id={} masks={} emojis={}",
        update.stickerset,
        update.masks.unwrap_or(false),
        update.emojis.unwrap_or(false)
    );
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_bot_webhook_json_update(
    update: &im_protocol::protocol::UpdateBotWebhookJsonCtor,
) -> LocalMessage {
    let payload_len = data_json_payload_len(update.data.as_ref());
    let text = match payload_len {
        Some(payload_len) => format!("bot webhook json updated bytes={}", payload_len),
        None => "bot webhook json updated".to_string(),
    };
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_bot_webhook_json_query_update(
    update: &im_protocol::protocol::UpdateBotWebhookJsonQueryCtor,
) -> LocalMessage {
    let payload_len = data_json_payload_len(update.data.as_ref()).unwrap_or(0);
    let text = format!(
        "bot webhook json query updated query_id={} timeout={} bytes={}",
        update.query_id, update.timeout, payload_len
    );
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_config_update(
    update: &im_protocol::protocol::UpdateConfigCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "config updated".to_string(),
    )
}

fn local_message_from_dc_options_update(
    update: &im_protocol::protocol::UpdateDcOptionsCtor,
) -> LocalMessage {
    let first_id = update.dc_options.iter().find_map(extract_dc_option_id);
    let text = match first_id {
        Some(first_id) => format!(
            "dc options updated count={} first_id={}",
            update.dc_options.len(),
            first_id
        ),
        None => format!("dc options updated count={}", update.dc_options.len()),
    };
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_lang_pack_update(
    update: &im_protocol::protocol::UpdateLangPackCtor,
) -> LocalMessage {
    let text = match lang_pack_difference_summary(update.difference.as_ref()) {
        Some(summary) => format!("lang pack updated ({})", summary),
        None => "lang pack updated".to_string(),
    };
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_lang_pack_too_long_update(
    update: &im_protocol::protocol::UpdateLangPackTooLongCtor,
) -> LocalMessage {
    let lang_code = update.lang_code.trim();
    let text = if lang_code.is_empty() {
        "lang pack too long".to_string()
    } else {
        format!("lang pack too long lang_code={}", lang_code)
    };
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_login_token_update(
    update: &im_protocol::protocol::UpdateLoginTokenCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "login token updated".to_string(),
    )
}

fn local_message_from_new_sticker_set_update(
    update: &im_protocol::protocol::UpdateNewStickerSetCtor,
) -> LocalMessage {
    let text = match new_sticker_set_summary(update.stickerset.as_ref()) {
        Some(summary) => format!("new sticker set updated ({})", summary),
        None => "new sticker set updated".to_string(),
    };
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_paid_reaction_privacy_update(
    update: &im_protocol::protocol::UpdatePaidReactionPrivacyCtor,
) -> LocalMessage {
    let text = format!(
        "paid reaction privacy updated mode={}",
        paid_reaction_privacy_label(update.r#private.as_ref())
    );
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_pts_changed_update(
    update: &im_protocol::protocol::UpdatePtsChangedCtor,
) -> LocalMessage {
    local_system_service_message(
        update.encode_to_vec(),
        now_seconds(),
        "pts changed".to_string(),
    )
}

fn local_message_from_star_gift_auction_state_update(
    update: &im_protocol::protocol::UpdateStarGiftAuctionStateCtor,
) -> LocalMessage {
    let text = match star_gift_auction_state_summary(update.state.as_ref()) {
        Some(summary) => format!(
            "star gift auction state updated gift_id={} ({})",
            update.gift_id, summary
        ),
        None => format!("star gift auction state updated gift_id={}", update.gift_id),
    };
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_star_gift_auction_user_state_update(
    update: &im_protocol::protocol::UpdateStarGiftAuctionUserStateCtor,
) -> LocalMessage {
    let text = match star_gift_auction_user_state_summary(update.user_state.as_ref()) {
        Some(summary) => format!(
            "star gift auction user state updated gift_id={} ({})",
            update.gift_id, summary
        ),
        None => format!(
            "star gift auction user state updated gift_id={}",
            update.gift_id
        ),
    };
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn local_message_from_stars_balance_update(
    update: &im_protocol::protocol::UpdateStarsBalanceCtor,
) -> LocalMessage {
    let text = match stars_amount_summary(update.balance.as_ref()) {
        Some(summary) => format!("stars balance updated ({})", summary),
        None => "stars balance updated".to_string(),
    };
    local_system_service_message(update.encode_to_vec(), now_seconds(), text)
}

fn data_json_payload_len(data: Option<&DataJson>) -> Option<usize> {
    let data = data?;
    match data.kind.as_ref()? {
        data_json::Kind::DataJson(value) => {
            let trimmed = value.data.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.len())
            }
        }
    }
}

fn extract_dc_option_id(dc_option: &im_protocol::protocol::DcOption) -> Option<i32> {
    let dc_option = dc_option.kind.as_ref()?;
    match dc_option {
        im_protocol::protocol::dc_option::Kind::DcOption(value) => Some(value.id),
    }
}

fn lang_pack_difference_summary(
    difference: Option<&im_protocol::protocol::LangPackDifference>,
) -> Option<String> {
    let difference = difference?.kind.as_ref()?;
    match difference {
        lang_pack_difference::Kind::LangPackDifference(value) => Some(format!(
            "lang_code={} from_version={} version={} strings={}",
            value.lang_code.trim(),
            value.from_version,
            value.version,
            value.strings.len()
        )),
    }
}

fn new_sticker_set_summary(
    sticker_set: Option<&im_protocol::protocol::MessagesStickerSet>,
) -> Option<String> {
    let sticker_set = sticker_set?.kind.as_ref()?;
    match sticker_set {
        messages_sticker_set::Kind::MessagesStickerSetNotModified(_) => {
            Some("not_modified=true".to_string())
        }
        messages_sticker_set::Kind::MessagesStickerSet(value) => {
            let mut details = Vec::new();
            details.push(format!("documents={}", value.documents.len()));

            if let Some(set) = value.set.as_ref().and_then(|set| set.kind.as_ref()) {
                match set {
                    sticker_set::Kind::StickerSet(inner) => {
                        details.push(format!("id={}", inner.id));
                        if !inner.short_name.trim().is_empty() {
                            details.push(format!("short_name={}", inner.short_name.trim()));
                        }
                        if !inner.title.trim().is_empty() {
                            details.push(format!("title={}", inner.title.trim()));
                        }
                    }
                }
            }

            Some(details.join(", "))
        }
    }
}

fn paid_reaction_privacy_label(
    privacy: Option<&im_protocol::protocol::PaidReactionPrivacy>,
) -> &'static str {
    let Some(privacy) = privacy else {
        return "unknown";
    };
    match privacy.kind.as_ref() {
        Some(paid_reaction_privacy::Kind::PaidReactionPrivacyDefault(_)) => "default",
        Some(paid_reaction_privacy::Kind::PaidReactionPrivacyAnonymous(_)) => "anonymous",
        Some(paid_reaction_privacy::Kind::PaidReactionPrivacyPeer(_)) => "peer",
        None => "unknown",
    }
}

fn star_gift_auction_state_summary(
    state: Option<&im_protocol::protocol::StarGiftAuctionState>,
) -> Option<String> {
    let state = state?.kind.as_ref()?;
    match state {
        star_gift_auction_state::Kind::StarGiftAuctionStateNotModified(_) => {
            Some("state=not_modified".to_string())
        }
        star_gift_auction_state::Kind::StarGiftAuctionState(value) => Some(format!(
            "state=active version={} current_round={} total_rounds={} gifts_left={}",
            value.version, value.current_round, value.total_rounds, value.gifts_left
        )),
        star_gift_auction_state::Kind::StarGiftAuctionStateFinished(value) => Some(format!(
            "state=finished start_date={} end_date={} average_price={}",
            value.start_date, value.end_date, value.average_price
        )),
    }
}

fn star_gift_auction_user_state_summary(
    user_state: Option<&im_protocol::protocol::StarGiftAuctionUserState>,
) -> Option<String> {
    let user_state = user_state?.kind.as_ref()?;
    match user_state {
        star_gift_auction_user_state::Kind::StarGiftAuctionUserState(value) => {
            let mut details = vec![format!("acquired_count={}", value.acquired_count)];
            if value.returned.unwrap_or(false) {
                details.push("returned=true".to_string());
            }
            if let Some(bid_amount) = value.bid_amount {
                details.push(format!("bid_amount={}", bid_amount));
            }
            if let Some(min_bid_amount) = value.min_bid_amount {
                details.push(format!("min_bid_amount={}", min_bid_amount));
            }
            if let Some(bid_date) = value.bid_date {
                details.push(format!("bid_date={}", bid_date));
            }
            Some(details.join(", "))
        }
    }
}

fn stars_amount_summary(balance: Option<&im_protocol::protocol::StarsAmount>) -> Option<String> {
    let balance = balance?.kind.as_ref()?;
    match balance {
        stars_amount::Kind::StarsAmount(value) => {
            Some(format!("amount={} nanos={}", value.amount, value.nanos))
        }
        stars_amount::Kind::StarsTonAmount(value) => Some(format!("ton_amount={}", value.amount)),
    }
}

fn stories_stealth_mode_window(
    stealth_mode: Option<&im_protocol::protocol::StoriesStealthMode>,
) -> (Option<i64>, Option<i64>) {
    let Some(stealth_mode) = stealth_mode else {
        return (None, None);
    };
    match stealth_mode.kind.as_ref() {
        Some(stories_stealth_mode::Kind::StoriesStealthMode(value)) => (
            value.active_until_date.map(i64::from),
            value.cooldown_until_date.map(i64::from),
        ),
        None => (None, None),
    }
}

fn system_service_action_data(raw_data: &[u8], text: &str) -> Option<Vec<u8>> {
    serde_json::to_vec(&SystemServiceActionEnvelope {
        schema_version: SYSTEM_SERVICE_STRUCTURED_ACTION_SCHEMA_VERSION,
        source: "update_applier.system_service".to_string(),
        raw_data_len: raw_data.len(),
        text: text.to_string(),
    })
    .ok()
}

fn local_system_service_message(raw_data: Vec<u8>, date: i64, text: String) -> LocalMessage {
    const SYSTEM_PEER_TYPE: i32 = 1;
    const SYSTEM_PEER_ID: i64 = 777_000;
    let message_id =
        synthesize_positive_message_id_with_context(SYSTEM_PEER_ID, raw_data.as_slice(), &text);
    let action_data = system_service_action_data(raw_data.as_slice(), text.as_str());

    LocalMessage {
        app_id: 0,
        message_id,
        peer_type: SYSTEM_PEER_TYPE,
        peer_id: SYSTEM_PEER_ID,
        from_id_type: SYSTEM_PEER_TYPE,
        from_id: SYSTEM_PEER_ID,
        date,
        message_text: Some(text),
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
        is_service: true,
        edit_date: None,
        views: None,
        forwards: None,
        grouped_id: None,
        post_author: None,
        via_bot_id: None,
        ttl_period: None,
        reactions_data: None,
        replies_data: None,
        action_type: Some(SYSTEM_SERVICE_STRUCTURED_ACTION_TYPE),
        action_data,
        local_request_id: None,
        pending_request_status: None,
        raw_data: Some(raw_data),
        created_at: now_seconds(),
    }
}

fn auth_sent_code_kind_label(
    sent_code: Option<&im_protocol::protocol::AuthSentCode>,
) -> &'static str {
    let Some(sent_code) = sent_code else {
        return "unknown";
    };
    match sent_code.kind.as_ref() {
        Some(auth_sent_code::Kind::AuthSentCode(_)) => "sent_code",
        Some(auth_sent_code::Kind::AuthSentCodeSuccess(_)) => "success",
        Some(auth_sent_code::Kind::AuthSentCodePaymentRequired(_)) => "payment_required",
        None => "unknown",
    }
}

fn privacy_key_label(key: Option<&im_protocol::protocol::PrivacyKey>) -> &'static str {
    let Some(key) = key else {
        return "unknown";
    };
    match key.kind.as_ref() {
        Some(privacy_key::Kind::PrivacyKeyStatusTimestamp(_)) => "status_timestamp",
        Some(privacy_key::Kind::PrivacyKeyChatInvite(_)) => "chat_invite",
        Some(privacy_key::Kind::PrivacyKeyPhoneCall(_)) => "phone_call",
        Some(privacy_key::Kind::PrivacyKeyPhoneP2P(_)) => "phone_p2p",
        Some(privacy_key::Kind::PrivacyKeyForwards(_)) => "forwards",
        Some(privacy_key::Kind::PrivacyKeyProfilePhoto(_)) => "profile_photo",
        Some(privacy_key::Kind::PrivacyKeyPhoneNumber(_)) => "phone_number",
        Some(privacy_key::Kind::PrivacyKeyAddedByPhone(_)) => "added_by_phone",
        Some(privacy_key::Kind::PrivacyKeyVoiceMessages(_)) => "voice_messages",
        Some(privacy_key::Kind::PrivacyKeyAbout(_)) => "about",
        Some(privacy_key::Kind::PrivacyKeyBirthday(_)) => "birthday",
        Some(privacy_key::Kind::PrivacyKeyStarGiftsAutoSave(_)) => "star_gifts_auto_save",
        Some(privacy_key::Kind::PrivacyKeyNoPaidMessages(_)) => "no_paid_messages",
        Some(privacy_key::Kind::PrivacyKeySavedMusic(_)) => "saved_music",
        None => "unknown",
    }
}

async fn apply_read_messages_contents_by_lookup(
    storage: &dyn UpdatesStorage,
    message_ids: &[i64],
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if message_ids.is_empty() {
        return Ok(Vec::new());
    }

    let coords = storage.lookup_message_coords_by_ids(message_ids).await?;
    if coords.is_empty() {
        return Ok(Vec::new());
    }

    let mut grouped_max_id: BTreeMap<(i32, i64), i64> = BTreeMap::new();
    for (peer_type, peer_id, message_id) in coords {
        let entry = grouped_max_id
            .entry((peer_type, peer_id))
            .or_insert(message_id);
        if message_id > *entry {
            *entry = message_id;
        }
    }

    let mut events = Vec::new();
    for ((peer_type, peer_id), max_id) in grouped_max_id {
        events.extend(
            apply_dialog_read_update(storage, peer_type, peer_id, max_id, false, None).await?,
        );
    }
    Ok(events)
}

async fn mutate_message_by_id<F>(
    storage: &dyn UpdatesStorage,
    peer_type: i32,
    peer_id: i64,
    message_id: i64,
    mut mutator: F,
) -> std::result::Result<Option<LocalMessage>, SdkError>
where
    F: FnMut(&mut LocalMessage),
{
    let existing = storage
        .get_messages_around(peer_type, peer_id, message_id, 3)
        .await?
        .into_iter()
        .find(|message| message.message_id == message_id);
    let Some(mut message) = existing else {
        return Ok(None);
    };
    mutator(&mut message);
    storage.upsert_message(&message).await?;
    Ok(Some(message))
}

async fn mutate_message_by_id_if_changed<F>(
    storage: &dyn UpdatesStorage,
    peer_type: i32,
    peer_id: i64,
    message_id: i64,
    mut mutator: F,
) -> std::result::Result<Option<LocalMessage>, SdkError>
where
    F: FnMut(&mut LocalMessage) -> bool,
{
    let existing = storage
        .get_messages_around(peer_type, peer_id, message_id, 3)
        .await?
        .into_iter()
        .find(|message| message.message_id == message_id);
    let Some(mut message) = existing else {
        return Ok(None);
    };
    if !mutator(&mut message) {
        return Ok(None);
    }
    storage.upsert_message(&message).await?;
    Ok(Some(message))
}

async fn mutate_dialog_by_coords<F>(
    storage: &dyn UpdatesStorage,
    peer_type: i32,
    peer_id: i64,
    mut mutator: F,
) -> std::result::Result<Option<LocalDialog>, SdkError>
where
    F: FnMut(&mut LocalDialog),
{
    let existing = storage.get_dialog(peer_type, peer_id).await?;
    let Some(mut dialog) = existing else {
        return Ok(None);
    };
    mutator(&mut dialog);
    storage.upsert_dialog(&dialog).await?;
    Ok(Some(dialog))
}

async fn mutate_dialog_by_coords_if_changed<F>(
    storage: &dyn UpdatesStorage,
    peer_type: i32,
    peer_id: i64,
    mut mutator: F,
) -> std::result::Result<Option<LocalDialog>, SdkError>
where
    F: FnMut(&mut LocalDialog) -> bool,
{
    let existing = storage.get_dialog(peer_type, peer_id).await?;
    let Some(mut dialog) = existing else {
        return Ok(None);
    };
    if !mutator(&mut dialog) {
        return Ok(None);
    }
    storage.upsert_dialog(&dialog).await?;
    Ok(Some(dialog))
}

async fn apply_dialog_state_update(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateDialogStateCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let Some((peer_type, peer_id)) = extract_peer_coords(update.peer.as_ref()) else {
        return Ok(Vec::new());
    };
    if peer_type <= 0 || peer_id <= 0 {
        return Ok(Vec::new());
    }

    let updated_at = if update.updated_at > 0 {
        update.updated_at
    } else {
        now_seconds()
    };
    let dialog = LocalDialog {
        app_id: storage.app_id(),
        peer_type,
        peer_id,
        top_message: update.top_message,
        read_inbox_max: update.read_inbox_max,
        read_outbox_max: update.read_outbox_max,
        unread_count: update.unread_count,
        unread_mentions: update.unread_mentions,
        unread_reactions: update.unread_reactions,
        pts: update.pts,
        folder_id: update.folder_id,
        ttl_period: update.ttl_period,
        has_draft: update.has_draft,
        pinned_order: update.pinned_order,
        is_pinned: update.is_pinned,
        is_unread_mark: update.is_unread_mark,
        notify_mute_until: update.notify_mute_until,
        notify_settings: None,
        updated_at,
    };
    let should_compare_updated_at = update.updated_at > 0;
    if let Some(existing) = storage.get_dialog(peer_type, peer_id).await? {
        if dialog_state_matches(&existing, &dialog, should_compare_updated_at) {
            return Ok(Vec::new());
        }
    }
    storage.upsert_dialog(&dialog).await?;
    Ok(vec![SdkUpdate::DialogUpdated { dialog }])
}

fn dialog_state_matches(
    existing: &LocalDialog,
    incoming: &LocalDialog,
    compare_updated_at: bool,
) -> bool {
    existing.app_id == incoming.app_id
        && existing.peer_type == incoming.peer_type
        && existing.peer_id == incoming.peer_id
        && existing.top_message == incoming.top_message
        && existing.read_inbox_max == incoming.read_inbox_max
        && existing.read_outbox_max == incoming.read_outbox_max
        && existing.unread_count == incoming.unread_count
        && existing.unread_mentions == incoming.unread_mentions
        && existing.unread_reactions == incoming.unread_reactions
        && existing.pts == incoming.pts
        && existing.folder_id == incoming.folder_id
        && existing.ttl_period == incoming.ttl_period
        && existing.has_draft == incoming.has_draft
        && existing.pinned_order == incoming.pinned_order
        && existing.is_pinned == incoming.is_pinned
        && existing.is_unread_mark == incoming.is_unread_mark
        && existing.notify_mute_until == incoming.notify_mute_until
        && existing.notify_settings == incoming.notify_settings
        && (!compare_updated_at || existing.updated_at == incoming.updated_at)
}

async fn apply_dialog_read_update(
    storage: &dyn UpdatesStorage,
    peer_type: i32,
    peer_id: i64,
    max_id: i64,
    is_outbox: bool,
    unread_count: Option<i32>,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if let Some(dialog) = storage.get_dialog(peer_type, peer_id).await? {
        let read_watermark_reached = if is_outbox {
            dialog.read_outbox_max >= max_id
        } else {
            dialog.read_inbox_max >= max_id
        };
        let unread_count_unchanged = unread_count
            .map(|value| dialog.unread_count == value)
            .unwrap_or(true);
        if read_watermark_reached && unread_count_unchanged {
            return Ok(Vec::new());
        }
    }

    let read_inbox_max = if is_outbox { None } else { Some(max_id) };
    let read_outbox_max = if is_outbox { Some(max_id) } else { None };
    storage
        .update_dialog_read_state(
            peer_type,
            peer_id,
            read_inbox_max,
            read_outbox_max,
            unread_count,
        )
        .await?;
    let mut events = vec![SdkUpdate::ReadHistoryUpdated {
        peer_type,
        peer_id,
        max_id,
        is_outbox,
    }];
    if let Some(dialog) = storage.get_dialog(peer_type, peer_id).await? {
        events.push(SdkUpdate::DialogUpdated { dialog });
    }
    Ok(events)
}

/// Preserves an explicit cancel while accepting legacy updates with no action.
fn realtime_typing_state(
    action: Option<&im_protocol::protocol::SendMessageAction>,
) -> Option<bool> {
    use im_protocol::protocol::send_message_action::Kind;
    action
        .and_then(|value| value.kind.as_ref())
        .map(|kind| !matches!(kind, Kind::SendMessageCancelAction(_)))
}

/// 处理无序列号的实时 Update（§2.2.8.3）
///
/// UserStatus / Typing / Online 等纯事件，不写数据库
pub async fn apply_realtime_update(
    update: &UkUpdate,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateUserStatus(value)) => value
            .status
            .as_ref()
            .map(|status| SdkUpdate::UserStatusChanged {
                user_id: value.user_id,
                status: user_status_from_proto(status),
            })
            .into_iter()
            .collect(),
        Some(uk_update::Kind::UpdateUserTyping(value)) => vec![SdkUpdate::UserTyping {
            peer_type: 1,
            peer_id: value.user_id,
            user_id: value.user_id,
            is_typing: realtime_typing_state(value.action.as_ref()),
        }],
        Some(uk_update::Kind::UpdateChatUserTyping(value)) => {
            extract_user_id(value.from_id.as_ref())
                .map(|user_id| SdkUpdate::UserTyping {
                    peer_type: 2,
                    peer_id: value.chat_id,
                    user_id,
                    is_typing: realtime_typing_state(value.action.as_ref()),
                })
                .into_iter()
                .collect()
        }
        Some(uk_update::Kind::UpdateChannelUserTyping(value)) => {
            extract_user_id(value.from_id.as_ref())
                .map(|user_id| SdkUpdate::UserTyping {
                    peer_type: 3,
                    peer_id: value.channel_id,
                    user_id,
                    is_typing: realtime_typing_state(value.action.as_ref()),
                })
                .into_iter()
                .collect()
        }
        _ => Vec::new(),
    };

    Ok(events)
}

/// 处理 getDifference 响应的批量数据（§2.2.9）
///
/// 在数据库事务中：users/chats → messages → encrypted → other_updates
pub async fn apply_difference_data(
    storage: &dyn UpdatesStorage,
    diff: &UpdatesDifference,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    Ok(apply_difference_data_with_report(storage, diff)
        .await?
        .events)
}

/// 处理 getDifference 响应并返回可观测摘要。
pub async fn apply_difference_data_with_report(
    storage: &dyn UpdatesStorage,
    diff: &UpdatesDifference,
) -> std::result::Result<DifferenceApplyReport, SdkError> {
    apply_difference_data_with_context_and_report(storage, diff, DifferenceApplyContext::default())
        .await
}

/// One difference page and the position covered by its local writes.
struct DifferencePageBatch {
    page: DifferencePage,
    context: DifferenceApplyContext,
    cursor: LocalUpdatesState,
    scope: Option<EnvelopeSyncScope>,
    report: Option<DifferenceApplyReport>,
}

/// Owns only the validated envelope projection or the legacy payload needed by storage.
enum DifferencePage {
    Legacy(UpdatesDifference),
    Envelope(EnvelopeDifferencePage, UpdatesStateSnapshot),
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl UpdatesWriteBatch for DifferencePageBatch {
    /// Applies the page and saves its cursor in the transaction provided by the storage backend.
    async fn apply(&mut self, storage: &dyn UpdatesStorage) -> Result<(), SdkError> {
        let report = match &self.page {
            DifferencePage::Envelope(page, committed) => {
                let scope = self.scope.as_ref().ok_or_else(|| {
                    SdkError::InternalError(
                        "envelope difference requires an authenticated device scope".into(),
                    )
                })?;
                let report =
                    apply_envelope_difference_page(storage, page, self.context, scope, *committed)
                        .await?;
                if self.cursor.qts > committed.qts
                    && storage.get_envelope_acked_qts(scope).await?.is_none()
                {
                    storage
                        .save_envelope_acked_qts(scope, committed.qts)
                        .await?;
                }
                report
            }
            DifferencePage::Legacy(difference) => {
                apply_difference_data_with_context_and_report(storage, difference, self.context)
                    .await?
            }
        };
        if let Some(scope) = self.scope.as_ref() {
            storage
                .save_envelope_sync_state(scope, &self.cursor)
                .await?;
        } else {
            storage.save_updates_state(&self.cursor).await?;
        }
        self.report = Some(report);
        Ok(())
    }
}

/// Returns the page's events only after its writes and cursor have been committed together.
pub(super) async fn try_apply_difference_page_atomically(
    storage: &dyn UpdatesStorage,
    difference: &UpdatesDifference,
    context: DifferenceApplyContext,
    cursor: LocalUpdatesState,
    scope: Option<&EnvelopeSyncScope>,
    envelope_page: Option<(EnvelopeDifferencePage, UpdatesStateSnapshot)>,
    on_commit: impl FnOnce() + Send + 'static,
) -> Result<Option<DifferenceApplyReport>, SdkError> {
    let page = match envelope_page {
        Some((page, committed)) => DifferencePage::Envelope(page, committed),
        None => DifferencePage::Legacy(difference.clone()),
    };
    let batch = DifferencePageBatch {
        page,
        context,
        cursor,
        scope: scope.cloned(),
        report: None,
    };
    let Some(batch) = commit_owned_batch_then(storage, batch, on_commit).await? else {
        return Ok(None);
    };
    let report = batch.report.ok_or_else(|| {
        SdkError::InternalError("storage committed a difference page without applying it".into())
    })?;
    Ok(Some(report))
}

/// Applies the uncovered positions of a validated v2 page against the same device store.
async fn apply_envelope_difference_page(
    storage: &dyn UpdatesStorage,
    page: &EnvelopeDifferencePage,
    context: DifferenceApplyContext,
    scope: &EnvelopeSyncScope,
    committed: UpdatesStateSnapshot,
) -> Result<DifferenceApplyReport, SdkError> {
    apply_users_and_chats(storage, &page.users, &page.chats).await?;
    let mut report = DifferenceApplyReport::default();
    for update in page.updates_after(committed.pts) {
        match update {
            PlainDifferenceUpdate::Legacy(message) => {
                apply_legacy_difference_message(storage, message, context, &mut report).await?;
            }
            PlainDifferenceUpdate::Canonical(CanonicalAccountUpdate::Message(message)) => {
                if message.rewrites_existing() {
                    report.events.push(
                        super::dialog_snapshot::apply_message_revision(
                            storage,
                            scope,
                            context.current_user_id,
                            message,
                        )
                        .await?,
                    );
                    continue;
                }
                apply_difference_local_message(storage, &message.local, &mut report).await?;
                if context.current_user_id.is_some() {
                    super::dialog_snapshot::apply_message(
                        storage,
                        scope,
                        &message.local,
                        &message.stored,
                        message.pts,
                    )
                    .await?;
                }
            }
            PlainDifferenceUpdate::Canonical(CanonicalAccountUpdate::Read(receipt)) => {
                if let Some(owner_id) = context.current_user_id {
                    report.events.extend(
                        super::dialog_snapshot::apply_read_receipt(
                            storage, scope, owner_id, receipt,
                        )
                        .await?,
                    );
                }
            }
        }
    }
    super::dialog_pin::save_entries_and_project_dialog_events(
        storage,
        scope,
        context.current_user_id,
        page.state_entries
            .iter()
            .filter(|entry| entry.seq > committed.seq),
        &mut report.events,
    )
    .await?;
    Ok(report)
}

/// 处理 getDifference 响应并按账号上下文归一化本地私聊会话。
pub async fn apply_difference_data_with_context_and_report(
    storage: &dyn UpdatesStorage,
    diff: &UpdatesDifference,
    context: DifferenceApplyContext,
) -> std::result::Result<DifferenceApplyReport, SdkError> {
    let mut report = DifferenceApplyReport::default();

    match diff.kind.as_ref() {
        Some(updates_difference::Kind::UpdatesDifference(value)) => {
            apply_users_and_chats(storage, value.users.as_slice(), value.chats.as_slice()).await?;
            let messages_report = apply_difference_messages_with_report(
                storage,
                value.new_messages.as_slice(),
                context,
            )
            .await?;
            report.closed_message_holes += messages_report.closed_message_holes;
            report.events.extend(messages_report.events);
            report.events.extend(
                apply_difference_encrypted_messages(
                    storage,
                    value.new_encrypted_messages.as_slice(),
                )
                .await?,
            );
            let updates_report = apply_difference_other_updates_with_report(
                storage,
                value.other_updates.as_slice(),
                context,
            )
            .await?;
            report.closed_message_holes += updates_report.closed_message_holes;
            report.events.extend(updates_report.events);
        }
        Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
            apply_users_and_chats(storage, value.users.as_slice(), value.chats.as_slice()).await?;
            let messages_report = apply_difference_messages_with_report(
                storage,
                value.new_messages.as_slice(),
                context,
            )
            .await?;
            report.closed_message_holes += messages_report.closed_message_holes;
            report.events.extend(messages_report.events);
            report.events.extend(
                apply_difference_encrypted_messages(
                    storage,
                    value.new_encrypted_messages.as_slice(),
                )
                .await?,
            );
            let updates_report = apply_difference_other_updates_with_report(
                storage,
                value.other_updates.as_slice(),
                context,
            )
            .await?;
            report.closed_message_holes += updates_report.closed_message_holes;
            report.events.extend(updates_report.events);
        }
        Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => {}
        Some(updates_difference::Kind::UpdatesDifferenceTooLong(_)) => {}
        None => {}
    }

    Ok(report)
}

async fn apply_difference_other_updates_with_report(
    storage: &dyn UpdatesStorage,
    other_updates: &[UkUpdate],
    context: DifferenceApplyContext,
) -> std::result::Result<DifferenceApplyReport, SdkError> {
    let mut report = DifferenceApplyReport::default();
    for update in other_updates {
        let candidate = local_new_message_from_typed_update(update)
            .map(|message| context.normalize_private_message(message));
        let was_covered_by_hole = if let Some(message) = candidate.as_ref() {
            storage
                .get_holes(message.peer_type, message.peer_id)
                .await?
                .iter()
                .any(|hole| {
                    hole.hole_start <= message.message_id && hole.hole_end >= message.message_id
                })
        } else {
            false
        };

        let events = apply_typed_update_with_difference_context(storage, update, context).await?;
        if was_covered_by_hole {
            if let Some(message) = candidate.as_ref() {
                if events.iter().any(|event| {
                    matches!(
                        event,
                        SdkUpdate::NewMessage { message: event_message }
                            if event_message.peer_type == message.peer_type
                                && event_message.peer_id == message.peer_id
                                && event_message.message_id == message.message_id
                    )
                }) {
                    report.closed_message_holes += 1;
                }
            }
        }
        report.events.extend(events);
    }
    Ok(report)
}

/// 处理 getChannelDifference 响应的批量数据。
///
/// 统一应用频道差异中的 `new_messages`、`other_updates`，以及 TooLong 返回的 `messages`。
pub async fn apply_channel_difference_data(
    storage: &dyn UpdatesStorage,
    diff: &UpdatesChannelDifference,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let mut events = Vec::new();

    match diff.kind.as_ref() {
        Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
            apply_users_and_chats(storage, value.users.as_slice(), value.chats.as_slice()).await?;
            events.extend(apply_difference_messages(storage, value.new_messages.as_slice()).await?);
            for update in &value.other_updates {
                events.extend(apply_typed_update(storage, update).await?);
            }
        }
        Some(updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(value)) => {
            if let Some((channel_id, pts)) =
                extract_channel_too_long_dialog_context(value.dialog.as_ref())
            {
                storage.cleanup_channel_for_too_long(channel_id).await?;
                if let Some(pts) = pts {
                    storage.save_channel_pts(channel_id, pts).await?;
                }
            }
            apply_users_and_chats(storage, value.users.as_slice(), value.chats.as_slice()).await?;
            events.extend(apply_difference_messages(storage, value.messages.as_slice()).await?);
        }
        Some(updates_channel_difference::Kind::UpdatesChannelDifferenceEmpty(_)) => {}
        None => {}
    }

    Ok(events)
}

async fn apply_users_and_chats(
    storage: &dyn UpdatesStorage,
    users: &[User],
    chats: &[Chat],
) -> std::result::Result<(), SdkError> {
    let local_users: Vec<LocalUser> = users.iter().filter_map(local_user_from_uk_user).collect();
    if !local_users.is_empty() {
        storage.upsert_users(local_users.as_slice()).await?;
    }

    let mut local_chats = Vec::new();
    let mut local_channels = Vec::new();
    for chat_value in chats {
        if let Some(local_chat) = local_chat_from_uk_chat(chat_value) {
            local_chats.push(local_chat);
        }
        if let Some(local_channel) = local_channel_from_uk_chat(chat_value) {
            local_channels.push(local_channel);
        }
    }
    if !local_chats.is_empty() {
        storage.upsert_chats(local_chats.as_slice()).await?;
    }
    if !local_channels.is_empty() {
        storage.upsert_channels(local_channels.as_slice()).await?;
    }

    Ok(())
}

fn extract_input_group_call_peer_hint(
    call: Option<&im_protocol::protocol::InputGroupCall>,
) -> Option<i64> {
    let call = call?;
    match call.kind.as_ref()? {
        input_group_call::Kind::InputGroupCall(value) => Some(value.id),
        input_group_call::Kind::InputGroupCallInviteMessage(value) => Some(i64::from(value.msg_id)),
        input_group_call::Kind::InputGroupCallSlug(_) => None,
    }
}

fn extract_encrypted_chat_id(chat: Option<&im_protocol::protocol::EncryptedChat>) -> Option<i64> {
    let chat = chat?;
    let chat_id = match chat.kind.as_ref()? {
        encrypted_chat::Kind::EncryptedChatEmpty(value) => value.id,
        encrypted_chat::Kind::EncryptedChatWaiting(value) => value.id,
        encrypted_chat::Kind::EncryptedChatRequested(value) => value.id,
        encrypted_chat::Kind::EncryptedChat(value) => value.id,
        encrypted_chat::Kind::EncryptedChatDiscarded(value) => value.id,
        encrypted_chat::Kind::EncryptedChatMultiDevice(value) => value.id,
    };
    Some(i64::from(chat_id))
}

fn extract_dialog_peer_coords(dialog_peer_value: Option<&DialogPeer>) -> Option<(i32, i64)> {
    let dialog_peer_value = dialog_peer_value?;
    match dialog_peer_value.kind.as_ref()? {
        dialog_peer::Kind::DialogPeer(value) => extract_peer_coords(value.peer.as_ref()),
        dialog_peer::Kind::DialogPeerFolder(_) => None,
    }
}

fn extract_channel_too_long_dialog_context(
    dialog_value: Option<&im_protocol::protocol::Dialog>,
) -> Option<(i64, Option<i32>)> {
    let dialog_value = dialog_value?;
    match dialog_value.kind.as_ref()? {
        dialog::Kind::Dialog(value) => {
            let (peer_type, peer_id) = extract_peer_coords(value.peer.as_ref())?;
            if peer_type != 3 {
                return None;
            }
            Some((peer_id, value.pts))
        }
        dialog::Kind::DialogFolder(value) => {
            let (peer_type, peer_id) = extract_peer_coords(value.peer.as_ref())?;
            if peer_type != 3 {
                return None;
            }
            Some((peer_id, None))
        }
    }
}

fn extract_notify_peer_coords(notify_peer_value: Option<&NotifyPeer>) -> Option<(i32, i64)> {
    let notify_peer_value = notify_peer_value?;
    match notify_peer_value.kind.as_ref()? {
        notify_peer::Kind::NotifyPeer(value) => extract_peer_coords(value.peer.as_ref()),
        notify_peer::Kind::NotifyForumTopic(value) => extract_peer_coords(value.peer.as_ref()),
        notify_peer::Kind::NotifyUsers(_)
        | notify_peer::Kind::NotifyChats(_)
        | notify_peer::Kind::NotifyBroadcasts(_) => None,
    }
}

fn extract_notify_settings_mute_until(
    notify_settings: &im_protocol::protocol::PeerNotifySettings,
) -> Option<i64> {
    match notify_settings.kind.as_ref()? {
        peer_notify_settings::Kind::PeerNotifySettings(value) => value.mute_until.map(i64::from),
    }
}

fn extract_folder_peer_assignment(folder_peer_value: &FolderPeer) -> Option<(i32, i64, i32)> {
    let folder_peer::Kind::FolderPeer(inner) = folder_peer_value.kind.as_ref()?;
    let (peer_type, peer_id) = extract_peer_coords(inner.peer.as_ref())?;
    Some((peer_type, peer_id, inner.folder_id))
}

fn draft_has_content(draft: Option<&DraftMessage>) -> bool {
    matches!(
        draft.and_then(|draft| draft.kind.as_ref()),
        Some(draft_message::Kind::DraftMessage(_))
    )
}

fn extract_primary_username(usernames: &[Username]) -> Option<String> {
    let mut fallback: Option<String> = None;
    for username in usernames {
        let Some(username::Kind::Username(value)) = username.kind.as_ref() else {
            continue;
        };
        if value.username.trim().is_empty() {
            continue;
        }
        if fallback.is_none() {
            fallback = Some(value.username.clone());
        }
        if value.active.unwrap_or(false) {
            return Some(value.username.clone());
        }
    }
    fallback
}

fn local_user_from_uk_user(user_value: &User) -> Option<LocalUser> {
    let updated_at = now_seconds();

    match user_value.kind.as_ref()? {
        user::Kind::User(inner) => Some(LocalUser {
            app_id: 0,
            user_id: inner.id,
            access_hash: inner.access_hash.unwrap_or_default(),
            first_name: inner.first_name.clone().unwrap_or_default(),
            last_name: inner.last_name.clone().unwrap_or_default(),
            username: extract_primary_username(inner.usernames.as_slice())
                .or_else(|| inner.username.clone()),
            phone: inner.phone.clone(),
            photo_id: None,
            photo_stripped: None,
            status: inner
                .status
                .as_ref()
                .map(user_status_from_proto)
                .unwrap_or_default(),
            is_bot: inner.bot.unwrap_or(false),
            is_verified: inner.verified.unwrap_or(false),
            is_premium: inner.premium.unwrap_or(false),
            is_scam: inner.scam.unwrap_or(false),
            is_fake: inner.fake.unwrap_or(false),
            is_deleted: inner.deleted.unwrap_or(false),
            is_restricted: inner.restricted.unwrap_or(false),
            raw_data: Some(user_value.encode_to_vec()),
            updated_at,
        }),
        user::Kind::UserEmpty(inner) => Some(LocalUser {
            app_id: 0,
            user_id: inner.id,
            access_hash: 0,
            first_name: String::new(),
            last_name: String::new(),
            username: None,
            phone: None,
            photo_id: None,
            photo_stripped: None,
            status: UserStatus::Empty,
            is_bot: false,
            is_verified: false,
            is_premium: false,
            is_scam: false,
            is_fake: false,
            is_deleted: true,
            is_restricted: false,
            raw_data: Some(user_value.encode_to_vec()),
            updated_at,
        }),
    }
}

fn local_chat_from_uk_chat(chat_value: &Chat) -> Option<LocalChat> {
    let updated_at = now_seconds();
    match chat_value.kind.as_ref()? {
        chat::Kind::Chat(chat) => Some(LocalChat {
            app_id: 0,
            chat_id: chat.id,
            title: chat.title.clone(),
            photo_id: None,
            photo_stripped: None,
            participants_count: chat.participants_count,
            date: i64::from(chat.date),
            version: chat.version,
            is_creator: chat.creator.unwrap_or(false),
            is_left: chat.left.unwrap_or(false),
            is_deactivated: chat.deactivated.unwrap_or(false),
            admin_rights: if chat.admin_rights.is_some() { 1 } else { 0 },
            default_banned_rights: if chat.default_banned_rights.is_some() {
                1
            } else {
                0
            },
            raw_data: Some(chat_value.encode_to_vec()),
            updated_at,
        }),
        chat::Kind::ChatForbidden(chat) => Some(LocalChat {
            app_id: 0,
            chat_id: chat.id,
            title: chat.title.clone(),
            photo_id: None,
            photo_stripped: None,
            participants_count: 0,
            date: 0,
            version: 0,
            is_creator: false,
            is_left: true,
            is_deactivated: false,
            admin_rights: 0,
            default_banned_rights: 0,
            raw_data: Some(chat_value.encode_to_vec()),
            updated_at,
        }),
        chat::Kind::ChatEmpty(chat) => Some(LocalChat {
            app_id: 0,
            chat_id: chat.id,
            title: String::new(),
            photo_id: None,
            photo_stripped: None,
            participants_count: 0,
            date: 0,
            version: 0,
            is_creator: false,
            is_left: false,
            is_deactivated: false,
            admin_rights: 0,
            default_banned_rights: 0,
            raw_data: Some(chat_value.encode_to_vec()),
            updated_at,
        }),
        _ => None,
    }
}

fn local_channel_from_uk_chat(chat_value: &Chat) -> Option<LocalChannel> {
    let updated_at = now_seconds();
    match chat_value.kind.as_ref()? {
        chat::Kind::Channel(channel) => Some(LocalChannel {
            app_id: 0,
            channel_id: channel.id,
            access_hash: channel.access_hash.unwrap_or_default(),
            title: channel.title.clone(),
            username: extract_primary_username(channel.usernames.as_slice())
                .or_else(|| channel.username.clone()),
            photo_id: None,
            photo_stripped: None,
            date: i64::from(channel.date),
            participants_count: channel.participants_count,
            is_broadcast: channel.broadcast.unwrap_or(false),
            is_megagroup: channel.megagroup.unwrap_or(false),
            is_gigagroup: channel.gigagroup.unwrap_or(false),
            is_forum: channel.forum.unwrap_or(false),
            is_creator: channel.creator.unwrap_or(false),
            is_left: channel.left.unwrap_or(false),
            is_verified: channel.verified.unwrap_or(false),
            is_restricted: channel.restricted.unwrap_or(false),
            admin_rights: if channel.admin_rights.is_some() { 1 } else { 0 },
            banned_rights: if channel.banned_rights.is_some() {
                1
            } else {
                0
            },
            default_banned_rights: if channel.default_banned_rights.is_some() {
                1
            } else {
                0
            },
            raw_data: Some(chat_value.encode_to_vec()),
            updated_at,
        }),
        chat::Kind::ChannelForbidden(channel) => Some(LocalChannel {
            app_id: 0,
            channel_id: channel.id,
            access_hash: channel.access_hash,
            title: channel.title.clone(),
            username: None,
            photo_id: None,
            photo_stripped: None,
            date: 0,
            participants_count: None,
            is_broadcast: channel.broadcast.unwrap_or(false),
            is_megagroup: channel.megagroup.unwrap_or(false),
            is_gigagroup: false,
            is_forum: false,
            is_creator: false,
            is_left: true,
            is_verified: false,
            is_restricted: true,
            admin_rights: 0,
            banned_rights: 0,
            default_banned_rights: 0,
            raw_data: Some(chat_value.encode_to_vec()),
            updated_at,
        }),
        _ => None,
    }
}

fn decode_message_reaction_counts(payload: Option<&Vec<u8>>) -> Vec<ReactionCount> {
    payload
        .and_then(|bytes| MessageReactions::decode(bytes.as_slice()).ok())
        .and_then(|reactions| match reactions.kind {
            Some(message_reactions::Kind::MessageReactions(value)) => Some(value.results),
            _ => None,
        })
        .unwrap_or_default()
}

fn encode_message_reaction_counts(results: Vec<ReactionCount>) -> Vec<u8> {
    MessageReactions {
        kind: Some(message_reactions::Kind::MessageReactions(
            MessageReactionsCtor {
                min: None,
                can_see_list: None,
                reactions_as_tags: None,
                results,
                recent_reactions: Vec::new(),
                top_reactors: Vec::new(),
            },
        )),
    }
    .encode_to_vec()
}

fn apply_reaction_delta(results: &mut Vec<ReactionCount>, reaction: &Reaction, delta: i32) {
    if delta == 0 {
        return;
    }
    let index = results.iter().position(|entry| {
        matches!(
            entry.kind.as_ref(),
            Some(reaction_count::Kind::ReactionCount(inner))
                if inner.reaction.as_ref() == Some(reaction)
        )
    });
    if let Some(index) = index {
        let mut remove = false;
        if let Some(reaction_count::Kind::ReactionCount(inner)) = results[index].kind.as_mut() {
            inner.count = inner.count.saturating_add(delta);
            remove = inner.count <= 0;
        }
        if remove {
            results.remove(index);
        }
        return;
    }
    if delta > 0 {
        results.push(ReactionCount {
            kind: Some(reaction_count::Kind::ReactionCount(ReactionCountCtor {
                chosen_order: None,
                reaction: Some(reaction.clone()),
                count: delta,
            })),
        });
    }
}

fn make_default_local_user(user_id: i64) -> LocalUser {
    LocalUser {
        app_id: 0,
        user_id,
        access_hash: 0,
        first_name: String::new(),
        last_name: String::new(),
        username: None,
        phone: None,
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
        updated_at: now_seconds(),
    }
}

async fn upsert_user_with_patch_if_changed<F>(
    storage: &dyn UpdatesStorage,
    user_id: i64,
    mut patch: F,
) -> std::result::Result<Option<LocalUser>, SdkError>
where
    F: FnMut(&mut LocalUser) -> bool,
{
    let mut user = storage
        .get_user(user_id)
        .await?
        .unwrap_or_else(|| make_default_local_user(user_id));
    if !patch(&mut user) {
        return Ok(None);
    }
    storage.upsert_users(std::slice::from_ref(&user)).await?;
    Ok(Some(user))
}

async fn apply_user_touch_update(
    storage: &dyn UpdatesStorage,
    user_id: i64,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if user_id <= 0 {
        return Ok(Vec::new());
    }
    let Some(mut user) = storage.get_user(user_id).await? else {
        return Ok(Vec::new());
    };
    user.updated_at = now_seconds();
    storage.upsert_users(std::slice::from_ref(&user)).await?;
    Ok(Vec::new())
}

async fn apply_dialog_touch_from_peer(
    storage: &dyn UpdatesStorage,
    peer_value: Option<&im_protocol::protocol::Peer>,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let Some((peer_type, peer_id)) = extract_peer_coords(peer_value) else {
        return Ok(Vec::new());
    };
    apply_dialog_touch_update(storage, peer_type, peer_id).await
}

async fn apply_dialog_touch_update(
    storage: &dyn UpdatesStorage,
    peer_type: i32,
    peer_id: i64,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if peer_type <= 0 || peer_id <= 0 {
        return Ok(Vec::new());
    }
    if let Some(dialog) = mutate_dialog_by_coords(storage, peer_type, peer_id, |dialog| {
        dialog.updated_at = now_seconds();
    })
    .await?
    {
        Ok(vec![SdkUpdate::DialogUpdated { dialog }])
    } else {
        Ok(Vec::new())
    }
}

async fn apply_peer_located_touch_update(
    storage: &dyn UpdatesStorage,
    peers: &[im_protocol::protocol::PeerLocated],
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let mut touched = BTreeSet::new();
    for peer in peers {
        if let Some((peer_type, peer_id)) = extract_peer_located_coords(peer) {
            touched.insert((peer_type, peer_id));
        }
    }

    let mut events = Vec::new();
    for (peer_type, peer_id) in touched {
        events.extend(apply_dialog_touch_update(storage, peer_type, peer_id).await?);
    }
    Ok(events)
}

async fn apply_group_call_participants_touch_update(
    storage: &dyn UpdatesStorage,
    participants: &[im_protocol::protocol::GroupCallParticipant],
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let mut user_ids = BTreeSet::new();
    let mut dialog_peers = BTreeSet::new();
    for participant in participants {
        let Some((peer_type, peer_id)) = extract_group_call_participant_coords(participant) else {
            continue;
        };
        dialog_peers.insert((peer_type, peer_id));
        if peer_type == 1 {
            user_ids.insert(peer_id);
        }
    }

    for user_id in user_ids {
        apply_user_touch_update(storage, user_id).await?;
    }

    let mut events = Vec::new();
    for (peer_type, peer_id) in dialog_peers {
        events.extend(apply_dialog_touch_update(storage, peer_type, peer_id).await?);
    }
    Ok(events)
}

async fn apply_group_call_connection_update(
    storage: &dyn UpdatesStorage,
    params: Option<&DataJson>,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let Some(call_id) = extract_group_call_connection_call_id(params) else {
        return Ok(Vec::new());
    };
    apply_dialog_touch_update(storage, 3, call_id).await
}

async fn apply_phone_call_user_touch_update(
    storage: &dyn UpdatesStorage,
    phone_call: Option<&im_protocol::protocol::PhoneCall>,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    for user_id in extract_phone_call_user_ids(phone_call) {
        apply_user_touch_update(storage, user_id).await?;
    }
    Ok(Vec::new())
}

async fn apply_phone_call_signaling_data_update(
    storage: &dyn UpdatesStorage,
    phone_call_id: i64,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    if phone_call_id <= 0 {
        return Ok(Vec::new());
    }

    let dialog_coords = collect_dialog_coords_for_scan(storage).await?;
    if dialog_coords.is_empty() {
        return Ok(Vec::new());
    }

    let mut touched_dialogs = BTreeSet::new();
    for (peer_type, peer_id) in dialog_coords {
        let mut cursor = 0_i64;
        let page_size = 200usize;

        loop {
            let messages = storage
                .get_messages_forward(peer_type, peer_id, cursor, page_size)
                .await?;
            if messages.is_empty() {
                break;
            }

            if messages
                .iter()
                .any(|message| extract_message_phone_call_id(message) == Some(phone_call_id))
            {
                touched_dialogs.insert((peer_type, peer_id));
                break;
            }

            cursor = messages
                .last()
                .map(|message| message.message_id)
                .unwrap_or(cursor);
            if messages.len() < page_size {
                break;
            }
        }
    }

    let mut events = Vec::new();
    for (peer_type, peer_id) in touched_dialogs {
        events.extend(apply_dialog_touch_update(storage, peer_type, peer_id).await?);
    }
    Ok(events)
}

fn extract_group_call_connection_call_id(params: Option<&DataJson>) -> Option<i64> {
    let raw = match params?.kind.as_ref()? {
        data_json::Kind::DataJson(value) => value.data.trim(),
    };
    if raw.is_empty() {
        return None;
    }

    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    find_group_call_connection_call_id_in_json(&value)
}

fn find_group_call_connection_call_id_in_json(value: &serde_json::Value) -> Option<i64> {
    const CALL_ID_KEYS: [&str; 4] = [
        "call_id",
        "group_call_id",
        "conference_call_id",
        "conferenceCallId",
    ];

    match value {
        serde_json::Value::Object(map) => {
            for key in CALL_ID_KEYS {
                if let Some(call_id) = map.get(key).and_then(parse_positive_i64_json_value) {
                    return Some(call_id);
                }
            }
            for nested in map.values() {
                if let Some(call_id) = find_group_call_connection_call_id_in_json(nested) {
                    return Some(call_id);
                }
            }
            None
        }
        serde_json::Value::Array(items) => items
            .iter()
            .find_map(find_group_call_connection_call_id_in_json),
        _ => None,
    }
}

fn parse_positive_i64_json_value(value: &serde_json::Value) -> Option<i64> {
    match value {
        serde_json::Value::Number(number) => number.as_i64().filter(|id| *id > 0),
        serde_json::Value::String(text) => text.parse::<i64>().ok().filter(|id| *id > 0),
        _ => None,
    }
}

fn extract_peer_app_id(peer_value: Option<&im_protocol::protocol::Peer>) -> i64 {
    match peer_value.and_then(|peer| peer.kind.as_ref()) {
        Some(peer::Kind::PeerUser(value)) => value.app_id.unwrap_or(0),
        Some(peer::Kind::PeerChat(value)) => value.app_id.unwrap_or(0),
        Some(peer::Kind::PeerChannel(value)) => value.app_id.unwrap_or(0),
        _ => 0,
    }
}

fn extract_user_id(peer_value: Option<&im_protocol::protocol::Peer>) -> Option<i64> {
    match peer_value?.kind.as_ref() {
        Some(peer::Kind::PeerUser(value)) => Some(value.user_id),
        _ => None,
    }
}

fn extract_bot_business_connection_user_id(
    connection: Option<&im_protocol::protocol::BotBusinessConnection>,
) -> Option<i64> {
    match connection?.kind.as_ref()? {
        bot_business_connection::Kind::BotBusinessConnection(value) => Some(value.user_id),
    }
}

fn extract_peer_located_coords(
    peer_located_value: &im_protocol::protocol::PeerLocated,
) -> Option<(i32, i64)> {
    match peer_located_value.kind.as_ref()? {
        peer_located::Kind::PeerLocated(value) => extract_peer_coords(value.peer.as_ref()),
        peer_located::Kind::PeerSelfLocated(_) => None,
    }
}

fn extract_group_call_participant_coords(
    participant: &im_protocol::protocol::GroupCallParticipant,
) -> Option<(i32, i64)> {
    match participant.kind.as_ref()? {
        group_call_participant::Kind::GroupCallParticipant(value) => {
            extract_peer_coords(value.peer.as_ref())
        }
    }
}

fn extract_phone_call_user_ids(phone_call: Option<&im_protocol::protocol::PhoneCall>) -> Vec<i64> {
    let mut user_ids = BTreeSet::new();
    let Some(phone_call) = phone_call else {
        return Vec::new();
    };

    match phone_call.kind.as_ref() {
        Some(phone_call::Kind::PhoneCallWaiting(value)) => {
            if value.admin_id > 0 {
                user_ids.insert(value.admin_id);
            }
            if value.participant_id > 0 {
                user_ids.insert(value.participant_id);
            }
        }
        Some(phone_call::Kind::PhoneCallRequested(value)) => {
            if value.admin_id > 0 {
                user_ids.insert(value.admin_id);
            }
            if value.participant_id > 0 {
                user_ids.insert(value.participant_id);
            }
        }
        Some(phone_call::Kind::PhoneCallAccepted(value)) => {
            if value.admin_id > 0 {
                user_ids.insert(value.admin_id);
            }
            if value.participant_id > 0 {
                user_ids.insert(value.participant_id);
            }
        }
        Some(phone_call::Kind::PhoneCall(value)) => {
            if value.admin_id > 0 {
                user_ids.insert(value.admin_id);
            }
            if value.participant_id > 0 {
                user_ids.insert(value.participant_id);
            }
        }
        Some(phone_call::Kind::PhoneCallEmpty(_))
        | Some(phone_call::Kind::PhoneCallDiscarded(_))
        | None => {}
    }

    user_ids.into_iter().collect()
}

fn extract_message_phone_call_id(message: &LocalMessage) -> Option<i64> {
    if let Some(action_data) = message.action_data.as_ref() {
        if let Ok(action) = MessageAction::decode(action_data.as_slice()) {
            if let Some(message_action::Kind::MessageActionPhoneCall(value)) = action.kind.as_ref()
            {
                if value.call_id > 0 {
                    return Some(value.call_id);
                }
            }
        }
    }

    let raw_data = message.raw_data.as_ref()?;
    let service = MessageServiceCtor::decode(raw_data.as_slice()).ok()?;
    let action = service.action.as_ref()?;
    match action.kind.as_ref()? {
        message_action::Kind::MessageActionPhoneCall(value) if value.call_id > 0 => {
            Some(value.call_id)
        }
        _ => None,
    }
}

fn user_status_from_proto(status: &im_protocol::protocol::UserStatus) -> UserStatus {
    match status.kind.as_ref() {
        Some(user_status::Kind::UserStatusOnline(value)) => UserStatus::Online {
            expires: i64::from(value.expires),
        },
        Some(user_status::Kind::UserStatusOffline(value)) => UserStatus::Offline {
            was_online: i64::from(value.was_online),
        },
        Some(user_status::Kind::UserStatusRecently(_)) => UserStatus::Recently,
        Some(user_status::Kind::UserStatusLastWeek(_)) => UserStatus::LastWeek,
        Some(user_status::Kind::UserStatusLastMonth(_)) => UserStatus::LastMonth,
        Some(user_status::Kind::UserStatusEmpty(_)) | None => UserStatus::Empty,
    }
}

async fn apply_difference_messages(
    storage: &dyn UpdatesStorage,
    new_messages: &[UkMessage],
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    Ok(apply_difference_messages_with_report(
        storage,
        new_messages,
        DifferenceApplyContext::default(),
    )
    .await?
    .events)
}

async fn apply_difference_messages_with_report(
    storage: &dyn UpdatesStorage,
    new_messages: &[UkMessage],
    context: DifferenceApplyContext,
) -> std::result::Result<DifferenceApplyReport, SdkError> {
    let mut report = DifferenceApplyReport::default();
    for message in new_messages {
        apply_legacy_difference_message(storage, message, context, &mut report).await?;
    }
    Ok(report)
}

/// Preserves legacy peer normalization and pending-send reconciliation.
async fn apply_legacy_difference_message(
    storage: &dyn UpdatesStorage,
    message: &UkMessage,
    context: DifferenceApplyContext,
    report: &mut DifferenceApplyReport,
) -> Result<(), SdkError> {
    let Some(local_message) = local_message_from_uk(Some(message)) else {
        return Ok(());
    };
    let local_message = context.normalize_private_message(local_message);
    if let Some(events) =
        try_reconcile_difference_outgoing_message_with_pending_request(storage, &local_message)
            .await?
    {
        report.events.extend(events);
        return Ok(());
    }
    apply_difference_local_message(storage, &local_message, report).await
}

/// Stores a difference message and accounts for any known hole it covers.
async fn apply_difference_local_message(
    storage: &dyn UpdatesStorage,
    message: &LocalMessage,
    report: &mut DifferenceApplyReport,
) -> Result<(), SdkError> {
    let was_covered_by_hole = storage
        .get_holes(message.peer_type, message.peer_id)
        .await?
        .iter()
        .any(|hole| hole.hole_start <= message.message_id && hole.hole_end >= message.message_id);
    let events = apply_single_update(storage, message).await?;
    if was_covered_by_hole {
        report.closed_message_holes += 1;
    }
    report.events.extend(events);
    Ok(())
}

async fn apply_difference_encrypted_messages(
    storage: &dyn UpdatesStorage,
    new_encrypted_messages: &[EncryptedMessage],
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let mut events = Vec::new();
    for message in new_encrypted_messages {
        events.extend(apply_encrypted_message_as_new(storage, Some(message)).await?);
    }
    Ok(events)
}

async fn resolve_local_request_id_from_random_id(
    storage: &dyn UpdatesStorage,
    random_id: i64,
) -> std::result::Result<Option<i64>, SdkError> {
    if random_id <= 0 {
        return Ok(None);
    }

    let pending_requests = storage.get_pending_requests().await?;
    for pending_request in pending_requests {
        if pending_request_random_ids(&pending_request).contains(&random_id) {
            return Ok(Some(pending_request.local_request_id));
        }
    }

    Ok(None)
}

fn pending_request_random_ids(pending_request: &PendingRequest) -> Vec<i64> {
    match pending_request.method_id {
        method_id if method_id == ApiMethodId::ApiMessagesSendmessage as i32 => {
            MessagesSendMessageRequest::decode(pending_request.params_data.as_slice())
                .ok()
                .map(|request| vec![request.random_id])
                .unwrap_or_default()
        }
        method_id if method_id == ApiMethodId::ApiMessagesSendmedia as i32 => {
            MessagesSendMediaRequest::decode(pending_request.params_data.as_slice())
                .ok()
                .map(|request| vec![request.random_id])
                .unwrap_or_default()
        }
        method_id if method_id == ApiMethodId::ApiMessagesForwardmessages as i32 => {
            MessagesForwardMessagesRequest::decode(pending_request.params_data.as_slice())
                .ok()
                .map(|request| request.random_id)
                .unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

async fn try_reconcile_difference_outgoing_message_with_pending_request(
    storage: &dyn UpdatesStorage,
    server_message: &LocalMessage,
) -> std::result::Result<Option<Vec<SdkUpdate>>, SdkError> {
    if !server_message.is_outgoing {
        return Ok(None);
    }

    let server_text = server_message.message_text.as_deref().unwrap_or_default();
    if server_text.is_empty() {
        return Ok(None);
    }

    let pending_requests = storage.get_pending_requests().await?;
    for pending_request in pending_requests {
        let Some((peer_type, peer_id, pending_text)) =
            pending_request_send_message_signature(&pending_request)
        else {
            continue;
        };
        if peer_type != server_message.peer_type
            || peer_id != server_message.peer_id
            || pending_text != server_text
        {
            continue;
        }

        let Some(local_pending_message) = storage
            .get_message_by_local_request_id(pending_request.local_request_id)
            .await?
        else {
            continue;
        };
        if !local_pending_message.is_pending
            || local_pending_message.peer_type != server_message.peer_type
            || local_pending_message.peer_id != server_message.peer_id
        {
            continue;
        }

        let local_message_id = local_pending_message.message_id;
        let mut merged_server_message = server_message.clone();
        merged_server_message.local_request_id = Some(pending_request.local_request_id);
        merged_server_message.is_pending = false;
        merged_server_message.pending_request_status = None;

        storage.upsert_message(&merged_server_message).await?;
        if local_message_id != merged_server_message.message_id {
            storage
                .delete_messages(
                    merged_server_message.peer_type,
                    merged_server_message.peer_id,
                    std::slice::from_ref(&local_message_id),
                )
                .await?;
        }
        storage
            .update_dialog_top_message(
                merged_server_message.peer_type,
                merged_server_message.peer_id,
                merged_server_message.message_id,
                merged_server_message.date,
            )
            .await?;

        return Ok(Some(vec![SdkUpdate::MessageSentSuccess {
            local_request_id: pending_request.local_request_id,
            local_message_id,
            server_message: merged_server_message,
        }]));
    }

    Ok(None)
}

fn pending_request_send_message_signature(
    pending_request: &PendingRequest,
) -> Option<(i32, i64, String)> {
    if pending_request.method_id != ApiMethodId::ApiMessagesSendmessage as i32 {
        return None;
    }
    let request =
        MessagesSendMessageRequest::decode(pending_request.params_data.as_slice()).ok()?;
    let (peer_type, peer_id) = extract_input_peer_coords(request.peer.as_ref())?;
    Some((peer_type, peer_id, request.message))
}

fn extract_input_peer_coords(
    peer_value: Option<&im_protocol::protocol::InputPeer>,
) -> Option<(i32, i64)> {
    let peer_value = peer_value?;
    match peer_value.kind.as_ref() {
        Some(input_peer::Kind::InputPeerUser(value)) => Some((1, value.user_id)),
        Some(input_peer::Kind::InputPeerChat(value)) => Some((2, value.chat_id)),
        Some(input_peer::Kind::InputPeerChannel(value)) => Some((3, value.channel_id)),
        _ => None,
    }
}

async fn apply_uk_message_as_new(
    storage: &dyn UpdatesStorage,
    message: Option<&UkMessage>,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let Some(local_message) = local_message_from_uk(message) else {
        return Ok(Vec::new());
    };
    apply_single_update(storage, &local_message).await
}

async fn apply_uk_message_as_new_with_difference_context(
    storage: &dyn UpdatesStorage,
    message: Option<&UkMessage>,
    context: DifferenceApplyContext,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let Some(local_message) = local_message_from_uk(message) else {
        return Ok(Vec::new());
    };
    let local_message = context.normalize_private_message(local_message);
    apply_single_update(storage, &local_message).await
}

async fn apply_typed_update_with_difference_context(
    storage: &dyn UpdatesStorage,
    update: &UkUpdate,
    context: DifferenceApplyContext,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateNewMessage(value)) => {
            apply_uk_message_as_new_with_difference_context(
                storage,
                value.message.as_ref(),
                context,
            )
            .await
        }
        Some(uk_update::Kind::UpdateNewScheduledMessage(value)) => {
            apply_uk_message_as_new_with_difference_context(
                storage,
                value.message.as_ref(),
                context,
            )
            .await
        }
        Some(uk_update::Kind::UpdateQuickReplyMessage(value)) => {
            apply_uk_message_as_new_with_difference_context(
                storage,
                value.message.as_ref(),
                context,
            )
            .await
        }
        Some(uk_update::Kind::UpdateBotNewBusinessMessage(value)) => {
            apply_uk_message_as_new_with_difference_context(
                storage,
                value.message.as_ref(),
                context,
            )
            .await
        }
        _ => apply_typed_update(storage, update).await,
    }
}

async fn apply_encrypted_message_as_new(
    storage: &dyn UpdatesStorage,
    message: Option<&EncryptedMessage>,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let Some(local_message) = local_message_from_encrypted(message) else {
        return Ok(Vec::new());
    };
    apply_single_update(storage, &local_message).await
}

async fn apply_group_call_message_as_new(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateGroupCallMessageCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let Some(local_message) = local_message_from_group_call_update(update) else {
        return Ok(Vec::new());
    };
    apply_single_update(storage, &local_message).await
}

async fn apply_group_call_encrypted_message_as_new(
    storage: &dyn UpdatesStorage,
    update: &im_protocol::protocol::UpdateGroupCallEncryptedMessageCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let Some(local_message) = local_message_from_group_call_encrypted_update(update) else {
        return Ok(Vec::new());
    };
    apply_single_update(storage, &local_message).await
}

fn local_new_message_from_typed_update(update: &UkUpdate) -> Option<LocalMessage> {
    match update.kind.as_ref()? {
        uk_update::Kind::UpdateNewMessage(value) => local_message_from_uk(value.message.as_ref()),
        uk_update::Kind::UpdateNewScheduledMessage(value) => {
            local_message_from_uk(value.message.as_ref())
        }
        uk_update::Kind::UpdateQuickReplyMessage(value) => {
            local_message_from_uk(value.message.as_ref())
        }
        uk_update::Kind::UpdateBotNewBusinessMessage(value) => {
            local_message_from_uk(value.message.as_ref())
        }
        uk_update::Kind::UpdateGroupCallMessage(value) => {
            local_message_from_group_call_update(value)
        }
        uk_update::Kind::UpdateGroupCallEncryptedMessage(value) => {
            local_message_from_group_call_encrypted_update(value)
        }
        _ => None,
    }
}

async fn apply_uk_message_as_edit(
    storage: &dyn UpdatesStorage,
    message: Option<&UkMessage>,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let Some(local_message) = local_message_from_uk(message) else {
        return Ok(Vec::new());
    };

    storage.upsert_message(&local_message).await?;
    storage
        .update_dialog_top_message(
            local_message.peer_type,
            local_message.peer_id,
            local_message.message_id,
            local_message.date,
        )
        .await?;

    Ok(vec![SdkUpdate::MessageEdited {
        message: local_message,
    }])
}

fn local_message_from_uk(message: Option<&UkMessage>) -> Option<LocalMessage> {
    let message = message?;
    match message.kind.as_ref() {
        Some(uk_message::Kind::Message(inner)) => {
            let (peer_type, peer_id) = extract_peer_coords(inner.peer_id.as_ref())?;
            Some(LocalMessage::from_proto(inner, peer_type, peer_id))
        }
        Some(uk_message::Kind::MessageService(inner)) => service_to_local_message(inner),
        Some(uk_message::Kind::MessageZymix(inner)) => {
            let (peer_type, peer_id) = extract_peer_coords(inner.peer_id.as_ref())?;
            let app_id = extract_peer_app_id(inner.peer_id.as_ref());
            let (from_id_type, from_id) =
                extract_peer_coords(inner.from_id.as_ref()).unwrap_or((0, 0));
            Some(LocalMessage {
                app_id,
                message_id: i64::from(inner.id),
                peer_type,
                peer_id,
                from_id_type,
                from_id,
                date: i64::from(inner.date),
                message_text: if inner.payload.is_empty() {
                    None
                } else {
                    Some(inner.payload.clone())
                },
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
                raw_data: Some(inner.encode_to_vec()),
                created_at: now_seconds(),
            })
        }
        _ => None,
    }
}

fn local_message_from_encrypted(message: Option<&EncryptedMessage>) -> Option<LocalMessage> {
    let message = message?;
    match message.kind.as_ref()? {
        encrypted_message::Kind::EncryptedMessage(value) => {
            let raw_data = message.encode_to_vec();
            let protocol_hint = encrypted_payload_protocol_hint(&value.bytes);
            let message_id = normalize_message_id(
                value.random_id,
                i64::from(value.chat_id),
                raw_data.as_slice(),
            );
            Some(make_synthetic_local_message(
                2,
                i64::from(value.chat_id),
                message_id,
                i64::from(value.date),
                Some(format!(
                    "[encrypted:{}:{} bytes]",
                    protocol_hint,
                    value.bytes.len()
                )),
                0,
                0,
                true,
                false,
                Some(raw_data),
            ))
        }
        encrypted_message::Kind::EncryptedMessageService(value) => {
            let raw_data = message.encode_to_vec();
            let protocol_hint = encrypted_payload_protocol_hint(&value.bytes);
            let message_id = normalize_message_id(
                value.random_id,
                i64::from(value.chat_id),
                raw_data.as_slice(),
            );
            Some(make_synthetic_local_message(
                2,
                i64::from(value.chat_id),
                message_id,
                i64::from(value.date),
                Some(format!(
                    "[encrypted_service:{}:{} bytes]",
                    protocol_hint,
                    value.bytes.len()
                )),
                0,
                0,
                true,
                true,
                Some(raw_data),
            ))
        }
    }
}

fn encrypted_payload_protocol_hint(payload: &[u8]) -> &'static str {
    if payload.first().copied() == Some(0xE2) {
        "new_e2ee"
    } else {
        "legacy"
    }
}

fn local_message_from_group_call_update(
    update: &im_protocol::protocol::UpdateGroupCallMessageCtor,
) -> Option<LocalMessage> {
    let call_id = extract_input_group_call_peer_hint(update.call.as_ref())?;
    if call_id <= 0 {
        return None;
    }
    let message = update.message.as_ref()?;
    let group_call_message::Kind::GroupCallMessage(group_call_message) = message.kind.as_ref()?;

    let (from_id_type, from_id) =
        extract_peer_coords(group_call_message.from_id.as_ref()).unwrap_or_default();
    let raw_data = message.encode_to_vec();
    let message_id = normalize_message_id(
        i64::from(group_call_message.id),
        call_id,
        raw_data.as_slice(),
    );

    Some(make_synthetic_local_message(
        3,
        call_id,
        message_id,
        i64::from(group_call_message.date),
        extract_text_with_entities_text(group_call_message.message.as_ref())
            .or_else(|| Some("[group_call]".to_string())),
        from_id_type,
        from_id,
        false,
        false,
        Some(raw_data),
    ))
}

fn local_message_from_group_call_encrypted_update(
    update: &im_protocol::protocol::UpdateGroupCallEncryptedMessageCtor,
) -> Option<LocalMessage> {
    let call_id = extract_input_group_call_peer_hint(update.call.as_ref())?;
    if call_id <= 0 {
        return None;
    }
    let (from_id_type, from_id) = extract_peer_coords(update.from_id.as_ref()).unwrap_or_default();
    let message_id = synthesize_positive_message_id(call_id, update.encrypted_message.as_slice());

    Some(make_synthetic_local_message(
        3,
        call_id,
        message_id,
        now_seconds(),
        Some(format!(
            "[group_call_encrypted:{} bytes]",
            update.encrypted_message.len()
        )),
        from_id_type,
        from_id,
        true,
        false,
        Some(update.encrypted_message.clone()),
    ))
}

/// Initializes a synthetic message from the protocol event's original fields.
#[expect(
    clippy::too_many_arguments,
    reason = "Keeps the message and sender fields explicit across four event constructors"
)]
fn make_synthetic_local_message(
    peer_type: i32,
    peer_id: i64,
    message_id: i64,
    date: i64,
    message_text: Option<String>,
    from_id_type: i32,
    from_id: i64,
    is_e2e: bool,
    is_service: bool,
    raw_data: Option<Vec<u8>>,
) -> LocalMessage {
    LocalMessage {
        app_id: 0,
        message_id,
        peer_type,
        peer_id,
        from_id_type,
        from_id,
        date,
        message_text,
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
        is_e2e,
        is_pending: false,
        is_service,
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
        raw_data,
        created_at: now_seconds(),
    }
}

fn normalize_message_id(message_id: i64, seed: i64, payload: &[u8]) -> i64 {
    if message_id > 0 {
        message_id
    } else {
        synthesize_positive_message_id(seed, payload)
    }
}

fn synthesize_positive_message_id(seed: i64, payload: &[u8]) -> i64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    seed.hash(&mut hasher);
    payload.hash(&mut hasher);
    let hashed = (hasher.finish() & (i64::MAX as u64)) as i64;
    if hashed > 0 {
        hashed
    } else {
        1
    }
}

fn synthesize_positive_message_id_with_context(seed: i64, payload: &[u8], context: &str) -> i64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    seed.hash(&mut hasher);
    payload.hash(&mut hasher);
    context.hash(&mut hasher);
    let hashed = (hasher.finish() & (i64::MAX as u64)) as i64;
    if hashed > 0 {
        hashed
    } else {
        1
    }
}

fn extract_text_with_entities_text(
    text: Option<&im_protocol::protocol::TextWithEntities>,
) -> Option<String> {
    match text?.kind.as_ref()? {
        text_with_entities::Kind::TextWithEntities(value) => Some(value.text.clone()),
    }
}

fn service_to_local_message(service: &MessageServiceCtor) -> Option<LocalMessage> {
    let (peer_type, peer_id) = extract_peer_coords(service.peer_id.as_ref())?;
    let app_id = extract_peer_app_id(service.peer_id.as_ref());
    let (from_id_type, from_id) = extract_peer_coords(service.from_id.as_ref()).unwrap_or((0, 0));
    Some(LocalMessage {
        app_id,
        message_id: i64::from(service.id),
        peer_type,
        peer_id,
        from_id_type,
        from_id,
        date: i64::from(service.date),
        message_text: None,
        media_type: 0,
        media_data: None,
        reply_to_msg_id: None,
        reply_to_peer_id: None,
        reply_to_type: None,
        fwd_from_data: None,
        entities_data: None,
        reply_markup_data: None,
        is_outgoing: service.out.unwrap_or(false),
        is_mentioned: service.mentioned.unwrap_or(false),
        is_media_unread: service.media_unread.unwrap_or(false),
        is_silent: service.silent.unwrap_or(false),
        is_post: service.post.unwrap_or(false),
        is_pinned: false,
        is_e2e: false,
        is_pending: false,
        is_service: true,
        edit_date: None,
        views: None,
        forwards: None,
        grouped_id: None,
        post_author: None,
        via_bot_id: None,
        ttl_period: service.ttl_period,
        reactions_data: service.action.as_ref().map(Message::encode_to_vec),
        replies_data: service.reactions.as_ref().map(Message::encode_to_vec),
        action_type: service.action.as_ref().map(|_| 1),
        action_data: service.action.as_ref().map(Message::encode_to_vec),
        local_request_id: None,
        pending_request_status: None,
        raw_data: Some(service.encode_to_vec()),
        created_at: now_seconds(),
    })
}

fn now_seconds() -> i64 {
    (crate::utils::current_timestamp_ms() / 1000) as i64
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
