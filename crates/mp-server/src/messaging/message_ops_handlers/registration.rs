//! Per-RPC-area registration of the message-op handlers.
//!
//! `register_message_op_handlers_with_manager` composes these functions in the original
//! order, so the produced `(MethodMeta, handler)` list is identical to the former single function.

use super::*;
use mp_im::protocol::account_methods::CompatibilityAccountHandlers;
use mp_im::protocol::contacts::ContactHandlers;
use mp_im::protocol::emoji_reactions::{emoji_peer_settings_entries, reaction_draft_entries};
use mp_im::protocol::legacy_photo::LegacyPhotoHandlers;
use mp_im::protocol::message_mutations::message_mutation_entries;
use mp_im::protocol::message_queries::MessageQueryHandlers;
use mp_im::protocol::read_state::MessageReadStateHandlers;

/// Repositories and services shared by the per-area handler registration functions.
pub(super) struct MessageOpHandlerDeps {
    /// Injected `admin_log` dependency.
    pub(super) admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
    /// Injected `updates_manager` dependency.
    pub(super) updates_manager: Arc<UpdatesManager>,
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
}

/// One registry entry: method metadata plus the boxed RPC handler.
pub(super) type MessageOpHandlerEntry = (MethodMeta, Box<dyn RpcHandler>);

/// Registers the message mutation (delete/edit/pin/reaction) handlers.
///
/// Methods (in order): `messages.deleteMessages`, `messages.editMessage`, `messages.updatePinnedMessage`, `messages.sendReaction`.
pub(super) fn register_message_mutation_handlers(
    entries: &mut Vec<MessageOpHandlerEntry>,
    deps: &MessageOpHandlerDeps,
) {
    entries.extend(message_mutation_entries(
        Box::new(
            DeleteMessagesHandler::new_with_manager_and_chat_participants(
                Arc::clone(&deps.admin_log),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.dialog_repo),
                Arc::clone(&deps.updates_manager),
                Arc::clone(&deps.chat_participant_repo),
            ),
        ),
        Box::new(UpdatePinnedMessageHandler::new(Arc::clone(&deps.admin_log))),
    ));
}

/// Binds the platform query dependencies in the shared compatibility catalog.
pub(super) fn register_message_query_handlers(
    entries: &mut Vec<MessageOpHandlerEntry>,
    deps: &MessageOpHandlerDeps,
) {
    entries.extend(
        MessageQueryHandlers {
            messages: Box::new(MessagesGetMessagesHandler::new(
                Arc::clone(&deps.chat_repo),
                Arc::clone(&deps.channel_repo),
                Arc::clone(&deps.channel_participant_repo),
                Arc::clone(&deps.message_repo),
            )),
            message_views: Box::new(MessagesGetMessagesViewsHandler::new(
                Arc::clone(&deps.chat_repo),
                Arc::clone(&deps.chat_participant_repo),
                Arc::clone(&deps.channel_repo),
                Arc::clone(&deps.channel_participant_repo),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.tenant_app_mappings),
            )),
            chats: Box::new(MessagesGetChatsHandler::new(Arc::clone(&deps.chat_repo))),
            dialogs: Box::new(
                MessagesGetDialogsHandler::new(
                    Arc::clone(&deps.dialog_repo),
                    Arc::clone(&deps.chat_repo),
                    Arc::clone(&deps.channel_repo),
                    Arc::clone(&deps.channel_participant_repo),
                    Arc::clone(&deps.message_repo),
                    Arc::clone(&deps.tenant_app_mappings),
                )
                .with_chat_participants(Arc::clone(&deps.chat_participant_repo)),
            ),
            history: Box::new(MessagesGetHistoryHandler::new(
                Arc::clone(&deps.chat_repo),
                Arc::clone(&deps.chat_participant_repo),
                Arc::clone(&deps.channel_repo),
                Arc::clone(&deps.channel_participant_repo),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.tenant_app_mappings),
            )),
            replies: Box::new(MessagesGetRepliesHandler::new(
                Arc::clone(&deps.chat_repo),
                Arc::clone(&deps.chat_participant_repo),
                Arc::clone(&deps.channel_repo),
                Arc::clone(&deps.channel_participant_repo),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.tenant_app_mappings),
            )),
            unread_mentions: Box::new(MessagesGetUnreadMentionsHandler::new(
                Arc::clone(&deps.chat_repo),
                Arc::clone(&deps.chat_participant_repo),
                Arc::clone(&deps.channel_repo),
                Arc::clone(&deps.channel_participant_repo),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.tenant_app_mappings),
            )),
            recent_locations: Box::new(MessagesGetRecentLocationsHandler::new(
                Arc::clone(&deps.chat_repo),
                Arc::clone(&deps.chat_participant_repo),
                Arc::clone(&deps.channel_repo),
                Arc::clone(&deps.channel_participant_repo),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.tenant_app_mappings),
            )),
        }
        .entries(),
    );
}

/// Registers emoji lookup and peer settings.
pub(super) fn register_emoji_peer_settings_handlers(entries: &mut Vec<MessageOpHandlerEntry>) {
    entries.extend(emoji_peer_settings_entries());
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
    let dialog_peer_access = DialogPeerAccess::new(
        Arc::clone(&deps.chat_repo),
        Arc::clone(&deps.chat_participant_repo),
        Arc::clone(&deps.channel_repo),
        Arc::clone(&deps.channel_participant_repo),
    );

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesToggledialogpin as i32,
            name: "messages.toggleDialogPin".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(
            MessagesToggleDialogPinHandler::new_with_manager(
                Arc::clone(&deps.dialog_repo),
                Arc::clone(&deps.contact_repo),
                Arc::clone(&deps.updates_manager),
            )
            .with_peer_access(dialog_peer_access.clone()),
        ),
    ));

    entries.push((
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesReorderpinneddialogs as i32,
            name: "messages.reorderPinnedDialogs".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(
            MessagesReorderPinnedDialogsHandler::new_with_manager(
                Arc::clone(&deps.dialog_repo),
                Arc::clone(&deps.contact_repo),
                Arc::clone(&deps.updates_manager),
            )
            .with_peer_access(dialog_peer_access.clone()),
        ),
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
            Arc::clone(&deps.chat_repo),
            Arc::clone(&deps.chat_participant_repo),
            Arc::clone(&deps.channel_repo),
            Arc::clone(&deps.channel_participant_repo),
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
        Box::new(
            FoldersEditPeerFoldersHandler::new_with_manager(
                Arc::clone(&deps.dialog_repo),
                Arc::clone(&deps.updates_manager),
            )
            .with_peer_access(dialog_peer_access),
        ),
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

/// Registers reaction lookups and draft and reaction cleanup.
pub(super) fn register_reaction_draft_handlers(entries: &mut Vec<MessageOpHandlerEntry>) {
    entries.extend(reaction_draft_entries());
}

/// Registers the discussion, full-chat and read-state (readHistory/readMessageContents/setTyping) handlers.
///
/// Methods (in order): `messages.getDiscussionMessage`, `messages.readDiscussion`, `messages.readMentions`, `messages.getFullChat`, `messages.readHistory`, `messages.receivedMessages`, `messages.readMessageContents`, `messages.setTyping`.
pub(super) fn register_read_state_handlers(
    entries: &mut Vec<MessageOpHandlerEntry>,
    deps: &MessageOpHandlerDeps,
) {
    entries.extend(
        MessageReadStateHandlers {
            discussion_message: Box::new(MessagesGetDiscussionMessageHandler::new(
                Arc::clone(&deps.chat_repo),
                Arc::clone(&deps.chat_participant_repo),
                Arc::clone(&deps.channel_repo),
                Arc::clone(&deps.channel_participant_repo),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.tenant_app_mappings),
            )),
            read_discussion: Box::new(MessagesReadDiscussionHandler::new(
                Arc::clone(&deps.chat_repo),
                Arc::clone(&deps.chat_participant_repo),
                Arc::clone(&deps.channel_repo),
                Arc::clone(&deps.channel_participant_repo),
                Arc::clone(&deps.tenant_app_mappings),
            )),
            full_chat: Box::new(MessagesGetFullChatHandler::new(
                Arc::clone(&deps.chat_repo),
                Arc::clone(&deps.chat_participant_repo),
                Arc::clone(&deps.tenant_app_mappings),
            )),
            read_history: Box::new(
                MessagesReadHistoryHandler::new_with_manager_and_chat_participants(
                    Arc::clone(&deps.dialog_repo),
                    Arc::clone(&deps.message_repo),
                    Arc::clone(&deps.updates_manager),
                    Arc::clone(&deps.chat_participant_repo),
                ),
            ),
            read_contents: Box::new(
                MessagesReadMessageContentsHandler::new_with_manager_and_messages(
                    Arc::clone(&deps.updates_manager),
                    Arc::clone(&deps.message_repo),
                ),
            ),
            typing: Box::new(MessagesSetTypingHandler::new_with_manager(
                Arc::clone(&deps.updates_manager),
                Arc::clone(&deps.chat_participant_repo),
                Arc::clone(&deps.channel_participant_repo),
            )),
        }
        .entries(),
    );
}

/// Registers the contacts handlers (statuses, list, import, delete, block, unblock).
///
/// Methods (in order): `contacts.getStatuses`, `contacts.getContacts`, `contacts.importContacts`, `contacts.deleteContacts`, `contacts.block`, `contacts.unblock`.
pub(super) fn register_contact_handlers(
    entries: &mut Vec<MessageOpHandlerEntry>,
    deps: &MessageOpHandlerDeps,
) {
    entries.extend(
        ContactHandlers {
            list: Box::new(ContactsGetContactsHandler::new(Arc::clone(
                &deps.contact_repo,
            ))),
            import: Box::new(ContactsImportContactsHandler::new(Arc::clone(
                &deps.contact_repo,
            ))),
            delete: Box::new(ContactsDeleteContactsHandler::new(Arc::clone(
                &deps.contact_repo,
            ))),
            block: Box::new(ContactsBlockHandler::new(Arc::clone(&deps.contact_repo))),
            unblock: Box::new(ContactsUnblockHandler::new(Arc::clone(&deps.contact_repo))),
        }
        .entries(),
    );
}

/// Registers the compatibility account catalog using the native host adapters.
pub(super) fn register_account_handlers(
    entries: &mut Vec<MessageOpHandlerEntry>,
    deps: &MessageOpHandlerDeps,
) {
    entries.extend(
        CompatibilityAccountHandlers {
            update_profile: Box::new(AccountUpdateProfileHandler::new(
                Arc::clone(&deps.user_repo),
                Arc::clone(&deps.connection_manager),
            )),
            check_username: Box::new(AccountCheckUsernameHandler::new(
                Arc::clone(&deps.user_repo),
                Arc::clone(&deps.connection_manager),
            )),
            update_username: Box::new(AccountUpdateUsernameHandler::new(
                Arc::clone(&deps.user_repo),
                Arc::clone(&deps.connection_manager),
            )),
            delete_account: Box::new(AccountDeleteAccountHandler::new(
                Arc::clone(&deps.user_repo),
                Arc::clone(&deps.connection_manager),
            )),
            photos: LegacyPhotoHandlers {
                update_profile: Box::new(PhotosUpdateProfilePhotoHandler::new(
                    Arc::clone(&deps.user_repo),
                    Arc::clone(&deps.connection_manager),
                )),
                upload_profile: Box::new(PhotosUploadProfilePhotoHandler::new(
                    Arc::clone(&deps.user_repo),
                    Arc::clone(&deps.connection_manager),
                )),
                upload_contact: Box::new(PhotosUploadContactProfilePhotoHandler::new(
                    Arc::clone(&deps.user_repo),
                    Arc::clone(&deps.connection_manager),
                )),
                delete: Box::new(PhotosDeletePhotosHandler::new(
                    Arc::clone(&deps.user_repo),
                    Arc::clone(&deps.connection_manager),
                )),
                get_user_photos: Box::new(PhotosGetUserPhotosHandler::new(
                    Arc::clone(&deps.user_repo),
                    Arc::clone(&deps.connection_manager),
                )),
            },
            set_privacy: Box::new(AccountSetPrivacyHandler::new(Arc::clone(
                &deps.contact_repo,
            ))),
            get_privacy: Box::new(AccountGetPrivacyHandler::new(Arc::clone(
                &deps.contact_repo,
            ))),
            get_blocked: Box::new(ContactsGetBlockedHandler::new(Arc::clone(
                &deps.contact_repo,
            ))),
            get_full_user: Box::new(UsersGetFullUserHandler::new(
                Arc::clone(&deps.user_repo),
                Arc::clone(&deps.connection_manager),
            )),
        }
        .entries(),
    );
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
            MessagesSendMessageHandler::new_with_manager_contact_channel_participants(
                Arc::clone(&deps.admin_log),
                Arc::clone(&deps.updates_manager),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.dialog_repo),
                Some(Arc::clone(&deps.contact_repo)),
                Arc::clone(&deps.chat_participant_repo),
                Some(Arc::clone(&deps.channel_participant_repo)),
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
            MessagesSendMediaHandler::new_with_manager_contact_chat_and_channel_participants(
                Arc::clone(&deps.admin_log),
                Arc::clone(&deps.updates_manager),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.dialog_repo),
                Some(Arc::clone(&deps.contact_repo)),
                Some(Arc::clone(&deps.chat_participant_repo)),
                Some(Arc::clone(&deps.channel_participant_repo)),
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
            MessagesSendMultiMediaHandler::new_with_manager_contact_chat_and_channel_participants(
                Arc::clone(&deps.admin_log),
                Arc::clone(&deps.updates_manager),
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.dialog_repo),
                Some(Arc::clone(&deps.contact_repo)),
                Some(Arc::clone(&deps.chat_participant_repo)),
                Some(Arc::clone(&deps.channel_participant_repo)),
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
        Box::new(MessagesUploadEncryptedFileHandler::new()),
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
                Arc::clone(&deps.message_repo),
                Arc::clone(&deps.dialog_repo),
                Some(Arc::clone(&deps.contact_repo)),
            )
            .with_chat_participants(Arc::clone(&deps.chat_participant_repo)),
        ),
    ));
}
