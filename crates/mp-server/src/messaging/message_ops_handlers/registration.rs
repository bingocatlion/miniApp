//! Per-RPC-area registration of the message-op handlers.
//!
//! `register_message_op_handlers_with_manager_and_billing` composes these functions in the original
//! order, so the produced `(MethodMeta, handler)` list is identical to the former single function.

use super::*;

/// Repositories and services shared by the per-area handler registration functions.
pub(super) struct MessageOpHandlerDeps {
    /// Injected `admin_log` dependency.
    pub(super) admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
    /// Injected `updates_manager` dependency.
    pub(super) updates_manager: Arc<UpdatesManager>,
    /// Injected `feed_repo` dependency.
    pub(super) feed_repo: Arc<dyn FeedInteractionRepository>,
    /// Injected `message_repo` dependency.
    pub(super) message_repo: Arc<dyn MessageRepository>,
    /// Injected `chat_repo` dependency.
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    /// Injected `chat_participant_repo` dependency.
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    /// Injected `channel_repo` dependency.
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    /// Injected `channel_participant_repo` dependency.
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    /// Injected `connection_manager` dependency.
    pub(super) connection_manager: Arc<ConnectionManager>,
    /// Injected `contact_repo` dependency.
    pub(super) contact_repo: Arc<dyn ContactRepository>,
    /// Injected `user_repo` dependency.
    pub(super) user_repo: Arc<dyn UserRepository>,
    /// Injected `dialog_repo` dependency.
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    /// Injected `tenant_app_mappings` dependency.
    pub(super) tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    /// Injected `billing_checker` dependency.
    pub(super) billing_checker: Arc<dyn BillingChecker>,
}

/// One registry entry: method metadata plus the boxed RPC handler.
pub(super) type MessageOpHandlerEntry = (MethodMeta, Box<dyn RpcHandler>);

/// Registers the message mutation (delete/edit/pin/reaction) handlers.
///
/// Methods (in order): `messages.deleteMessages`, `messages.editMessage`, `messages.updatePinnedMessage`, `messages.sendReaction`, `channels.deleteMessages`.
pub(super) fn register_message_mutation_handlers(
    entries: &mut Vec<MessageOpHandlerEntry>,
    deps: &MessageOpHandlerDeps,
) {
    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesDeletemessages as i32,
            name: "messages.deleteMessages".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: Some(REVOKE_TIME_LIMIT_SECS),
        },
        Box::new(
            DeleteMessagesHandler::new_with_manager_and_chat_participants(
                Arc::clone(&deps.admin_log),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.dialog_repo),
                Arc::clone(&deps.updates_manager),
                Arc::clone(&deps.chat_participant_repo),
            ),
        ),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesEditmessage as i32,
            name: "messages.editMessage".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesEditMessageNotImplementedHandler),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesUpdatepinnedmessage as i32,
            name: "messages.updatePinnedMessage".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(UpdatePinnedMessageHandler::new(Arc::clone(&deps.admin_log))),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesSendreaction as i32,
            name: "messages.sendReaction".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesSendReactionNotImplementedHandler),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiChannelsDeletemessages as i32,
            name: "channels.deleteMessages".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: Some(REVOKE_TIME_LIMIT_SECS),
        },
        Box::new(ChannelsDeleteMessagesHandler::new_with_repositories(
            Arc::clone(&deps.admin_log),
            Arc::clone(&deps.message_repo),
            Arc::clone(&deps.dialog_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
            Arc::clone(&deps.updates_manager),
        )),
    ));
}

/// Registers the message query (getMessages/views/chats/dialogs/history/replies/mentions/locations) handlers.
///
/// Methods (in order): `messages.getMessages`, `messages.getMessagesViews`, `messages.getChats`, `messages.getDialogs`, `messages.getHistory`, `messages.getReplies`, `messages.getUnreadMentions`, `messages.getRecentLocations`.
pub(super) fn register_message_query_handlers(
    entries: &mut Vec<MessageOpHandlerEntry>,
    deps: &MessageOpHandlerDeps,
) {
    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetmessages as i32,
            name: "messages.getMessages".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetMessagesHandler::new(
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
            Arc::clone(&deps.message_repo),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetmessagesviews as i32,
            name: "messages.getMessagesViews".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetMessagesViewsHandler::new(
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.chat_participant_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
            Arc::clone(&deps.message_repo),
            Arc::clone(&deps.tenant_app_mappings),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetchats as i32,
            name: "messages.getChats".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetChatsHandler::new(Arc::clone(&deps.chat_repo))),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetdialogs as i32,
            name: "messages.getDialogs".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetDialogsHandler::new(
            Arc::clone(&deps.dialog_repo),
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
            Arc::clone(&deps.message_repo),
            Arc::clone(&deps.tenant_app_mappings),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGethistory as i32,
            name: "messages.getHistory".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetHistoryHandler::new(
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.chat_participant_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
            Arc::clone(&deps.message_repo),
            Arc::clone(&deps.tenant_app_mappings),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetreplies as i32,
            name: "messages.getReplies".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetRepliesHandler::new(
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.chat_participant_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
            Arc::clone(&deps.message_repo),
            Arc::clone(&deps.tenant_app_mappings),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetunreadmentions as i32,
            name: "messages.getUnreadMentions".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetUnreadMentionsHandler::new(
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.chat_participant_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
            Arc::clone(&deps.message_repo),
            Arc::clone(&deps.tenant_app_mappings),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetrecentlocations as i32,
            name: "messages.getRecentLocations".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetRecentLocationsHandler::new(
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.chat_participant_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
            Arc::clone(&deps.message_repo),
            Arc::clone(&deps.tenant_app_mappings),
        )),
    ));
}

/// Registers the sticker, emoji and peer-settings handlers.
///
/// Methods (in order): `messages.searchStickerSets`, `messages.getOldFeaturedStickers`, `messages.getArchivedStickers`, `messages.readFeaturedStickers`, `messages.getMaskStickers`, `messages.getEmojiStickers`, `messages.getFeaturedEmojiStickers`, `messages.getCustomEmojiDocuments`, `messages.getEmojiGroups`, `messages.getEmojiStatusGroups`, `messages.getEmojiProfilePhotoGroups`, `messages.searchCustomEmoji`, `messages.getPeerSettings`.
pub(super) fn register_sticker_emoji_handlers(
    entries: &mut Vec<MessageOpHandlerEntry>,
    _deps: &MessageOpHandlerDeps,
) {
    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesSearchstickersets as i32,
            name: "messages.searchStickerSets".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesSearchStickerSetsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetoldfeaturedstickers as i32,
            name: "messages.getOldFeaturedStickers".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetOldFeaturedStickersHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetarchivedstickers as i32,
            name: "messages.getArchivedStickers".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetArchivedStickersHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesReadfeaturedstickers as i32,
            name: "messages.readFeaturedStickers".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesReadFeaturedStickersHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetmaskstickers as i32,
            name: "messages.getMaskStickers".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetMaskStickersHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetemojistickers as i32,
            name: "messages.getEmojiStickers".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetEmojiStickersHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetfeaturedemojistickers as i32,
            name: "messages.getFeaturedEmojiStickers".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetFeaturedEmojiStickersHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetcustomemojidocuments as i32,
            name: "messages.getCustomEmojiDocuments".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetCustomEmojiDocumentsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetemojigroups as i32,
            name: "messages.getEmojiGroups".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetEmojiGroupsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetemojistatusgroups as i32,
            name: "messages.getEmojiStatusGroups".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetEmojiStatusGroupsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetemojiprofilephotogroups as i32,
            name: "messages.getEmojiProfilePhotoGroups".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetEmojiProfilePhotoGroupsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesSearchcustomemoji as i32,
            name: "messages.searchCustomEmoji".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesSearchCustomEmojiHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetpeersettings as i32,
            name: "messages.getPeerSettings".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetPeerSettingsHandler::new()),
    ));
}

/// Registers the dialog (peer dialogs, pins, filters, folders, unread marks, saved dialogs) handlers.
///
/// Methods (in order): `messages.getPeerDialogs`, `messages.toggleDialogPin`, `messages.reorderPinnedDialogs`, `messages.getPinnedDialogs`, `messages.getDialogFilters`, `messages.getSuggestedDialogFilters`, `messages.updateDialogFilter`, `messages.updateDialogFiltersOrder`, `messages.toggleDialogFilterTags`, `folders.editPeerFolders`, `messages.markDialogUnread`, `messages.getDialogUnreadMarks`, `messages.getSavedDialogs`, `messages.getSavedDialogsByID`, `messages.getPinnedSavedDialogs`, `messages.toggleSavedDialogPin`, `messages.reorderPinnedSavedDialogs`.
pub(super) fn register_dialog_handlers(
    entries: &mut Vec<MessageOpHandlerEntry>,
    deps: &MessageOpHandlerDeps,
) {
    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetpeerdialogs as i32,
            name: "messages.getPeerDialogs".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetPeerDialogsHandler::new(
            Arc::clone(&deps.dialog_repo),
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.chat_participant_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
            Arc::clone(&deps.message_repo),
            Arc::clone(&deps.tenant_app_mappings),
        )),
    ));

    // --- regular dialog pin handlers ---

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesToggledialogpin as i32,
            name: "messages.toggleDialogPin".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesToggleDialogPinHandler::new_with_manager(
            Arc::clone(&deps.dialog_repo),
            Arc::clone(&deps.contact_repo),
            Arc::clone(&deps.updates_manager),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesReorderpinneddialogs as i32,
            name: "messages.reorderPinnedDialogs".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesReorderPinnedDialogsHandler::new_with_manager(
            Arc::clone(&deps.dialog_repo),
            Arc::clone(&deps.contact_repo),
            Arc::clone(&deps.updates_manager),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetpinneddialogs as i32,
            name: "messages.getPinnedDialogs".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetPinnedDialogsHandler::new(
            Arc::clone(&deps.dialog_repo),
            Arc::clone(&deps.contact_repo),
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.message_repo),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetdialogfilters as i32,
            name: "messages.getDialogFilters".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetDialogFiltersHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetsuggesteddialogfilters as i32,
            name: "messages.getSuggestedDialogFilters".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetSuggestedDialogFiltersHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesUpdatedialogfilter as i32,
            name: "messages.updateDialogFilter".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesUpdateDialogFilterHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesUpdatedialogfiltersorder as i32,
            name: "messages.updateDialogFiltersOrder".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesUpdateDialogFiltersOrderHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesToggledialogfiltertags as i32,
            name: "messages.toggleDialogFilterTags".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesToggleDialogFilterTagsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiFoldersEditpeerfolders as i32,
            name: "folders.editPeerFolders".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(FoldersEditPeerFoldersHandler::new_with_manager(
            Arc::clone(&deps.dialog_repo),
            Arc::clone(&deps.updates_manager),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesMarkdialogunread as i32,
            name: "messages.markDialogUnread".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesMarkDialogUnreadHandler::new_with_manager(
            Arc::clone(&deps.contact_repo),
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.chat_participant_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
            Arc::clone(&deps.updates_manager),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetdialogunreadmarks as i32,
            name: "messages.getDialogUnreadMarks".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetDialogUnreadMarksHandler::new(
            Arc::clone(&deps.contact_repo),
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.chat_participant_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetsaveddialogs as i32,
            name: "messages.getSavedDialogs".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetSavedDialogsHandler::new(
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
            Arc::clone(&deps.connection_manager),
            Arc::clone(&deps.message_repo),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetsaveddialogsbyid as i32,
            name: "messages.getSavedDialogsByID".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetSavedDialogsByIdHandler::new(
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
            Arc::clone(&deps.connection_manager),
            Arc::clone(&deps.message_repo),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetpinnedsaveddialogs as i32,
            name: "messages.getPinnedSavedDialogs".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetPinnedSavedDialogsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesTogglesaveddialogpin as i32,
            name: "messages.toggleSavedDialogPin".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesToggleSavedDialogPinHandler::new(Arc::clone(
            &deps.contact_repo,
        ))),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesReorderpinnedsaveddialogs as i32,
            name: "messages.reorderPinnedSavedDialogs".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesReorderPinnedSavedDialogsHandler::new(Arc::clone(
            &deps.contact_repo,
        ))),
    ));
}

/// Registers the reaction, sticker-set and draft handlers.
///
/// Methods (in order): `messages.getTopReactions`, `messages.getRecentReactions`, `messages.getDefaultTagReactions`, `messages.getStickerSet`, `messages.saveRecentSticker`, `messages.getAttachedStickers`, `messages.clearRecentStickers`, `messages.clearAllDrafts`, `messages.clearRecentReactions`.
pub(super) fn register_reaction_sticker_draft_handlers(
    entries: &mut Vec<MessageOpHandlerEntry>,
    _deps: &MessageOpHandlerDeps,
) {
    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGettopreactions as i32,
            name: "messages.getTopReactions".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetTopReactionsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetrecentreactions as i32,
            name: "messages.getRecentReactions".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetRecentReactionsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetdefaulttagreactions as i32,
            name: "messages.getDefaultTagReactions".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetDefaultTagReactionsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetstickerset as i32,
            name: "messages.getStickerSet".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetStickerSetHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesSaverecentsticker as i32,
            name: "messages.saveRecentSticker".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesSaveRecentStickerHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetattachedstickers as i32,
            name: "messages.getAttachedStickers".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetAttachedStickersHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesClearrecentstickers as i32,
            name: "messages.clearRecentStickers".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesClearRecentStickersHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesClearalldrafts as i32,
            name: "messages.clearAllDrafts".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesClearAllDraftsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesClearrecentreactions as i32,
            name: "messages.clearRecentReactions".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesClearRecentReactionsHandler::new()),
    ));
}

/// Registers the discussion, full-chat and read-state (readHistory/readMessageContents/setTyping) handlers.
///
/// Methods (in order): `messages.getDiscussionMessage`, `messages.readDiscussion`, `messages.readMentions`, `messages.getFullChat`, `messages.readHistory`, `channels.readHistory`, `messages.receivedMessages`, `messages.readMessageContents`, `channels.readMessageContents`, `messages.setTyping`.
pub(super) fn register_read_state_handlers(
    entries: &mut Vec<MessageOpHandlerEntry>,
    deps: &MessageOpHandlerDeps,
) {
    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetdiscussionmessage as i32,
            name: "messages.getDiscussionMessage".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetDiscussionMessageHandler::new(
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.chat_participant_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
            Arc::clone(&deps.message_repo),
            Arc::clone(&deps.tenant_app_mappings),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesReaddiscussion as i32,
            name: "messages.readDiscussion".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesReadDiscussionHandler::new(
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.chat_participant_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
            Arc::clone(&deps.tenant_app_mappings),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesReadmentions as i32,
            name: "messages.readMentions".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesReadMentionsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetfullchat as i32,
            name: "messages.getFullChat".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetFullChatHandler::new(
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.chat_participant_repo),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesReadhistory as i32,
            name: "messages.readHistory".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(
            MessagesReadHistoryHandler::new_with_manager_and_chat_participants(
                Arc::clone(&deps.dialog_repo),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.updates_manager),
                Arc::clone(&deps.chat_participant_repo),
            ),
        ),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiChannelsReadhistory as i32,
            name: "channels.readHistory".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(
            ChannelsReadHistoryHandler::new_with_manager_and_participants(
                Arc::clone(&deps.dialog_repo),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.updates_manager),
                Arc::clone(&deps.channel_participant_repo),
            ),
        ),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesReceivedmessages as i32,
            name: "messages.receivedMessages".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesReceivedMessagesHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesReadmessagecontents as i32,
            name: "messages.readMessageContents".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(
            MessagesReadMessageContentsHandler::new_with_manager_and_messages(
                Arc::clone(&deps.updates_manager),
                Arc::clone(&deps.message_repo),
            ),
        ),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiChannelsReadmessagecontents as i32,
            name: "channels.readMessageContents".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(
            ChannelsReadMessageContentsHandler::new_with_manager_and_messages(
                Arc::clone(&deps.updates_manager),
                Arc::clone(&deps.message_repo),
            ),
        ),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesSettyping as i32,
            name: "messages.setTyping".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesSetTypingHandler::new_with_manager(
            Arc::clone(&deps.updates_manager),
            Arc::clone(&deps.chat_participant_repo),
            Arc::clone(&deps.channel_participant_repo),
        )),
    ));
}

/// Registers the contacts handlers (statuses, list, import, delete, block, unblock).
///
/// Methods (in order): `contacts.getStatuses`, `contacts.getContacts`, `contacts.importContacts`, `contacts.deleteContacts`, `contacts.block`, `contacts.unblock`.
pub(super) fn register_contact_handlers(
    entries: &mut Vec<MessageOpHandlerEntry>,
    deps: &MessageOpHandlerDeps,
) {
    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiContactsGetstatuses as i32,
            name: "contacts.getStatuses".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(ContactsGetStatusesHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiContactsGetcontacts as i32,
            name: "contacts.getContacts".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(ContactsGetContactsHandler::new(Arc::clone(
            &deps.contact_repo,
        ))),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiContactsImportcontacts as i32,
            name: "contacts.importContacts".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(ContactsImportContactsHandler::new(Arc::clone(
            &deps.contact_repo,
        ))),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiContactsDeletecontacts as i32,
            name: "contacts.deleteContacts".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(ContactsDeleteContactsHandler::new(Arc::clone(
            &deps.contact_repo,
        ))),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiContactsBlock as i32,
            name: "contacts.block".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(ContactsBlockHandler::new(Arc::clone(&deps.contact_repo))),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiContactsUnblock as i32,
            name: "contacts.unblock".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(ContactsUnblockHandler::new(Arc::clone(&deps.contact_repo))),
    ));
}

/// Registers the account, photos, privacy, notify, password, phone/email verification and users.getFullUser handlers.
///
/// Methods (in order): `account.updateProfile`, `account.updateStatus`, `account.checkUsername`, `account.updateUsername`, `account.deleteAccount`, `photos.updateProfilePhoto`, `photos.uploadProfilePhoto`, `photos.uploadContactProfilePhoto`, `photos.deletePhotos`, `photos.getUserPhotos`, `account.setPrivacy`, `account.getPrivacy`, `contacts.getBlocked`, `account.updateNotifySettings`, `account.getNotifySettings`, `account.resetNotifySettings`, `account.getGlobalPrivacySettings`, `account.setGlobalPrivacySettings`, `account.getAuthorizations`, `account.resetAuthorization`, `account.getPassword`, `account.getPasswordSettings`, `account.updatePasswordSettings`, `account.getTmpPassword`, `account.confirmPasswordEmail`, `account.resendPasswordEmail`, `account.sendChangePhoneCode`, `account.changePhone`, `account.sendConfirmPhoneCode`, `account.confirmPhone`, `account.sendVerifyPhoneCode`, `account.verifyPhone`, `account.sendVerifyEmailCode`, `account.verifyEmail`, `users.getFullUser`.
pub(super) fn register_account_handlers(
    entries: &mut Vec<MessageOpHandlerEntry>,
    deps: &MessageOpHandlerDeps,
) {
    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountUpdateprofile as i32,
            name: "account.updateProfile".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountUpdateProfileHandler::new(
            Arc::clone(&deps.user_repo),
            Arc::clone(&deps.connection_manager),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountUpdatestatus as i32,
            name: "account.updateStatus".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountUpdateStatusHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountCheckusername as i32,
            name: "account.checkUsername".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountCheckUsernameHandler::new(
            Arc::clone(&deps.user_repo),
            Arc::clone(&deps.connection_manager),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountUpdateusername as i32,
            name: "account.updateUsername".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountUpdateUsernameHandler::new(
            Arc::clone(&deps.user_repo),
            Arc::clone(&deps.connection_manager),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountDeleteaccount as i32,
            name: "account.deleteAccount".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountDeleteAccountHandler::new(
            Arc::clone(&deps.user_repo),
            Arc::clone(&deps.connection_manager),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiPhotosUpdateprofilephoto as i32,
            name: "photos.updateProfilePhoto".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(PhotosUpdateProfilePhotoHandler::new(
            Arc::clone(&deps.user_repo),
            Arc::clone(&deps.connection_manager),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiPhotosUploadprofilephoto as i32,
            name: "photos.uploadProfilePhoto".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(PhotosUploadProfilePhotoHandler::new(
            Arc::clone(&deps.user_repo),
            Arc::clone(&deps.connection_manager),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiPhotosUploadcontactprofilephoto as i32,
            name: "photos.uploadContactProfilePhoto".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(PhotosUploadContactProfilePhotoHandler::new(
            Arc::clone(&deps.user_repo),
            Arc::clone(&deps.connection_manager),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiPhotosDeletephotos as i32,
            name: "photos.deletePhotos".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(PhotosDeletePhotosHandler::new(
            Arc::clone(&deps.user_repo),
            Arc::clone(&deps.connection_manager),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiPhotosGetuserphotos as i32,
            name: "photos.getUserPhotos".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(PhotosGetUserPhotosHandler::new(
            Arc::clone(&deps.user_repo),
            Arc::clone(&deps.connection_manager),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountSetprivacy as i32,
            name: "account.setPrivacy".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountSetPrivacyHandler::new(Arc::clone(
            &deps.contact_repo,
        ))),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountGetprivacy as i32,
            name: "account.getPrivacy".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountGetPrivacyHandler::new(Arc::clone(
            &deps.contact_repo,
        ))),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiContactsGetblocked as i32,
            name: "contacts.getBlocked".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(ContactsGetBlockedHandler::new(Arc::clone(
            &deps.contact_repo,
        ))),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountUpdatenotifysettings as i32,
            name: "account.updateNotifySettings".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountUpdateNotifySettingsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountGetnotifysettings as i32,
            name: "account.getNotifySettings".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountGetNotifySettingsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountResetnotifysettings as i32,
            name: "account.resetNotifySettings".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountResetNotifySettingsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountGetglobalprivacysettings as i32,
            name: "account.getGlobalPrivacySettings".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountGetGlobalPrivacySettingsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountSetglobalprivacysettings as i32,
            name: "account.setGlobalPrivacySettings".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountSetGlobalPrivacySettingsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountGetauthorizations as i32,
            name: "account.getAuthorizations".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountGetAuthorizationsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountResetauthorization as i32,
            name: "account.resetAuthorization".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountResetAuthorizationHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountGetpassword as i32,
            name: "account.getPassword".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountGetPasswordHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountGetpasswordsettings as i32,
            name: "account.getPasswordSettings".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountGetPasswordSettingsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountUpdatepasswordsettings as i32,
            name: "account.updatePasswordSettings".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountUpdatePasswordSettingsHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountGettmppassword as i32,
            name: "account.getTmpPassword".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountGetTmpPasswordHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountConfirmpasswordemail as i32,
            name: "account.confirmPasswordEmail".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountConfirmPasswordEmailHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountResendpasswordemail as i32,
            name: "account.resendPasswordEmail".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountResendPasswordEmailHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountSendchangephonecode as i32,
            name: "account.sendChangePhoneCode".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountSendChangePhoneCodeHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountChangephone as i32,
            name: "account.changePhone".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountChangePhoneHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountSendconfirmphonecode as i32,
            name: "account.sendConfirmPhoneCode".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountSendConfirmPhoneCodeHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountConfirmphone as i32,
            name: "account.confirmPhone".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountConfirmPhoneHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountSendverifyphonecode as i32,
            name: "account.sendVerifyPhoneCode".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountSendVerifyPhoneCodeHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountVerifyphone as i32,
            name: "account.verifyPhone".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountVerifyPhoneHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountSendverifyemailcode as i32,
            name: "account.sendVerifyEmailCode".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountSendVerifyEmailCodeHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiAccountVerifyemail as i32,
            name: "account.verifyEmail".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountVerifyEmailHandler::new()),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiUsersGetfulluser as i32,
            name: "users.getFullUser".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(UsersGetFullUserHandler::new(
            Arc::clone(&deps.user_repo),
            Arc::clone(&deps.connection_manager),
        )),
    ));
}

/// Registers the send/forward handlers (sendMessage, screenshot, media, multi-media, encrypted file, forward).
///
/// Methods (in order): `messages.sendMessage`, `messages.sendScreenshotNotification`, `messages.sendMedia`, `messages.sendMultiMedia`, `messages.uploadEncryptedFile`, `messages.forwardMessages`.
pub(super) fn register_send_handlers(
    entries: &mut Vec<MessageOpHandlerEntry>,
    deps: &MessageOpHandlerDeps,
) {
    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesSendmessage as i32,
            name: "messages.sendMessage".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(
            MessagesSendMessageHandler::new_with_manager_contact_channel_participants_and_billing(
                Arc::clone(&deps.admin_log),
                Arc::clone(&deps.updates_manager),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.dialog_repo),
                Some(Arc::clone(&deps.contact_repo)),
                Arc::clone(&deps.chat_participant_repo),
                Some(Arc::clone(&deps.channel_participant_repo)),
                Arc::clone(&deps.billing_checker),
            ),
        ),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesSendscreenshotnotification as i32,
            name: "messages.sendScreenshotNotification".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesSendScreenshotNotificationHandler::new_with_manager(
            Arc::clone(&deps.admin_log),
            Arc::clone(&deps.updates_manager),
            Arc::clone(&deps.message_repo),
            Arc::clone(&deps.dialog_repo),
            Arc::clone(&deps.chat_participant_repo),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesSendmedia as i32,
            name: "messages.sendMedia".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(
            MessagesSendMediaHandler::new_with_manager_contact_chat_and_channel_participants_and_billing(
                Arc::clone(&deps.admin_log),
                Arc::clone(&deps.updates_manager),
                Arc::clone(&deps.feed_repo),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.dialog_repo),
                Some(Arc::clone(&deps.contact_repo)),
                Some(Arc::clone(&deps.chat_participant_repo)),
                Some(Arc::clone(&deps.channel_participant_repo)),
                Arc::clone(&deps.billing_checker),
            ),
        ),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesSendmultimedia as i32,
            name: "messages.sendMultiMedia".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(
            MessagesSendMultiMediaHandler::new_with_manager_contact_chat_and_channel_participants_and_billing(
                Arc::clone(&deps.admin_log),
                Arc::clone(&deps.updates_manager),
                Arc::clone(&deps.feed_repo),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.dialog_repo),
                Some(Arc::clone(&deps.contact_repo)),
                Some(Arc::clone(&deps.chat_participant_repo)),
                Some(Arc::clone(&deps.channel_participant_repo)),
                Arc::clone(&deps.billing_checker),
            ),
        ),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesUploadencryptedfile as i32,
            name: "messages.uploadEncryptedFile".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesUploadEncryptedFileHandler::new_with_billing(
            Arc::clone(&deps.billing_checker),
        )),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesForwardmessages as i32,
            name: "messages.forwardMessages".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(
            MessagesForwardMessagesHandler::new_with_manager_and_contact_repo(
                Arc::clone(&deps.admin_log),
                Arc::clone(&deps.updates_manager),
                Arc::clone(&deps.feed_repo),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.dialog_repo),
                Some(Arc::clone(&deps.contact_repo)),
            ),
        ),
    ));
}
