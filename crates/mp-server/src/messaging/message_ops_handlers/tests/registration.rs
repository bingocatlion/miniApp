//! `message_ops_handlers` tests: registration.

use super::*;

#[test]
fn register_produces_expected_handlers() {
    let (chat_repo, chat_participant_repo, connection_manager, contact_repo) =
        make_status_dependencies(1, vec![], vec![]);
    let channel_repo: Arc<dyn ChannelRepository> = Arc::new(StubChannelRepo::default());
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::default());
    let user_repo = make_user_repo_with_mapping(&connection_manager, 1, "user_1", None);
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::default());
    let entries = register_message_op_handlers_with_manager(
        make_admin_log(),
        make_updates_manager(),
        make_message_repo(),
        chat_repo,
        chat_participant_repo,
        channel_repo,
        channel_participant_repo,
        connection_manager,
        contact_repo,
        user_repo,
        dialog_repo,
        mapped_tenant_app_mappings(),
    );
    assert!(
        entries.len() >= 87,
        "expected at least 87 handlers, got {}",
        entries.len()
    );

    let delete_meta = &entries[0].0;
    assert_eq!(delete_meta.name, "messages.deleteMessages");
    assert_eq!(delete_meta.revoke_time_limit, Some(120));

    let edit_meta = &entries[1].0;
    assert_eq!(edit_meta.name, "messages.editMessage");
    assert_eq!(edit_meta.revoke_time_limit, None);

    let account_start = entries
        .iter()
        .position(|(meta, _)| meta.name == "account.updateProfile")
        .unwrap();
    let account_end = entries
        .iter()
        .position(|(meta, _)| meta.name == "users.getFullUser")
        .unwrap();
    let account_metadata = entries[account_start..=account_end]
        .iter()
        .map(|(meta, handler)| {
            assert_eq!(meta.method_id, handler.method_id(), "{}", meta.name);
            assert!(meta.requires_auth, "{}", meta.name);
            assert_eq!(meta.revoke_time_limit, None, "{}", meta.name);
            (meta.name.as_str(), meta.mutating)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        account_metadata,
        [
            ("account.updateProfile", true),
            ("account.updateStatus", true),
            ("account.checkUsername", false),
            ("account.updateUsername", true),
            ("account.deleteAccount", true),
            ("photos.updateProfilePhoto", true),
            ("photos.uploadProfilePhoto", true),
            ("photos.uploadContactProfilePhoto", true),
            ("photos.deletePhotos", true),
            ("photos.getUserPhotos", false),
            ("account.setPrivacy", true),
            ("account.getPrivacy", false),
            ("contacts.getBlocked", false),
            ("account.updateNotifySettings", true),
            ("account.getNotifySettings", false),
            ("account.resetNotifySettings", true),
            ("account.getGlobalPrivacySettings", false),
            ("account.setGlobalPrivacySettings", true),
            ("account.getAuthorizations", false),
            ("account.resetAuthorization", true),
            ("account.getPassword", false),
            ("account.getPasswordSettings", false),
            ("account.updatePasswordSettings", true),
            ("account.getTmpPassword", false),
            ("account.confirmPasswordEmail", true),
            ("account.resendPasswordEmail", true),
            ("account.sendChangePhoneCode", true),
            ("account.changePhone", true),
            ("account.sendConfirmPhoneCode", true),
            ("account.confirmPhone", true),
            ("account.sendVerifyPhoneCode", true),
            ("account.verifyPhone", true),
            ("account.sendVerifyEmailCode", true),
            ("account.verifyEmail", true),
            ("users.getFullUser", false),
        ]
    );

    let by_name = entries
        .iter()
        .map(|(meta, _)| (meta.name.as_str(), meta))
        .collect::<HashMap<_, _>>();

    for required in [
        "messages.getMessages",
        "messages.getMessagesViews",
        "messages.getChats",
        "messages.getDialogs",
        "messages.getHistory",
        "messages.getReplies",
        "messages.getUnreadMentions",
        "messages.getRecentLocations",
        "messages.getCustomEmojiDocuments",
        "messages.getEmojiGroups",
        "messages.getEmojiStatusGroups",
        "messages.getEmojiProfilePhotoGroups",
        "messages.searchCustomEmoji",
        "messages.getPeerSettings",
        "messages.getPeerDialogs",
        "messages.getDialogFilters",
        "messages.getSuggestedDialogFilters",
        "messages.updateDialogFilter",
        "messages.updateDialogFiltersOrder",
        "messages.toggleDialogFilterTags",
        "messages.markDialogUnread",
        "messages.getDialogUnreadMarks",
        "messages.getSavedDialogs",
        "messages.getSavedDialogsByID",
        "messages.getPinnedSavedDialogs",
        "messages.toggleSavedDialogPin",
        "messages.reorderPinnedSavedDialogs",
        "messages.getTopReactions",
        "messages.getRecentReactions",
        "messages.getDefaultTagReactions",
        "messages.clearAllDrafts",
        "messages.clearRecentReactions",
        "messages.getDiscussionMessage",
        "messages.readDiscussion",
        "messages.readMentions",
        "messages.getFullChat",
        "messages.readHistory",
        "messages.receivedMessages",
        "messages.readMessageContents",
        "messages.setTyping",
        "contacts.getStatuses",
        "account.updateProfile",
        "account.getTmpPassword",
        "users.getFullUser",
        "messages.sendMessage",
        "messages.sendMedia",
        "messages.sendMultiMedia",
        "messages.uploadEncryptedFile",
        "messages.forwardMessages",
    ] {
        assert!(
            by_name.contains_key(required),
            "missing handler registration: {}",
            required
        );
    }
    for retired in [
        "channels.deleteMessages",
        "channels.readHistory",
        "channels.readMessageContents",
        "messages.searchStickerSets",
        "messages.getOldFeaturedStickers",
        "messages.getArchivedStickers",
        "messages.readFeaturedStickers",
        "messages.getMaskStickers",
        "messages.getEmojiStickers",
        "messages.getFeaturedEmojiStickers",
        "messages.getStickerSet",
        "messages.saveRecentSticker",
        "messages.getAttachedStickers",
        "messages.clearRecentStickers",
    ] {
        assert!(
            !by_name.contains_key(retired),
            "retired handler registered: {retired}"
        );
    }
}
