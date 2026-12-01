//! `message_ops_handlers` tests: dialogs.

use super::*;

#[test]
fn messages_get_dialogs_returns_user_chats_with_limit() {
    let now = Utc::now();
    let older_chat = ChatEntity {
        id: 410,
        title: "older-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 3,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let newer_chat = ChatEntity {
        id: 420,
        title: "newer-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 5,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 8,
        created_at: now + chrono::Duration::seconds(1),
        updated_at: now + chrono::Duration::seconds(1),
        deleted_at: None,
    };

    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats(
        42,
        vec![older_chat, newer_chat],
    ));
    let handler = MessagesGetDialogsHandler::new(
        Arc::new(StubDialogRepo::default()),
        chat_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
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
        limit: 1,
        hash: 0,
        ..Default::default()
    };

    let response = handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesGetdialogs as i32),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetDialogsResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing dialogs result");
    let (dialogs, chats) = match result.kind.expect("missing dialogs kind") {
        messages_dialogs::Kind::MessagesDialogs(inner) => (inner.dialogs, inner.chats),
        messages_dialogs::Kind::MessagesDialogsSlice(inner) => (inner.dialogs, inner.chats),
        other => panic!("unexpected dialogs kind: {:?}", other),
    };

    assert_eq!(dialogs.len(), 1);
    assert_eq!(chats.len(), 1);
    let dialog = &dialogs[0];
    let Some(dialog::Kind::Dialog(dialog_inner)) = dialog.kind.as_ref() else {
        panic!("unexpected dialog kind");
    };
    let Some(peer::Kind::PeerChat(peer_inner)) =
        dialog_inner.peer.as_ref().and_then(|p| p.kind.as_ref())
    else {
        panic!("unexpected dialog peer kind");
    };
    assert_eq!(peer_inner.chat_id, 420);
}

#[test]
fn messages_get_dialogs_requires_an_explicit_application_scope() {
    let handler = MessagesGetDialogsHandler::new(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetDialogsRequest {
        limit: 20,
        ..Default::default()
    };

    assert!(matches!(
        handler.handle(
            &context_for_user(42, ApiMethodId::ApiMessagesGetdialogs as i32),
            &req.encode_to_vec(),
        ),
        Err(ProtocolError::RpcError { code: 400, .. })
    ));
}

#[test]
fn messages_get_dialogs_does_not_fill_a_dialog_from_another_application_resource() {
    let now = Utc::now();
    let other_app_chat = ChatEntity {
        id: 430,
        title: "other-app-dialog-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 1,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 430,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 1,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: now.timestamp(),
        },
    ]));
    let handler = MessagesGetDialogsHandler::new(
        dialog_repo,
        Arc::new(StubChatRepo::with_app_user_chats(vec![(
            2,
            42,
            vec![other_app_chat],
        )])),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetDialogsRequest {
        limit: 20,
        ..Default::default()
    };

    let response = handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesGetdialogs as i32),
            &req.encode_to_vec(),
        )
        .expect("scoped dialog lookup should succeed");
    let decoded = MessagesGetDialogsResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing dialogs result");
    match result.kind.expect("missing dialogs kind") {
        messages_dialogs::Kind::MessagesDialogs(inner) => {
            assert!(inner.dialogs.is_empty());
            assert!(inner.chats.is_empty());
        }
        messages_dialogs::Kind::MessagesDialogsSlice(inner) => {
            assert!(inner.dialogs.is_empty());
            assert!(inner.chats.is_empty());
        }
        other => panic!("unexpected dialogs result kind: {:?}", other),
    }
}

#[test]
fn messages_get_dialogs_returns_repository_top_message() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 421,
        title: "dialogs-top-message-chat".to_string(),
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
        updated_at: now + chrono::Duration::seconds(1),
        deleted_at: None,
    };

    let chat_repo: Arc<dyn ChatRepository> =
        Arc::new(StubChatRepo::with_user_chats(42, vec![chat]));
    let message_repo = make_message_repo();
    message_repo.insert_app_protocol_message(
        1,
        "chat",
        421,
        "dialogs-top-message",
        77,
        7011,
        now + chrono::Duration::seconds(2),
    );
    message_repo.insert_app_protocol_message(
        2,
        "chat",
        421,
        "other-app-newer-dialogs-top-message",
        77,
        9011,
        now + chrono::Duration::seconds(3),
    );

    let handler = MessagesGetDialogsHandler::new(
        Arc::new(StubDialogRepo::default()),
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
        .unwrap();
    let decoded = MessagesGetDialogsResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing dialogs result");
    let messages_dialogs::Kind::MessagesDialogs(inner) = result.kind.expect("missing dialogs kind")
    else {
        panic!("unexpected dialogs kind");
    };

    assert_eq!(inner.dialogs.len(), 1);
    assert_eq!(inner.messages.len(), 1);
    assert!(matches!(
        inner.dialogs[0].kind.as_ref(),
        Some(dialog::Kind::Dialog(value)) if value.top_message == 7011
    ));
    assert!(matches!(
        inner.messages[0].kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(value))
            if value.id == 7011 && value.payload == "dialogs-top-message"
    ));
}

#[test]
fn messages_get_dialogs_reads_dialog_repository_metadata() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 422,
        title: "dialogs-state-chat".to_string(),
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

    let chat_repo: Arc<dyn ChatRepository> =
        Arc::new(StubChatRepo::with_user_chats(42, vec![chat]));
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "chat",
        422,
        "dialogs-state-top-message",
        77,
        8001,
        now + chrono::Duration::seconds(2),
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 422,
            top_message: 8001,
            read_inbox_max: 7000,
            unread_count: 7,
            pts: 9,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    assert!(dialog_repo
        .get_dialog(1, "chat", 422)
        .expect("dialog repo lookup should succeed")
        .is_some());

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
            assert_eq!(value.top_message, 8001);
            assert_eq!(value.unread_count, 7);
            assert_eq!(value.read_inbox_max_id, 7000);
            assert_eq!(value.pts, Some(9));
        }
        other => panic!("unexpected dialog kind: {:?}", other),
    }
}

#[test]
fn messages_get_dialogs_derives_read_outbox_max_from_caller_messages() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 423,
        title: "dialogs-outbox-chat".to_string(),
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

    let chat_repo: Arc<dyn ChatRepository> =
        Arc::new(StubChatRepo::with_user_chats(42, vec![chat]));
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "chat",
        423,
        "inbound-dialog-message",
        7,
        8001,
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_protocol_message(
        "chat",
        423,
        "outbound-dialog-message",
        42,
        8002,
        now + chrono::Duration::seconds(2),
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 423,
            top_message: 8002,
            read_inbox_max: 8001,
            unread_count: 0,
            pts: 9,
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
            assert_eq!(value.read_inbox_max_id, 8001);
            assert_eq!(value.read_outbox_max_id, 8002);
        }
        other => panic!("unexpected dialog kind: {:?}", other),
    }
}

#[test]
fn messages_get_dialogs_derives_unread_mentions_without_changing_unread_count() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 424,
        title: "dialogs-unread-mentions-chat".to_string(),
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

    let chat_repo: Arc<dyn ChatRepository> =
        Arc::new(StubChatRepo::with_user_chats(42, vec![chat]));
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message_with(
        "chat",
        424,
        "@you old read mention",
        7,
        8100,
        "text",
        Some(serde_json::json!({ "mentions": [42] })),
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_protocol_message_with(
        "chat",
        424,
        "@you unread mention",
        7,
        8102,
        "text",
        Some(serde_json::json!({ "mentions": [42] })),
        now + chrono::Duration::seconds(2),
    );
    message_repo.insert_protocol_message_with(
        "chat",
        424,
        "@self unread mention",
        42,
        8103,
        "text",
        Some(serde_json::json!({ "mentions": [42] })),
        now + chrono::Duration::seconds(3),
    );
    message_repo.insert_protocol_message(
        "chat",
        424,
        "plain unread",
        7,
        8104,
        now + chrono::Duration::seconds(4),
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 424,
            top_message: 8104,
            read_inbox_max: 8101,
            unread_count: 2,
            pts: 9,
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
            assert_eq!(value.read_inbox_max_id, 8101);
            assert_eq!(value.unread_count, 2);
            assert_eq!(value.unread_mentions_count, 1);
            assert_eq!(value.unread_reactions_count, 0);
        }
        other => panic!("unexpected dialog kind: {:?}", other),
    }
}

#[test]
fn messages_get_dialogs_uses_dialog_repository_as_list_source_and_sort_order() {
    let now = Utc::now();
    let normal_chat = ChatEntity {
        id: 430,
        title: "normal-dialog-chat".to_string(),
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
    let pinned_empty_chat = ChatEntity {
        id: 431,
        title: "pinned-empty-dialog-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 11,
        created_at: now + chrono::Duration::seconds(1),
        updated_at: now + chrono::Duration::seconds(1),
        deleted_at: None,
    };
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats_and_lookup(
        42,
        vec![normal_chat.clone()],
        vec![normal_chat, pinned_empty_chat],
    ));
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "chat",
        430,
        "normal-dialog-top-message",
        7,
        8101,
        now + chrono::Duration::seconds(10),
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 430,
            top_message: 8101,
            read_inbox_max: 8000,
            unread_count: 2,
            pts: 8,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 431,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 11,
            folder_id: 0,
            pinned_order: Some(1),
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

    assert_eq!(inner.dialogs.len(), 2);
    assert_eq!(inner.messages.len(), 1);
    let peers = inner
        .dialogs
        .iter()
        .map(|dialog| {
            let Some(dialog::Kind::Dialog(inner)) = dialog.kind.as_ref() else {
                panic!("unexpected dialog kind");
            };
            let Some(peer::Kind::PeerChat(peer)) =
                inner.peer.as_ref().and_then(|peer| peer.kind.as_ref())
            else {
                panic!("unexpected dialog peer kind");
            };
            (
                peer.chat_id,
                inner.pinned.unwrap_or(false),
                inner.top_message,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(peers, vec![(431, true, 0), (430, false, 8101)]);
    assert!(matches!(
        inner.messages[0].kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(value))
            if value.id == 8101 && value.payload == "normal-dialog-top-message"
    ));
}

#[test]
fn messages_get_dialogs_1000_dialog_homepage_p95_under_200ms_contract() {
    let now = Utc::now();
    let caller_id = 42;
    let app_id = 1;
    let mut chats = Vec::with_capacity(1000);
    let mut lookup_chats = Vec::with_capacity(1000);
    let mut dialogs = Vec::with_capacity(1000);

    for i in 0..1000_i64 {
        let chat_id = 10_000 + i;
        let created_at = now + chrono::Duration::seconds(i);
        let updated_at = now + chrono::Duration::seconds(i);
        let chat = ChatEntity {
            id: chat_id,
            title: format!("home-dialog-chat-{i}"),
            chat_type: ChatType::Private,
            photo_id: None,
            about: None,
            creator_id: caller_id,
            participant_count: 2,
            max_participants: 200,
            admin_rights_default: 0,
            banned_rights_default: 0,
            pts: i,
            created_at,
            updated_at,
            deleted_at: None,
        };
        chats.push(chat.clone());
        lookup_chats.push(chat.clone());
        dialogs.push(crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: chat_id,
            top_message: 50_000 + i,
            read_inbox_max: 0,
            unread_count: 0,
            pts: i,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: updated_at.timestamp(),
        });
    }

    let message_repo = make_message_repo();
    for i in 0..1000_i64 {
        let chat_id = 10_000 + i;
        let updated_at = now + chrono::Duration::seconds(i);
        message_repo.insert_app_protocol_message(
            app_id,
            "chat",
            chat_id,
            &format!("home-dialog-message-{i}"),
            7,
            70_000 + i,
            updated_at,
        );
    }

    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats_and_lookup(
        caller_id,
        chats,
        lookup_chats,
    ));
    let handler = MessagesGetDialogsHandler::new(
        Arc::new(StubDialogRepo::with_dialogs(dialogs)),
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
        limit: 50,
        hash: 0,
        ..Default::default()
    };

    let mut samples = Vec::with_capacity(48);
    for _ in 0..48 {
        let started = Instant::now();
        let response = handler
            .handle(
                &context_for_user_with_app(
                    caller_id,
                    app_id,
                    ApiMethodId::ApiMessagesGetdialogs as i32,
                ),
                &req.encode_to_vec(),
            )
            .expect("messages.getDialogs should succeed");
        samples.push(started.elapsed().as_micros());
        let decoded = MessagesGetDialogsResponse::decode(response.as_slice())
            .expect("response should decode");
        let result = decoded.result.expect("missing dialogs result");
        let dialogs = match result.kind.expect("missing dialogs kind") {
            messages_dialogs::Kind::MessagesDialogs(inner) => inner.dialogs,
            messages_dialogs::Kind::MessagesDialogsSlice(inner) => inner.dialogs,
            other => panic!("unexpected dialogs kind: {:?}", other),
        };
        assert_eq!(dialogs.len(), 50);
    }

    let p95 = p95_duration_us_ignoring_scheduler_outliers(samples.as_mut_slice());
    let max = samples.last().copied().unwrap_or(0);
    assert!(
            p95 < 200_000,
            "messages.getDialogs 1000-dialog homepage p95 {}us exceeded target 200_000us; max={}us; samples={:?}",
            p95,
            max,
            samples
        );
    eprintln!(
        "messages.getDialogs 1000-dialog homepage p95={}us max={}us over {} samples",
        p95,
        max,
        samples.len()
    );
}

#[test]
fn messages_get_dialogs_uses_stable_cursor_after_offset_peer() {
    let now = Utc::now();
    let chat_10 = ChatEntity {
        id: 10,
        title: "cursor-first-chat".to_string(),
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
    let chat_20 = ChatEntity {
        id: 20,
        title: "cursor-offset-chat".to_string(),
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
    let chat_30 = ChatEntity {
        id: 30,
        title: "cursor-after-chat".to_string(),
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
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats_and_lookup(
        42,
        Vec::new(),
        vec![chat_10, chat_20, chat_30],
    ));
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "chat",
        10,
        "cursor-first-message",
        7,
        9003,
        now + chrono::Duration::seconds(3),
    );
    message_repo.insert_protocol_message(
        "chat",
        20,
        "cursor-offset-message",
        7,
        9002,
        now + chrono::Duration::seconds(2),
    );
    message_repo.insert_protocol_message(
        "chat",
        30,
        "cursor-after-message",
        7,
        9001,
        now + chrono::Duration::seconds(1),
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 10,
            top_message: 9003,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 8,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 20,
            top_message: 9002,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 8,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 30,
            top_message: 9001,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 8,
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
        offset_id: 9002,
        offset_peer: Some(make_input_peer_chat(20)),
        limit: 10,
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
    let (dialogs, messages) = match result.kind.expect("missing dialogs kind") {
        messages_dialogs::Kind::MessagesDialogs(inner) => (inner.dialogs, inner.messages),
        messages_dialogs::Kind::MessagesDialogsSlice(inner) => (inner.dialogs, inner.messages),
        other => panic!("unexpected dialogs kind: {:?}", other),
    };

    let peers = dialogs
        .iter()
        .map(|dialog| {
            let Some(dialog::Kind::Dialog(inner)) = dialog.kind.as_ref() else {
                panic!("unexpected dialog kind");
            };
            let Some(peer::Kind::PeerChat(peer)) =
                inner.peer.as_ref().and_then(|peer| peer.kind.as_ref())
            else {
                panic!("unexpected dialog peer kind");
            };
            (peer.chat_id, inner.top_message)
        })
        .collect::<Vec<_>>();
    assert_eq!(peers, vec![(30, 9001)]);
    assert!(matches!(
        messages[0].kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(value))
            if value.id == 9001 && value.payload == "cursor-after-message"
    ));
}

#[test]
fn messages_get_dialogs_uses_full_sort_cursor_when_offset_peer_is_missing() {
    let now = Utc::now();
    let updated_at = 1_777_000_000_i64;
    let chat_10 = ChatEntity {
        id: 10,
        title: "missing-cursor-before".to_string(),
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
    let chat_20 = ChatEntity {
        id: 20,
        title: "missing-cursor-boundary".to_string(),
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
        deleted_at: Some(now),
    };
    let chat_30 = ChatEntity {
        id: 30,
        title: "missing-cursor-after-same-sort-key".to_string(),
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
    let chat_40 = ChatEntity {
        id: 40,
        title: "missing-cursor-after-older-message".to_string(),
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
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats_and_lookup(
        42,
        Vec::new(),
        vec![chat_10, chat_20, chat_30, chat_40],
    ));
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "chat",
        10,
        "missing-cursor-before-message",
        7,
        9003,
        now + chrono::Duration::seconds(3),
    );
    message_repo.insert_protocol_message(
        "chat",
        20,
        "missing-cursor-boundary-message",
        7,
        9002,
        now + chrono::Duration::seconds(2),
    );
    message_repo.insert_protocol_message(
        "chat",
        30,
        "missing-cursor-same-message-id-after-peer",
        7,
        9002,
        now + chrono::Duration::seconds(2),
    );
    message_repo.insert_protocol_message(
        "chat",
        40,
        "missing-cursor-older-message",
        7,
        9001,
        now + chrono::Duration::seconds(1),
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 10,
            top_message: 9003,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 8,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 20,
            top_message: 9002,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 8,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 30,
            top_message: 9002,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 8,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 40,
            top_message: 9001,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 8,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at,
        },
    ]));

    let handler = MessagesGetDialogsHandler::new(
        dialog_repo,
        chat_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        message_repo,
        mapped_tenant_app_mappings(),
    )
    .with_chat_participants(chat_participant_repo_with_member_for_app(1, 20, 42));
    let req = MessagesGetDialogsRequest {
        exclude_pinned: Some(false),
        folder_id: None,
        offset_date: updated_at as i32,
        offset_id: 9002,
        offset_peer: Some(make_input_peer_chat(20)),
        limit: 10,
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
    let dialogs = match result.kind.expect("missing dialogs kind") {
        messages_dialogs::Kind::MessagesDialogs(inner) => inner.dialogs,
        messages_dialogs::Kind::MessagesDialogsSlice(inner) => inner.dialogs,
        other => panic!("unexpected dialogs kind: {:?}", other),
    };

    let peers = dialogs
        .iter()
        .map(|dialog| {
            let Some(dialog::Kind::Dialog(inner)) = dialog.kind.as_ref() else {
                panic!("unexpected dialog kind");
            };
            let Some(peer::Kind::PeerChat(peer)) =
                inner.peer.as_ref().and_then(|peer| peer.kind.as_ref())
            else {
                panic!("unexpected dialog peer kind");
            };
            (peer.chat_id, inner.top_message)
        })
        .collect::<Vec<_>>();
    assert_eq!(peers, vec![(30, 9002), (40, 9001)]);
}

#[test]
fn messages_get_dialogs_uses_repository_pinned_cursor_when_offset_peer_is_missing() {
    let now = Utc::now();
    let pinned_boundary_chat = ChatEntity {
        id: 20,
        title: "deleted-pinned-cursor".to_string(),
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
        deleted_at: Some(now),
    };
    let pinned_after_chat = ChatEntity {
        id: 30,
        title: "visible-pinned-after-cursor".to_string(),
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
    let normal_chat = ChatEntity {
        id: 40,
        title: "normal-after-pinned".to_string(),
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
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats_and_lookup(
        42,
        Vec::new(),
        vec![pinned_boundary_chat, pinned_after_chat, normal_chat],
    ));
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "chat",
        20,
        "deleted-pinned-cursor-message",
        7,
        100,
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_protocol_message(
        "chat",
        30,
        "visible-pinned-after-cursor-message",
        7,
        900,
        now + chrono::Duration::seconds(2),
    );
    message_repo.insert_protocol_message(
        "chat",
        40,
        "normal-after-pinned-message",
        7,
        800,
        now + chrono::Duration::seconds(3),
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 20,
            top_message: 100,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 8,
            folder_id: 0,
            pinned_order: Some(1),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 100,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 30,
            top_message: 900,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 8,
            folder_id: 0,
            pinned_order: Some(2),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 300,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 40,
            top_message: 800,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 8,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 400,
        },
    ]));

    let handler = MessagesGetDialogsHandler::new(
        dialog_repo,
        chat_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        message_repo,
        mapped_tenant_app_mappings(),
    )
    .with_chat_participants(chat_participant_repo_with_member_for_app(1, 20, 42));
    let req = MessagesGetDialogsRequest {
        exclude_pinned: Some(false),
        folder_id: None,
        offset_date: 100,
        offset_id: 100,
        offset_peer: Some(make_input_peer_chat(20)),
        limit: 10,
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

    let peers = inner
        .dialogs
        .iter()
        .map(|dialog| {
            let Some(dialog::Kind::Dialog(inner)) = dialog.kind.as_ref() else {
                panic!("unexpected dialog kind");
            };
            let Some(peer::Kind::PeerChat(peer)) =
                inner.peer.as_ref().and_then(|peer| peer.kind.as_ref())
            else {
                panic!("unexpected dialog peer kind");
            };
            (
                peer.chat_id,
                inner.top_message,
                inner.pinned.unwrap_or(false),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(peers, vec![(30, 900, true), (40, 800, false)]);
}

#[test]
fn messages_get_dialogs_orders_repository_source_by_updated_at_before_top_message() {
    let now = Utc::now();
    let recently_recalculated_chat = ChatEntity {
        id: 32,
        title: "recently-recalculated-dialog".to_string(),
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
    let older_high_message_chat = ChatEntity {
        id: 64,
        title: "older-high-message-dialog".to_string(),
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
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats_and_lookup(
        42,
        Vec::new(),
        vec![recently_recalculated_chat, older_high_message_chat],
    ));
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "chat",
        32,
        "recent-dialog-after-delete-recalc",
        7,
        1001,
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_protocol_message(
        "chat",
        64,
        "older-dialog-high-top-message",
        7,
        9001,
        now + chrono::Duration::seconds(2),
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 32,
            top_message: 1001,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 8,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 200,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 64,
            top_message: 9001,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 8,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 100,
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
        limit: 10,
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

    let peers = inner
        .dialogs
        .iter()
        .map(|dialog| {
            let Some(dialog::Kind::Dialog(inner)) = dialog.kind.as_ref() else {
                panic!("unexpected dialog kind");
            };
            let Some(peer::Kind::PeerChat(peer)) =
                inner.peer.as_ref().and_then(|peer| peer.kind.as_ref())
            else {
                panic!("unexpected dialog peer kind");
            };
            (peer.chat_id, inner.top_message)
        })
        .collect::<Vec<_>>();
    assert_eq!(peers, vec![(32, 1001), (64, 9001)]);
}

#[test]
fn should_page_only_current_app_group_memberships_in_repository_dialogs() {
    let now = Utc::now();
    let chat = |id| ChatEntity {
        id,
        title: format!("page-group-{id}"),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 7,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 0,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let chat_repo = Arc::new(StubChatRepo::with_app_user_chats(vec![
        (1, 42, vec![chat(30), chat(40)]),
        (1, 7, vec![chat(20)]),
        (2, 42, vec![chat(20)]),
    ]));
    let snapshot = |peer_id, top_message, updated_at, pinned_order| DialogData {
        app_id: 1,
        owner_user_id: None,
        peer_type: "chat".into(),
        peer_id,
        top_message,
        read_inbox_max: 0,
        unread_count: 0,
        pts: 0,
        folder_id: 2,
        pinned_order,
        notify_settings: None,
        notify_settings_from: None,
        updated_at,
    };
    let handler = MessagesGetDialogsHandler::new(
        Arc::new(StubDialogRepo::with_dialogs(vec![
            snapshot(20, 500, 300, Some(1)),
            snapshot(30, 100, 200, None),
            snapshot(40, 400, 100, None),
        ])),
        chat_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let context = context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesGetdialogs as i32);
    for (offset_peer, expected) in [(None, 30), (Some(make_input_peer_chat(30)), 40)] {
        let request = MessagesGetDialogsRequest {
            folder_id: Some(2),
            offset_peer,
            limit: 1,
            ..Default::default()
        };
        let bytes = handler.handle(&context, &request.encode_to_vec()).unwrap();
        let response = MessagesGetDialogsResponse::decode(bytes.as_slice()).unwrap();
        let Some(messages_dialogs::Kind::MessagesDialogsSlice(page)) =
            response.result.and_then(|result| result.kind)
        else {
            panic!("expected a paginated group list");
        };
        assert_eq!(page.count, 2);
        assert_eq!(page.dialogs.len(), 1);
        assert!(matches!(
            page.dialogs[0].kind.as_ref(),
            Some(dialog::Kind::Dialog(dialog))
                if matches!(dialog.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
                    Some(peer::Kind::PeerChat(peer)) if peer.chat_id == expected)
        ));
        assert_eq!(page.chats.len(), 1);
    }
}

#[test]
fn messages_get_dialogs_filters_repository_user_dialogs_by_caller_membership() {
    let now = Utc::now();
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "user",
        99,
        "other-user-private-message",
        7,
        8201,
        now + chrono::Duration::seconds(10),
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "user".to_string(),
            peer_id: 99,
            top_message: 8201,
            read_inbox_max: 0,
            unread_count: 1,
            pts: 8,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let handler = MessagesGetDialogsHandler::new(
        dialog_repo,
        Arc::new(StubChatRepo::default()),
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

    assert_eq!(inner.dialogs.len(), 0);
    assert_eq!(inner.messages.len(), 0);
    assert_eq!(inner.users.len(), 0);
}

#[test]
fn messages_get_dialogs_filters_repository_user_dialogs_by_persisted_owner() {
    let now = Utc::now();
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "user",
        99,
        "historical-message-between-caller-and-peer",
        42,
        8211,
        now + chrono::Duration::seconds(10),
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: Some(7),
            peer_type: "user".to_string(),
            peer_id: 99,
            top_message: 8211,
            read_inbox_max: 0,
            unread_count: 1,
            pts: 8,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let handler = MessagesGetDialogsHandler::new(
        dialog_repo,
        Arc::new(StubChatRepo::default()),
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

    assert_eq!(inner.dialogs.len(), 0);
    assert_eq!(inner.messages.len(), 0);
    assert_eq!(inner.users.len(), 0);
}

#[test]
fn dialog_repository_keeps_private_user_dialogs_isolated_by_owner() {
    let dialog_repo = StubDialogRepo::default();
    let owner_42_dialog = crate::repository::dialog_repository::DialogData {
        app_id: 1,
        owner_user_id: Some(42),
        peer_type: "user".to_string(),
        peer_id: 99,
        top_message: 9101,
        read_inbox_max: 9000,
        unread_count: 3,
        pts: 11,
        folder_id: 0,
        pinned_order: None,
        notify_settings: None,
        notify_settings_from: None,
        updated_at: 100,
    };
    let owner_7_dialog = crate::repository::dialog_repository::DialogData {
        app_id: 1,
        owner_user_id: Some(7),
        peer_type: "user".to_string(),
        peer_id: 99,
        top_message: 9201,
        read_inbox_max: 9200,
        unread_count: 0,
        pts: 19,
        folder_id: 0,
        pinned_order: None,
        notify_settings: None,
        notify_settings_from: None,
        updated_at: 200,
    };

    dialog_repo
        .upsert_dialog(&owner_42_dialog)
        .expect("first owner dialog should be stored");
    dialog_repo
        .upsert_dialog(&owner_7_dialog)
        .expect("second owner dialog should be stored");

    let caller_dialog = dialog_repo
        .get_dialog_for_owner(1, Some(42), "user", 99)
        .expect("owner-aware lookup should succeed")
        .expect("caller dialog should exist");
    assert_eq!(caller_dialog.owner_user_id, Some(42));
    assert_eq!(caller_dialog.top_message, 9101);
    assert_eq!(caller_dialog.unread_count, 3);

    let other_dialog = dialog_repo
        .get_dialog_for_owner(1, Some(7), "user", 99)
        .expect("owner-aware lookup should succeed")
        .expect("other owner dialog should exist");
    assert_eq!(other_dialog.owner_user_id, Some(7));
    assert_eq!(other_dialog.top_message, 9201);

    let caller_dialogs = dialog_repo
        .list_all_dialogs_for_owner(1, 42, 0, 10)
        .expect("owner-aware list should succeed");
    assert_eq!(caller_dialogs.len(), 1);
    assert_eq!(caller_dialogs[0].owner_user_id, Some(42));
    assert_eq!(caller_dialogs[0].top_message, 9101);
}

#[test]
fn dialog_repository_lists_folder_dialogs_for_owner_before_applying_limit() {
    let dialog_repo = StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: Some(7),
            peer_type: "user".to_string(),
            peer_id: 99,
            top_message: 9201,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 3,
            pinned_order: Some(1),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 200,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: Some(42),
            peer_type: "user".to_string(),
            peer_id: 100,
            top_message: 9101,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 3,
            pinned_order: Some(2),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 100,
        },
    ]);

    let caller_dialogs = dialog_repo
        .list_dialogs_by_folder_for_owner(1, 42, 3, 1)
        .expect("owner-aware folder list should succeed");

    assert_eq!(caller_dialogs.len(), 1);
    assert_eq!(caller_dialogs[0].owner_user_id, Some(42));
    assert_eq!(caller_dialogs[0].peer_id, 100);
}

#[test]
fn dialog_repository_deletes_private_dialog_for_owner_only() {
    let dialog_repo = StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: Some(7),
            peer_type: "user".to_string(),
            peer_id: 99,
            top_message: 9201,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 200,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: Some(42),
            peer_type: "user".to_string(),
            peer_id: 99,
            top_message: 9101,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 100,
        },
    ]);

    dialog_repo
        .delete_dialog_for_owner(1, Some(42), "user", 99)
        .expect("owner-aware delete should succeed");

    assert!(dialog_repo
        .get_dialog_for_owner(1, Some(42), "user", 99)
        .expect("owner dialog lookup should succeed")
        .is_none());
    assert_eq!(
        dialog_repo
            .get_dialog_for_owner(1, Some(7), "user", 99)
            .expect("other owner dialog lookup should succeed")
            .expect("other owner dialog must remain")
            .top_message,
        9201
    );
}

#[test]
fn dialog_repository_counts_dialogs_for_owner() {
    let dialog_repo = StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: Some(7),
            peer_type: "user".to_string(),
            peer_id: 99,
            top_message: 9201,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 200,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: Some(42),
            peer_type: "user".to_string(),
            peer_id: 100,
            top_message: 9101,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 100,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 200,
            top_message: 9001,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 50,
        },
    ]);

    assert_eq!(
        dialog_repo
            .count_dialogs_for_owner(1, 42)
            .expect("owner-aware count should succeed"),
        2
    );
}

#[test]
fn dialog_repository_owner_list_uses_commercial_sort_order() {
    let dialog_repo = StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: Some(42),
            peer_type: "user".to_string(),
            peer_id: 99,
            top_message: 10,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 100,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 77,
            top_message: 20,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 100,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "channel".to_string(),
            peer_id: 66,
            top_message: 5,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: Some(2),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 1,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 55,
            top_message: 30,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: Some(1),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 1,
        },
    ]);

    let first_page = dialog_repo
        .list_all_dialogs_for_owner(1, 42, 0, 10)
        .expect("owner dialog list should load");
    let first_page_order = first_page
        .iter()
        .map(|dialog| (dialog.peer_type.as_str(), dialog.peer_id))
        .collect::<Vec<_>>();
    assert_eq!(
        first_page_order,
        vec![("chat", 55), ("channel", 66), ("chat", 77), ("user", 99)]
    );

    let second_page = dialog_repo
        .list_all_dialogs_for_owner(1, 42, 1, 2)
        .expect("owner dialog list second page should load");
    let second_page_order = second_page
        .iter()
        .map(|dialog| (dialog.peer_type.as_str(), dialog.peer_id))
        .collect::<Vec<_>>();
    assert_eq!(second_page_order, vec![("channel", 66), ("chat", 77)]);
}

#[test]
fn messages_get_dialogs_includes_private_user_dialog_with_bidirectional_latest_message() {
    let now = Utc::now();
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "user",
        1001,
        "outbound-older",
        42,
        7001,
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_protocol_message(
        "user",
        42,
        "inbound-newer",
        1001,
        7002,
        now + chrono::Duration::seconds(2),
    );

    let handler = MessagesGetDialogsHandler::new(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        message_repo,
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetDialogsRequest {
        exclude_pinned: None,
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
    assert_eq!(inner.messages.len(), 1);
    assert_eq!(inner.users.len(), 1);
    assert!(inner.chats.is_empty());

    let Some(dialog::Kind::Dialog(dialog_inner)) = inner.dialogs[0].kind.as_ref() else {
        panic!("unexpected dialog kind");
    };
    assert!(matches!(
        dialog_inner.peer.as_ref().and_then(|value| value.kind.as_ref()),
        Some(peer::Kind::PeerUser(value)) if value.user_id == 1001
    ));
    assert_eq!(dialog_inner.top_message, 7002);
    assert!(matches!(
        inner.messages[0].kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(value))
            if value.id == 7002 && value.payload == "inbound-newer"
    ));
    assert!(matches!(
        inner.users[0].kind.as_ref(),
        Some(user::Kind::UserEmpty(value)) if value.id == 1001
    ));
}

#[test]
fn messages_get_peer_dialogs_method_id() {
    let handler = MessagesGetPeerDialogsHandler::new(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetpeerdialogs as i32
    );
}

#[test]
fn messages_get_peer_dialogs_returns_payload() {
    let handler = MessagesGetPeerDialogsHandler::new(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetPeerDialogsRequest {
        session_ref: None,
        peers: vec![im_protocol::protocol::InputDialogPeer {
            kind: Some(input_dialog_peer::Kind::InputDialogPeer(
                im_protocol::protocol::InputDialogPeerCtor {
                    peer: Some(InputPeer {
                        kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                            user_id: 2,
                            access_hash: 0,
                            app_id: Some(1),
                        })),
                    }),
                },
            )),
        }],
    };
    let context = context_for_user_with_app_and_tenant(
        1,
        1,
        ApiMethodId::ApiMessagesGetpeerdialogs as i32,
        Uuid::new_v4(),
    );
    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("get peer dialogs should succeed");
    let decoded =
        MessagesGetPeerDialogsResponse::decode(encoded.as_slice()).expect("response should decode");
    let result = decoded.result.expect("missing peer dialogs result");
    match result.kind {
        Some(messages_peer_dialogs::Kind::MessagesPeerDialogs(inner)) => {
            assert_eq!(inner.dialogs.len(), 1);
            assert!(inner.messages.is_empty());
            assert!(inner.chats.is_empty());
            assert!(inner.users.is_empty());
            assert!(inner.state.is_some());
        }
        other => panic!("unexpected peer dialogs result: {:?}", other),
    }
}

#[test]
fn should_return_only_the_latest_message_between_the_requested_private_peers() {
    let messages = make_message_repo();
    let now = Utc::now();
    for (app, sender, recipient, id, payload) in [
        (1, 42, 77, 31, "outbound"),
        (1, 77, 42, 32, "inbound"),
        (1, 99, 77, 33, "different sender"),
        (1, 99, 42, 34, "different conversation"),
        (2, 77, 42, 35, "different app"),
    ] {
        messages.insert_app_protocol_message(
            app,
            "user",
            recipient,
            payload,
            sender,
            id,
            now + chrono::Duration::seconds(id),
        );
    }
    let handler = MessagesGetPeerDialogsHandler::new(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        messages,
        mapped_tenant_app_mappings(),
    );
    let request = MessagesGetPeerDialogsRequest {
        session_ref: None,
        peers: [77, 77, 88]
            .into_iter()
            .map(|peer| make_input_dialog_peer(make_input_peer_user(peer)))
            .collect(),
    };
    let context = context_for_user_with_app(42, 1, handler.method_id());
    let response = handler.handle(&context, &request.encode_to_vec()).unwrap();
    let response = MessagesGetPeerDialogsResponse::decode(response.as_slice()).unwrap();
    let Some(messages_peer_dialogs::Kind::MessagesPeerDialogs(result)) =
        response.result.and_then(|value| value.kind)
    else {
        panic!("expected compatible peer dialogs");
    };
    let heads = result
        .dialogs
        .iter()
        .map(|entry| match entry.kind.as_ref() {
            Some(dialog::Kind::Dialog(entry)) => entry.top_message,
            _ => panic!("expected a dialog"),
        })
        .collect::<Vec<_>>();
    assert_eq!(heads, [32, 0]);
    assert_eq!(result.messages.len(), 1);
    assert!(matches!(result.messages[0].kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(value)) if value.id == 32 && value.payload == "inbound"
    ));
}

#[test]
fn messages_get_peer_dialogs_requires_explicit_app_scope_before_decoding() {
    let handler = MessagesGetPeerDialogsHandler::new(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );

    let error = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesGetpeerdialogs as i32),
            &[],
        )
        .expect_err("peer dialogs must not fall back to a default app");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 400, message } if message == "APP_ID_REQUIRED"
    ));
}

#[test]
fn messages_get_peer_dialogs_rejects_unmapped_tenant_app_before_decoding() {
    let handler = MessagesGetPeerDialogsHandler::new(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        Arc::new(TestTenantAppMappingRepository { mapped: false }),
    );

    let error = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetpeerdialogs as i32,
                Uuid::new_v4(),
            ),
            &[],
        )
        .expect_err("unmapped tenant app scope must fail before protobuf decoding");

    assert!(matches!(
        error,
        ProtocolError::AuthenticationFailed(message)
            if message == "TENANT_APP_SCOPE_MISMATCH"
    ));
}

#[test]
fn messages_get_peer_dialogs_rejects_cross_app_peer() {
    let handler = MessagesGetPeerDialogsHandler::new(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let request = MessagesGetPeerDialogsRequest {
        session_ref: None,
        peers: vec![im_protocol::protocol::InputDialogPeer {
            kind: Some(input_dialog_peer::Kind::InputDialogPeer(
                im_protocol::protocol::InputDialogPeerCtor {
                    peer: Some(InputPeer {
                        kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                            user_id: 99,
                            access_hash: 0,
                            app_id: Some(2),
                        })),
                    }),
                },
            )),
        }],
    };

    let error = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetpeerdialogs as i32,
                Uuid::new_v4(),
            ),
            &request.encode_to_vec(),
        )
        .expect_err("cross-app peer must not construct a dialog");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 403, message }
            if message == "PEER_APP_SCOPE_MISMATCH"
    ));
}

#[test]
fn messages_get_peer_dialogs_rejects_same_id_chat_from_another_app() {
    let now = Utc::now();
    let other_app_chat = ChatEntity {
        id: 703,
        title: "other-app-peer-dialog-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 1,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let legacy_chat = ChatEntity {
        title: "legacy-unscoped-peer-dialog-chat".to_string(),
        ..other_app_chat.clone()
    };
    let handler = MessagesGetPeerDialogsHandler::new(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubChatRepo::with_unscoped_and_app_user_chats(
            42,
            vec![legacy_chat],
            vec![(2, 42, vec![other_app_chat])],
        )),
        chat_participant_repo_with_member(703, 42),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let request = MessagesGetPeerDialogsRequest {
        session_ref: None,
        peers: vec![im_protocol::protocol::InputDialogPeer {
            kind: Some(input_dialog_peer::Kind::InputDialogPeer(
                im_protocol::protocol::InputDialogPeerCtor {
                    peer: Some(InputPeer {
                        kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                            chat_id: 703,
                            app_id: Some(1),
                        })),
                    }),
                },
            )),
        }],
    };

    let error = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetpeerdialogs as i32,
                Uuid::new_v4(),
            ),
            &request.encode_to_vec(),
        )
        .expect_err("same-id chat from another app must not construct a dialog");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 404, message } if message == "chat not found"
    ));
}

#[test]
fn messages_get_peer_dialogs_returns_chat_dialog_with_top_message() {
    let app_id = 1_i64;
    let now = Utc::now();
    let chat = ChatEntity {
        id: 701,
        title: "peer-dialog-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 11,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let chat_repo: Arc<dyn ChatRepository> =
        Arc::new(StubChatRepo::with_user_chats(42, vec![chat]));
    let mut by_chat = HashMap::new();
    by_chat.insert(
        701,
        vec![ChatParticipantEntity {
            chat_id: 701,
            user_id: 42,
            role: ParticipantRole::Member,
            admin_rights: 0,
            banned_rights: 0,
            inviter_id: None,
            joined_at: now,
        }],
    );
    let chat_participant_repo: Arc<dyn ChatParticipantRepository> =
        Arc::new(StubChatParticipantRepo {
            app_id: None,
            by_chat: RwLock::new(by_chat),
        });
    let message_repo = make_message_repo();
    message_repo.insert_app_protocol_message(
        app_id,
        "chat",
        701,
        "peer-dialog-top-message",
        99,
        602,
        now + chrono::Duration::seconds(1),
    );
    let handler = MessagesGetPeerDialogsHandler::new(
        Arc::new(StubDialogRepo::default()),
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        message_repo,
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetPeerDialogsRequest {
        session_ref: None,
        peers: vec![im_protocol::protocol::InputDialogPeer {
            kind: Some(input_dialog_peer::Kind::InputDialogPeer(
                im_protocol::protocol::InputDialogPeerCtor {
                    peer: Some(InputPeer {
                        kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                            chat_id: 701,
                            app_id: Some(app_id),
                        })),
                    }),
                },
            )),
        }],
    };
    let context = context_for_user_with_app_and_tenant(
        42,
        app_id,
        ApiMethodId::ApiMessagesGetpeerdialogs as i32,
        Uuid::new_v4(),
    );
    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("get peer dialogs should succeed");
    let decoded =
        MessagesGetPeerDialogsResponse::decode(encoded.as_slice()).expect("response should decode");
    let result = decoded.result.expect("missing peer dialogs result");
    match result.kind {
        Some(messages_peer_dialogs::Kind::MessagesPeerDialogs(inner)) => {
            assert_eq!(inner.dialogs.len(), 1);
            assert_eq!(inner.messages.len(), 1);
            assert_eq!(inner.chats.len(), 1);
            assert!(matches!(
                inner.dialogs[0].kind.as_ref(),
                Some(dialog::Kind::Dialog(value))
                    if value.app_id == Some(app_id) && value.top_message == 602
            ));
            assert!(matches!(
                inner.messages[0].kind.as_ref(),
                Some(uk_message::Kind::MessageZymix(value))
                    if value.id == 602 && value.payload == "peer-dialog-top-message"
            ));
        }
        other => panic!("unexpected peer dialogs result: {:?}", other),
    }
}

#[test]
fn messages_toggle_dialog_pin_updates_dialog_repo_pinned_order() {
    let dialog_repo = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 42,
            owner_user_id: None,
            peer_type: "user".to_string(),
            peer_id: 100,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let handler = MessagesToggleDialogPinHandler::new(
        dialog_repo.clone(),
        Arc::new(StubContactRepo::default()),
    );
    let req = protocol::MessagesToggleDialogPinRequest {
        pinned: Some(true),
        peer: Some(make_input_dialog_peer(make_input_peer_user(100))),
    };

    let encoded = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesToggledialogpin as i32),
            &req.encode_to_vec(),
        )
        .expect("toggle dialog pin should succeed");
    let decoded = protocol::MessagesToggleDialogPinResponse::decode(encoded.as_slice())
        .expect("response should decode");
    assert!(decoded.result);

    let updated = dialog_repo
        .get_dialog(42, "user", 100)
        .expect("repo query should succeed")
        .expect("dialog should exist");
    assert_eq!(updated.pinned_order, Some(1));
}

/// A group pin requires membership in the app that owns the pinned snapshot.
#[test]
fn should_reject_group_pin_before_writing_order_or_updates_without_membership() {
    let dialogs = Arc::new(StubDialogRepo::with_dialogs(vec![
        derived_dialog_data_for_peer(81, None, "chat", 200, 0),
    ]));
    let updates = Arc::new(UpdatesManager::in_memory_legacy(make_updates_state()));
    let handler = MessagesToggleDialogPinHandler::new_with_manager(
        dialogs.clone(),
        Arc::new(StubContactRepo::default()),
        Arc::clone(&updates),
    );
    let request = protocol::MessagesToggleDialogPinRequest {
        pinned: Some(true),
        peer: Some(make_input_dialog_peer(make_input_peer_chat(200))),
    };
    let error = handler.handle(
        &context_for_user_with_app(42, 81, handler.method_id()),
        &request.encode_to_vec(),
    );
    assert!(matches!(
        error,
        Err(ProtocolError::RpcError { code: 403, .. })
    ));
    assert_eq!(
        dialogs
            .get_dialog(81, "chat", 200)
            .unwrap()
            .unwrap()
            .pinned_order,
        None
    );
    assert_eq!(updates.compute_get_state(81, 42, 1).pts, 0);
}

#[test]
fn messages_toggle_dialog_pin_writes_difference_update() {
    let dialog_repo = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1001,
            owner_user_id: Some(42),
            peer_type: "user".to_string(),
            peer_id: 100,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(make_updates_state()));
    let handler = MessagesToggleDialogPinHandler::new_with_manager(
        dialog_repo,
        Arc::new(StubContactRepo::default()),
        Arc::clone(&updates_manager),
    );
    let app_id = 1001;
    let context =
        context_for_user_with_app(42, app_id, ApiMethodId::ApiMessagesToggledialogpin as i32);
    let req = protocol::MessagesToggleDialogPinRequest {
        pinned: Some(true),
        peer: Some(make_input_dialog_peer(make_input_peer_user(100))),
    };

    handler
        .handle(&context, &req.encode_to_vec())
        .expect("toggle dialog pin should succeed");

    let difference = updates_manager
        .compute_get_difference(
            app_id,
            42,
            1,
            &UpdatesGetDifferenceRequest {
                pts: 0,
                pts_limit: None,
                pts_total_limit: None,
                date: 0,
                qts: 0,
                qts_limit: None,
                ..Default::default()
            },
        )
        .expect("getDifference should recover pin update");
    let updates = match difference.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            inner.other_updates
        }
        other => panic!("unexpected difference kind: {:?}", other),
    };
    assert_eq!(updates.len(), 2);
    match updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateDialogPinned(inner)) => {
            assert_eq!(inner.pinned, Some(true));
            let dialog_peer = inner.peer.as_ref().expect("peer should be present");
            match dialog_peer.kind.as_ref() {
                Some(im_protocol::protocol::dialog_peer::Kind::DialogPeer(value)) => {
                    match value.peer.as_ref().and_then(|peer| peer.kind.as_ref()) {
                        Some(peer::Kind::PeerUser(user)) => {
                            assert_eq!(user.user_id, 100);
                            assert_eq!(user.app_id, Some(app_id));
                        }
                        other => panic!("unexpected peer kind: {:?}", other),
                    }
                }
                other => panic!("unexpected dialog peer kind: {:?}", other),
            }
        }
        other => panic!("unexpected update kind: {:?}", other),
    }
    match updates[1].kind.as_ref() {
        Some(uk_update::Kind::UpdateDialogState(inner)) => {
            assert_eq!(inner.pinned_order, 1);
            assert!(inner.is_pinned);
            assert_eq!(inner.folder_id, 0);
            assert_eq!(inner.pts, 2);
            assert!(matches!(
                inner
                    .peer
                    .as_ref()
                    .and_then(|peer| peer.kind.as_ref()),
                Some(peer::Kind::PeerUser(user)) if user.user_id == 100 && user.app_id == Some(app_id)
            ));
        }
        other => panic!("unexpected final dialog state update kind: {:?}", other),
    }
}

#[test]
fn messages_toggle_dialog_pin_does_not_update_other_owner_private_dialog() {
    let dialog_repo = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: Some(7),
            peer_type: "user".to_string(),
            peer_id: 100,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: Some(4),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let handler = MessagesToggleDialogPinHandler::new(
        dialog_repo.clone(),
        Arc::new(StubContactRepo::default()),
    );
    let req = protocol::MessagesToggleDialogPinRequest {
        pinned: Some(false),
        peer: Some(make_input_dialog_peer(make_input_peer_user(100))),
    };

    let encoded = handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesToggledialogpin as i32),
            &req.encode_to_vec(),
        )
        .expect("toggle dialog pin should succeed");
    let decoded = protocol::MessagesToggleDialogPinResponse::decode(encoded.as_slice())
        .expect("response should decode");
    assert!(decoded.result);

    let other_owner_dialog = dialog_repo
        .get_dialog_for_owner(1, Some(7), "user", 100)
        .expect("repo query should succeed")
        .expect("other owner dialog should remain");
    assert_eq!(other_owner_dialog.pinned_order, Some(4));
    assert!(
        dialog_repo
            .get_dialog_for_owner(1, Some(42), "user", 100)
            .expect("repo query should succeed")
            .is_none(),
        "pinning must not create or mutate caller dialog by touching another owner row"
    );
    assert!(
        dialog_repo
            .get_dialog_for_owner(1, None, "user", 100)
            .expect("repo query should succeed")
            .is_none(),
        "pinning must not create a legacy owner-less private dialog when caller row is absent"
    );
}

/// Supplies app-bound profiles for existing reorder tests.
fn dialog_peer_access_fixture(app_id: i64, caller_id: i64, channel_id: i64) -> DialogPeerAccess {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 200,
        title: "shared group".into(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: caller_id,
        participant_count: 1,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 0,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let channel = ChannelEntity {
        id: channel_id,
        title: "shared channel".into(),
        channel_type: ChannelType::Broadcast,
        username: None,
        photo_id: None,
        about: None,
        creator_id: caller_id,
        participant_count: 1,
        pts: 0,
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
    };
    DialogPeerAccess::new(
        Arc::new(StubChatRepo::with_app_user_chats(vec![(
            app_id,
            caller_id,
            vec![chat],
        )])),
        chat_participant_repo_with_member_for_app(app_id, 200, caller_id),
        Arc::new(StubChannelRepo::with_unscoped_and_app_channels(
            vec![],
            vec![(app_id, vec![channel])],
        )),
        Arc::new(StubChannelParticipantRepo::default()),
    )
}

#[test]
fn messages_reorder_pinned_dialogs_merges_existing_when_not_forced() {
    let dialog_repo = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 42,
            owner_user_id: None,
            peer_type: "user".to_string(),
            peer_id: 100,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: Some(1),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 42,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 200,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: Some(2),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 42,
            owner_user_id: None,
            peer_type: "channel".to_string(),
            peer_id: 300,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: Some(3),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));

    let handler = MessagesReorderPinnedDialogsHandler::new(
        dialog_repo.clone(),
        Arc::new(StubContactRepo::default()),
    )
    .with_peer_access(dialog_peer_access_fixture(42, 42, 300));
    let req = protocol::MessagesReorderPinnedDialogsRequest {
        force: Some(false),
        folder_id: 0,
        order: vec![
            make_input_dialog_peer(make_input_peer_channel(300)),
            make_input_dialog_peer(make_input_peer_user(100)),
        ],
    };

    let encoded = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesReorderpinneddialogs as i32),
            &req.encode_to_vec(),
        )
        .expect("reorder pinned dialogs should succeed");
    let decoded = protocol::MessagesReorderPinnedDialogsResponse::decode(encoded.as_slice())
        .expect("response should decode");
    assert!(decoded.result);

    let reordered = dialog_repo
        .get_pinned_dialogs(42, 10)
        .expect("repo query should succeed");
    let ordered_keys = reordered
        .into_iter()
        .map(|d| (d.peer_type, d.peer_id, d.pinned_order))
        .collect::<Vec<_>>();
    assert_eq!(
        ordered_keys,
        vec![
            ("channel".to_string(), 300, Some(1)),
            ("user".to_string(), 100, Some(2)),
            ("chat".to_string(), 200, Some(3)),
        ]
    );
}

#[test]
fn messages_reorder_pinned_dialogs_writes_difference_update() {
    let dialog_repo = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1001,
            owner_user_id: Some(42),
            peer_type: "user".to_string(),
            peer_id: 100,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: Some(1),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1001,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 200,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: Some(2),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(make_updates_state()));
    let handler = MessagesReorderPinnedDialogsHandler::new_with_manager(
        dialog_repo,
        Arc::new(StubContactRepo::default()),
        Arc::clone(&updates_manager),
    )
    .with_peer_access(dialog_peer_access_fixture(1001, 42, 300));
    let app_id = 1001;
    let context = context_for_user_with_app(
        42,
        app_id,
        ApiMethodId::ApiMessagesReorderpinneddialogs as i32,
    );
    let req = protocol::MessagesReorderPinnedDialogsRequest {
        force: Some(true),
        folder_id: 0,
        order: vec![
            make_input_dialog_peer(make_input_peer_chat(200)),
            make_input_dialog_peer(make_input_peer_user(100)),
        ],
    };

    handler
        .handle(&context, &req.encode_to_vec())
        .expect("reorder pinned dialogs should succeed");

    let difference = updates_manager
        .compute_get_difference(
            app_id,
            42,
            1,
            &UpdatesGetDifferenceRequest {
                pts: 0,
                pts_limit: None,
                pts_total_limit: None,
                date: 0,
                qts: 0,
                qts_limit: None,
                ..Default::default()
            },
        )
        .expect("getDifference should recover pinned dialogs update");
    let updates = match difference.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            inner.other_updates
        }
        other => panic!("unexpected difference kind: {:?}", other),
    };
    assert_eq!(updates.len(), 3);
    match updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdatePinnedDialogs(inner)) => {
            assert_eq!(inner.folder_id, Some(0));
            assert_eq!(inner.order.len(), 2);
            let first_peer = inner.order[0]
                .kind
                .as_ref()
                .and_then(|kind| match kind {
                    im_protocol::protocol::dialog_peer::Kind::DialogPeer(value) => {
                        value.peer.as_ref()
                    }
                    _ => None,
                })
                .and_then(|peer| peer.kind.as_ref());
            assert!(matches!(
                first_peer,
                Some(peer::Kind::PeerChat(chat)) if chat.chat_id == 200 && chat.app_id == Some(app_id)
            ));
        }
        other => panic!("unexpected update kind: {:?}", other),
    }
    let dialog_states = updates
        .iter()
        .skip(1)
        .filter_map(|update| match update.kind.as_ref() {
            Some(uk_update::Kind::UpdateDialogState(inner)) => Some(inner),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(dialog_states.len(), 2);
    assert!(dialog_states.iter().any(|inner| {
            inner.pinned_order == 1
                && inner.is_pinned
                && inner.pts == 2
                && matches!(
                    inner
                        .peer
                        .as_ref()
                        .and_then(|peer| peer.kind.as_ref()),
                    Some(peer::Kind::PeerChat(chat)) if chat.chat_id == 200 && chat.app_id == Some(app_id)
                )
        }));
    assert!(dialog_states.iter().any(|inner| {
            inner.pinned_order == 2
                && inner.is_pinned
                && inner.pts == 3
                && matches!(
                    inner
                        .peer
                        .as_ref()
                        .and_then(|peer| peer.kind.as_ref()),
                    Some(peer::Kind::PeerUser(user)) if user.user_id == 100 && user.app_id == Some(app_id)
                )
        }));
}

#[test]
fn messages_get_pinned_dialogs_filters_other_owner_private_dialogs() {
    let dialog_repo = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: Some(7),
            peer_type: "user".to_string(),
            peer_id: 100,
            top_message: 0,
            read_inbox_max: 33,
            unread_count: 7,
            pts: 9,
            folder_id: 0,
            pinned_order: Some(1),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));

    let handler = MessagesGetPinnedDialogsHandler::new(
        dialog_repo,
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
    );
    let req = protocol::MessagesGetPinnedDialogsRequest { folder_id: 0 };

    let encoded = handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesGetpinneddialogs as i32),
            &req.encode_to_vec(),
        )
        .expect("get pinned dialogs should succeed");
    let decoded = protocol::MessagesGetPinnedDialogsResponse::decode(encoded.as_slice())
        .expect("response should decode");
    let result = decoded.result.expect("missing get pinned dialogs result");
    match result.kind {
        Some(messages_peer_dialogs::Kind::MessagesPeerDialogs(inner)) => {
            assert_eq!(inner.dialogs.len(), 0);
            assert_eq!(inner.users.len(), 0);
        }
        other => panic!("unexpected peer dialogs result: {:?}", other),
    }
}

/// A pinned snapshot attaches its own top message even when another sender is more recent.
#[test]
fn should_attach_the_pinned_top_from_the_same_private_conversation() {
    let dialog_repo = Arc::new(StubDialogRepo::with_dialogs(vec![DialogData {
        app_id: 81,
        owner_user_id: Some(42),
        peer_type: "user".into(),
        peer_id: 100,
        top_message: 701,
        read_inbox_max: 0,
        unread_count: 1,
        pts: 9,
        folder_id: 0,
        pinned_order: Some(1),
        notify_settings: None,
        notify_settings_from: None,
        updated_at: 0,
    }]));
    let messages = make_message_repo();
    let now = Utc::now();
    messages.insert_app_protocol_message(81, "user", 42, "pinned inbound", 100, 701, now);
    messages.insert_app_protocol_message(
        81,
        "user",
        100,
        "unrelated conversation",
        77,
        703,
        now + chrono::Duration::seconds(2),
    );
    let handler = MessagesGetPinnedDialogsHandler::new(
        dialog_repo,
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        messages,
    );
    let response = handler
        .handle(
            &context_for_user_with_app(42, 81, handler.method_id()),
            &protocol::MessagesGetPinnedDialogsRequest { folder_id: 0 }.encode_to_vec(),
        )
        .unwrap();
    let result = protocol::MessagesGetPinnedDialogsResponse::decode(response.as_slice())
        .unwrap()
        .result
        .unwrap();
    let Some(messages_peer_dialogs::Kind::MessagesPeerDialogs(result)) = result.kind else {
        panic!("expected pinned dialogs");
    };
    assert_eq!(result.dialogs.len(), 1);
    let [message] = result.messages.as_slice() else {
        panic!("expected one top message");
    };
    assert!(matches!(
        message.kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(value))
            if value.id == 701 && value.payload == "pinned inbound"
    ));
}

#[test]
fn messages_get_pinned_dialogs_does_not_lose_owner_dialog_after_filtering_limit() {
    let dialog_repo = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: Some(7),
            peer_type: "user".to_string(),
            peer_id: 100,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: Some(1),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: Some(42),
            peer_type: "user".to_string(),
            peer_id: 200,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: Some(2),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));

    let pinned = dialog_repo
        .get_pinned_dialogs_for_owner(1, 42, 1)
        .expect("repo query should succeed");

    assert_eq!(pinned.len(), 1);
    assert_eq!(pinned[0].owner_user_id, Some(42));
    assert_eq!(pinned[0].peer_id, 200);
}

#[test]
fn messages_get_pinned_dialogs_reads_dialog_metadata_from_dialog_repo() {
    let dialog_repo = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 42,
            owner_user_id: None,
            peer_type: "user".to_string(),
            peer_id: 100,
            top_message: 0,
            read_inbox_max: 33,
            unread_count: 7,
            pts: 9,
            folder_id: 0,
            pinned_order: Some(1),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));

    let handler = MessagesGetPinnedDialogsHandler::new(
        dialog_repo,
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
    );
    let req = protocol::MessagesGetPinnedDialogsRequest { folder_id: 0 };

    let encoded = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesGetpinneddialogs as i32),
            &req.encode_to_vec(),
        )
        .expect("get pinned dialogs should succeed");
    let decoded = protocol::MessagesGetPinnedDialogsResponse::decode(encoded.as_slice())
        .expect("response should decode");
    let result = decoded.result.expect("missing get pinned dialogs result");
    match result.kind {
        Some(messages_peer_dialogs::Kind::MessagesPeerDialogs(inner)) => {
            assert_eq!(inner.dialogs.len(), 1);
            assert_eq!(inner.users.len(), 1);
            match inner.dialogs[0].kind.as_ref() {
                Some(dialog::Kind::Dialog(value)) => {
                    assert_eq!(value.unread_count, 7);
                    assert_eq!(value.read_inbox_max_id, 33);
                    assert_eq!(value.pts, Some(9));
                    assert_eq!(value.pinned, Some(true));
                }
                other => panic!("unexpected dialog kind: {:?}", other),
            }
        }
        other => panic!("unexpected get pinned dialogs result: {:?}", other),
    }
}

#[test]
fn messages_get_dialog_filters_method_id() {
    let handler = MessagesGetDialogFiltersHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetdialogfilters as i32
    );
}

#[test]
fn dialog_filter_handlers_fail_closed_without_scoped_state() {
    let _contact_repo: Arc<dyn ContactRepository> = Arc::new(StubContactRepo::default());
    let cases: Vec<(i32, Box<dyn RpcHandler>, Vec<u8>)> = vec![
        (
            ApiMethodId::ApiMessagesGetdialogfilters as i32,
            Box::new(MessagesGetDialogFiltersHandler::new()),
            protocol::MessagesGetDialogFiltersRequest {}.encode_to_vec(),
        ),
        (
            ApiMethodId::ApiMessagesGetsuggesteddialogfilters as i32,
            Box::new(MessagesGetSuggestedDialogFiltersHandler::new()),
            protocol::MessagesGetSuggestedDialogFiltersRequest {}.encode_to_vec(),
        ),
        (
            ApiMethodId::ApiMessagesUpdatedialogfilter as i32,
            Box::new(MessagesUpdateDialogFilterHandler::new()),
            protocol::MessagesUpdateDialogFilterRequest {
                id: 1,
                filter: None,
            }
            .encode_to_vec(),
        ),
        (
            ApiMethodId::ApiMessagesUpdatedialogfiltersorder as i32,
            Box::new(MessagesUpdateDialogFiltersOrderHandler::new()),
            protocol::MessagesUpdateDialogFiltersOrderRequest { order: vec![1] }.encode_to_vec(),
        ),
        (
            ApiMethodId::ApiMessagesToggledialogfiltertags as i32,
            Box::new(MessagesToggleDialogFilterTagsHandler::new()),
            protocol::MessagesToggleDialogFilterTagsRequest { enabled: false }.encode_to_vec(),
        ),
    ];

    for (method_id, handler, payload) in cases {
        assert!(matches!(
            handler.handle(&context_for_user(42, method_id), &payload),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }
}

#[test]
fn folders_edit_peer_folders_writes_update_and_updates_dialog_folder() {
    let dialog_repo = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1001,
            owner_user_id: Some(42),
            peer_type: "user".to_string(),
            peer_id: 100,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
        crate::repository::dialog_repository::DialogData {
            app_id: 1001,
            owner_user_id: None,
            peer_type: "channel".to_string(),
            peer_id: 200,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(make_updates_state()));
    let handler = FoldersEditPeerFoldersHandler::new_with_manager(
        dialog_repo.clone(),
        Arc::clone(&updates_manager),
    )
    .with_peer_access(dialog_peer_access_fixture(1001, 42, 200));
    let app_id = 1001;
    let context =
        context_for_user_with_app(42, app_id, ApiMethodId::ApiFoldersEditpeerfolders as i32);
    let req = FoldersEditPeerFoldersRequest {
        folder_peers: vec![
            protocol::InputFolderPeer {
                kind: Some(input_folder_peer::Kind::InputFolderPeer(
                    InputFolderPeerCtor {
                        peer: Some(make_input_peer_user(100)),
                        folder_id: 2,
                    },
                )),
            },
            protocol::InputFolderPeer {
                kind: Some(input_folder_peer::Kind::InputFolderPeer(
                    InputFolderPeerCtor {
                        peer: Some(make_input_peer_channel(200)),
                        folder_id: 4,
                    },
                )),
            },
        ],
    };

    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("folders.editPeerFolders should succeed");
    let decoded =
        FoldersEditPeerFoldersResponse::decode(encoded.as_slice()).expect("response should decode");
    let response_updates = match decoded.result.and_then(|updates| updates.kind) {
        Some(uk_updates::Kind::Updates(inner)) => inner.updates,
        other => panic!("unexpected folders.editPeerFolders result: {:?}", other),
    };
    assert_eq!(response_updates.len(), 1);
    match response_updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateFolderPeers(inner)) => {
            assert_eq!(inner.pts_count, 2);
            assert_eq!(inner.folder_peers.len(), 2);
        }
        other => panic!("unexpected response update kind: {:?}", other),
    }

    let user_dialog = dialog_repo
        .get_dialog_for_owner(app_id, Some(42), "user", 100)
        .expect("load user dialog")
        .expect("user dialog exists");
    assert_eq!(user_dialog.folder_id, 2);
    let channel_dialog = dialog_repo
        .get_dialog_for_owner(app_id, None, "channel", 200)
        .expect("load channel dialog")
        .expect("channel dialog exists");
    assert_eq!(channel_dialog.folder_id, 4);

    let difference = updates_manager
        .compute_get_difference(
            app_id,
            42,
            1,
            &UpdatesGetDifferenceRequest {
                pts: 0,
                pts_limit: None,
                pts_total_limit: None,
                date: 0,
                qts: 0,
                qts_limit: None,
                ..Default::default()
            },
        )
        .expect("getDifference should recover folder peers update");
    let updates = match difference.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            inner.other_updates
        }
        other => panic!("unexpected difference kind: {:?}", other),
    };
    assert_eq!(updates.len(), 3);
    match updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateFolderPeers(inner)) => {
            assert_eq!(inner.pts_count, 2);
            let folder_ids = inner
                .folder_peers
                .iter()
                .filter_map(|folder_peer| match folder_peer.kind.as_ref() {
                    Some(folder_peer::Kind::FolderPeer(value)) => Some(value.folder_id),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(folder_ids, vec![2, 4]);
        }
        other => panic!("unexpected update kind: {:?}", other),
    }
    let dialog_states = updates
        .iter()
        .skip(1)
        .filter_map(|update| match update.kind.as_ref() {
            Some(uk_update::Kind::UpdateDialogState(inner)) => Some(inner),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(dialog_states.len(), 2);
    assert!(dialog_states.iter().any(|inner| {
            inner.folder_id == 2
                && inner.pts == 2
                && matches!(
                    inner
                        .peer
                        .as_ref()
                        .and_then(|peer| peer.kind.as_ref()),
                    Some(peer::Kind::PeerUser(user)) if user.user_id == 100 && user.app_id == Some(app_id)
                )
        }));
    assert!(dialog_states.iter().any(|inner| {
            inner.folder_id == 4
                && inner.pts == 3
                && matches!(
                    inner
                        .peer
                        .as_ref()
                        .and_then(|peer| peer.kind.as_ref()),
                    Some(peer::Kind::PeerChannel(channel)) if channel.channel_id == 200 && channel.app_id == Some(app_id)
                )
        }));
}

/// A malformed final selector cannot apply or publish the preceding folder edit.
#[test]
fn should_validate_every_folder_edit_before_writing_any_snapshot() {
    let app_id = 1001;
    let caller = 42;
    let dialogs = Arc::new(StubDialogRepo::with_dialogs(vec![
        derived_dialog_data_for_peer(app_id, Some(caller), "user", 100, 0),
    ]));
    let updates = Arc::new(UpdatesManager::in_memory_legacy(make_updates_state()));
    let handler =
        FoldersEditPeerFoldersHandler::new_with_manager(dialogs.clone(), Arc::clone(&updates));
    let request = FoldersEditPeerFoldersRequest {
        folder_peers: [(100, 2), (101, -1)]
            .into_iter()
            .map(|(peer_id, folder_id)| protocol::InputFolderPeer {
                kind: Some(input_folder_peer::Kind::InputFolderPeer(
                    InputFolderPeerCtor {
                        peer: Some(make_input_peer_user(peer_id)),
                        folder_id,
                    },
                )),
            })
            .collect(),
    };
    let result = handler.handle(
        &context_for_user_with_app(caller, app_id, handler.method_id()),
        &request.encode_to_vec(),
    );
    assert!(matches!(
        result,
        Err(ProtocolError::RpcError { code: 400, .. })
    ));
    assert_eq!(
        dialogs
            .get_dialog_for_owner(app_id, Some(caller), "user", 100)
            .unwrap()
            .unwrap()
            .folder_id,
        0
    );
    assert_eq!(updates.compute_get_state(app_id, caller, 1).pts, 0);
}

#[test]
fn messages_mark_dialog_unread_method_id() {
    let handler = MessagesMarkDialogUnreadHandler::new(
        Arc::new(StubContactRepo::default()),
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesMarkdialogunread as i32
    );
}

#[test]
fn messages_mark_dialog_unread_persists_and_clears_mark() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 701,
        title: "dialog-mark-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 1,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 1,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats(1, vec![chat]));
    let mut by_chat = HashMap::new();
    by_chat.insert(
        701,
        vec![ChatParticipantEntity {
            chat_id: 701,
            user_id: 1,
            role: ParticipantRole::Member,
            admin_rights: 0,
            banned_rights: 0,
            inviter_id: None,
            joined_at: now,
        }],
    );
    let chat_participant_repo: Arc<dyn ChatParticipantRepository> =
        Arc::new(StubChatParticipantRepo {
            app_id: None,
            by_chat: RwLock::new(by_chat),
        });
    let contact_repo: Arc<dyn ContactRepository> = Arc::new(StubContactRepo::default());
    let mark_handler = MessagesMarkDialogUnreadHandler::new(
        Arc::clone(&contact_repo),
        Arc::clone(&chat_repo),
        Arc::clone(&chat_participant_repo),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
    );
    let get_handler = MessagesGetDialogUnreadMarksHandler::new(
        Arc::clone(&contact_repo),
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
    );
    let context = context_for_user(1, ApiMethodId::ApiMessagesMarkdialogunread as i32);
    let mark_req = protocol::MessagesMarkDialogUnreadRequest {
        unread: Some(true),
        parent_peer: None,
        peer: Some(make_input_dialog_peer(make_input_peer_chat(701))),
    };
    let marked = mark_handler
        .handle(&context, &mark_req.encode_to_vec())
        .expect("mark dialog unread should succeed");
    let marked_resp = protocol::MessagesMarkDialogUnreadResponse::decode(marked.as_slice())
        .expect("response should decode");
    assert!(marked_resp.result);

    let get_req = protocol::MessagesGetDialogUnreadMarksRequest { parent_peer: None };
    let fetched = get_handler
        .handle(&context, &get_req.encode_to_vec())
        .expect("get dialog unread marks should succeed");
    let fetched_resp = protocol::MessagesGetDialogUnreadMarksResponse::decode(fetched.as_slice())
        .expect("response should decode");
    assert!(fetched_resp.result.iter().any(|item| {
        matches!(
            item.kind.as_ref(),
            Some(protocol::dialog_peer::Kind::DialogPeer(value))
                if matches!(
                    value.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
                    Some(peer::Kind::PeerChat(chat)) if chat.chat_id == 701
                )
        )
    }));

    let clear_req = protocol::MessagesMarkDialogUnreadRequest {
        unread: Some(false),
        parent_peer: None,
        peer: Some(make_input_dialog_peer(make_input_peer_chat(701))),
    };
    let cleared = mark_handler
        .handle(&context, &clear_req.encode_to_vec())
        .expect("clear dialog unread should succeed");
    let cleared_resp = protocol::MessagesMarkDialogUnreadResponse::decode(cleared.as_slice())
        .expect("response should decode");
    assert!(cleared_resp.result);
    let fetched_after_clear = get_handler
        .handle(&context, &get_req.encode_to_vec())
        .expect("get dialog unread marks should succeed");
    let fetched_after_clear_resp =
        protocol::MessagesGetDialogUnreadMarksResponse::decode(fetched_after_clear.as_slice())
            .expect("response should decode");
    assert!(fetched_after_clear_resp.result.is_empty());
}

#[test]
fn messages_mark_dialog_unread_writes_difference_update() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 702,
        title: "dialog-mark-updates-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 1,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 1,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_app_user_chats(vec![(
        1001,
        1,
        vec![chat],
    )]));
    let mut by_chat = HashMap::new();
    by_chat.insert(
        702,
        vec![ChatParticipantEntity {
            chat_id: 702,
            user_id: 1,
            role: ParticipantRole::Member,
            admin_rights: 0,
            banned_rights: 0,
            inviter_id: None,
            joined_at: now,
        }],
    );
    let chat_participant_repo: Arc<dyn ChatParticipantRepository> =
        Arc::new(StubChatParticipantRepo {
            app_id: Some(1001),
            by_chat: RwLock::new(by_chat),
        });
    let updates_state = make_updates_state();
    let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(updates_state));
    let handler = MessagesMarkDialogUnreadHandler::new_with_manager(
        Arc::new(StubContactRepo::default()),
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        Arc::clone(&updates_manager),
    );
    let app_id = 1001;
    let context =
        context_for_user_with_app(1, app_id, ApiMethodId::ApiMessagesMarkdialogunread as i32);
    let mark_req = protocol::MessagesMarkDialogUnreadRequest {
        unread: Some(true),
        parent_peer: None,
        peer: Some(make_input_dialog_peer(make_input_peer_chat(702))),
    };

    handler
        .handle(&context, &mark_req.encode_to_vec())
        .expect("mark dialog unread should succeed");

    let difference = updates_manager
        .compute_get_difference(
            app_id,
            1,
            1,
            &UpdatesGetDifferenceRequest {
                pts: 0,
                pts_limit: None,
                pts_total_limit: None,
                date: 0,
                qts: 0,
                qts_limit: None,
                ..Default::default()
            },
        )
        .expect("getDifference should recover unread mark update");
    let updates = match difference.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            inner.other_updates
        }
        other => panic!("unexpected difference kind: {:?}", other),
    };
    assert_eq!(updates.len(), 1);
    match updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateDialogUnreadMark(inner)) => {
            assert_eq!(inner.unread, Some(true));
            let dialog_peer = inner.peer.as_ref().expect("peer should be present");
            match dialog_peer.kind.as_ref() {
                Some(im_protocol::protocol::dialog_peer::Kind::DialogPeer(value)) => {
                    match value.peer.as_ref().and_then(|peer| peer.kind.as_ref()) {
                        Some(peer::Kind::PeerChat(chat)) => {
                            assert_eq!(chat.chat_id, 702);
                            assert_eq!(chat.app_id, Some(app_id));
                        }
                        other => panic!("unexpected peer kind: {:?}", other),
                    }
                }
                other => panic!("unexpected dialog peer kind: {:?}", other),
            }
        }
        other => panic!("unexpected update kind: {:?}", other),
    }

    let clear_req = protocol::MessagesMarkDialogUnreadRequest {
        unread: Some(false),
        parent_peer: None,
        peer: Some(make_input_dialog_peer(make_input_peer_chat(702))),
    };
    handler
        .handle(&context, &clear_req.encode_to_vec())
        .expect("clear dialog unread should succeed");
    let difference_after_clear = updates_manager
        .compute_get_difference(
            app_id,
            1,
            1,
            &UpdatesGetDifferenceRequest {
                pts: 1,
                pts_limit: None,
                pts_total_limit: None,
                date: 0,
                qts: 0,
                qts_limit: None,
                ..Default::default()
            },
        )
        .expect("getDifference should recover clear unread mark update");
    let updates_after_clear = match difference_after_clear.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            inner.other_updates
        }
        other => panic!("unexpected difference kind: {:?}", other),
    };
    assert_eq!(updates_after_clear.len(), 1);
    match updates_after_clear[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateDialogUnreadMark(inner)) => {
            assert_eq!(inner.unread, Some(false));
        }
        other => panic!("unexpected update kind: {:?}", other),
    }
}

#[test]
fn messages_mark_dialog_unread_keeps_device_updates_scoped() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 703,
        title: "dialog-mark-device-scope-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 1,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 1,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats(1, vec![chat]));
    let mut by_chat = HashMap::new();
    by_chat.insert(
        703,
        vec![ChatParticipantEntity {
            chat_id: 703,
            user_id: 1,
            role: ParticipantRole::Member,
            admin_rights: 0,
            banned_rights: 0,
            inviter_id: None,
            joined_at: now,
        }],
    );
    let chat_participant_repo: Arc<dyn ChatParticipantRepository> =
        Arc::new(StubChatParticipantRepo {
            app_id: None,
            by_chat: RwLock::new(by_chat),
        });
    let updates_state = make_updates_state();
    let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(updates_state));
    let handler = MessagesMarkDialogUnreadHandler::new_with_manager(
        Arc::new(StubContactRepo::default()),
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        Arc::clone(&updates_manager),
    );
    let app_id = 1;
    let req = protocol::MessagesMarkDialogUnreadRequest {
        unread: Some(true),
        parent_peer: None,
        peer: Some(make_input_dialog_peer(make_input_peer_chat(703))),
    };

    handler
        .handle(
            &context_for_user_session(1, 9001, 11, ApiMethodId::ApiMessagesMarkdialogunread as i32),
            &req.encode_to_vec(),
        )
        .expect("mark dialog unread should succeed on device 11");

    let device_11_state = updates_manager.compute_get_state(app_id, 1, 11);
    assert_eq!(device_11_state.pts, 1);

    let bus = updates_manager
        .basu_event_bus()
        .expect("default manager should have basu event bus");
    let batch = bus.poll_batch(10).expect("poll basu batch");
    assert_eq!(batch.len(), 1);
    match &batch[0] {
        crate::updates::types::UpdatesEvent::WritePts(message) => {
            assert_eq!(message.app_id, app_id);
            assert_eq!(message.user_id, 1);
            assert_eq!(message.device_id, 11);
        }
        other => panic!("unexpected updates event: {:?}", other),
    }
}

#[test]
fn messages_get_dialog_unread_marks_method_id() {
    let handler = MessagesGetDialogUnreadMarksHandler::new(
        Arc::new(StubContactRepo::default()),
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetdialogunreadmarks as i32
    );
}

#[test]
fn messages_get_dialog_unread_marks_returns_payload() {
    let handler = MessagesGetDialogUnreadMarksHandler::new(
        Arc::new(StubContactRepo::default()),
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
    );
    let req = protocol::MessagesGetDialogUnreadMarksRequest {
        parent_peer: Some(make_input_peer_user(2)),
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetdialogunreadmarks as i32);
    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("get dialog unread marks should succeed");
    let decoded = protocol::MessagesGetDialogUnreadMarksResponse::decode(encoded.as_slice())
        .expect("response should decode");
    assert!(decoded.result.is_empty());
}

/// A device in another app cannot read or clear this app's manual unread mark.
#[test]
fn should_keep_manual_unread_marks_isolated_between_apps_for_the_same_account() {
    let contact_repo: Arc<dyn ContactRepository> = Arc::new(StubContactRepo::default());
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::default());
    let chat_members: Arc<dyn ChatParticipantRepository> =
        Arc::new(StubChatParticipantRepo::default());
    let channels: Arc<dyn ChannelRepository> = Arc::new(StubChannelRepo::default());
    let channel_members: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::default());
    let write = MessagesMarkDialogUnreadHandler::new(
        Arc::clone(&contact_repo),
        Arc::clone(&chat_repo),
        Arc::clone(&chat_members),
        Arc::clone(&channels),
        Arc::clone(&channel_members),
    );
    let read = MessagesGetDialogUnreadMarksHandler::new(
        contact_repo,
        chat_repo,
        chat_members,
        channels,
        channel_members,
    );
    let set_mark = |app, unread| {
        let context = context_for_user_with_app(1, app, write.method_id());
        write
            .handle(
                &context,
                &protocol::MessagesMarkDialogUnreadRequest {
                    peer: Some(make_input_dialog_peer(make_input_peer_user(2))),
                    unread: Some(unread),
                    parent_peer: None,
                }
                .encode_to_vec(),
            )
            .expect("write mark");
    };
    let read_marks = |app| {
        let context = context_for_user_with_app(1, app, read.method_id());
        let bytes = read
            .handle(
                &context,
                &protocol::MessagesGetDialogUnreadMarksRequest::default().encode_to_vec(),
            )
            .expect("read marks");
        protocol::MessagesGetDialogUnreadMarksResponse::decode(bytes.as_slice())
            .expect("decode marks")
            .result
    };

    set_mark(710, true);
    assert_eq!(read_marks(710).len(), 1);
    assert!(read_marks(711).is_empty());
    set_mark(711, false);
    assert_eq!(read_marks(710).len(), 1);
    set_mark(710, false);
    assert!(read_marks(710).is_empty());
}

/// The target and parent of a mark require membership in the writing app.
#[test]
fn should_reject_manual_unread_marks_for_a_group_in_another_app() {
    let contact_repo: Arc<dyn ContactRepository> = Arc::new(StubContactRepo::default());
    let updates = Arc::new(UpdatesManager::in_memory_legacy(make_updates_state()));
    let handler = MessagesMarkDialogUnreadHandler::new_with_manager(
        Arc::clone(&contact_repo),
        Arc::new(StubChatRepo::default()),
        chat_participant_repo_with_member_for_app(710, 701, 1),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        Arc::clone(&updates),
    );
    let context = context_for_user_with_app(1, 711, handler.method_id());
    let group = make_input_peer_chat(701);
    for (parent_peer, target) in [
        (None, group.clone()),
        (Some(group), make_input_peer_user(2)),
    ] {
        let bytes = protocol::MessagesMarkDialogUnreadRequest {
            unread: Some(true),
            parent_peer,
            peer: Some(make_input_dialog_peer(target)),
        }
        .encode_to_vec();
        assert!(matches!(
            handler.handle(&context, &bytes),
            Err(ProtocolError::RpcError { code: 403, .. })
        ));
    }
    assert!(block_on_repo(contact_repo.get_dialog_unread_marks(711, 1))
        .unwrap()
        .is_empty());
    assert_eq!(updates.compute_get_state(711, 1, 1).pts, 0);
}

#[test]
fn messages_get_dialog_unread_marks_returns_persisted_marks() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 701,
        title: "dialog-unread-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 1,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 1,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats(1, vec![chat]));
    let mut by_chat = HashMap::new();
    by_chat.insert(
        701,
        vec![ChatParticipantEntity {
            chat_id: 701,
            user_id: 1,
            role: ParticipantRole::Member,
            admin_rights: 0,
            banned_rights: 0,
            inviter_id: None,
            joined_at: now,
        }],
    );
    let chat_participant_repo: Arc<dyn ChatParticipantRepository> =
        Arc::new(StubChatParticipantRepo {
            app_id: None,
            by_chat: RwLock::new(by_chat),
        });
    let contact_repo: Arc<dyn ContactRepository> = Arc::new(StubContactRepo::default());
    block_on_repo(contact_repo.set_privacy_rules(
        1,
        mp_im::routing::dialog_unread::DIALOG_UNREAD_MARKS_KEY.to_string(),
        vec![
            PrivacyRuleEntity {
                variant: "peer:user:2".to_string(),
                user_ids: vec![],
                chat_ids: vec![],
            },
            PrivacyRuleEntity {
                variant: "peer:chat:701".to_string(),
                user_ids: vec![],
                chat_ids: vec![],
            },
            PrivacyRuleEntity {
                variant: "folder:3".to_string(),
                user_ids: vec![],
                chat_ids: vec![],
            },
        ],
    ))
    .expect("persist dialog unread marks should succeed");
    let handler = MessagesGetDialogUnreadMarksHandler::new(
        Arc::clone(&contact_repo),
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
    );
    let req = protocol::MessagesGetDialogUnreadMarksRequest { parent_peer: None };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetdialogunreadmarks as i32);
    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("get dialog unread marks should succeed");
    let decoded = protocol::MessagesGetDialogUnreadMarksResponse::decode(encoded.as_slice())
        .expect("response should decode");
    assert_eq!(decoded.result.len(), 3);
    assert!(decoded.result.iter().any(|item| {
        matches!(
            item.kind.as_ref(),
            Some(protocol::dialog_peer::Kind::DialogPeer(value))
                if matches!(
                    value.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
                    Some(peer::Kind::PeerUser(user)) if user.user_id == 2
                )
        )
    }));
    assert!(decoded.result.iter().any(|item| {
        matches!(
            item.kind.as_ref(),
            Some(protocol::dialog_peer::Kind::DialogPeer(value))
                if matches!(
                    value.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
                    Some(peer::Kind::PeerChat(chat)) if chat.chat_id == 701
                )
        )
    }));
    assert!(decoded.result.iter().any(|item| {
        matches!(
            item.kind.as_ref(),
            Some(protocol::dialog_peer::Kind::DialogPeerFolder(value)) if value.folder_id == 3
        )
    }));
}

#[test]
fn messages_read_history_updates_dialog_repository_watermark() {
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "user".to_string(),
            peer_id: 1234,
            top_message: 90,
            read_inbox_max: 10,
            unread_count: 5,
            pts: 3,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let state = make_updates_state();
    let handler = MessagesReadHistoryHandler::new_with_manager(
        Arc::clone(&dialog_repo),
        Arc::new(StubMessageRepo::default()),
        Arc::new(UpdatesManager::in_memory_legacy(state)),
    );

    let req = MessagesReadHistoryRequest {
        peer: Some(make_input_peer_user(1234)),
        max_id: 88,
        ..Default::default()
    };

    handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesReadhistory as i32),
            &req.encode_to_vec(),
        )
        .expect("messages.readHistory should succeed");

    let updated = dialog_repo
        .get_dialog(1, "user", 1234)
        .expect("dialog repo lookup should succeed")
        .expect("dialog should exist");
    assert_eq!(updated.read_inbox_max, 88);
    assert_eq!(updated.unread_count, 0);
    assert_eq!(updated.pts, 1);
}

#[test]
fn messages_read_history_does_not_update_other_owner_private_dialog() {
    let app_id = 1_i64;
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: Some(7),
            peer_type: "user".to_string(),
            peer_id: 99,
            top_message: 90,
            read_inbox_max: 10,
            unread_count: 5,
            pts: 3,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let state = make_updates_state();
    let handler = MessagesReadHistoryHandler::new_with_manager(
        Arc::clone(&dialog_repo),
        Arc::new(StubMessageRepo::default()),
        Arc::new(UpdatesManager::in_memory_legacy(state)),
    );

    let req = MessagesReadHistoryRequest {
        peer: Some(make_input_peer_user(99)),
        max_id: 88,
        ..Default::default()
    };

    handler
        .handle(
            &context_for_user_with_app(42, app_id, ApiMethodId::ApiMessagesReadhistory as i32),
            &req.encode_to_vec(),
        )
        .expect("messages.readHistory should not fail when caller dialog is absent");

    let other_owner_dialog = dialog_repo
        .get_dialog_for_owner(app_id, Some(7), "user", 99)
        .expect("owner-aware lookup should succeed")
        .expect("other owner dialog should remain");
    assert_eq!(other_owner_dialog.read_inbox_max, 10);
    assert_eq!(other_owner_dialog.unread_count, 5);
    assert_eq!(other_owner_dialog.pts, 3);
    assert!(
        dialog_repo
            .get_dialog_for_owner(app_id, Some(42), "user", 99)
            .expect("owner-aware lookup should succeed")
            .is_none(),
        "readHistory must not create a caller dialog by mutating another owner row"
    );
}

#[test]
fn channels_read_history_updates_dialog_repository_watermark() {
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "channel".to_string(),
            peer_id: 999,
            top_message: 100,
            read_inbox_max: 10,
            unread_count: 9,
            pts: 4,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let state = make_updates_state();
    let handler = ChannelsReadHistoryHandler::new_with_manager(
        Arc::clone(&dialog_repo),
        Arc::new(StubMessageRepo::default()),
        Arc::new(UpdatesManager::in_memory_legacy(state)),
    );

    let req = ChannelsReadHistoryRequest {
        channel: Some(make_input_channel(999)),
        max_id: 77,
    };

    handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiChannelsReadhistory as i32),
            &req.encode_to_vec(),
        )
        .expect("channels.readHistory should succeed");

    let updated = dialog_repo
        .get_dialog(1, "channel", 999)
        .expect("dialog repo lookup should succeed")
        .expect("dialog should exist");
    assert_eq!(updated.read_inbox_max, 77);
    assert_eq!(updated.unread_count, 0);
    assert_eq!(updated.pts, 1);
}
