//! `message_ops_handlers` tests: message mutations.

use super::*;
use mp_im::protocol::message_mutations::{
    MessagesEditMessageNotImplementedHandler, MessagesSendReactionNotImplementedHandler,
};

#[test]
fn messages_delete_messages_requires_an_explicit_application_scope() {
    let handler = DeleteMessagesHandler::new(
        make_admin_log(),
        make_message_repo(),
        Arc::new(StubDialogRepo::default()),
    );
    let request = MessagesDeleteMessagesRequest {
        revoke: Some(false),
        id: vec![1],
    };

    assert!(matches!(
        handler.handle(
            &context_for_user(42, ApiMethodId::ApiMessagesDeletemessages as i32),
            &request.encode_to_vec(),
        ),
        Err(ProtocolError::RpcError { code: 400, .. })
    ));
}

#[test]
fn revoke_time_limit_constant() {
    assert_eq!(REVOKE_TIME_LIMIT_SECS, 120);
}

#[test]
fn delete_messages_method_id() {
    let handler = DeleteMessagesHandler::new(
        make_admin_log(),
        make_message_repo(),
        Arc::new(StubDialogRepo::default()),
    );
    assert_eq!(handler.method_id(), -443640366);
}

#[test]
fn messages_edit_message_is_fixed_route_and_fail_closed() {
    let handler = MessagesEditMessageNotImplementedHandler;
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesEditmessage as i32
    );
    let error = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesEditmessage as i32),
            &[0xff],
        )
        .expect_err("editMessage must not decode or mutate before its full state model exists");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn update_pinned_method_id() {
    let handler = UpdatePinnedMessageHandler::new(make_admin_log());
    assert_eq!(handler.method_id(), -760547348);
}

#[test]
fn channels_delete_method_id() {
    let handler = ChannelsDeleteMessagesHandler::new(make_admin_log());
    assert_eq!(handler.method_id(), -2067661490);
}

#[test]
fn messages_send_reaction_is_fixed_route_and_fail_closed() {
    let handler = MessagesSendReactionNotImplementedHandler;
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesSendreaction as i32
    );
    let error = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesSendreaction as i32),
            &[0xff],
        )
        .expect_err("sendReaction must not decode or mutate before its full state model exists");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn messages_delete_messages_removes_top_message_from_dialogs() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 422,
        title: "delete-top-message-chat".to_string(),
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
    message_repo.insert_protocol_message(
        "chat",
        422,
        "older-dialog-message",
        42,
        7021,
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_protocol_message(
        "chat",
        422,
        "deleted-top-message",
        42,
        7022,
        now + chrono::Duration::seconds(2),
    );

    let delete_message_repo: Arc<dyn MessageRepository> = message_repo.clone();
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::default());
    let delete_handler = DeleteMessagesHandler::new_with_manager_and_chat_participants(
        make_admin_log(),
        delete_message_repo,
        Arc::clone(&dialog_repo),
        make_updates_manager(),
        chat_participant_repo_with_member(422, 42),
    );
    let delete_req = MessagesDeleteMessagesRequest {
        revoke: Some(true),
        id: vec![7022],
    };
    delete_handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesDeletemessages as i32),
            &delete_req.encode_to_vec(),
        )
        .expect("messages.deleteMessages should succeed");

    let get_dialogs_handler = MessagesGetDialogsHandler::new(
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

    let response = get_dialogs_handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesGetdialogs as i32),
            &req.encode_to_vec(),
        )
        .expect("messages.getDialogs should succeed");
    let decoded =
        MessagesGetDialogsResponse::decode(response.as_slice()).expect("response decodes");
    let result = decoded.result.expect("missing dialogs result");
    let messages_dialogs::Kind::MessagesDialogs(inner) = result.kind.expect("missing dialogs kind")
    else {
        panic!("unexpected dialogs kind");
    };

    assert_eq!(inner.dialogs.len(), 1);
    assert_eq!(inner.messages.len(), 1);
    assert!(matches!(
        inner.dialogs[0].kind.as_ref(),
        Some(dialog::Kind::Dialog(value)) if value.top_message == 7021
    ));
    assert!(matches!(
        inner.messages[0].kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(value))
            if value.id == 7021 && value.payload == "older-dialog-message"
    ));
}

#[test]
fn messages_delete_messages_recalculates_dialog_repository_top_message() {
    let now = Utc::now();
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "chat",
        423,
        "older-repository-dialog-message",
        42,
        7031,
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_protocol_message(
        "chat",
        423,
        "deleted-repository-top-message",
        42,
        7032,
        now + chrono::Duration::seconds(2),
    );

    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 423,
            top_message: 7032,
            read_inbox_max: 7000,
            unread_count: 3,
            pts: 8,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));

    let delete_message_repo: Arc<dyn MessageRepository> = message_repo.clone();
    let delete_handler = DeleteMessagesHandler::new_with_manager_and_chat_participants(
        make_admin_log(),
        delete_message_repo,
        Arc::clone(&dialog_repo),
        make_updates_manager(),
        chat_participant_repo_with_member(423, 42),
    );
    let delete_req = MessagesDeleteMessagesRequest {
        revoke: Some(true),
        id: vec![7032],
    };
    delete_handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesDeletemessages as i32),
            &delete_req.encode_to_vec(),
        )
        .expect("messages.deleteMessages should succeed");

    let updated = dialog_repo
        .get_dialog(1, "chat", 423)
        .expect("dialog repo lookup should succeed")
        .expect("dialog should exist");
    assert_eq!(updated.top_message, 7031);
    assert_eq!(updated.unread_count, 0);
    assert_eq!(updated.read_inbox_max, 7000);
}

#[test]
fn messages_delete_messages_recalculates_dialog_repository_unread_count() {
    let now = Utc::now();
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "chat",
        424,
        "read-message",
        7,
        7040,
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_protocol_message(
        "chat",
        424,
        "remaining-unread-message",
        7,
        7041,
        now + chrono::Duration::seconds(2),
    );
    message_repo.insert_protocol_message(
        "chat",
        424,
        "deleted-unread-message",
        7,
        7042,
        now + chrono::Duration::seconds(3),
    );

    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 424,
            top_message: 7042,
            read_inbox_max: 7040,
            unread_count: 2,
            pts: 9,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));

    let delete_message_repo: Arc<dyn MessageRepository> = message_repo.clone();
    let delete_handler = DeleteMessagesHandler::new_with_manager_and_chat_participants(
        make_admin_log(),
        delete_message_repo,
        Arc::clone(&dialog_repo),
        make_updates_manager(),
        chat_participant_repo_with_member(424, 42),
    );
    let delete_req = MessagesDeleteMessagesRequest {
        revoke: Some(true),
        id: vec![7042],
    };
    delete_handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesDeletemessages as i32),
            &delete_req.encode_to_vec(),
        )
        .expect("messages.deleteMessages should succeed");

    let updated = dialog_repo
        .get_dialog(1, "chat", 424)
        .expect("dialog repo lookup should succeed")
        .expect("dialog should exist");
    assert_eq!(updated.top_message, 7041);
    assert_eq!(updated.unread_count, 1);
    assert_eq!(updated.read_inbox_max, 7040);
}

#[test]
fn messages_delete_messages_advances_dialog_updated_at() {
    let now = Utc::now();
    let old_updated_at = now.timestamp() - 3600;
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "chat",
        426,
        "remaining-dialog-message",
        7,
        7061,
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_protocol_message(
        "chat",
        426,
        "deleted-dialog-top-message",
        7,
        7062,
        now + chrono::Duration::seconds(2),
    );

    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 426,
            top_message: 7062,
            read_inbox_max: 7060,
            unread_count: 2,
            pts: 10,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: old_updated_at,
        },
    ]));

    let delete_handler = DeleteMessagesHandler::new_with_manager_and_chat_participants(
        make_admin_log(),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        Arc::clone(&dialog_repo),
        make_updates_manager(),
        chat_participant_repo_with_member(426, 42),
    );
    let delete_req = MessagesDeleteMessagesRequest {
        revoke: Some(true),
        id: vec![7062],
    };
    delete_handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesDeletemessages as i32),
            &delete_req.encode_to_vec(),
        )
        .expect("messages.deleteMessages should succeed");

    let updated = dialog_repo
        .get_dialog(1, "chat", 426)
        .expect("dialog repo lookup should succeed")
        .expect("dialog should exist");
    assert_eq!(updated.top_message, 7061);
    assert_eq!(updated.unread_count, 1);
    assert!(
        updated.updated_at > old_updated_at,
        "delete recalculation must advance dialog.updated_at: old={}, new={}",
        old_updated_at,
        updated.updated_at
    );
}

#[test]
fn messages_delete_messages_keeps_empty_dialog_after_last_message_deleted() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 425,
        title: "delete-last-message-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 10,
        created_at: now,
        updated_at: now + chrono::Duration::seconds(1),
        deleted_at: None,
    };
    let chat_repo: Arc<dyn ChatRepository> =
        Arc::new(StubChatRepo::with_user_chats(42, vec![chat]));
    let message_repo = make_message_repo();
    message_repo.insert_protocol_message(
        "chat",
        425,
        "deleted-only-message",
        7,
        7051,
        now + chrono::Duration::seconds(2),
    );

    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 425,
            top_message: 7051,
            read_inbox_max: 7050,
            unread_count: 1,
            pts: 10,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));

    let delete_handler = DeleteMessagesHandler::new_with_manager_and_chat_participants(
        make_admin_log(),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        Arc::clone(&dialog_repo),
        make_updates_manager(),
        chat_participant_repo_with_member(425, 42),
    );
    let delete_req = MessagesDeleteMessagesRequest {
        revoke: Some(true),
        id: vec![7051],
    };
    delete_handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesDeletemessages as i32),
            &delete_req.encode_to_vec(),
        )
        .expect("messages.deleteMessages should succeed");

    let updated = dialog_repo
        .get_dialog(1, "chat", 425)
        .expect("dialog repo lookup should succeed")
        .expect("empty dialog should be retained");
    assert_eq!(updated.top_message, 0);
    assert_eq!(updated.unread_count, 0);
    assert_eq!(updated.read_inbox_max, 7050);

    let get_dialogs_handler = MessagesGetDialogsHandler::new(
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

    let response = get_dialogs_handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesGetdialogs as i32),
            &req.encode_to_vec(),
        )
        .expect("messages.getDialogs should succeed");
    let decoded =
        MessagesGetDialogsResponse::decode(response.as_slice()).expect("response decodes");
    let result = decoded.result.expect("missing dialogs result");
    let messages_dialogs::Kind::MessagesDialogs(inner) = result.kind.expect("missing dialogs kind")
    else {
        panic!("unexpected dialogs kind");
    };

    assert_eq!(inner.dialogs.len(), 1);
    assert!(inner.messages.is_empty());
    assert!(matches!(
        inner.dialogs[0].kind.as_ref(),
        Some(dialog::Kind::Dialog(value)) if value.top_message == 0 && value.unread_count == 0
    ));
}

#[test]
fn messages_delete_messages_writes_update_delete_messages_to_difference() {
    let app_id = 600_i64;
    let caller_id = 42_i64;
    let updates_manager = make_updates_manager_with_new_backend();
    let message_repo = make_message_repo();
    block_on_repo(message_repo.create(NewMessageEntity {
        id: Uuid::new_v4(),
        app_id,
        protocol_message_id: Some(7061),
        sender_id: 7,
        message_type: "text".to_string(),
        target_type: "chat".to_string(),
        target_id: Some("426".to_string()),
        content: "deleted-difference-message".to_string(),
        metadata: Some(serde_json::json!({
            "protocol_sender_id": 7,
            "protocol_message_id": 7061,
        })),
    }))
    .expect("insert app-scoped protocol message");
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 426,
            top_message: 7061,
            read_inbox_max: 7060,
            unread_count: 1,
            pts: 10,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));

    let delete_handler = DeleteMessagesHandler::new_with_manager_and_chat_participants(
        make_admin_log(),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        Arc::clone(&dialog_repo),
        Arc::clone(&updates_manager),
        chat_participant_repo_with_member_for_app(app_id, 426, caller_id),
    );
    let delete_req = MessagesDeleteMessagesRequest {
        revoke: Some(true),
        id: vec![7061],
    };
    delete_handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiMessagesDeletemessages as i32,
            ),
            &delete_req.encode_to_vec(),
        )
        .expect("messages.deleteMessages should succeed");

    let difference = updates_manager
        .compute_get_difference(
            app_id,
            caller_id,
            0,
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
        .expect("getDifference should include delete update");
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
        Some(uk_update::Kind::UpdateDeleteMessages(inner)) => {
            assert_eq!(inner.messages, vec![7061]);
            assert_eq!(inner.pts, 1);
            assert_eq!(inner.pts_count, 1);
            assert_eq!(inner.app_id, Some(app_id));
        }
        other => panic!("unexpected delete update kind: {:?}", other),
    }
    match updates[1].kind.as_ref() {
        Some(uk_update::Kind::UpdateDialogState(inner)) => {
            assert_eq!(inner.top_message, 0);
            assert_eq!(inner.read_inbox_max, 7060);
            assert_eq!(inner.unread_count, 0);
            assert_eq!(inner.pts, 2);
            assert_eq!(inner.folder_id, 0);
            assert!(inner.updated_at > 0);
            assert!(matches!(
                inner.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
                Some(peer::Kind::PeerChat(peer)) if peer.chat_id == 426
            ));
        }
        other => panic!("unexpected dialog state update kind: {:?}", other),
    }
}

#[test]
fn messages_delete_messages_revoke_fanouts_private_peer_delete_update() {
    let app_id = 614_i64;
    let caller_id = 42_i64;
    let peer_user_id = 77_i64;
    let updates_manager = make_updates_manager_with_new_backend();
    let message_repo = make_message_repo();
    block_on_repo(message_repo.create(NewMessageEntity {
        id: Uuid::new_v4(),
        app_id,
        protocol_message_id: Some(9081),
        sender_id: caller_id,
        message_type: "text".to_string(),
        target_type: "user".to_string(),
        target_id: Some(peer_user_id.to_string()),
        content: "private-revoke-delete-message".to_string(),
        metadata: Some(serde_json::json!({
            "protocol_sender_id": caller_id,
            "protocol_peer_type": "user",
            "protocol_peer_id": peer_user_id,
            "protocol_message_id": 9081,
        })),
    }))
    .expect("insert app-scoped private protocol message");
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "user".to_string(),
            peer_id: peer_user_id,
            top_message: 9081,
            read_inbox_max: 9080,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "user".to_string(),
            peer_id: caller_id,
            top_message: 9081,
            read_inbox_max: 9080,
            unread_count: 1,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));

    let delete_handler = DeleteMessagesHandler::new_with_manager(
        make_admin_log(),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        dialog_repo,
        Arc::clone(&updates_manager),
    );
    let delete_req = MessagesDeleteMessagesRequest {
        revoke: Some(true),
        id: vec![9081],
    };
    delete_handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiMessagesDeletemessages as i32,
            ),
            &delete_req.encode_to_vec(),
        )
        .expect("messages.deleteMessages should succeed");

    let peer_difference = updates_manager
        .compute_get_difference(
            app_id,
            peer_user_id,
            0,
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
        .expect("peer getDifference should include revoke delete update");
    let peer_updates = match peer_difference.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            inner.other_updates
        }
        other => panic!("unexpected peer difference kind: {:?}", other),
    };
    assert!(peer_updates.iter().any(|update| matches!(
        update.kind.as_ref(),
        Some(uk_update::Kind::UpdateDeleteMessages(inner))
            if inner.messages == vec![9081]
                && inner.pts == 1
                && inner.pts_count == 1
                && inner.app_id == Some(app_id)
    )));
    let dialog_state = peer_updates
        .iter()
        .find_map(|update| match update.kind.as_ref() {
            Some(uk_update::Kind::UpdateDialogState(inner)) => Some(inner),
            _ => None,
        });
    let dialog_state = dialog_state.expect("private revoke peer must receive final dialog state");
    assert_eq!(dialog_state.top_message, 0);
    assert_eq!(dialog_state.read_inbox_max, 9080);
    assert_eq!(dialog_state.unread_count, 0);
    assert_eq!(dialog_state.pts, 2);
    assert!(matches!(
        dialog_state
            .peer
            .as_ref()
            .and_then(|peer| peer.kind.as_ref()),
        Some(peer::Kind::PeerUser(peer)) if peer.user_id == caller_id
    ));
}

/// Each recipient sees only the committed deletion IDs from its own conversation.
#[test]
fn should_scope_legacy_revoke_batches_to_each_private_recipient() {
    use crate::updates::types::UpdatePartitionKey;

    let app_id = 615;
    let caller = 42;
    let recipients = [(71, 9101), (72, 9102)];
    let updates = make_updates_manager_with_new_backend();
    let messages = make_message_repo();
    for (recipient, id) in recipients {
        block_on_repo(messages.create(NewMessageEntity {
            id: Uuid::new_v4(),
            app_id,
            protocol_message_id: Some(id),
            sender_id: caller,
            message_type: "text".into(),
            target_type: "user".into(),
            target_id: Some(recipient.to_string()),
            content: "fixture text".into(),
            metadata: Some(serde_json::json!({"protocol_sender_id": caller})),
        }))
        .unwrap();
    }
    let handler = DeleteMessagesHandler::new_with_manager(
        make_admin_log(),
        messages,
        Arc::new(StubDialogRepo::default()),
        updates.clone(),
    );
    let request = MessagesDeleteMessagesRequest {
        id: vec![9102, 9999, 9101, 9102],
        revoke: Some(true),
    };
    let context = context_for_user_with_app(caller, app_id, handler.method_id());
    let response = handler.handle(&context, &request.encode_to_vec()).unwrap();
    let receipt = MessagesDeleteMessagesResponse::decode(response.as_slice()).unwrap();

    let storage = updates.trait_bundle().unwrap();
    for (user_id, expected) in recipients
        .into_iter()
        .map(|(peer, id)| (peer, vec![id]))
        .chain([(caller, vec![9102, 9101])])
    {
        let key = UpdatePartitionKey::User { app_id, user_id };
        let rows = storage.pts_message_store.get_pts_range(key, 1, 10).unwrap();
        let [row] = rows.as_slice() else {
            let pending = updates
                .basu_event_bus()
                .map(|bus| bus.poll_batch(10).unwrap());
            panic!("expected one delete update for {user_id}, got {rows:?}; PTS={:?}; receipt={receipt:?}; events={pending:?}", storage.pts_counter.current_pts(key));
        };
        let Some(uk_update::Kind::UpdateDeleteMessages(update)) = row.update.kind.as_ref() else {
            panic!("expected a delete update for {user_id}");
        };
        assert_eq!(update.messages, expected, "account {user_id}");
        assert_eq!(
            update.pts_count as usize,
            expected.len(),
            "account {user_id}"
        );
        assert_eq!(
            row.pts,
            expected.len() as i64,
            "account {user_id} watermark"
        );
    }
    handler.handle(&context, &request.encode_to_vec()).unwrap();
    for user_id in [caller, 71, 72] {
        let key = UpdatePartitionKey::User { app_id, user_id };
        assert_eq!(
            storage
                .pts_message_store
                .get_pts_range(key, 1, 10)
                .unwrap()
                .len(),
            1
        );
    }
}

#[test]
fn messages_delete_messages_revoke_fanouts_chat_member_delete_update() {
    let app_id = 615_i64;
    let caller_id = 42_i64;
    let peer_user_id = 77_i64;
    let chat_id = 9001_i64;
    let now = Utc::now();
    let updates_manager = make_updates_manager_with_new_backend();
    let message_repo = make_message_repo();
    message_repo.insert_app_protocol_message(
        app_id,
        "chat",
        chat_id,
        "chat-revoke-delete-message",
        peer_user_id,
        9181,
        now,
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: chat_id,
            top_message: 9181,
            read_inbox_max: 9180,
            unread_count: 1,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let mut by_chat = HashMap::new();
    by_chat.insert(
        chat_id,
        vec![
            ChatParticipantEntity {
                chat_id,
                user_id: caller_id,
                role: ParticipantRole::Member,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
            },
            ChatParticipantEntity {
                chat_id,
                user_id: peer_user_id,
                role: ParticipantRole::Member,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: Some(caller_id),
                joined_at: now,
            },
        ],
    );
    let chat_participant_repo: Arc<dyn ChatParticipantRepository> =
        Arc::new(StubChatParticipantRepo {
            app_id: Some(app_id),
            by_chat: RwLock::new(by_chat),
        });

    let delete_handler = DeleteMessagesHandler::new_with_manager_and_chat_participants(
        make_admin_log(),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        dialog_repo,
        Arc::clone(&updates_manager),
        chat_participant_repo,
    );
    let delete_req = MessagesDeleteMessagesRequest {
        revoke: Some(true),
        id: vec![9181],
    };
    delete_handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiMessagesDeletemessages as i32,
            ),
            &delete_req.encode_to_vec(),
        )
        .expect("messages.deleteMessages should succeed");

    let peer_difference = updates_manager
        .compute_get_difference(
            app_id,
            peer_user_id,
            0,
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
        .expect("chat peer getDifference should include revoke delete update");
    let peer_updates = match peer_difference.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            inner.other_updates
        }
        other => panic!("unexpected chat peer difference kind: {:?}", other),
    };
    assert!(peer_updates.iter().any(|update| matches!(
        update.kind.as_ref(),
        Some(uk_update::Kind::UpdateDeleteMessages(inner))
            if inner.messages == vec![9181]
                && inner.pts == 1
                && inner.pts_count == 1
                && inner.app_id == Some(app_id)
    )));
    let dialog_state = peer_updates
        .iter()
        .find_map(|update| match update.kind.as_ref() {
            Some(uk_update::Kind::UpdateDialogState(inner)) => Some(inner),
            _ => None,
        });
    let dialog_state = dialog_state.expect("chat revoke member must receive final dialog state");
    assert_eq!(dialog_state.top_message, 0);
    assert_eq!(dialog_state.read_inbox_max, 9180);
    assert_eq!(dialog_state.unread_count, 0);
    assert_eq!(dialog_state.pts, 2);
    assert!(matches!(
        dialog_state
            .peer
            .as_ref()
            .and_then(|peer| peer.kind.as_ref()),
        Some(peer::Kind::PeerChat(peer)) if peer.chat_id == chat_id
    ));
}

#[test]
fn messages_delete_messages_rejects_non_chat_participant() {
    let app_id = 616_i64;
    let caller_id = 42_i64;
    let chat_id = 9002_i64;
    let now = Utc::now();
    let updates_manager = make_updates_manager_with_new_backend();
    let message_repo = make_message_repo();
    message_repo.insert_app_protocol_message(
        app_id,
        "chat",
        chat_id,
        "chat-delete-non-member-message",
        77,
        9281,
        now,
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: chat_id,
            top_message: 9281,
            read_inbox_max: 9280,
            unread_count: 1,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let chat_participant_repo: Arc<dyn ChatParticipantRepository> =
        Arc::new(StubChatParticipantRepo::with_participants(vec![]));

    let delete_handler = DeleteMessagesHandler::new_with_manager_and_chat_participants(
        make_admin_log(),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        Arc::clone(&dialog_repo),
        Arc::clone(&updates_manager),
        chat_participant_repo,
    );
    let delete_req = MessagesDeleteMessagesRequest {
        revoke: Some(true),
        id: vec![9281],
    };
    let err = delete_handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiMessagesDeletemessages as i32,
            ),
            &delete_req.encode_to_vec(),
        )
        .expect_err("non-participant must not delete chat messages");
    match err {
        ProtocolError::RpcError { code, message } => {
            assert_eq!(code, 403);
            assert!(message.contains("caller is not allowed to delete messages"));
        }
        other => panic!("unexpected error: {:?}", other),
    }
    let remaining = block_on_repo(message_repo.find_latest_by_target_for_app(
        app_id,
        "chat",
        chat_id.to_string().as_str(),
        10,
    ))
    .expect("remaining chat messages should be queryable");
    assert_eq!(remaining.len(), 1);
    assert_eq!(protocol_message_id_from_entity(&remaining[0]), 9281);
    let difference = updates_manager
        .compute_get_difference(
            app_id,
            caller_id,
            0,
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
        .expect("getDifference should remain empty for rejected delete");
    match difference.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            assert!(inner.other_updates.is_empty());
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceEmpty(_)) => {}
        other => panic!("unexpected difference kind: {:?}", other),
    }
}

#[test]
fn messages_delete_messages_rejects_unrelated_private_message_without_dialog() {
    let app_id = 617_i64;
    let caller_id = 42_i64;
    let sender_id = 77_i64;
    let target_user_id = 88_i64;
    let protocol_message_id = 9381_i32;
    let updates_manager = make_updates_manager_with_new_backend();
    let message_repo = make_message_repo();
    block_on_repo(message_repo.create(NewMessageEntity {
        id: Uuid::new_v4(),
        app_id,
        protocol_message_id: Some(protocol_message_id),
        sender_id,
        message_type: "text".to_string(),
        target_type: "user".to_string(),
        target_id: Some(target_user_id.to_string()),
        content: "private-delete-unrelated-message".to_string(),
        metadata: Some(serde_json::json!({
            "protocol_sender_id": sender_id,
            "protocol_peer_type": "user",
            "protocol_peer_id": target_user_id,
            "protocol_message_id": protocol_message_id,
        })),
    }))
    .expect("insert unrelated private protocol message");
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::default());

    let delete_handler = DeleteMessagesHandler::new_with_manager(
        make_admin_log(),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        dialog_repo,
        Arc::clone(&updates_manager),
    );
    let delete_req = MessagesDeleteMessagesRequest {
        revoke: Some(true),
        id: vec![protocol_message_id],
    };
    let err = delete_handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiMessagesDeletemessages as i32,
            ),
            &delete_req.encode_to_vec(),
        )
        .expect_err("unrelated private message must not be deleted without dialog");
    match err {
        ProtocolError::RpcError { code, message } => {
            assert_eq!(code, 403);
            assert!(message.contains("caller is not allowed to delete messages"));
        }
        other => panic!("unexpected error: {:?}", other),
    }
    let remaining = block_on_repo(message_repo.find_latest_by_target_for_app(
        app_id,
        "user",
        target_user_id.to_string().as_str(),
        10,
    ))
    .expect("remaining private messages should be queryable");
    assert_eq!(remaining.len(), 1);
    assert_eq!(
        protocol_message_id_from_entity(&remaining[0]),
        protocol_message_id
    );
    let difference = updates_manager
        .compute_get_difference(
            app_id,
            caller_id,
            0,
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
        .expect("getDifference should remain empty for rejected delete");
    match difference.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            assert!(inner.other_updates.is_empty());
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceEmpty(_)) => {}
        other => panic!("unexpected difference kind: {:?}", other),
    }
}

#[test]
fn messages_delete_messages_is_idempotent_for_repeated_ids() {
    let app_id = 601_i64;
    let caller_id = 42_i64;
    let updates_manager = make_updates_manager_with_new_backend();
    let message_repo = make_message_repo();
    block_on_repo(message_repo.create(NewMessageEntity {
        id: Uuid::new_v4(),
        app_id,
        protocol_message_id: Some(7071),
        sender_id: 7,
        message_type: "text".to_string(),
        target_type: "chat".to_string(),
        target_id: Some("427".to_string()),
        content: "idempotent-delete-message".to_string(),
        metadata: Some(serde_json::json!({
            "protocol_sender_id": 7,
            "protocol_message_id": 7071,
        })),
    }))
    .expect("insert app-scoped protocol message");
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: 427,
            top_message: 7071,
            read_inbox_max: 7070,
            unread_count: 1,
            pts: 10,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));

    let delete_handler = DeleteMessagesHandler::new_with_manager_and_chat_participants(
        make_admin_log(),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        Arc::clone(&dialog_repo),
        Arc::clone(&updates_manager),
        chat_participant_repo_with_member_for_app(app_id, 427, caller_id),
    );
    let context = context_for_user_with_app(
        caller_id,
        app_id,
        ApiMethodId::ApiMessagesDeletemessages as i32,
    );
    let delete_req = MessagesDeleteMessagesRequest {
        revoke: Some(true),
        id: vec![7071],
    };

    let first_response = delete_handler
        .handle(&context, &delete_req.encode_to_vec())
        .expect("first messages.deleteMessages should succeed");
    let first_decoded = MessagesDeleteMessagesResponse::decode(first_response.as_slice())
        .expect("first response should decode");
    assert!(matches!(
        first_decoded.result.as_ref().and_then(|value| value.kind.as_ref()),
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(value))
            if value.pts == 1 && value.pts_count == 1
    ));

    let second_response = delete_handler
        .handle(&context, &delete_req.encode_to_vec())
        .expect("second messages.deleteMessages should be idempotent");
    let second_decoded = MessagesDeleteMessagesResponse::decode(second_response.as_slice())
        .expect("second response should decode");
    assert!(matches!(
        second_decoded.result.as_ref().and_then(|value| value.kind.as_ref()),
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(value))
            if value.pts == 0 && value.pts_count == 0
    ));

    let updated = dialog_repo
        .get_dialog(app_id, "chat", 427)
        .expect("dialog repo lookup should succeed")
        .expect("empty dialog should be retained after idempotent delete");
    assert_eq!(updated.top_message, 0);
    assert_eq!(updated.unread_count, 0);
    assert_eq!(updated.read_inbox_max, 7070);

    let difference = updates_manager
        .compute_get_difference(
            app_id,
            caller_id,
            0,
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
        .expect("getDifference should include only one delete update");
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
    assert!(matches!(
        updates[0].kind.as_ref(),
        Some(uk_update::Kind::UpdateDeleteMessages(inner))
            if inner.messages == vec![7071]
                && inner.pts == 1
                && inner.pts_count == 1
                && inner.app_id == Some(app_id)
    ));
    match updates[1].kind.as_ref() {
        Some(uk_update::Kind::UpdateDialogState(inner)) => {
            assert_eq!(inner.top_message, 0);
            assert_eq!(inner.read_inbox_max, 7070);
            assert_eq!(inner.unread_count, 0);
            assert_eq!(inner.pts, 2);
            assert!(matches!(
                inner.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
                Some(peer::Kind::PeerChat(peer)) if peer.chat_id == 427
            ));
        }
        other => panic!("unexpected dialog state update kind: {:?}", other),
    }
}

#[test]
fn channels_delete_messages_returns_affected_messages() {
    let app_id = 1_i64;
    let caller_id = 42_i64;
    let channel_id = 999_i64;
    let now = Utc::now();
    let updates_manager = make_updates_manager_with_new_backend();
    let message_repo = make_message_repo();
    message_repo.insert_app_protocol_message(
        app_id,
        "channel",
        channel_id,
        "first",
        7,
        41,
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_app_protocol_message(
        app_id,
        "channel",
        channel_id,
        "second",
        7,
        42,
        now + chrono::Duration::seconds(2),
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "channel".to_string(),
            peer_id: channel_id,
            top_message: 42,
            read_inbox_max: 40,
            unread_count: 2,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let channel_repo: Arc<dyn ChannelRepository> =
        Arc::new(StubChannelRepo::with_channels(vec![ChannelEntity {
            id: channel_id,
            title: "delete-channel-messages".to_string(),
            channel_type: ChannelType::Megagroup,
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
        }]));
    let participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![]));
    let handler = ChannelsDeleteMessagesHandler::new_with_repositories(
        make_admin_log(),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        Arc::clone(&dialog_repo),
        channel_repo,
        participant_repo,
        Arc::clone(&updates_manager),
    );
    let req = ChannelsDeleteMessagesRequest {
        channel: Some(make_input_channel(999)),
        id: vec![41, 42],
    };

    let response = handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiChannelsDeletemessages as i32,
            ),
            &req.encode_to_vec(),
        )
        .unwrap();

    let decoded = ChannelsDeleteMessagesResponse::decode(response.as_slice()).unwrap();
    let affected = decoded.result.expect("missing affected messages");
    match affected.kind {
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(inner)) => {
            assert_eq!(inner.pts, 1);
            assert_eq!(inner.pts_count, 2);
        }
        other => panic!("unexpected affected messages kind: {:?}", other),
    }
}

#[test]
fn channels_delete_messages_writes_l3_and_recovers_via_get_channel_difference() {
    let app_id = crate::config::get_default_app_id();
    let caller_id = 42_i64;
    let channel_id = 999_i64;
    let now = Utc::now();
    let updates_manager = make_updates_manager_with_new_backend();
    let message_repo = make_message_repo();
    message_repo.insert_app_protocol_message(
        app_id,
        "channel",
        channel_id,
        "older-channel-message",
        7,
        8011,
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_app_protocol_message(
        app_id,
        "channel",
        channel_id,
        "deleted-channel-top-message",
        7,
        8012,
        now + chrono::Duration::seconds(2),
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "channel".to_string(),
            peer_id: channel_id,
            top_message: 8012,
            read_inbox_max: 8010,
            unread_count: 2,
            pts: 4,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let channel_repo: Arc<dyn ChannelRepository> =
        Arc::new(StubChannelRepo::with_channels(vec![ChannelEntity {
            id: channel_id,
            title: "delete-channel-message".to_string(),
            channel_type: ChannelType::Megagroup,
            username: None,
            photo_id: None,
            about: None,
            creator_id: caller_id,
            participant_count: 2,
            pts: 4,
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
    let participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id,
                user_id: caller_id,
                role: ChannelParticipantRole::Creator,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
        ]));
    let handler = ChannelsDeleteMessagesHandler::new_with_repositories(
        make_admin_log(),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        Arc::clone(&dialog_repo),
        channel_repo,
        participant_repo,
        Arc::clone(&updates_manager),
    );
    let req = ChannelsDeleteMessagesRequest {
        channel: Some(make_input_channel(channel_id)),
        id: vec![8012],
    };

    let response = handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiChannelsDeletemessages as i32,
            ),
            &req.encode_to_vec(),
        )
        .expect("channels.deleteMessages should succeed");
    let decoded = ChannelsDeleteMessagesResponse::decode(response.as_slice()).unwrap();
    match decoded.result.expect("missing affected messages").kind {
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(inner)) => {
            assert_eq!(inner.pts, 1);
            assert_eq!(inner.pts_count, 1);
        }
        other => panic!("unexpected affected messages kind: {:?}", other),
    }
    assert_eq!(
        block_on_repo(message_repo.find_latest_by_target_for_app(
            app_id,
            "channel",
            channel_id.to_string().as_str(),
            10
        ))
        .expect("load channel messages")
        .len(),
        1
    );
    let updated = dialog_repo
        .get_dialog(app_id, "channel", channel_id)
        .expect("dialog lookup should succeed")
        .expect("dialog should exist");
    assert_eq!(updated.top_message, 8011);
    assert_eq!(updated.unread_count, 1);

    let channel_difference = updates_manager
        .compute_get_channel_difference(channel_id, 0, 10)
        .expect("getChannelDifference should include channel delete update");
    let channel_updates = match channel_difference.kind {
        Some(
            im_protocol::protocol::updates_channel_difference::Kind::UpdatesChannelDifference(
                inner,
            ),
        ) => inner.other_updates,
        other => panic!("unexpected channel difference kind: {:?}", other),
    };
    assert_eq!(channel_updates.len(), 1);
    match channel_updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateDeleteChannelMessages(inner)) => {
            assert_eq!(inner.channel_id, channel_id);
            assert_eq!(inner.messages, vec![8012]);
            assert_eq!(inner.pts, 1);
            assert_eq!(inner.pts_count, 1);
        }
        other => panic!("unexpected update kind: {:?}", other),
    }

    let account_difference = updates_manager
        .compute_get_difference(
            app_id,
            caller_id,
            0,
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
        .expect("getDifference should include account dialog state only");
    let account_updates = match account_difference.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            inner.other_updates
        }
        other => panic!("unexpected account difference kind: {:?}", other),
    };
    assert!(
        !account_updates.iter().any(|update| matches!(
            update.kind.as_ref(),
            Some(uk_update::Kind::UpdateDeleteChannelMessages(_))
        )),
        "channel-authoritative delete update must not be written into User PTS"
    );
    assert_eq!(account_updates.len(), 1);
    match account_updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateDialogState(inner)) => {
            assert_eq!(inner.top_message, 8011);
            assert_eq!(inner.read_inbox_max, 8010);
            assert_eq!(inner.unread_count, 1);
            assert_eq!(inner.pts, 1);
            assert!(matches!(
                inner.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
                Some(peer::Kind::PeerChannel(peer)) if peer.channel_id == channel_id
            ));
        }
        other => panic!("unexpected channel dialog state update kind: {:?}", other),
    }
}

#[test]
fn channels_delete_messages_does_not_fanout_channel_delete_update_to_user_pts() {
    let app_id = crate::config::get_default_app_id();
    let caller_id = 42_i64;
    let peer_user_id = 77_i64;
    let channel_id = 1004_i64;
    let now = Utc::now();
    let updates_manager = make_updates_manager_with_new_backend();
    let message_repo = make_message_repo();
    message_repo.insert_app_protocol_message(
        app_id,
        "channel",
        channel_id,
        "channel-fanout-delete-message",
        peer_user_id,
        8112,
        now + chrono::Duration::seconds(2),
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "channel".to_string(),
            peer_id: channel_id,
            top_message: 8112,
            read_inbox_max: 8111,
            unread_count: 1,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let channel_repo: Arc<dyn ChannelRepository> =
        Arc::new(StubChannelRepo::with_channels(vec![ChannelEntity {
            id: channel_id,
            title: "delete-channel-fanout".to_string(),
            channel_type: ChannelType::Megagroup,
            username: None,
            photo_id: None,
            about: None,
            creator_id: caller_id,
            participant_count: 2,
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
        }]));
    let participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id,
                user_id: caller_id,
                role: ChannelParticipantRole::Creator,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
            ChannelParticipantEntity {
                channel_id,
                user_id: peer_user_id,
                role: ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: Some(caller_id),
                joined_at: now,
                banned_until: None,
            },
        ]));
    let handler = ChannelsDeleteMessagesHandler::new_with_repositories(
        make_admin_log(),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        dialog_repo,
        channel_repo,
        participant_repo,
        Arc::clone(&updates_manager),
    );
    let req = ChannelsDeleteMessagesRequest {
        channel: Some(make_input_channel(channel_id)),
        id: vec![8112],
    };

    handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiChannelsDeletemessages as i32,
            ),
            &req.encode_to_vec(),
        )
        .expect("channels.deleteMessages should succeed");

    let channel_difference = updates_manager
        .compute_get_channel_difference(channel_id, 0, 10)
        .expect("channel peer should recover delete through getChannelDifference");
    let channel_updates = match channel_difference.kind {
        Some(
            im_protocol::protocol::updates_channel_difference::Kind::UpdatesChannelDifference(
                inner,
            ),
        ) => inner.other_updates,
        other => panic!("unexpected channel difference kind: {:?}", other),
    };
    assert!(channel_updates.iter().any(|update| matches!(
        update.kind.as_ref(),
        Some(uk_update::Kind::UpdateDeleteChannelMessages(inner))
            if inner.channel_id == channel_id
                && inner.messages == vec![8112]
                && inner.pts == 1
                && inner.pts_count == 1
    )));

    let peer_difference = updates_manager
        .compute_get_difference(
            app_id,
            peer_user_id,
            0,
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
        .expect("channel peer getDifference should not include channel delete update");
    let peer_updates = match peer_difference.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceEmpty(_)) => {
            Vec::new()
        }
        other => panic!("unexpected channel peer difference kind: {:?}", other),
    };
    assert!(
        peer_updates.is_empty(),
        "channels.deleteMessages must not perform O(member_count) User PTS write fanout"
    );
}

#[test]
fn channels_delete_messages_rejects_subscriber() {
    let app_id = 611_i64;
    let caller_id = 51_i64;
    let channel_id = 1001_i64;
    let now = Utc::now();
    let updates_manager = make_updates_manager_with_new_backend();
    let message_repo = make_message_repo();
    message_repo.insert_app_protocol_message(
        app_id,
        "channel",
        channel_id,
        "subscriber-must-not-delete",
        7,
        9011,
        now,
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "channel".to_string(),
            peer_id: channel_id,
            top_message: 9011,
            read_inbox_max: 9010,
            unread_count: 1,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let channel_repo: Arc<dyn ChannelRepository> =
        Arc::new(StubChannelRepo::with_channels(vec![ChannelEntity {
            id: channel_id,
            title: "subscriber-delete-denied".to_string(),
            channel_type: ChannelType::Megagroup,
            username: None,
            photo_id: None,
            about: None,
            creator_id: 99,
            participant_count: 2,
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
        }]));
    let participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id,
                user_id: caller_id,
                role: ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
        ]));
    let handler = ChannelsDeleteMessagesHandler::new_with_repositories(
        make_admin_log(),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        dialog_repo,
        channel_repo,
        participant_repo,
        Arc::clone(&updates_manager),
    );
    let req = ChannelsDeleteMessagesRequest {
        channel: Some(make_input_channel(channel_id)),
        id: vec![9011],
    };

    let err = handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiChannelsDeletemessages as i32,
            ),
            &req.encode_to_vec(),
        )
        .expect_err("subscriber must not delete channel messages");
    match err {
        ProtocolError::RpcError { code, message } => {
            assert_eq!(code, 403);
            assert!(message.contains("insufficient channel delete permissions"));
        }
        other => panic!("unexpected error: {:?}", other),
    }
    assert_eq!(
        block_on_repo(message_repo.find_latest_by_target_for_app(
            app_id,
            "channel",
            &channel_id.to_string(),
            10
        ))
        .expect("load channel messages")
        .len(),
        1
    );
}

#[test]
fn channels_delete_messages_rejects_admin_without_delete_messages_right() {
    let app_id = 612_i64;
    let caller_id = 52_i64;
    let channel_id = 1002_i64;
    let now = Utc::now();
    let updates_manager = make_updates_manager_with_new_backend();
    let message_repo = make_message_repo();
    message_repo.insert_app_protocol_message(
        app_id,
        "channel",
        channel_id,
        "admin-without-delete-right",
        7,
        9021,
        now,
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "channel".to_string(),
            peer_id: channel_id,
            top_message: 9021,
            read_inbox_max: 9020,
            unread_count: 1,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let channel_repo: Arc<dyn ChannelRepository> =
        Arc::new(StubChannelRepo::with_channels(vec![ChannelEntity {
            id: channel_id,
            title: "admin-delete-right-denied".to_string(),
            channel_type: ChannelType::Megagroup,
            username: None,
            photo_id: None,
            about: None,
            creator_id: 99,
            participant_count: 2,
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
        }]));
    let participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id,
                user_id: caller_id,
                role: ChannelParticipantRole::Admin,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
        ]));
    let handler = ChannelsDeleteMessagesHandler::new_with_repositories(
        make_admin_log(),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        dialog_repo,
        channel_repo,
        participant_repo,
        Arc::clone(&updates_manager),
    );
    let req = ChannelsDeleteMessagesRequest {
        channel: Some(make_input_channel(channel_id)),
        id: vec![9021],
    };

    let err = handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiChannelsDeletemessages as i32,
            ),
            &req.encode_to_vec(),
        )
        .expect_err("admin without delete_messages right must not delete channel messages");
    match err {
        ProtocolError::RpcError { code, message } => {
            assert_eq!(code, 403);
            assert!(message.contains("insufficient channel delete permissions"));
        }
        other => panic!("unexpected error: {:?}", other),
    }
    assert_eq!(
        block_on_repo(message_repo.find_latest_by_target_for_app(
            app_id,
            "channel",
            &channel_id.to_string(),
            10
        ))
        .expect("load channel messages")
        .len(),
        1
    );
}

#[test]
fn channels_delete_messages_allows_admin_with_delete_messages_right() {
    let app_id = 613_i64;
    let caller_id = 53_i64;
    let channel_id = 1003_i64;
    let now = Utc::now();
    let updates_manager = make_updates_manager_with_new_backend();
    let message_repo = make_message_repo();
    message_repo.insert_app_protocol_message(
        app_id,
        "channel",
        channel_id,
        "admin-with-delete-right",
        7,
        9031,
        now,
    );
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "channel".to_string(),
            peer_id: channel_id,
            top_message: 9031,
            read_inbox_max: 9030,
            unread_count: 1,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let channel_repo: Arc<dyn ChannelRepository> =
        Arc::new(StubChannelRepo::with_channels(vec![ChannelEntity {
            id: channel_id,
            title: "admin-delete-right-allowed".to_string(),
            channel_type: ChannelType::Megagroup,
            username: None,
            photo_id: None,
            about: None,
            creator_id: 99,
            participant_count: 2,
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
        }]));
    let participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id,
                user_id: caller_id,
                role: ChannelParticipantRole::Admin,
                admin_rights: 1 << 3,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
        ]));
    let handler = ChannelsDeleteMessagesHandler::new_with_repositories(
        make_admin_log(),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        dialog_repo,
        channel_repo,
        participant_repo,
        Arc::clone(&updates_manager),
    );
    let req = ChannelsDeleteMessagesRequest {
        channel: Some(make_input_channel(channel_id)),
        id: vec![9031],
    };

    let response = handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiChannelsDeletemessages as i32,
            ),
            &req.encode_to_vec(),
        )
        .expect("admin with delete_messages right should delete channel messages");
    let decoded = ChannelsDeleteMessagesResponse::decode(response.as_slice()).unwrap();
    assert!(matches!(
        decoded.result.as_ref().and_then(|value| value.kind.as_ref()),
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(inner))
            if inner.pts == 1 && inner.pts_count == 1
    ));
    assert_eq!(
        block_on_repo(message_repo.find_latest_by_target_for_app(
            app_id,
            "channel",
            &channel_id.to_string(),
            10
        ))
        .expect("load channel messages")
        .len(),
        0
    );
}
