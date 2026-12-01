//! `message_ops_handlers` tests: saved dialogs.

use super::*;

#[test]
fn messages_get_saved_dialogs_method_id() {
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::default());
    let channel_repo: Arc<dyn ChannelRepository> = Arc::new(StubChannelRepo::default());
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::default());
    let handler = MessagesGetSavedDialogsHandler::new(
        chat_repo,
        channel_repo,
        channel_participant_repo,
        Arc::new(ConnectionManager::new()),
        make_message_repo(),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetsaveddialogs as i32
    );
}

#[test]
fn messages_get_saved_dialogs_returns_payload() {
    let now = Utc::now();
    let older_chat = ChatEntity {
        id: 510,
        title: "saved-dialog-older".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 1,
        participant_count: 3,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 5,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let newer_chat = ChatEntity {
        id: 520,
        title: "saved-dialog-newer".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 1,
        participant_count: 4,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 8,
        created_at: now + chrono::Duration::seconds(1),
        updated_at: now + chrono::Duration::seconds(1),
        deleted_at: None,
    };
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats(
        1,
        vec![older_chat, newer_chat],
    ));
    let channel_repo: Arc<dyn ChannelRepository> = Arc::new(StubChannelRepo::default());
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::default());
    let handler = MessagesGetSavedDialogsHandler::new(
        chat_repo,
        channel_repo,
        channel_participant_repo,
        Arc::new(ConnectionManager::new()),
        make_message_repo(),
    );
    let req = MessagesGetSavedDialogsRequest {
        exclude_pinned: Some(true),
        parent_peer: Some(make_input_peer_user(2)),
        offset_date: 0,
        offset_id: 0,
        offset_peer: Some(make_input_peer_user(2)),
        limit: 1,
        hash: 0,
    };
    let context = context_for_user_with_app(1, 1, ApiMethodId::ApiMessagesGetsaveddialogs as i32);
    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("get saved dialogs should succeed");
    let decoded = MessagesGetSavedDialogsResponse::decode(encoded.as_slice())
        .expect("response should decode");
    let result = decoded.result.expect("missing saved dialogs result");
    match result.kind {
        Some(messages_saved_dialogs::Kind::MessagesSavedDialogsSlice(inner)) => {
            assert_eq!(inner.count, 2);
            assert_eq!(inner.dialogs.len(), 1);
            assert_eq!(inner.messages.len(), 1);
            assert!(matches!(
                inner.messages[0].kind.as_ref(),
                Some(uk_message::Kind::MessageEmpty(message)) if message.id == 8
            ));
            assert_eq!(inner.chats.len(), 1);
            let chat = &inner.chats[0];
            assert!(matches!(
                chat.kind.as_ref(),
                Some(chat::Kind::Chat(chat_ctor)) if chat_ctor.id == 520
            ));
            assert_eq!(inner.users.len(), 1);
            assert!(matches!(
                inner.users[0].kind.as_ref(),
                Some(user::Kind::User(user_ctor)) if user_ctor.id == 1
            ));
        }
        other => panic!("unexpected saved dialogs result: {:?}", other),
    }
}

#[test]
fn messages_get_saved_dialogs_requires_an_explicit_application_scope() {
    let handler = MessagesGetSavedDialogsHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        Arc::new(ConnectionManager::new()),
        make_message_repo(),
    );
    let req = MessagesGetSavedDialogsRequest {
        offset_peer: Some(make_input_peer_user(2)),
        limit: 20,
        ..Default::default()
    };

    assert!(matches!(
        handler.handle(
            &context_for_user(1, ApiMethodId::ApiMessagesGetsaveddialogs as i32),
            &req.encode_to_vec(),
        ),
        Err(ProtocolError::RpcError { code: 400, .. })
    ));
}

#[test]
fn messages_get_saved_dialogs_prefers_repository_message_payload() {
    let now = Utc::now();
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats(
        1,
        vec![ChatEntity {
            id: 521,
            title: "saved-dialog-repo-message".to_string(),
            chat_type: ChatType::Private,
            photo_id: None,
            about: None,
            creator_id: 1,
            participant_count: 3,
            max_participants: 200,
            admin_rights_default: 0,
            banned_rights_default: 0,
            pts: 8,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        }],
    ));
    let channel_repo: Arc<dyn ChannelRepository> = Arc::new(StubChannelRepo::default());
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::default());
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "chat",
        521,
        "repo-message",
        99,
        777,
        now + chrono::Duration::seconds(2),
    );
    let handler = MessagesGetSavedDialogsHandler::new(
        chat_repo,
        channel_repo,
        channel_participant_repo,
        Arc::new(ConnectionManager::new()),
        message_repo,
    );
    let req = MessagesGetSavedDialogsRequest {
        exclude_pinned: Some(true),
        parent_peer: None,
        offset_date: 0,
        offset_id: 0,
        offset_peer: Some(make_input_peer_user(2)),
        limit: 20,
        hash: 0,
    };
    let context = context_for_user_with_app(1, 1, ApiMethodId::ApiMessagesGetsaveddialogs as i32);
    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("get saved dialogs should succeed");
    let decoded = MessagesGetSavedDialogsResponse::decode(encoded.as_slice())
        .expect("response should decode");
    let result = decoded.result.expect("missing saved dialogs result");
    match result.kind {
        Some(messages_saved_dialogs::Kind::MessagesSavedDialogs(inner)) => {
            assert_eq!(inner.dialogs.len(), 1);
            assert!(matches!(
                inner.dialogs[0].kind.as_ref(),
                Some(saved_dialog::Kind::SavedDialog(dialog)) if dialog.top_message == 777
            ));
            assert_eq!(inner.messages.len(), 1);
            assert!(matches!(
                inner.messages[0].kind.as_ref(),
                Some(uk_message::Kind::MessageZymix(message))
                    if message.id == 777 && message.payload == "repo-message"
            ));
        }
        other => panic!("unexpected saved dialogs result: {:?}", other),
    }
}

#[test]
fn messages_get_saved_dialogs_returns_not_modified_when_hash_matches() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 530,
        title: "saved-dialog-hash".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 1,
        participant_count: 3,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 6,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let expected_hash = saved_dialogs_content_hash(&[SavedDialogItem::Chat(chat.clone())]);
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats(1, vec![chat]));
    let channel_repo: Arc<dyn ChannelRepository> = Arc::new(StubChannelRepo::default());
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::default());
    let handler = MessagesGetSavedDialogsHandler::new(
        chat_repo,
        channel_repo,
        channel_participant_repo,
        Arc::new(ConnectionManager::new()),
        make_message_repo(),
    );
    let req = MessagesGetSavedDialogsRequest {
        exclude_pinned: Some(false),
        parent_peer: None,
        offset_date: 0,
        offset_id: 0,
        offset_peer: Some(make_input_peer_user(2)),
        limit: 20,
        hash: expected_hash,
    };
    let context = context_for_user_with_app(1, 1, ApiMethodId::ApiMessagesGetsaveddialogs as i32);
    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("get saved dialogs should succeed");
    let decoded = MessagesGetSavedDialogsResponse::decode(encoded.as_slice())
        .expect("response should decode");
    let result = decoded.result.expect("missing saved dialogs result");
    match result.kind {
        Some(messages_saved_dialogs::Kind::MessagesSavedDialogsNotModified(inner)) => {
            assert_eq!(inner.count, 1);
        }
        other => panic!("unexpected saved dialogs result: {:?}", other),
    }
}

#[test]
fn messages_get_saved_dialogs_by_id_method_id() {
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::default());
    let channel_repo: Arc<dyn ChannelRepository> = Arc::new(StubChannelRepo::default());
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::default());
    let handler = MessagesGetSavedDialogsByIdHandler::new(
        chat_repo,
        channel_repo,
        channel_participant_repo,
        Arc::new(ConnectionManager::new()),
        make_message_repo(),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetsaveddialogsbyid as i32
    );
}

#[test]
fn messages_get_saved_dialogs_by_id_returns_payload() {
    let now = Utc::now();
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats(
        1,
        vec![ChatEntity {
            id: 610,
            title: "saved-dialog-by-id".to_string(),
            chat_type: ChatType::Private,
            photo_id: None,
            about: None,
            creator_id: 1,
            participant_count: 3,
            max_participants: 200,
            admin_rights_default: 0,
            banned_rights_default: 0,
            pts: 11,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        }],
    ));
    let channel_repo: Arc<dyn ChannelRepository> = Arc::new(StubChannelRepo::default());
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::default());
    let handler = MessagesGetSavedDialogsByIdHandler::new(
        chat_repo,
        channel_repo,
        channel_participant_repo,
        Arc::new(ConnectionManager::new()),
        make_message_repo(),
    );
    let req = MessagesGetSavedDialogsByIdRequest {
        parent_peer: Some(make_input_peer_user(2)),
        ids: vec![make_input_peer_chat(610), make_input_peer_user(2)],
    };
    let context =
        context_for_user_with_app(1, 1, ApiMethodId::ApiMessagesGetsaveddialogsbyid as i32);
    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("get saved dialogs by id should succeed");
    let decoded = MessagesGetSavedDialogsByIdResponse::decode(encoded.as_slice())
        .expect("response should decode");
    let result = decoded.result.expect("missing saved dialogs by id result");
    match result.kind {
        Some(messages_saved_dialogs::Kind::MessagesSavedDialogs(inner)) => {
            assert_eq!(inner.dialogs.len(), 1);
            assert_eq!(inner.messages.len(), 1);
            assert!(matches!(
                inner.messages[0].kind.as_ref(),
                Some(uk_message::Kind::MessageEmpty(message)) if message.id == 11
            ));
            assert_eq!(inner.chats.len(), 1);
            let chat = &inner.chats[0];
            assert!(matches!(
                chat.kind.as_ref(),
                Some(chat::Kind::Chat(chat_ctor)) if chat_ctor.id == 610
            ));
            assert_eq!(inner.users.len(), 1);
            assert!(matches!(
                inner.users[0].kind.as_ref(),
                Some(user::Kind::User(user_ctor)) if user_ctor.id == 1
            ));
        }
        other => panic!("unexpected saved dialogs by id result: {:?}", other),
    }
}

#[test]
fn messages_get_saved_dialogs_by_id_requires_an_explicit_application_scope() {
    let handler = MessagesGetSavedDialogsByIdHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        Arc::new(ConnectionManager::new()),
        make_message_repo(),
    );
    let req = MessagesGetSavedDialogsByIdRequest {
        parent_peer: None,
        ids: vec![make_input_peer_chat(610)],
    };

    assert!(matches!(
        handler.handle(
            &context_for_user(1, ApiMethodId::ApiMessagesGetsaveddialogsbyid as i32),
            &req.encode_to_vec(),
        ),
        Err(ProtocolError::RpcError { code: 400, .. })
    ));
}

#[test]
fn messages_get_saved_dialogs_includes_visible_channel_payload() {
    let now = Utc::now();
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::default());
    let channel_repo: Arc<dyn ChannelRepository> =
        Arc::new(StubChannelRepo::with_channels(vec![ChannelEntity {
            id: 701,
            title: "saved-channel".to_string(),
            channel_type: ChannelType::Broadcast,
            username: Some("saved_channel".to_string()),
            photo_id: None,
            about: Some("saved channel for dialogs".to_string()),
            creator_id: 2,
            participant_count: 8,
            pts: 15,
            slowmode_seconds: 0,
            forum_enabled: false,
            antispam_enabled: false,
            join_request_required: false,
            invite_link: None,
            admin_rights_default: 0,
            banned_rights_default: 0,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        }]));
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id: 701,
                user_id: 1,
                role: ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
        ]));
    let handler = MessagesGetSavedDialogsHandler::new(
        chat_repo,
        channel_repo,
        channel_participant_repo,
        Arc::new(ConnectionManager::new()),
        make_message_repo(),
    );
    let req = MessagesGetSavedDialogsRequest {
        exclude_pinned: Some(false),
        parent_peer: None,
        offset_date: 0,
        offset_id: 0,
        offset_peer: Some(make_input_peer_user(2)),
        limit: 20,
        hash: 0,
    };
    let context = context_for_user_with_app(1, 1, ApiMethodId::ApiMessagesGetsaveddialogs as i32);
    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("get saved dialogs should succeed");
    let decoded = MessagesGetSavedDialogsResponse::decode(encoded.as_slice())
        .expect("response should decode");
    let result = decoded.result.expect("missing saved dialogs result");
    match result.kind {
        Some(messages_saved_dialogs::Kind::MessagesSavedDialogs(inner)) => {
            assert_eq!(inner.dialogs.len(), 1);
            assert_eq!(inner.messages.len(), 1);
            assert!(matches!(
                inner.messages[0].kind.as_ref(),
                Some(uk_message::Kind::MessageEmpty(message)) if message.id == 15
            ));
            assert_eq!(inner.chats.len(), 1);
            assert!(matches!(
                inner.chats[0].kind.as_ref(),
                Some(chat::Kind::Channel(channel)) if channel.id == 701
            ));
            assert!(matches!(
                inner.dialogs[0].kind.as_ref(),
                Some(saved_dialog::Kind::SavedDialog(dialog))
                    if matches!(
                        dialog.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
                        Some(peer::Kind::PeerChannel(channel_peer)) if channel_peer.channel_id == 701
                    )
            ));
            assert_eq!(inner.users.len(), 1);
            assert!(matches!(
                inner.users[0].kind.as_ref(),
                Some(user::Kind::User(user_ctor)) if user_ctor.id == 2
            ));
        }
        other => panic!("unexpected saved dialogs result: {:?}", other),
    }
}

#[test]
fn messages_get_saved_dialogs_includes_creator_owned_channel_without_membership_row() {
    let now = Utc::now();
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::default());
    let channel_repo: Arc<dyn ChannelRepository> =
        Arc::new(StubChannelRepo::with_channels(vec![ChannelEntity {
            id: 709,
            title: "saved-channel-owned".to_string(),
            channel_type: ChannelType::Broadcast,
            username: Some("saved_owned".to_string()),
            photo_id: None,
            about: Some("owned channel for dialogs".to_string()),
            creator_id: 1,
            participant_count: 4,
            pts: 12,
            slowmode_seconds: 0,
            forum_enabled: false,
            antispam_enabled: false,
            join_request_required: false,
            invite_link: None,
            admin_rights_default: 0,
            banned_rights_default: 0,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        }]));
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::default());
    let handler = MessagesGetSavedDialogsHandler::new(
        chat_repo,
        channel_repo,
        channel_participant_repo,
        Arc::new(ConnectionManager::new()),
        make_message_repo(),
    );
    let req = MessagesGetSavedDialogsRequest {
        exclude_pinned: Some(false),
        parent_peer: None,
        offset_date: 0,
        offset_id: 0,
        offset_peer: Some(make_input_peer_user(2)),
        limit: 20,
        hash: 0,
    };
    let context = context_for_user_with_app(1, 1, ApiMethodId::ApiMessagesGetsaveddialogs as i32);
    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("get saved dialogs should succeed");
    let decoded = MessagesGetSavedDialogsResponse::decode(encoded.as_slice())
        .expect("response should decode");
    let result = decoded.result.expect("missing saved dialogs result");
    match result.kind {
        Some(messages_saved_dialogs::Kind::MessagesSavedDialogs(inner)) => {
            assert_eq!(inner.dialogs.len(), 1);
            assert_eq!(inner.messages.len(), 1);
            assert!(matches!(
                inner.messages[0].kind.as_ref(),
                Some(uk_message::Kind::MessageEmpty(message)) if message.id == 12
            ));
            assert_eq!(inner.chats.len(), 1);
            assert!(matches!(
                inner.chats[0].kind.as_ref(),
                Some(chat::Kind::Channel(channel)) if channel.id == 709
            ));
        }
        other => panic!("unexpected saved dialogs result: {:?}", other),
    }
}

#[test]
fn messages_get_saved_dialogs_by_id_preserves_chat_channel_order() {
    let now = Utc::now();
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats(
        1,
        vec![ChatEntity {
            id: 611,
            title: "saved-dialog-chat".to_string(),
            chat_type: ChatType::Private,
            photo_id: None,
            about: None,
            creator_id: 1,
            participant_count: 3,
            max_participants: 200,
            admin_rights_default: 0,
            banned_rights_default: 0,
            pts: 9,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        }],
    ));
    let channel_repo: Arc<dyn ChannelRepository> =
        Arc::new(StubChannelRepo::with_channels(vec![ChannelEntity {
            id: 702,
            title: "saved-dialog-channel".to_string(),
            channel_type: ChannelType::Megagroup,
            username: None,
            photo_id: None,
            about: None,
            creator_id: 2,
            participant_count: 12,
            pts: 21,
            slowmode_seconds: 30,
            forum_enabled: true,
            antispam_enabled: false,
            join_request_required: false,
            invite_link: None,
            admin_rights_default: 0,
            banned_rights_default: 0,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        }]));
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id: 702,
                user_id: 1,
                role: ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
        ]));
    let handler = MessagesGetSavedDialogsByIdHandler::new(
        chat_repo,
        channel_repo,
        channel_participant_repo,
        Arc::new(ConnectionManager::new()),
        make_message_repo(),
    );
    let req = MessagesGetSavedDialogsByIdRequest {
        parent_peer: None,
        ids: vec![make_input_peer_channel(702), make_input_peer_chat(611)],
    };
    let context =
        context_for_user_with_app(1, 1, ApiMethodId::ApiMessagesGetsaveddialogsbyid as i32);
    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("get saved dialogs by id should succeed");
    let decoded = MessagesGetSavedDialogsByIdResponse::decode(encoded.as_slice())
        .expect("response should decode");
    let result = decoded.result.expect("missing saved dialogs by id result");
    match result.kind {
        Some(messages_saved_dialogs::Kind::MessagesSavedDialogs(inner)) => {
            assert_eq!(inner.chats.len(), 2);
            assert_eq!(inner.messages.len(), 2);
            assert!(matches!(
                inner.chats[0].kind.as_ref(),
                Some(chat::Kind::Channel(channel)) if channel.id == 702
            ));
            assert!(matches!(
                inner.chats[1].kind.as_ref(),
                Some(chat::Kind::Chat(chat_ctor)) if chat_ctor.id == 611
            ));
            assert_eq!(inner.users.len(), 2);
            assert!(matches!(
                inner.users[0].kind.as_ref(),
                Some(user::Kind::User(user_ctor)) if user_ctor.id == 2
            ));
            assert!(matches!(
                inner.users[1].kind.as_ref(),
                Some(user::Kind::User(user_ctor)) if user_ctor.id == 1
            ));
        }
        other => panic!("unexpected saved dialogs by id result: {:?}", other),
    }
}

#[test]
fn messages_get_saved_dialogs_parent_peer_channel_filters_items() {
    let now = Utc::now();
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats(
        1,
        vec![ChatEntity {
            id: 612,
            title: "saved-dialog-chat-parent-filter".to_string(),
            chat_type: ChatType::Private,
            photo_id: None,
            about: None,
            creator_id: 1,
            participant_count: 2,
            max_participants: 200,
            admin_rights_default: 0,
            banned_rights_default: 0,
            pts: 7,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        }],
    ));
    let channel_repo: Arc<dyn ChannelRepository> = Arc::new(StubChannelRepo::with_channels(vec![
        ChannelEntity {
            id: 703,
            title: "saved-channel-parent-703".to_string(),
            channel_type: ChannelType::Megagroup,
            username: None,
            photo_id: None,
            about: None,
            creator_id: 2,
            participant_count: 9,
            pts: 15,
            slowmode_seconds: 0,
            forum_enabled: false,
            antispam_enabled: false,
            join_request_required: false,
            invite_link: None,
            admin_rights_default: 0,
            banned_rights_default: 0,
            created_at: now,
            updated_at: now + chrono::Duration::seconds(1),
            deleted_at: None,
        },
        ChannelEntity {
            id: 704,
            title: "saved-channel-parent-704".to_string(),
            channel_type: ChannelType::Megagroup,
            username: None,
            photo_id: None,
            about: None,
            creator_id: 2,
            participant_count: 10,
            pts: 16,
            slowmode_seconds: 0,
            forum_enabled: false,
            antispam_enabled: false,
            join_request_required: false,
            invite_link: None,
            admin_rights_default: 0,
            banned_rights_default: 0,
            created_at: now,
            updated_at: now + chrono::Duration::seconds(2),
            deleted_at: None,
        },
    ]));
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id: 703,
                user_id: 1,
                role: ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
            ChannelParticipantEntity {
                channel_id: 704,
                user_id: 1,
                role: ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
        ]));
    let handler = MessagesGetSavedDialogsHandler::new(
        chat_repo,
        channel_repo,
        channel_participant_repo,
        Arc::new(ConnectionManager::new()),
        make_message_repo(),
    );
    let req = MessagesGetSavedDialogsRequest {
        exclude_pinned: Some(false),
        parent_peer: Some(make_input_peer_channel(703)),
        offset_date: 0,
        offset_id: 0,
        offset_peer: Some(make_input_peer_user(2)),
        limit: 20,
        hash: 0,
    };
    let context = context_for_user_with_app(1, 1, ApiMethodId::ApiMessagesGetsaveddialogs as i32);
    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("get saved dialogs should succeed");
    let decoded = MessagesGetSavedDialogsResponse::decode(encoded.as_slice())
        .expect("response should decode");
    let result = decoded.result.expect("missing saved dialogs result");
    match result.kind {
        Some(messages_saved_dialogs::Kind::MessagesSavedDialogs(inner)) => {
            assert_eq!(inner.dialogs.len(), 1);
            assert_eq!(inner.chats.len(), 1);
            assert!(matches!(
                inner.chats[0].kind.as_ref(),
                Some(chat::Kind::Channel(channel)) if channel.id == 703
            ));
        }
        other => panic!("unexpected saved dialogs result: {:?}", other),
    }
}

#[test]
fn should_limit_saved_dialogs_by_id_to_the_exact_parent_peer() {
    let now = Utc::now();
    let id = 612;
    let chats = Arc::new(StubChatRepo::with_user_chats(
        1,
        vec![ChatEntity {
            id,
            title: "parent group".into(),
            chat_type: ChatType::Private,
            photo_id: None,
            about: None,
            creator_id: 1,
            participant_count: 2,
            max_participants: 200,
            admin_rights_default: 0,
            banned_rights_default: 0,
            pts: 7,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        }],
    ));
    let channels = Arc::new(StubChannelRepo::with_channels(vec![ChannelEntity {
        id,
        title: "same number channel".into(),
        channel_type: ChannelType::Broadcast,
        username: None,
        photo_id: None,
        about: None,
        creator_id: 1,
        participant_count: 3,
        pts: 8,
        slowmode_seconds: 0,
        forum_enabled: false,
        antispam_enabled: false,
        join_request_required: false,
        invite_link: None,
        admin_rights_default: 0,
        banned_rights_default: 0,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    }]));
    let handler = MessagesGetSavedDialogsByIdHandler::new(
        chats,
        channels,
        Arc::new(StubChannelParticipantRepo::default()),
        Arc::new(ConnectionManager::new()),
        make_message_repo(),
    );
    let ctx = context_for_user_with_app(1, 1, handler.method_id());
    let request = MessagesGetSavedDialogsByIdRequest {
        parent_peer: Some(make_input_peer_chat(id)),
        ids: vec![make_input_peer_channel(id), make_input_peer_chat(id)],
    };
    let encoded = handler.handle(&ctx, &request.encode_to_vec()).unwrap();
    let response = MessagesGetSavedDialogsByIdResponse::decode(encoded.as_slice()).unwrap();
    let Some(messages_saved_dialogs::Kind::MessagesSavedDialogs(result)) =
        response.result.and_then(|value| value.kind)
    else {
        panic!("expected the selected saved dialog");
    };
    assert_eq!(result.dialogs.len(), 1);
    assert_eq!(result.chats.len(), 1);
    assert!(matches!(result.chats[0].kind.as_ref(), Some(chat::Kind::Chat(chat)) if chat.id == id));
    assert_eq!(result.messages.len(), 1);
}

#[test]
fn messages_get_saved_dialogs_offset_peer_channel_filters_older_ids() {
    let now = Utc::now();
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats(
        1,
        vec![ChatEntity {
            id: 630,
            title: "saved-dialog-chat-offset-630".to_string(),
            chat_type: ChatType::Private,
            photo_id: None,
            about: None,
            creator_id: 1,
            participant_count: 2,
            max_participants: 200,
            admin_rights_default: 0,
            banned_rights_default: 0,
            pts: 7,
            created_at: now,
            updated_at: now + chrono::Duration::seconds(3),
            deleted_at: None,
        }],
    ));
    let channel_repo: Arc<dyn ChannelRepository> = Arc::new(StubChannelRepo::with_channels(vec![
        ChannelEntity {
            id: 705,
            title: "saved-channel-offset-705".to_string(),
            channel_type: ChannelType::Broadcast,
            username: None,
            photo_id: None,
            about: None,
            creator_id: 2,
            participant_count: 10,
            pts: 20,
            slowmode_seconds: 0,
            forum_enabled: false,
            antispam_enabled: false,
            join_request_required: false,
            invite_link: None,
            admin_rights_default: 0,
            banned_rights_default: 0,
            created_at: now,
            updated_at: now + chrono::Duration::seconds(4),
            deleted_at: None,
        },
        ChannelEntity {
            id: 702,
            title: "saved-channel-offset-702".to_string(),
            channel_type: ChannelType::Broadcast,
            username: None,
            photo_id: None,
            about: None,
            creator_id: 2,
            participant_count: 11,
            pts: 21,
            slowmode_seconds: 0,
            forum_enabled: false,
            antispam_enabled: false,
            join_request_required: false,
            invite_link: None,
            admin_rights_default: 0,
            banned_rights_default: 0,
            created_at: now,
            updated_at: now + chrono::Duration::seconds(2),
            deleted_at: None,
        },
    ]));
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id: 705,
                user_id: 1,
                role: ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
            ChannelParticipantEntity {
                channel_id: 702,
                user_id: 1,
                role: ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
        ]));
    let handler = MessagesGetSavedDialogsHandler::new(
        chat_repo,
        channel_repo,
        channel_participant_repo,
        Arc::new(ConnectionManager::new()),
        make_message_repo(),
    );
    let req = MessagesGetSavedDialogsRequest {
        exclude_pinned: Some(false),
        parent_peer: None,
        offset_date: 0,
        offset_id: 0,
        offset_peer: Some(make_input_peer_channel(703)),
        limit: 20,
        hash: 0,
    };
    let context = context_for_user_with_app(1, 1, ApiMethodId::ApiMessagesGetsaveddialogs as i32);
    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("get saved dialogs should succeed");
    let decoded = MessagesGetSavedDialogsResponse::decode(encoded.as_slice())
        .expect("response should decode");
    let result = decoded.result.expect("missing saved dialogs result");
    match result.kind {
        Some(messages_saved_dialogs::Kind::MessagesSavedDialogs(inner)) => {
            assert_eq!(inner.dialogs.len(), 2);
            assert_eq!(inner.chats.len(), 2);
            assert!(inner.chats.iter().any(|chat_item| {
                matches!(
                    chat_item.kind.as_ref(),
                    Some(chat::Kind::Channel(channel)) if channel.id == 702
                )
            }));
            assert!(inner.chats.iter().any(|chat_item| {
                matches!(
                    chat_item.kind.as_ref(),
                    Some(chat::Kind::Chat(chat_ctor)) if chat_ctor.id == 630
                )
            }));
        }
        other => panic!("unexpected saved dialogs result: {:?}", other),
    }
}

#[test]
fn messages_get_saved_dialogs_by_id_drops_invisible_channel_ids() {
    let now = Utc::now();
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::default());
    let channel_repo: Arc<dyn ChannelRepository> = Arc::new(StubChannelRepo::with_channels(vec![
        ChannelEntity {
            id: 706,
            title: "saved-channel-visible".to_string(),
            channel_type: ChannelType::Broadcast,
            username: None,
            photo_id: None,
            about: None,
            creator_id: 2,
            participant_count: 12,
            pts: 22,
            slowmode_seconds: 0,
            forum_enabled: false,
            antispam_enabled: false,
            join_request_required: false,
            invite_link: None,
            admin_rights_default: 0,
            banned_rights_default: 0,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        },
        ChannelEntity {
            id: 707,
            title: "saved-channel-hidden".to_string(),
            channel_type: ChannelType::Broadcast,
            username: None,
            photo_id: None,
            about: None,
            creator_id: 3,
            participant_count: 13,
            pts: 23,
            slowmode_seconds: 0,
            forum_enabled: false,
            antispam_enabled: false,
            join_request_required: false,
            invite_link: None,
            admin_rights_default: 0,
            banned_rights_default: 0,
            created_at: now,
            updated_at: now + chrono::Duration::seconds(1),
            deleted_at: None,
        },
    ]));
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id: 706,
                user_id: 1,
                role: ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
        ]));
    let handler = MessagesGetSavedDialogsByIdHandler::new(
        chat_repo,
        channel_repo,
        channel_participant_repo,
        Arc::new(ConnectionManager::new()),
        make_message_repo(),
    );
    let req = MessagesGetSavedDialogsByIdRequest {
        parent_peer: None,
        ids: vec![make_input_peer_channel(707), make_input_peer_channel(706)],
    };
    let context =
        context_for_user_with_app(1, 1, ApiMethodId::ApiMessagesGetsaveddialogsbyid as i32);
    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("get saved dialogs by id should succeed");
    let decoded = MessagesGetSavedDialogsByIdResponse::decode(encoded.as_slice())
        .expect("response should decode");
    let result = decoded.result.expect("missing saved dialogs by id result");
    match result.kind {
        Some(messages_saved_dialogs::Kind::MessagesSavedDialogs(inner)) => {
            assert_eq!(inner.dialogs.len(), 1);
            assert_eq!(inner.chats.len(), 1);
            assert!(matches!(
                inner.chats[0].kind.as_ref(),
                Some(chat::Kind::Channel(channel)) if channel.id == 706
            ));
        }
        other => panic!("unexpected saved dialogs by id result: {:?}", other),
    }
}

#[test]
fn messages_get_pinned_saved_dialogs_method_id() {
    let handler = MessagesGetPinnedSavedDialogsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetpinnedsaveddialogs as i32
    );
}

#[test]
fn messages_get_pinned_saved_dialogs_fails_closed_without_app_scoped_pin_state() {
    let handler = MessagesGetPinnedSavedDialogsHandler::new();
    let req = MessagesGetPinnedSavedDialogsRequest {};
    let context =
        context_for_user_with_app(1, 1, ApiMethodId::ApiMessagesGetpinnedsaveddialogs as i32);
    assert!(matches!(
        handler.handle(&context, &req.encode_to_vec()),
        Err(ProtocolError::RpcError { code: 501, .. })
    ));
}

#[test]
fn messages_toggle_saved_dialog_pin_method_id() {
    let handler = MessagesToggleSavedDialogPinHandler::new(Arc::new(StubContactRepo::default()));
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesTogglesaveddialogpin as i32
    );
}

#[test]
fn messages_toggle_saved_dialog_pin_fails_closed_without_app_scoped_state() {
    let handler = MessagesToggleSavedDialogPinHandler::new(Arc::new(StubContactRepo::default()));
    let req = MessagesToggleSavedDialogPinRequest {
        pinned: Some(true),
        peer: Some(make_input_dialog_peer(make_input_peer_chat(611))),
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesTogglesaveddialogpin as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("saved dialog pin must not write unscoped user state");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_reorder_pinned_saved_dialogs_method_id() {
    let handler =
        MessagesReorderPinnedSavedDialogsHandler::new(Arc::new(StubContactRepo::default()));
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesReorderpinnedsaveddialogs as i32
    );
}

#[test]
fn messages_reorder_pinned_saved_dialogs_fail_closed_without_app_scoped_state() {
    let handler =
        MessagesReorderPinnedSavedDialogsHandler::new(Arc::new(StubContactRepo::default()));
    let req = MessagesReorderPinnedSavedDialogsRequest {
        force: Some(true),
        order: vec![
            make_input_dialog_peer(make_input_peer_chat(611)),
            make_input_dialog_peer(make_input_peer_channel(702)),
        ],
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesReorderpinnedsaveddialogs as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("saved dialog pin order must not write unscoped user state");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn pinned_saved_dialog_mutations_both_fail_closed_without_app_scoped_state() {
    let contact_repo: Arc<dyn ContactRepository> = Arc::new(StubContactRepo::default());
    let toggle_handler = MessagesToggleSavedDialogPinHandler::new(Arc::clone(&contact_repo));
    let reorder_handler = MessagesReorderPinnedSavedDialogsHandler::new(Arc::clone(&contact_repo));
    let context = context_for_user(1, ApiMethodId::ApiMessagesTogglesaveddialogpin as i32);
    let toggle_req = MessagesToggleSavedDialogPinRequest {
        pinned: Some(true),
        peer: Some(make_input_dialog_peer(make_input_peer_chat(611))),
    };
    let reorder_req = MessagesReorderPinnedSavedDialogsRequest {
        force: Some(true),
        order: vec![
            make_input_dialog_peer(make_input_peer_channel(702)),
            make_input_dialog_peer(make_input_peer_chat(611)),
        ],
    };
    assert!(matches!(
        toggle_handler.handle(&context, &toggle_req.encode_to_vec()),
        Err(ProtocolError::RpcError { code: 501, .. })
    ));
    assert!(matches!(
        reorder_handler.handle(&context, &reorder_req.encode_to_vec()),
        Err(ProtocolError::RpcError { code: 501, .. })
    ));
}
