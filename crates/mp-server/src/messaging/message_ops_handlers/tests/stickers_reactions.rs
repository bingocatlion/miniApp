//! `message_ops_handlers` tests: stickers reactions.

use super::*;

#[test]
fn messages_get_dialogs_derives_unread_reactions_without_changing_unread_count() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 425,
        title: "dialogs-unread-reactions-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 8,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };

    let unread_reactions = MessageReactions {
        kind: Some(message_reactions::Kind::MessageReactions(
            MessageReactionsCtor {
                min: None,
                can_see_list: Some(true),
                reactions_as_tags: None,
                results: Vec::new(),
                recent_reactions: vec![
                    MessagePeerReaction {
                        kind: Some(message_peer_reaction::Kind::MessagePeerReaction(
                            MessagePeerReactionCtor {
                                big: None,
                                unread: Some(true),
                                my: None,
                                peer_id: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 7,
                                        app_id: Some(1),
                                    })),
                                }),
                                date: 10,
                                reaction: Some(Reaction {
                                    kind: Some(reaction::Kind::ReactionEmoji(ReactionEmojiCtor {
                                        emoticon: "👍".to_string(),
                                    })),
                                }),
                            },
                        )),
                    },
                    MessagePeerReaction {
                        kind: Some(message_peer_reaction::Kind::MessagePeerReaction(
                            MessagePeerReactionCtor {
                                big: None,
                                unread: Some(false),
                                my: None,
                                peer_id: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 8,
                                        app_id: Some(1),
                                    })),
                                }),
                                date: 11,
                                reaction: Some(Reaction {
                                    kind: Some(reaction::Kind::ReactionEmoji(ReactionEmojiCtor {
                                        emoticon: "🔥".to_string(),
                                    })),
                                }),
                            },
                        )),
                    },
                ],
                top_reactors: Vec::new(),
            },
        )),
    };
    let encoded_reactions =
        base64::engine::general_purpose::STANDARD.encode(unread_reactions.encode_to_vec());

    let chat_repo: Arc<dyn ChatRepository> =
        Arc::new(StubChatRepo::with_user_chats(42, vec![chat]));
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message_with(
        "chat",
        425,
        "read reaction should be ignored",
        7,
        8200,
        "text",
        Some(serde_json::json!({
            "message_reactions_b64": encoded_reactions,
        })),
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_protocol_message_with(
        "chat",
        425,
        "unread reaction should be counted",
        7,
        8202,
        "text",
        Some(serde_json::json!({
            "message_reactions_b64": encoded_reactions,
        })),
        now + chrono::Duration::seconds(2),
    );
    message_repo.insert_protocol_message_with(
        "chat",
        425,
        "own message reaction should not count",
        42,
        8203,
        "text",
        Some(serde_json::json!({
            "unread_reactions_count": 5,
        })),
        now + chrono::Duration::seconds(3),
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 425,
            top_message: 8203,
            read_inbox_max: 8201,
            unread_count: 2,
            pts: 10,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));

    let handler = MessagesGetDialogsHandler::new(
        dialog_repo,
        chat_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        message_repo,
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetDialogsRequest {
        exclude_pinned: Some(false),
        folder_id: None,
        offset_date: 0,
        offset_id: 0,
        offset_peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerSelf(InputPeerSelfCtor {})),
        }),
        limit: 20,
        hash: 0,
        ..Default::default()
    };

    let response = handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesGetdialogs as i32),
            &req.encode_to_vec(),
        )
        .expect("messages.getDialogs should succeed");
    let decoded =
        MessagesGetDialogsResponse::decode(response.as_slice()).expect("response should decode");
    let result = decoded.result.expect("missing dialogs result");
    let messages_dialogs::Kind::MessagesDialogs(inner) = result.kind.expect("missing dialogs kind")
    else {
        panic!("unexpected dialogs kind");
    };

    assert_eq!(inner.dialogs.len(), 1);
    match inner.dialogs[0].kind.as_ref() {
        Some(dialog::Kind::Dialog(value)) => {
            assert_eq!(value.read_inbox_max_id, 8201);
            assert_eq!(value.unread_count, 2);
            assert_eq!(value.unread_mentions_count, 0);
            assert_eq!(value.unread_reactions_count, 1);
        }
        other => panic!("unexpected dialog kind: {:?}", other),
    }
}

#[test]
fn messages_search_sticker_sets_method_id() {
    let handler = MessagesSearchStickerSetsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesSearchstickersets as i32
    );
}

#[test]
fn messages_search_sticker_sets_fail_closed_without_search_index() {
    let handler = MessagesSearchStickerSetsHandler::new();
    let req = MessagesSearchStickerSetsRequest {
        exclude_featured: Some(true),
        q: "moba".to_string(),
        hash: 123,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesSearchstickersets as i32);

    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("sticker-set search requires a server-owned index");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_get_old_featured_stickers_method_id() {
    let handler = MessagesGetOldFeaturedStickersHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetoldfeaturedstickers as i32
    );
}

#[test]
fn messages_get_old_featured_stickers_fails_closed_without_history_catalog() {
    let handler = MessagesGetOldFeaturedStickersHandler::new();
    let req = MessagesGetOldFeaturedStickersRequest {
        offset: 0,
        limit: 20,
        hash: 654,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetoldfeaturedstickers as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("history catalog must fail closed");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_get_archived_stickers_method_id() {
    let handler = MessagesGetArchivedStickersHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetarchivedstickers as i32
    );
}

#[test]
fn messages_get_archived_stickers_fails_closed_without_archive_catalog() {
    let handler = MessagesGetArchivedStickersHandler::new();
    let req = MessagesGetArchivedStickersRequest {
        masks: Some(false),
        emojis: Some(false),
        offset_id: 0,
        limit: 20,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetarchivedstickers as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("archive catalog must fail closed");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_read_featured_stickers_method_id() {
    let handler = MessagesReadFeaturedStickersHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesReadfeaturedstickers as i32
    );
}

#[test]
fn messages_read_featured_stickers_fails_closed_without_user_read_state() {
    let handler = MessagesReadFeaturedStickersHandler::new();
    let req = MessagesReadFeaturedStickersRequest { id: vec![101, 102] };
    let context = context_for_user(1, ApiMethodId::ApiMessagesReadfeaturedstickers as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("user read state must fail closed");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_get_mask_stickers_method_id() {
    let handler = MessagesGetMaskStickersHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetmaskstickers as i32
    );
}

#[test]
fn messages_get_mask_stickers_fails_closed_without_mask_catalog() {
    let handler = MessagesGetMaskStickersHandler::new();
    let req = MessagesGetMaskStickersRequest { hash: 0 };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetmaskstickers as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("mask catalog must fail closed");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_get_emoji_stickers_method_id() {
    let handler = MessagesGetEmojiStickersHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetemojistickers as i32
    );
}

#[test]
fn messages_get_emoji_stickers_fails_closed_without_emoji_catalog() {
    let handler = MessagesGetEmojiStickersHandler::new();
    let req = MessagesGetEmojiStickersRequest { hash: 0 };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetemojistickers as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("emoji catalog must fail closed");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_get_featured_emoji_stickers_method_id() {
    let handler = MessagesGetFeaturedEmojiStickersHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetfeaturedemojistickers as i32
    );
}

#[test]
fn messages_get_featured_emoji_stickers_fails_closed_without_emoji_catalog() {
    let handler = MessagesGetFeaturedEmojiStickersHandler::new();
    let req = MessagesGetFeaturedEmojiStickersRequest { hash: 777 };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetfeaturedemojistickers as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("featured emoji catalog must fail closed");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_get_custom_emoji_documents_method_id() {
    let handler = MessagesGetCustomEmojiDocumentsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetcustomemojidocuments as i32
    );
}

#[test]
fn messages_get_custom_emoji_documents_fail_closed_without_document_catalog() {
    let handler = MessagesGetCustomEmojiDocumentsHandler::new();
    let req = MessagesGetCustomEmojiDocumentsRequest {
        document_id: vec![901, 902],
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetcustomemojidocuments as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("custom emoji documents require an authoritative catalog");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_get_emoji_groups_method_id() {
    let handler = MessagesGetEmojiGroupsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetemojigroups as i32
    );
}

#[test]
fn messages_get_emoji_groups_fail_closed_without_groups_catalog() {
    let handler = MessagesGetEmojiGroupsHandler::new();
    let req = MessagesGetEmojiGroupsRequest { hash: 123 };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetemojigroups as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("emoji groups require an authoritative catalog");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_get_emoji_status_groups_method_id() {
    let handler = MessagesGetEmojiStatusGroupsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetemojistatusgroups as i32
    );
}

#[test]
fn messages_get_emoji_status_groups_fail_closed_without_groups_catalog() {
    let handler = MessagesGetEmojiStatusGroupsHandler::new();
    let req = MessagesGetEmojiStatusGroupsRequest { hash: 456 };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetemojistatusgroups as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("emoji status groups require an authoritative catalog");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_get_emoji_profile_photo_groups_method_id() {
    let handler = MessagesGetEmojiProfilePhotoGroupsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetemojiprofilephotogroups as i32
    );
}

#[test]
fn messages_get_emoji_profile_photo_groups_fail_closed_without_groups_catalog() {
    let handler = MessagesGetEmojiProfilePhotoGroupsHandler::new();
    let req = MessagesGetEmojiProfilePhotoGroupsRequest { hash: 654 };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetemojiprofilephotogroups as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("emoji profile-photo groups require an authoritative catalog");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_search_custom_emoji_method_id() {
    let handler = MessagesSearchCustomEmojiHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesSearchcustomemoji as i32
    );
}

#[test]
fn messages_search_custom_emoji_fails_closed_without_document_catalog() {
    let handler = MessagesSearchCustomEmojiHandler::new();
    let req = MessagesSearchCustomEmojiRequest {
        emoticon: "😀".to_string(),
        hash: 987,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesSearchcustomemoji as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("custom emoji search requires a server-owned document catalog");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_get_top_reactions_method_id() {
    let handler = MessagesGetTopReactionsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGettopreactions as i32
    );
}

#[test]
fn messages_get_top_reactions_fails_closed_without_catalog() {
    let handler = MessagesGetTopReactionsHandler::new();
    let req = MessagesGetTopReactionsRequest {
        limit: 20,
        hash: 111,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGettopreactions as i32);
    assert!(matches!(
        handler.handle(&context, &req.encode_to_vec()),
        Err(ProtocolError::RpcError { code: 501, .. })
    ));
}

#[test]
fn messages_get_recent_reactions_method_id() {
    let handler = MessagesGetRecentReactionsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetrecentreactions as i32
    );
}

#[test]
fn messages_get_recent_reactions_fails_closed_without_user_state() {
    let handler = MessagesGetRecentReactionsHandler::new();
    let req = MessagesGetRecentReactionsRequest {
        limit: 20,
        hash: 222,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetrecentreactions as i32);
    assert!(matches!(
        handler.handle(&context, &req.encode_to_vec()),
        Err(ProtocolError::RpcError { code: 501, .. })
    ));
}

#[test]
fn messages_get_default_tag_reactions_method_id() {
    let handler = MessagesGetDefaultTagReactionsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetdefaulttagreactions as i32
    );
}

#[test]
fn messages_get_default_tag_reactions_fail_closed_without_policy_catalog() {
    let handler = MessagesGetDefaultTagReactionsHandler::new();
    let req = MessagesGetDefaultTagReactionsRequest { hash: 333 };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetdefaulttagreactions as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("default tag reactions require a server-owned policy catalog");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_get_sticker_set_method_id() {
    let handler = MessagesGetStickerSetHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetstickerset as i32
    );
}

#[test]
fn messages_get_sticker_set_fails_closed_without_sticker_set_catalog() {
    let handler = MessagesGetStickerSetHandler::new();
    let req = MessagesGetStickerSetRequest {
        stickerset: Some(make_input_sticker_set_short_name("test_pack")),
        hash: 7,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetstickerset as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("sticker set requires an authoritative catalog");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_save_recent_sticker_method_id() {
    let handler = MessagesSaveRecentStickerHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesSaverecentsticker as i32
    );
}

#[test]
fn messages_save_recent_sticker_fails_closed_without_user_state_storage() {
    let handler = MessagesSaveRecentStickerHandler::new();
    let req = MessagesSaveRecentStickerRequest {
        attached: Some(true),
        id: Some(make_input_document(701)),
        unsave: false,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesSaverecentsticker as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("recent-sticker mutation must not acknowledge without durable state");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_get_attached_stickers_method_id() {
    let handler = MessagesGetAttachedStickersHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetattachedstickers as i32
    );
}

#[test]
fn messages_get_attached_stickers_fails_closed_without_attachment_catalog() {
    let handler = MessagesGetAttachedStickersHandler::new();
    let req = MessagesGetAttachedStickersRequest {
        media: Some(make_input_stickered_media_document(801)),
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetattachedstickers as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("attachment catalog must not be inferred as empty");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_clear_recent_stickers_method_id() {
    let handler = MessagesClearRecentStickersHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesClearrecentstickers as i32
    );
}

#[test]
fn messages_clear_recent_stickers_fails_closed_without_user_state_storage() {
    let handler = MessagesClearRecentStickersHandler::new();
    let req = MessagesClearRecentStickersRequest {
        attached: Some(true),
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesClearrecentstickers as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("recent-sticker clearing must not acknowledge without durable state");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_clear_all_drafts_method_id() {
    let handler = MessagesClearAllDraftsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesClearalldrafts as i32
    );
}

#[test]
fn messages_clear_all_drafts_fails_closed_without_user_draft_storage() {
    let handler = MessagesClearAllDraftsHandler::new();
    let req = MessagesClearAllDraftsRequest {};
    let context = context_for_user(1, ApiMethodId::ApiMessagesClearalldrafts as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("draft clearing must not acknowledge without durable state");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_clear_recent_reactions_method_id() {
    let handler = MessagesClearRecentReactionsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesClearrecentreactions as i32
    );
}

#[test]
fn messages_clear_recent_reactions_fails_closed_without_user_reaction_storage() {
    let handler = MessagesClearRecentReactionsHandler::new();
    let req = MessagesClearRecentReactionsRequest {};
    let context = context_for_user(1, ApiMethodId::ApiMessagesClearrecentreactions as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("reaction clearing must not acknowledge without durable state");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_read_message_contents_marks_mentions_and_reactions_read_for_caller() {
    let state = make_updates_state();
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message_with(
        "user",
        42,
        "reactable @caller",
        1234,
        77,
        "text",
        Some(serde_json::json!({
            "mentions": [42],
            "unread_reactions_count": 1,
            "recent_reactions": [
                {
                    "unread": true,
                    "peer_id": 1234,
                    "reaction": "👍"
                }
            ]
        })),
        Utc::now(),
    );
    let dialog = crate::repository::dialog_repository::DialogData {
        app_id: 1,
        owner_user_id: Some(42),
        peer_type: "user".to_string(),
        peer_id: 1234,
        top_message: 77,
        read_inbox_max: 0,
        unread_count: 1,
        pts: 1,
        folder_id: 0,
        pinned_order: None,
        notify_settings: None,
        notify_settings_from: None,
        updated_at: 0,
    };
    let message_repo_for_derivation: Arc<dyn MessageRepository> = message_repo.clone();
    assert_eq!(
        derive_unread_mentions_for_dialog(&message_repo_for_derivation, 42, &dialog).unwrap(),
        1
    );
    assert_eq!(
        derive_unread_reactions_for_dialog(&message_repo_for_derivation, 42, &dialog).unwrap(),
        1
    );

    let handler = MessagesReadMessageContentsHandler::new_with_manager_and_messages(
        Arc::new(UpdatesManager::in_memory_legacy(state)),
        message_repo.clone(),
    );
    let req = MessagesReadMessageContentsRequest { id: vec![77] };

    handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesReadmessagecontents as i32),
            &req.encode_to_vec(),
        )
        .unwrap();

    assert_eq!(
        derive_unread_mentions_for_dialog(&message_repo_for_derivation, 42, &dialog).unwrap(),
        0
    );
    assert_eq!(
        derive_unread_reactions_for_dialog(&message_repo_for_derivation, 42, &dialog).unwrap(),
        0
    );
}

#[test]
fn channels_read_message_contents_marks_mentions_and_reactions_read_for_caller() {
    let state = make_updates_state();
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message_with(
        "channel",
        999,
        "channel mention @caller",
        1234,
        77,
        "text",
        Some(serde_json::json!({
            "mentions": [42],
            "unread_reactions_count": 1,
            "recent_reactions": [
                {
                    "unread": true,
                    "peer_id": 1234,
                    "reaction": "fire"
                }
            ]
        })),
        Utc::now(),
    );
    let dialog = crate::repository::dialog_repository::DialogData {
        app_id: 1,
        owner_user_id: Some(42),
        peer_type: "channel".to_string(),
        peer_id: 999,
        top_message: 77,
        read_inbox_max: 0,
        unread_count: 1,
        pts: 1,
        folder_id: 0,
        pinned_order: None,
        notify_settings: None,
        notify_settings_from: None,
        updated_at: 0,
    };
    let message_repo_for_derivation: Arc<dyn MessageRepository> = message_repo.clone();
    assert_eq!(
        derive_unread_mentions_for_dialog(&message_repo_for_derivation, 42, &dialog).unwrap(),
        1
    );
    assert_eq!(
        derive_unread_reactions_for_dialog(&message_repo_for_derivation, 42, &dialog).unwrap(),
        1
    );

    let handler = ChannelsReadMessageContentsHandler::new_with_manager_and_messages(
        Arc::new(UpdatesManager::in_memory_legacy(state.clone())),
        message_repo.clone(),
    );
    let req = ChannelsReadMessageContentsRequest {
        channel: Some(make_input_channel(999)),
        id: vec![77],
    };

    handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiChannelsReadmessagecontents as i32),
            &req.encode_to_vec(),
        )
        .unwrap();

    assert_eq!(
        derive_unread_mentions_for_dialog(&message_repo_for_derivation, 42, &dialog).unwrap(),
        0
    );
    assert_eq!(
        derive_unread_reactions_for_dialog(&message_repo_for_derivation, 42, &dialog).unwrap(),
        0
    );

    let updates = state.channel_updates_since_for_app(1, 999, 0);
    assert_eq!(updates.updates.len(), 1);
    assert!(matches!(
        updates.updates[0].kind.as_ref(),
        Some(uk_update::Kind::UpdateChannelReadMessagesContents(
            UpdateChannelReadMessagesContentsCtor { messages, .. }
        )) if *messages == vec![77]
    ));
}
