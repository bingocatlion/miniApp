//! `message_ops_handlers` tests: read state.

use super::*;
use im_protocol::protocol::ChannelsReadHistoryResponse;
use im_protocol::protocol::UpdateChatUserTypingCtor;

#[test]
fn messages_read_history_method_id() {
    let handler = MessagesReadHistoryHandler::new_with_manager(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubMessageRepo::default()),
        make_updates_manager(),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesReadhistory as i32
    );
}

#[test]
fn channels_read_history_method_id() {
    let handler = ChannelsReadHistoryHandler::new_with_manager(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubMessageRepo::default()),
        make_updates_manager(),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiChannelsReadhistory as i32
    );
}

#[test]
fn messages_received_messages_method_id() {
    let handler = MessagesReceivedMessagesHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesReceivedmessages as i32
    );
}

#[test]
fn messages_read_message_contents_method_id() {
    let handler = MessagesReadMessageContentsHandler::new_with_manager(make_updates_manager());
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesReadmessagecontents as i32
    );
}

#[test]
fn channels_read_message_contents_method_id() {
    let handler = ChannelsReadMessageContentsHandler::new_with_manager(make_updates_manager());
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiChannelsReadmessagecontents as i32
    );
}

#[test]
fn messages_set_typing_method_id() {
    let handler = MessagesSetTypingHandler::new_with_manager(
        make_updates_manager(),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesSettyping as i32
    );
}

#[test]
fn messages_get_discussion_message_method_id() {
    let handler = MessagesGetDiscussionMessageHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetdiscussionmessage as i32
    );
}

#[test]
fn messages_get_discussion_message_requires_explicit_app_scope_before_decoding() {
    let handler = MessagesGetDiscussionMessageHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );

    let error = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesGetdiscussionmessage as i32),
            &[],
        )
        .expect_err("discussion message must not fall back to a default app");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 400, message } if message == "APP_ID_REQUIRED"
    ));
}

#[test]
fn messages_get_discussion_message_rejects_unmapped_tenant_app_before_decoding() {
    let handler = MessagesGetDiscussionMessageHandler::new(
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
                ApiMethodId::ApiMessagesGetdiscussionmessage as i32,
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
fn messages_get_discussion_message_rejects_cross_app_peer_scope() {
    let handler = MessagesGetDiscussionMessageHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let request = MessagesGetDiscussionMessageRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id: 99,
                access_hash: 0,
                app_id: Some(2),
            })),
        }),
        msg_id: 88,
    };

    let error = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetdiscussionmessage as i32,
                Uuid::new_v4(),
            ),
            &request.encode_to_vec(),
        )
        .expect_err("peer app must match authenticated app scope");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 403, message } if message == "PEER_APP_SCOPE_MISMATCH"
    ));
}

#[test]
fn messages_get_discussion_message_rejects_same_id_chat_from_another_app() {
    let now = Utc::now();
    let other_app_chat = ChatEntity {
        id: 701,
        title: "other-app-discussion-chat".to_string(),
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
        title: "legacy-unscoped-discussion-chat".to_string(),
        ..other_app_chat.clone()
    };
    let handler = MessagesGetDiscussionMessageHandler::new(
        Arc::new(StubChatRepo::with_unscoped_and_app_user_chats(
            42,
            vec![legacy_chat],
            vec![(2, 42, vec![other_app_chat])],
        )),
        chat_participant_repo_with_member(701, 42),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let request = MessagesGetDiscussionMessageRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: Some(1),
            })),
        }),
        msg_id: 88,
    };

    let error = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetdiscussionmessage as i32,
                Uuid::new_v4(),
            ),
            &request.encode_to_vec(),
        )
        .expect_err("another app's same-id chat must not authorize discussion reads");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 404, message } if message == "chat not found"
    ));
}

#[test]
fn messages_get_discussion_message_returns_payload_for_member() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 701,
        title: "discussion-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 12,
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
    let handler = MessagesGetDiscussionMessageHandler::new(
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );

    let req = MessagesGetDiscussionMessageRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: Some(1),
            })),
        }),
        msg_id: 88,
    };
    let response = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetdiscussionmessage as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetDiscussionMessageResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing discussion result");
    let messages_discussion_message::Kind::MessagesDiscussionMessage(inner) =
        result.kind.expect("missing discussion kind");
    assert_eq!(inner.messages.len(), 0);
    assert_eq!(inner.max_id, Some(88));
    assert_eq!(inner.unread_count, 0);
    assert_eq!(inner.chats.len(), 1);
}

#[test]
fn messages_get_discussion_message_returns_repository_messages() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 701,
        title: "discussion-repo-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 12,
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
    message_repo.insert_protocol_message(
        "chat",
        701,
        "discussion-root",
        99,
        88,
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_protocol_message_with(
        "chat",
        701,
        "discussion-reply",
        100,
        89,
        "text",
        Some(serde_json::json!({ "reply_to_msg_id": 88 })),
        now + chrono::Duration::seconds(2),
    );

    let handler = MessagesGetDiscussionMessageHandler::new(
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        message_repo,
        mapped_tenant_app_mappings(),
    );

    let req = MessagesGetDiscussionMessageRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: Some(1),
            })),
        }),
        msg_id: 88,
    };
    let response = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetdiscussionmessage as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetDiscussionMessageResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing discussion result");
    let messages_discussion_message::Kind::MessagesDiscussionMessage(inner) =
        result.kind.expect("missing discussion kind");
    assert_eq!(inner.messages.len(), 2);
    assert_eq!(inner.max_id, Some(89));
    assert_eq!(inner.read_inbox_max_id, Some(0));
    assert_eq!(inner.read_outbox_max_id, Some(0));
    assert_eq!(inner.unread_count, 2);
}

#[test]
fn messages_read_discussion_fails_closed_without_app_scoped_state() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 701,
        title: "discussion-read-state-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 12,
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
    let read_handler = MessagesReadDiscussionHandler::new(
        Arc::clone(&chat_repo),
        Arc::clone(&chat_participant_repo),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        mapped_tenant_app_mappings(),
    );
    let read_req = MessagesReadDiscussionRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: Some(1),
            })),
        }),
        msg_id: 88,
        read_max_id: 89,
    };
    assert!(matches!(
        read_handler.handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesReaddiscussion as i32,
                Uuid::new_v4(),
            ),
            &read_req.encode_to_vec(),
        ),
        Err(ProtocolError::RpcError { code: 501, .. })
    ));
}

#[test]
fn messages_read_discussion_rejects_non_positive_read_max_id() {
    let handler = MessagesReadDiscussionHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        mapped_tenant_app_mappings(),
    );
    let req = MessagesReadDiscussionRequest {
        peer: Some(make_input_peer_user(42)),
        msg_id: 10,
        read_max_id: 0,
    };

    let err = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesReaddiscussion as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .expect_err("read_max_id <= 0 should fail");
    match err {
        ProtocolError::RpcError { code, message } => {
            assert_eq!(code, 400);
            assert_eq!(message, "read_max_id must be positive");
        }
        other => panic!("unexpected error: {:?}", other),
    }
}

#[test]
fn messages_read_discussion_requires_explicit_app_scope_before_decoding() {
    let handler = MessagesReadDiscussionHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        mapped_tenant_app_mappings(),
    );

    let error = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesReaddiscussion as i32),
            &[],
        )
        .expect_err("read discussion must not fall back to a default app");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 400, message } if message == "APP_ID_REQUIRED"
    ));
}

#[test]
fn messages_read_discussion_rejects_unmapped_tenant_app_before_decoding() {
    let handler = MessagesReadDiscussionHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        Arc::new(TestTenantAppMappingRepository { mapped: false }),
    );

    let error = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesReaddiscussion as i32,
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
fn messages_read_discussion_rejects_same_id_chat_from_another_app() {
    let now = Utc::now();
    let other_app_chat = ChatEntity {
        id: 701,
        title: "other-app-read-discussion-chat".to_string(),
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
        title: "legacy-unscoped-read-discussion-chat".to_string(),
        ..other_app_chat.clone()
    };
    let handler = MessagesReadDiscussionHandler::new(
        Arc::new(StubChatRepo::with_unscoped_and_app_user_chats(
            42,
            vec![legacy_chat],
            vec![(2, 42, vec![other_app_chat])],
        )),
        chat_participant_repo_with_member(701, 42),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        mapped_tenant_app_mappings(),
    );
    let request = MessagesReadDiscussionRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: Some(1),
            })),
        }),
        msg_id: 88,
        read_max_id: 89,
    };

    let error = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesReaddiscussion as i32,
                Uuid::new_v4(),
            ),
            &request.encode_to_vec(),
        )
        .expect_err("another app's same-id chat must not reach the read state stub");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 404, message } if message == "chat not found"
    ));
}

#[test]
fn messages_get_unread_mentions_method_id() {
    let handler = MessagesGetUnreadMentionsHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetunreadmentions as i32
    );
}

#[test]
fn messages_get_unread_mentions_returns_payload_for_member() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 701,
        title: "unread-mentions-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 9,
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
    let handler = MessagesGetUnreadMentionsHandler::new(
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );

    let req = MessagesGetUnreadMentionsRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: None,
            })),
        }),
        top_msg_id: None,
        offset_id: 0,
        add_offset: 0,
        limit: 20,
        max_id: 0,
        min_id: 0,
    };
    let response = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetunreadmentions as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetUnreadMentionsResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing unread mentions result");
    let messages_messages::Kind::MessagesMessages(inner) =
        result.kind.expect("missing unread mentions kind")
    else {
        panic!("unexpected unread mentions kind");
    };
    assert_eq!(inner.messages.len(), 0);
    assert_eq!(inner.chats.len(), 1);
}

#[test]
fn messages_get_unread_mentions_returns_repository_messages() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 701,
        title: "unread-mentions-repo-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 9,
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
    message_repo.insert_protocol_message_with(
        "chat",
        701,
        "@you hello",
        99,
        510,
        "text",
        Some(serde_json::json!({ "mentions": [42] })),
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_protocol_message_with(
        "chat",
        701,
        "@self mention",
        42,
        511,
        "text",
        Some(serde_json::json!({ "mentions": [42] })),
        now + chrono::Duration::seconds(2),
    );

    let handler = MessagesGetUnreadMentionsHandler::new(
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        message_repo,
        mapped_tenant_app_mappings(),
    );

    let req = MessagesGetUnreadMentionsRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: None,
            })),
        }),
        top_msg_id: None,
        offset_id: 0,
        add_offset: 0,
        limit: 20,
        max_id: 0,
        min_id: 0,
    };
    let response = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetunreadmentions as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetUnreadMentionsResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing unread mentions result");
    let messages_messages::Kind::MessagesMessages(inner) =
        result.kind.expect("missing unread mentions kind")
    else {
        panic!("unexpected unread mentions kind");
    };
    assert_eq!(inner.messages.len(), 1);
    assert!(matches!(
        inner.messages[0].kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(message))
            if message.id == 510 && message.payload == "@you hello"
    ));
}

#[test]
fn messages_get_unread_mentions_rejects_unmapped_tenant_app_before_decoding() {
    let handler = MessagesGetUnreadMentionsHandler::new(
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
                ApiMethodId::ApiMessagesGetunreadmentions as i32,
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
fn messages_get_unread_mentions_requires_explicit_app_scope() {
    let handler = MessagesGetUnreadMentionsHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );

    let error = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesGetunreadmentions as i32),
            &[],
        )
        .expect_err("unread mentions must not fall back to a default app");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 400, message } if message == "APP_ID_REQUIRED"
    ));
}

#[test]
fn messages_get_unread_mentions_rejects_same_id_chat_from_another_app() {
    let now = Utc::now();
    let other_app_chat = ChatEntity {
        id: 701,
        title: "other-app-unread-mentions-chat".to_string(),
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
        title: "legacy-unscoped-unread-mentions-chat".to_string(),
        ..other_app_chat.clone()
    };
    let handler = MessagesGetUnreadMentionsHandler::new(
        Arc::new(StubChatRepo::with_unscoped_and_app_user_chats(
            42,
            vec![legacy_chat],
            vec![(2, 42, vec![other_app_chat])],
        )),
        chat_participant_repo_with_member(701, 42),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let request = MessagesGetUnreadMentionsRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: Some(1),
            })),
        }),
        top_msg_id: None,
        offset_id: 0,
        add_offset: 0,
        limit: 20,
        max_id: 0,
        min_id: 0,
    };

    let error = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetunreadmentions as i32,
                Uuid::new_v4(),
            ),
            &request.encode_to_vec(),
        )
        .expect_err("another app's same-id chat must not authorize unread mentions");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 404, message } if message == "chat not found"
    ));
}

#[test]
fn messages_read_mentions_fails_closed_without_scoped_state() {
    let handler = MessagesReadMentionsHandler::new();
    let req = MessagesReadMentionsRequest {
        peer: Some(make_input_peer_user(42)),
        top_msg_id: Some(100),
    };

    assert!(matches!(
        handler.handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesReadmentions as i32),
            &req.encode_to_vec(),
        ),
        Err(ProtocolError::RpcError { code: 501, .. })
    ));
}

#[test]
fn messages_set_typing_user_records_update_for_target() {
    let updates_state = make_updates_state();
    let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(updates_state.clone()));
    let handler = MessagesSetTypingHandler::new_with_manager(
        Arc::clone(&updates_manager),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
    );
    let req = MessagesSetTypingRequest {
        peer: Some(make_input_peer_user(9002)),
        top_msg_id: Some(88),
        action: Some(make_typing_action()),
    };

    let response = handler
        .handle(
            &context_for_user(9001, ApiMethodId::ApiMessagesSettyping as i32),
            &req.encode_to_vec(),
        )
        .unwrap();

    let decoded = MessagesSetTypingResponse::decode(response.as_slice()).unwrap();
    assert!(decoded.result);

    let queued = updates_state.updates_since(9002, 0);
    assert!(
        queued.updates.is_empty(),
        "typing should be realtime-only and not persisted in getDifference queue"
    );

    let bus = updates_manager
        .basu_event_bus()
        .expect("default manager should have basu event bus");
    let events = bus.poll_batch(8).expect("poll basu batch");
    assert_eq!(events.len(), 1);
    match &events[0] {
        crate::updates::types::UpdatesEvent::PushNotification(notification) => {
            assert_eq!(notification.app_id, 1);
            assert_eq!(notification.user_id, 9002);
            assert!(notification.device_ids.is_empty());
            assert_eq!(
                notification.push_type,
                crate::updates::types::PushType::RealtimeAccount {
                    exclude_device_id: Some(1)
                }
            );
            let update_message = notification
                .update_message
                .as_ref()
                .expect("realtime push should carry update payload");
            match update_message.update.kind.as_ref() {
                Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                    user_id,
                    top_msg_id,
                    ..
                })) => {
                    assert_eq!(*user_id, 9001);
                    assert_eq!(*top_msg_id, Some(88));
                }
                other => panic!("unexpected update kind in realtime payload: {:?}", other),
            }
        }
        other => panic!("unexpected updates event: {:?}", other),
    }
}

#[test]
fn messages_set_typing_user_non_default_app_emits_realtime_without_difference_visibility() {
    let updates_state = make_updates_state();
    let updates_manager = Arc::new(UpdatesManager::with_config(
        updates_state,
        crate::updates::config::UpdatesConfig {
            storage_backend: crate::updates::config::UpdatesStorageBackend::Memory,
            ..crate::updates::config::UpdatesConfig::default()
        },
    ));
    let app_id = 600;
    let sender_user_id = 9001;
    let target_user_id = 9002;
    let handler = MessagesSetTypingHandler::new_with_manager(
        Arc::clone(&updates_manager),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
    );
    let req = MessagesSetTypingRequest {
        peer: Some(make_input_peer_user(target_user_id)),
        top_msg_id: Some(88),
        action: Some(make_typing_action()),
    };

    let response = handler
        .handle(
            &context_for_user_with_app(
                sender_user_id,
                app_id,
                ApiMethodId::ApiMessagesSettyping as i32,
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesSetTypingResponse::decode(response.as_slice()).unwrap();
    assert!(decoded.result);

    let difference = updates_manager
        .compute_get_difference(
            app_id,
            target_user_id,
            0,
            &im_protocol::protocol::UpdatesGetDifferenceRequest {
                pts: 0,
                pts_limit: None,
                pts_total_limit: None,
                date: 0,
                qts: 0,
                qts_limit: None,
                ..Default::default()
            },
        )
        .expect("difference should contain typing update");

    let has_typing_update = match difference.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(payload)) => {
            payload
                .other_updates
                .iter()
                .any(|update| matches!(update.kind, Some(uk_update::Kind::UpdateUserTyping(_))))
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(payload)) => {
            payload
                .other_updates
                .iter()
                .any(|update| matches!(update.kind, Some(uk_update::Kind::UpdateUserTyping(_))))
        }
        _ => false,
    };
    assert!(
        !has_typing_update,
        "typing update should be realtime-only and not visible in difference"
    );

    let bus = updates_manager
        .basu_event_bus()
        .expect("default manager should have basu event bus");
    let events = bus.poll_batch(8).expect("poll basu batch");
    assert_eq!(events.len(), 1);
    match &events[0] {
        crate::updates::types::UpdatesEvent::PushNotification(notification) => {
            assert_eq!(notification.app_id, app_id);
            assert_eq!(notification.user_id, target_user_id);
            assert!(notification.device_ids.is_empty());
            assert_eq!(
                notification.push_type,
                crate::updates::types::PushType::RealtimeAccount {
                    exclude_device_id: Some(1)
                }
            );
        }
        other => panic!("unexpected updates event: {:?}", other),
    }
}

#[test]
fn messages_set_typing_channel_records_realtime_for_channel_members() {
    let updates_state = make_updates_state();
    let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(updates_state.clone()));
    let handler = MessagesSetTypingHandler::new_with_manager(
        Arc::clone(&updates_manager),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id: 777,
                user_id: 9001,
                role: crate::repository::chat_channel_entities::ChannelParticipantRole::Creator,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: chrono::Utc::now(),
                banned_until: None,
            },
            ChannelParticipantEntity {
                channel_id: 777,
                user_id: 9002,
                role: crate::repository::chat_channel_entities::ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: chrono::Utc::now(),
                banned_until: None,
            },
            ChannelParticipantEntity {
                channel_id: 777,
                user_id: 9003,
                role: crate::repository::chat_channel_entities::ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: chrono::Utc::now(),
                banned_until: None,
            },
        ])),
    );
    let req = MessagesSetTypingRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
                channel_id: 777,
                access_hash: 0,
                app_id: None,
            })),
        }),
        top_msg_id: Some(1001),
        action: Some(make_typing_action()),
    };

    let response = handler
        .handle(
            &context_for_user(9001, ApiMethodId::ApiMessagesSettyping as i32),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesSetTypingResponse::decode(response.as_slice()).unwrap();
    assert!(decoded.result);

    let queued = updates_state.channel_updates_since(777, 0);
    assert!(
        queued.updates.is_empty(),
        "channel typing should be realtime-only and not persisted in channel difference queue"
    );

    let bus = updates_manager
        .basu_event_bus()
        .expect("default manager should have basu event bus");
    let events = bus.poll_batch(8).expect("poll basu batch");
    assert_eq!(events.len(), 2);
    let mut target_users = HashSet::new();
    for event in events {
        match event {
            crate::updates::types::UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.app_id, 1);
                assert!(notification.device_ids.is_empty());
                assert_eq!(
                    notification.push_type,
                    crate::updates::types::PushType::RealtimeAccount {
                        exclude_device_id: Some(1)
                    }
                );
                target_users.insert(notification.user_id);
                let update_message = notification
                    .update_message
                    .as_ref()
                    .expect("realtime push should carry update payload");
                match update_message.update.kind.as_ref() {
                    Some(uk_update::Kind::UpdateChannelUserTyping(
                        UpdateChannelUserTypingCtor {
                            channel_id,
                            top_msg_id,
                            ..
                        },
                    )) => {
                        assert_eq!(*channel_id, 777);
                        assert_eq!(*top_msg_id, Some(1001));
                    }
                    other => panic!("unexpected update kind in realtime payload: {:?}", other),
                }
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }
    assert_eq!(target_users, HashSet::from([9002_i64, 9003_i64]));
}

#[test]
fn messages_set_typing_chat_records_realtime_for_chat_members() {
    let updates_state = make_updates_state();
    let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(updates_state.clone()));
    let chat_participant_repo: Arc<dyn ChatParticipantRepository> =
        Arc::new(StubChatParticipantRepo {
            app_id: None,
            by_chat: RwLock::new(HashMap::from([(
                501_i64,
                vec![
                    ChatParticipantEntity {
                        chat_id: 501,
                        user_id: 9001,
                        role: ParticipantRole::Creator,
                        admin_rights: 0,
                        banned_rights: 0,
                        inviter_id: None,
                        joined_at: chrono::Utc::now(),
                    },
                    ChatParticipantEntity {
                        chat_id: 501,
                        user_id: 9002,
                        role: ParticipantRole::Member,
                        admin_rights: 0,
                        banned_rights: 0,
                        inviter_id: None,
                        joined_at: chrono::Utc::now(),
                    },
                    ChatParticipantEntity {
                        chat_id: 501,
                        user_id: 9003,
                        role: ParticipantRole::Member,
                        admin_rights: 0,
                        banned_rights: 0,
                        inviter_id: None,
                        joined_at: chrono::Utc::now(),
                    },
                ],
            )])),
        });
    let handler = MessagesSetTypingHandler::new_with_manager(
        Arc::clone(&updates_manager),
        chat_participant_repo,
        Arc::new(StubChannelParticipantRepo::default()),
    );
    let req = MessagesSetTypingRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 501,
                app_id: None,
            })),
        }),
        top_msg_id: Some(1001),
        action: Some(make_typing_action()),
    };

    let response = handler
        .handle(
            &context_for_user(9001, ApiMethodId::ApiMessagesSettyping as i32),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesSetTypingResponse::decode(response.as_slice()).unwrap();
    assert!(decoded.result);

    let bus = updates_manager
        .basu_event_bus()
        .expect("default manager should have basu event bus");
    let events = bus.poll_batch(8).expect("poll basu batch");
    assert_eq!(events.len(), 2);
    let mut target_users = HashSet::new();
    for event in events {
        match event {
            crate::updates::types::UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.app_id, 1);
                assert!(notification.device_ids.is_empty());
                assert_eq!(
                    notification.push_type,
                    crate::updates::types::PushType::RealtimeAccount {
                        exclude_device_id: Some(1)
                    }
                );
                target_users.insert(notification.user_id);
                let update_message = notification
                    .update_message
                    .as_ref()
                    .expect("realtime push should carry update payload");
                match update_message.update.kind.as_ref() {
                    Some(uk_update::Kind::UpdateChatUserTyping(UpdateChatUserTypingCtor {
                        chat_id,
                        ..
                    })) => {
                        assert_eq!(*chat_id, 501);
                    }
                    other => panic!("unexpected update kind in realtime payload: {:?}", other),
                }
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }
    assert_eq!(target_users, HashSet::from([9002_i64, 9003_i64]));
}

#[test]
fn messages_set_typing_channel_skips_banned_members() {
    let updates_state = make_updates_state();
    let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(updates_state.clone()));
    let handler = MessagesSetTypingHandler::new_with_manager(
        Arc::clone(&updates_manager),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id: 777,
                user_id: 9001,
                role: crate::repository::chat_channel_entities::ChannelParticipantRole::Creator,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: chrono::Utc::now(),
                banned_until: None,
            },
            ChannelParticipantEntity {
                channel_id: 777,
                user_id: 9002,
                role: crate::repository::chat_channel_entities::ChannelParticipantRole::Banned,
                admin_rights: 0,
                banned_rights: 1,
                inviter_id: None,
                joined_at: chrono::Utc::now(),
                banned_until: None,
            },
            ChannelParticipantEntity {
                channel_id: 777,
                user_id: 9003,
                role: crate::repository::chat_channel_entities::ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: chrono::Utc::now(),
                banned_until: None,
            },
        ])),
    );
    let req = MessagesSetTypingRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
                channel_id: 777,
                access_hash: 0,
                app_id: None,
            })),
        }),
        top_msg_id: Some(1001),
        action: Some(make_typing_action()),
    };

    let response = handler
        .handle(
            &context_for_user(9001, ApiMethodId::ApiMessagesSettyping as i32),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesSetTypingResponse::decode(response.as_slice()).unwrap();
    assert!(decoded.result);

    let bus = updates_manager
        .basu_event_bus()
        .expect("default manager should have basu event bus");
    let events = bus.poll_batch(8).expect("poll basu batch");
    assert_eq!(events.len(), 1);
    match &events[0] {
        crate::updates::types::UpdatesEvent::PushNotification(notification) => {
            assert_eq!(notification.user_id, 9003);
            assert!(notification.device_ids.is_empty());
            assert_eq!(
                notification.push_type,
                crate::updates::types::PushType::RealtimeAccount {
                    exclude_device_id: Some(1)
                }
            );
        }
        other => panic!("unexpected updates event: {:?}", other),
    }
}

#[test]
fn messages_set_typing_rejects_invalid_peer() {
    let updates_state = make_updates_state();
    let handler = MessagesSetTypingHandler::new_with_manager(
        Arc::new(UpdatesManager::in_memory_legacy(updates_state.clone())),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
    );
    let req = MessagesSetTypingRequest {
        peer: None,
        top_msg_id: Some(1),
        action: Some(make_typing_action()),
    };

    let err = handler
        .handle(
            &context_for_user(9001, ApiMethodId::ApiMessagesSettyping as i32),
            &req.encode_to_vec(),
        )
        .expect_err("missing peer must be rejected");

    match err {
        ProtocolError::RpcError { code, message } => {
            assert_eq!(code, 400);
            assert!(message.contains("peer"));
        }
        other => panic!("unexpected error: {:?}", other),
    }

    assert!(updates_state.updates_since(9001, 0).updates.is_empty());
}

#[test]
fn messages_set_typing_channel_records_channel_update() {
    let updates_state = make_updates_state();
    let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(updates_state.clone()));
    let handler = MessagesSetTypingHandler::new_with_manager(
        Arc::clone(&updates_manager),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id: 777,
                user_id: 9001,
                role: crate::repository::chat_channel_entities::ChannelParticipantRole::Creator,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: chrono::Utc::now(),
                banned_until: None,
            },
            ChannelParticipantEntity {
                channel_id: 777,
                user_id: 9002,
                role: crate::repository::chat_channel_entities::ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: chrono::Utc::now(),
                banned_until: None,
            },
        ])),
    );
    let req = MessagesSetTypingRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
                channel_id: 777,
                access_hash: 0,
                app_id: None,
            })),
        }),
        top_msg_id: Some(1001),
        action: Some(make_typing_action()),
    };

    let response = handler
        .handle(
            &context_for_user(9001, ApiMethodId::ApiMessagesSettyping as i32),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesSetTypingResponse::decode(response.as_slice()).unwrap();
    assert!(decoded.result);

    let queued = updates_state.channel_updates_since(777, 0);
    assert!(
        queued.updates.is_empty(),
        "channel typing should be realtime-only and not persisted in channel difference queue"
    );

    let bus = updates_manager
        .basu_event_bus()
        .expect("default manager should have basu event bus");
    let events = bus.poll_batch(8).expect("poll basu batch");
    assert_eq!(events.len(), 1);
    match &events[0] {
        crate::updates::types::UpdatesEvent::PushNotification(notification) => {
            assert_eq!(notification.user_id, 9002);
            assert!(notification.device_ids.is_empty());
            assert_eq!(
                notification.push_type,
                crate::updates::types::PushType::RealtimeAccount {
                    exclude_device_id: Some(1)
                }
            );
            let update_message = notification
                .update_message
                .as_ref()
                .expect("realtime push should carry update payload");
            match update_message.update.kind.as_ref() {
                Some(uk_update::Kind::UpdateChannelUserTyping(UpdateChannelUserTypingCtor {
                    channel_id,
                    top_msg_id,
                    ..
                })) => {
                    assert_eq!(*channel_id, 777);
                    assert_eq!(*top_msg_id, Some(1001));
                }
                other => panic!("unexpected update kind in realtime payload: {:?}", other),
            }
        }
        other => panic!("unexpected updates event: {:?}", other),
    }
}

#[test]
fn messages_read_history_records_update() {
    let state = make_updates_state();
    let handler = MessagesReadHistoryHandler::new_with_manager(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubMessageRepo::default()),
        Arc::new(UpdatesManager::in_memory_legacy(state.clone())),
    );

    let req = MessagesReadHistoryRequest {
        peer: Some(make_input_peer_user(1234)),
        max_id: 88,
        ..Default::default()
    };

    let response = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesReadhistory as i32),
            &req.encode_to_vec(),
        )
        .unwrap();

    let decoded = MessagesReadHistoryResponse::decode(response.as_slice()).unwrap();
    let affected = decoded.result.expect("missing affected messages");
    match affected.kind {
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(inner)) => {
            assert_eq!(inner.pts, 1);
            assert_eq!(inner.pts_count, 1);
        }
        other => panic!("unexpected affected messages kind: {:?}", other),
    }

    let updates = state.updates_since(42, 0);
    assert_eq!(updates.updates.len(), 1);
    match updates.updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateReadHistoryInbox(UpdateReadHistoryInboxCtor {
            max_id,
            pts,
            ..
        })) => {
            assert_eq!(*max_id, 88);
            assert_eq!(*pts, 1);
        }
        other => panic!("unexpected update kind: {:?}", other),
    }
}

#[test]
fn messages_read_history_recomputes_remaining_unread_from_messages() {
    let app_id = 1_i64;
    let caller_id = 42_i64;
    let peer_id = 1234_i64;
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: Some(caller_id),
            peer_type: "user".to_string(),
            peer_id,
            top_message: 90,
            read_inbox_max: 10,
            unread_count: 2,
            pts: 3,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let message_repo = Arc::new(StubMessageRepo::default());
    let now = Utc::now();
    message_repo.insert_app_protocol_message(
        app_id,
        "user",
        caller_id,
        "read by max id",
        peer_id,
        88,
        now,
    );
    message_repo.insert_app_protocol_message(
        app_id,
        "user",
        caller_id,
        "still unread",
        peer_id,
        90,
        now,
    );
    let state = make_updates_state();
    let handler = MessagesReadHistoryHandler::new_with_manager(
        Arc::clone(&dialog_repo),
        message_repo.clone(),
        Arc::new(UpdatesManager::in_memory_legacy(state.clone())),
    );

    let req = MessagesReadHistoryRequest {
        peer: Some(make_input_peer_user(peer_id)),
        max_id: 88,
        ..Default::default()
    };

    let response = handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiMessagesReadhistory as i32,
            ),
            &req.encode_to_vec(),
        )
        .expect("messages.readHistory should succeed");
    let decoded = MessagesReadHistoryResponse::decode(response.as_slice())
        .expect("messages.readHistory response should decode");
    assert!(matches!(
        decoded.result.as_ref().and_then(|value| value.kind.as_ref()),
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(value))
            if value.pts == 1 && value.pts_count == 1
    ));

    let updated = dialog_repo
        .get_dialog_for_owner(app_id, Some(caller_id), "user", peer_id)
        .expect("owner dialog lookup should succeed")
        .expect("dialog should exist");
    assert_eq!(updated.read_inbox_max, 88);
    assert_eq!(updated.unread_count, 1);
    assert_eq!(updated.pts, 1);

    let updates = state.updates_since(caller_id, 0);
    assert_eq!(updates.updates.len(), 2);
    assert!(matches!(
        updates.updates[0].kind.as_ref(),
        Some(uk_update::Kind::UpdateReadHistoryInbox(inner))
            if inner.max_id == 88 && inner.still_unread_count == 1
    ));
    match updates.updates[1].kind.as_ref() {
        Some(uk_update::Kind::UpdateDialogState(inner)) => {
            assert_eq!(inner.top_message, 90);
            assert_eq!(inner.read_inbox_max, 88);
            assert_eq!(inner.unread_count, 1);
            assert_eq!(inner.pts, 2);
            assert!(matches!(
                inner.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
                Some(peer::Kind::PeerUser(peer)) if peer.user_id == peer_id
            ));
        }
        other => panic!("unexpected dialog state update kind: {:?}", other),
    }
}

#[test]
fn messages_read_history_unread_recompute_p95_under_100ms_contract() {
    let mut samples = Vec::with_capacity(32);

    for sample_index in 0..32 {
        let app_id = 1_i64;
        let caller_id = 42_i64;
        let peer_id = 20_000 + sample_index as i64;
        let max_id = 150_i32;
        let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
            crate::repository::dialog_repository::DialogData {
                app_id,
                owner_user_id: Some(caller_id),
                peer_type: "user".to_string(),
                peer_id,
                top_message: 200,
                read_inbox_max: 0,
                unread_count: 200,
                pts: 0,
                folder_id: 0,
                pinned_order: None,
                notify_settings: None,
                notify_settings_from: None,
                updated_at: 0,
            },
        ]));
        let message_repo = Arc::new(StubMessageRepo::default());
        let now = Utc::now();
        for message_id in 1..=200_i64 {
            message_repo.insert_app_protocol_message(
                app_id,
                "user",
                caller_id,
                &format!("read-history-perf-{sample_index}-{message_id}"),
                peer_id,
                message_id,
                now + chrono::Duration::milliseconds(message_id),
            );
        }
        let handler = MessagesReadHistoryHandler::new_with_manager(
            Arc::clone(&dialog_repo),
            message_repo,
            Arc::new(UpdatesManager::in_memory_legacy(make_updates_state())),
        );
        let req = MessagesReadHistoryRequest {
            peer: Some(make_input_peer_user(peer_id)),
            max_id,
            ..Default::default()
        };

        let started = Instant::now();
        handler
            .handle(
                &context_for_user_with_app(
                    caller_id,
                    app_id,
                    ApiMethodId::ApiMessagesReadhistory as i32,
                ),
                &req.encode_to_vec(),
            )
            .expect("messages.readHistory should succeed");
        samples.push(started.elapsed().as_micros());

        let updated = dialog_repo
            .get_dialog_for_owner(app_id, Some(caller_id), "user", peer_id)
            .expect("owner dialog lookup should succeed")
            .expect("dialog should exist");
        assert_eq!(updated.read_inbox_max, i64::from(max_id));
        assert_eq!(updated.unread_count, 50);
    }

    let p95 = p95_duration_us(samples.as_mut_slice());
    assert!(
        p95 < 100_000,
        "messages.readHistory unread recompute p95 {}us exceeded target 100_000us; samples={:?}",
        p95,
        samples
    );
    eprintln!(
        "messages.readHistory unread recompute p95={}us over {} samples",
        p95,
        samples.len()
    );
}

#[test]
fn messages_read_history_uses_app_scoped_pts_after_existing_messages() {
    let app_id = 9_i64;
    let caller_id = 42_i64;
    let peer_id = 1234_i64;
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: Some(caller_id),
            peer_type: "user".to_string(),
            peer_id,
            top_message: 16,
            read_inbox_max: 0,
            unread_count: 2,
            pts: 16,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let state = make_updates_state();
    let manager = Arc::new(UpdatesManager::with_new_backend_forced(state.clone()));
    for _ in 0..16 {
        let _ = manager.next_user_state_for_app(app_id, caller_id);
    }
    let handler = MessagesReadHistoryHandler::new_with_manager(
        Arc::clone(&dialog_repo),
        Arc::new(StubMessageRepo::default()),
        manager,
    );
    let req = MessagesReadHistoryRequest {
        peer: Some(make_input_peer_user(peer_id)),
        max_id: 16,
        ..Default::default()
    };

    let response = handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiMessagesReadhistory as i32,
            ),
            &req.encode_to_vec(),
        )
        .expect("messages.readHistory should succeed");
    let decoded = MessagesReadHistoryResponse::decode(response.as_slice())
        .expect("messages.readHistory response should decode");
    assert!(matches!(
        decoded.result.as_ref().and_then(|value| value.kind.as_ref()),
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(value))
            if value.pts == 17 && value.pts_count == 1
    ));

    let updated = dialog_repo
        .get_dialog_for_owner(app_id, Some(caller_id), "user", peer_id)
        .expect("owner dialog lookup should succeed")
        .expect("dialog should exist");
    assert_eq!(updated.pts, 17);
}

#[test]
fn messages_read_history_rejects_non_chat_participant() {
    let app_id = 615_i64;
    let caller_id = 55_i64;
    let chat_id = 1005_i64;
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "chat".to_string(),
            peer_id: chat_id,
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
    let chat_participant_repo: Arc<dyn ChatParticipantRepository> =
        Arc::new(StubChatParticipantRepo::with_participants(vec![]));
    let handler = MessagesReadHistoryHandler::new_with_manager_and_chat_participants(
        Arc::clone(&dialog_repo),
        Arc::new(StubMessageRepo::default()),
        Arc::new(UpdatesManager::in_memory_legacy(state.clone())),
        chat_participant_repo,
    );
    let req = MessagesReadHistoryRequest {
        peer: Some(make_input_peer_chat(chat_id)),
        max_id: 77,
        ..Default::default()
    };

    let err = handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiMessagesReadhistory as i32,
            ),
            &req.encode_to_vec(),
        )
        .expect_err("non-participant must not mark chat history as read");
    match err {
        ProtocolError::RpcError { code, message } => {
            assert_eq!(code, 403);
            assert!(message.contains("caller is not chat participant"));
        }
        other => panic!("unexpected error: {:?}", other),
    }
    assert!(state.updates_since(caller_id, 0).updates.is_empty());
}

#[test]
fn messages_read_history_is_idempotent_for_repeated_max_id() {
    let app_id = 1_i64;
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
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
        Arc::new(UpdatesManager::in_memory_legacy(state.clone())),
    );
    let context = context_for_user_with_app(42, app_id, ApiMethodId::ApiMessagesReadhistory as i32);
    let req = MessagesReadHistoryRequest {
        peer: Some(make_input_peer_user(1234)),
        max_id: 88,
        ..Default::default()
    };

    let first_response = handler
        .handle(&context, &req.encode_to_vec())
        .expect("first messages.readHistory should succeed");
    let first_decoded = MessagesReadHistoryResponse::decode(first_response.as_slice())
        .expect("first response should decode");
    assert!(matches!(
        first_decoded.result.as_ref().and_then(|value| value.kind.as_ref()),
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(value))
            if value.pts == 1 && value.pts_count == 1
    ));

    let second_response = handler
        .handle(&context, &req.encode_to_vec())
        .expect("second messages.readHistory should be idempotent");
    let second_decoded = MessagesReadHistoryResponse::decode(second_response.as_slice())
        .expect("second response should decode");
    assert!(matches!(
        second_decoded.result.as_ref().and_then(|value| value.kind.as_ref()),
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(value))
            if value.pts == 1 && value.pts_count == 0
    ));

    let updated = dialog_repo
        .get_dialog(app_id, "user", 1234)
        .expect("dialog repo lookup should succeed")
        .expect("dialog should exist");
    assert_eq!(updated.read_inbox_max, 88);
    assert_eq!(updated.unread_count, 0);
    assert_eq!(updated.pts, 1);

    let updates = state.updates_since(42, 0);
    assert_eq!(updates.updates.len(), 2);
    assert!(matches!(
        updates.updates[0].kind.as_ref(),
        Some(uk_update::Kind::UpdateReadHistoryInbox(inner))
            if inner.max_id == 88 && inner.pts == 1 && inner.pts_count == 1
    ));
    match updates.updates[1].kind.as_ref() {
        Some(uk_update::Kind::UpdateDialogState(inner)) => {
            assert_eq!(inner.top_message, 90);
            assert_eq!(inner.read_inbox_max, 88);
            assert_eq!(inner.unread_count, 0);
            assert_eq!(inner.pts, 2);
            assert!(matches!(
                inner.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
                Some(peer::Kind::PeerUser(peer)) if peer.user_id == 1234
            ));
        }
        other => panic!("unexpected dialog state update kind: {:?}", other),
    }
}

#[test]
fn messages_received_messages_returns_notify() {
    let handler = MessagesReceivedMessagesHandler::new();
    let req = MessagesReceivedMessagesRequest { max_id: 55 };

    let response = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesReceivedmessages as i32),
            &req.encode_to_vec(),
        )
        .unwrap();

    let decoded = MessagesReceivedMessagesResponse::decode(response.as_slice()).unwrap();
    assert_eq!(decoded.result.len(), 1);
    match decoded.result[0].kind.as_ref() {
        Some(received_notify_message::Kind::ReceivedNotifyMessage(ReceivedNotifyMessageCtor {
            id,
            flags,
        })) => {
            assert_eq!(*id, 55);
            assert_eq!(*flags, 0);
        }
        other => panic!("unexpected notify message kind: {:?}", other),
    }
}

#[test]
fn messages_read_message_contents_records_update() {
    let state = make_updates_state();
    let handler = MessagesReadMessageContentsHandler::new_with_manager(Arc::new(
        UpdatesManager::in_memory_legacy(state.clone()),
    ));

    let req = MessagesReadMessageContentsRequest { id: vec![7, 8] };

    let response = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesReadmessagecontents as i32),
            &req.encode_to_vec(),
        )
        .unwrap();

    let decoded = MessagesReadMessageContentsResponse::decode(response.as_slice()).unwrap();
    let affected = decoded.result.expect("missing affected messages");
    match affected.kind {
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(inner)) => {
            assert_eq!(inner.pts, 1);
            assert_eq!(inner.pts_count, 2);
        }
        other => panic!("unexpected affected messages kind: {:?}", other),
    }

    let updates = state.updates_since(42, 0);
    assert_eq!(updates.updates.len(), 1);
    match updates.updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateReadMessagesContents(UpdateReadMessagesContentsCtor {
            messages,
            pts,
            pts_count,
            ..
        })) => {
            assert_eq!(*messages, vec![7, 8]);
            assert_eq!(*pts, 1);
            assert_eq!(*pts_count, 2);
        }
        other => panic!("unexpected update kind: {:?}", other),
    }
}

#[test]
fn messages_read_message_contents_advances_only_the_connected_application() {
    // given
    let user_id = 42;
    let default_app = crate::config::get_default_app_id();
    let app_id = default_app + 8;
    let state = make_updates_state();
    state.next_state_for_app_user(default_app, user_id);
    for _ in 0..4 {
        state.next_state_for_app_user(app_id, user_id);
    }
    let handler = MessagesReadMessageContentsHandler::new_with_manager(Arc::new(
        UpdatesManager::in_memory_legacy(state.clone()),
    ));
    let context = context_for_user_with_app(
        user_id,
        app_id,
        ApiMethodId::ApiMessagesReadmessagecontents as i32,
    );
    let request = MessagesReadMessageContentsRequest { id: vec![77] };

    // when
    let response = handler.handle(&context, &request.encode_to_vec()).unwrap();

    // then
    let response = MessagesReadMessageContentsResponse::decode(response.as_slice()).unwrap();
    assert!(matches!(response.result.and_then(|result| result.kind),
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(receipt))
            if receipt.pts == 5 && receipt.pts_count == 1));
    let diff = state.updates_since_for_app_user(app_id, user_id, 4);
    assert!(
        matches!(diff.updates.as_slice(), [update] if matches!(update.kind.as_ref(),
        Some(uk_update::Kind::UpdateReadMessagesContents(receipt))
            if receipt.messages == [77] && receipt.pts == 5))
    );
    assert_eq!(
        state
            .get_state_for_app_user(default_app, user_id)
            .unwrap()
            .pts,
        1
    );
    assert!(state
        .updates_since_for_app_user(default_app, user_id, 0)
        .updates
        .is_empty());
}

#[test]
fn channels_read_message_contents_records_channel_update() {
    let state = make_updates_state();
    let handler = ChannelsReadMessageContentsHandler::new_with_manager(Arc::new(
        UpdatesManager::in_memory_legacy(state.clone()),
    ));

    let req = ChannelsReadMessageContentsRequest {
        channel: Some(make_input_channel(999)),
        id: vec![77, 78],
    };

    let response = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiChannelsReadmessagecontents as i32),
            &req.encode_to_vec(),
        )
        .unwrap();

    let decoded = ChannelsReadMessageContentsResponse::decode(response.as_slice()).unwrap();
    assert!(decoded.result);

    let updates = state.channel_updates_since_for_app(1, 999, 0);
    assert_eq!(updates.updates.len(), 1);

    match updates.updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateChannelReadMessagesContents(
            UpdateChannelReadMessagesContentsCtor {
                channel_id,
                top_msg_id,
                messages,
                ..
            },
        )) => {
            assert_eq!(*channel_id, 999);
            assert_eq!(*top_msg_id, Some(78));
            assert_eq!(*messages, vec![77, 78]);
        }
        other => panic!("unexpected update kind: {:?}", other),
    }
}

#[test]
fn channels_read_history_records_channel_updates() {
    let caller_id = 42_i64;
    let channel_id = 999_i64;
    let now = Utc::now();
    let state = make_updates_state();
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
    let handler = ChannelsReadHistoryHandler::new_with_manager_and_participants(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubMessageRepo::default()),
        Arc::new(UpdatesManager::in_memory_legacy(state.clone())),
        participant_repo,
    );

    let req = ChannelsReadHistoryRequest {
        channel: Some(make_input_channel(channel_id)),
        max_id: 77,
    };

    let response = handler
        .handle(
            &context_for_user(caller_id, ApiMethodId::ApiChannelsReadhistory as i32),
            &req.encode_to_vec(),
        )
        .unwrap();

    let decoded = ChannelsReadHistoryResponse::decode(response.as_slice()).unwrap();
    assert!(decoded.result);

    let updates = state.channel_updates_since_for_app(1, channel_id, 0);
    assert_eq!(updates.updates.len(), 2);

    let mut saw_inbox = false;
    let mut saw_contents = false;

    for update in updates.updates {
        match update.kind {
            Some(uk_update::Kind::UpdateReadChannelInbox(UpdateReadChannelInboxCtor {
                max_id,
                pts,
                ..
            })) => {
                assert_eq!(max_id, 77);
                assert_eq!(pts, 1);
                saw_inbox = true;
            }
            Some(uk_update::Kind::UpdateChannelReadMessagesContents(
                UpdateChannelReadMessagesContentsCtor {
                    channel_id,
                    top_msg_id,
                    messages,
                    ..
                },
            )) => {
                assert_eq!(channel_id, 999);
                assert_eq!(top_msg_id, Some(77));
                assert_eq!(messages, vec![77]);
                saw_contents = true;
            }
            other => panic!("unexpected update kind: {:?}", other),
        }
    }

    assert!(saw_inbox);
    assert!(saw_contents);
}

#[test]
fn channels_read_history_allocates_both_positions_in_the_connected_app() {
    // given
    let default_app = crate::config::get_default_app_id();
    let app_id = default_app + 8;
    let channel_id = 999;
    let state = make_updates_state();
    state.next_channel_state_for_app(default_app, channel_id);
    for _ in 0..4 {
        state.next_channel_state_for_app(app_id, channel_id);
    }
    let handler = ChannelsReadHistoryHandler::new_with_manager(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubMessageRepo::default()),
        Arc::new(UpdatesManager::in_memory_legacy(state.clone())),
    );
    let context = context_for_user_with_app(42, app_id, ApiMethodId::ApiChannelsReadhistory as i32);
    let request = ChannelsReadHistoryRequest {
        channel: Some(make_input_channel(channel_id)),
        max_id: 77,
    };

    // when
    handler.handle(&context, &request.encode_to_vec()).unwrap();

    // then
    assert_eq!(
        state
            .get_channel_state_for_app(default_app, channel_id)
            .unwrap()
            .pts,
        1
    );
    assert_eq!(
        state
            .get_channel_state_for_app(app_id, channel_id)
            .unwrap()
            .pts,
        6
    );
    let updates = state.channel_updates_since_for_app(app_id, channel_id, 4);
    assert!(matches!(
        updates.updates.as_slice(),
        [inbox, contents] if matches!(inbox.kind.as_ref(),
            Some(uk_update::Kind::UpdateReadChannelInbox(update)) if update.pts == 5)
            && matches!(contents.kind.as_ref(),
                Some(uk_update::Kind::UpdateChannelReadMessagesContents(_)))
    ));
    assert!(state
        .channel_updates_since_for_app(default_app, channel_id, 0)
        .updates
        .is_empty());
}

#[test]
fn channels_read_history_catches_up_from_the_connected_app_storage_partition() {
    // given
    use im_protocol::protocol::updates_channel_difference::Kind;

    let default_app = crate::config::get_default_app_id();
    let app_id = default_app + 8;
    let channel_id = 999;
    let manager = Arc::new(UpdatesManager::with_new_backend_forced(make_updates_state()));
    manager.next_channel_state_for_app(default_app, channel_id);
    for _ in 0..4 {
        manager.next_channel_state_for_app(app_id, channel_id);
    }
    let handler = ChannelsReadHistoryHandler::new_with_manager(
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubMessageRepo::default()),
        manager.clone(),
    );
    let context = context_for_user_with_app(42, app_id, ApiMethodId::ApiChannelsReadhistory as i32);
    let request = ChannelsReadHistoryRequest {
        channel: Some(make_input_channel(channel_id)),
        max_id: 77,
    };

    // when
    handler.handle(&context, &request.encode_to_vec()).unwrap();

    // then
    let page = manager
        .compute_get_channel_difference_for_app(app_id, channel_id, 4, 10)
        .unwrap();
    let Some(Kind::UpdatesChannelDifference(page)) = page.kind else {
        panic!("expected the connected application's two entries");
    };
    assert_eq!(page.pts, 6);
    assert!(matches!(page.other_updates.as_slice(), [inbox, contents]
        if matches!(inbox.kind.as_ref(), Some(uk_update::Kind::UpdateReadChannelInbox(update))
            if update.pts == 5)
            && matches!(contents.kind.as_ref(),
                Some(uk_update::Kind::UpdateChannelReadMessagesContents(_)))));
    let default_page = manager
        .compute_get_channel_difference_for_app(default_app, channel_id, 1, 10)
        .unwrap();
    assert!(
        matches!(default_page.kind, Some(Kind::UpdatesChannelDifferenceEmpty(empty)) if empty.pts == 1)
    );
}

#[test]
fn channels_read_history_recomputes_remaining_unread_from_messages() {
    let app_id = 1_i64;
    let caller_id = 42_i64;
    let channel_id = 999_i64;
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "channel".to_string(),
            peer_id: channel_id,
            top_message: 100,
            read_inbox_max: 10,
            unread_count: 2,
            pts: 4,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        },
    ]));
    let message_repo = Arc::new(StubMessageRepo::default());
    let now = Utc::now();
    message_repo.insert_app_protocol_message(
        app_id,
        "channel",
        channel_id,
        "read by max id",
        7,
        77,
        now,
    );
    message_repo.insert_app_protocol_message(
        app_id,
        "channel",
        channel_id,
        "still unread",
        7,
        100,
        now,
    );
    let state = make_updates_state();
    let handler = ChannelsReadHistoryHandler::new_with_manager(
        Arc::clone(&dialog_repo),
        message_repo.clone(),
        Arc::new(UpdatesManager::in_memory_legacy(state.clone())),
    );

    let req = ChannelsReadHistoryRequest {
        channel: Some(make_input_channel(channel_id)),
        max_id: 77,
    };

    let response = handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiChannelsReadhistory as i32,
            ),
            &req.encode_to_vec(),
        )
        .expect("channels.readHistory should succeed");
    let decoded = ChannelsReadHistoryResponse::decode(response.as_slice())
        .expect("channels.readHistory response should decode");
    assert!(decoded.result);

    let updated = dialog_repo
        .get_dialog(app_id, "channel", channel_id)
        .expect("dialog repo lookup should succeed")
        .expect("dialog should exist");
    assert_eq!(updated.read_inbox_max, 77);
    assert_eq!(updated.unread_count, 1);
    assert_eq!(updated.pts, 1);

    let updates = state.channel_updates_since_for_app(app_id, channel_id, 0);
    assert_eq!(updates.updates.len(), 2);
    assert!(matches!(
        updates.updates[0].kind.as_ref(),
        Some(uk_update::Kind::UpdateReadChannelInbox(inner))
            if inner.max_id == 77 && inner.still_unread_count == 1
    ));
    let user_updates = state.updates_since(caller_id, 0);
    assert_eq!(user_updates.updates.len(), 1);
    match user_updates.updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateDialogState(inner)) => {
            assert_eq!(inner.top_message, 100);
            assert_eq!(inner.read_inbox_max, 77);
            assert_eq!(inner.unread_count, 1);
            assert_eq!(inner.pts, 1);
            assert!(matches!(
                inner.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
                Some(peer::Kind::PeerChannel(peer)) if peer.channel_id == channel_id
            ));
        }
        other => panic!("unexpected dialog state update kind: {:?}", other),
    }
}

#[test]
fn channels_read_history_is_idempotent_for_repeated_max_id() {
    let app_id = 1_i64;
    let channel_id = 999_i64;
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "channel".to_string(),
            peer_id: channel_id,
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
        Arc::new(UpdatesManager::in_memory_legacy(state.clone())),
    );
    let context = context_for_user_with_app(42, app_id, ApiMethodId::ApiChannelsReadhistory as i32);
    let req = ChannelsReadHistoryRequest {
        channel: Some(make_input_channel(channel_id)),
        max_id: 77,
    };

    handler
        .handle(&context, &req.encode_to_vec())
        .expect("first channels.readHistory should succeed");
    handler
        .handle(&context, &req.encode_to_vec())
        .expect("second channels.readHistory should be idempotent");

    let updated = dialog_repo
        .get_dialog(app_id, "channel", channel_id)
        .expect("dialog repo lookup should succeed")
        .expect("dialog should exist");
    assert_eq!(updated.read_inbox_max, 77);
    assert_eq!(updated.unread_count, 0);
    assert_eq!(updated.pts, 1);

    let updates = state.channel_updates_since_for_app(app_id, channel_id, 0);
    assert_eq!(updates.updates.len(), 2);
    assert!(matches!(
        updates.updates[0].kind.as_ref(),
        Some(uk_update::Kind::UpdateReadChannelInbox(inner))
            if inner.max_id == 77 && inner.pts == 1
    ));
    assert!(matches!(
        updates.updates[1].kind.as_ref(),
        Some(uk_update::Kind::UpdateChannelReadMessagesContents(inner))
            if inner.channel_id == channel_id
                && inner.top_msg_id == Some(77)
                && inner.messages == vec![77]
    ));
}

#[test]
fn channels_read_history_rejects_non_participant() {
    let app_id = 614_i64;
    let caller_id = 54_i64;
    let channel_id = 1004_i64;
    let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id,
            owner_user_id: None,
            peer_type: "channel".to_string(),
            peer_id: channel_id,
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
    let participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![]));
    let handler = ChannelsReadHistoryHandler::new_with_manager_and_participants(
        Arc::clone(&dialog_repo),
        Arc::new(StubMessageRepo::default()),
        Arc::new(UpdatesManager::in_memory_legacy(state.clone())),
        participant_repo,
    );
    let req = ChannelsReadHistoryRequest {
        channel: Some(make_input_channel(channel_id)),
        max_id: 77,
    };

    let err = handler
        .handle(
            &context_for_user_with_app(
                caller_id,
                app_id,
                ApiMethodId::ApiChannelsReadhistory as i32,
            ),
            &req.encode_to_vec(),
        )
        .expect_err("non-participant must not mark channel history as read");
    match err {
        ProtocolError::RpcError { code, message } => {
            assert_eq!(code, 403);
            assert!(message.contains("caller is not channel participant"));
        }
        other => panic!("unexpected error: {:?}", other),
    }
    assert!(state
        .channel_updates_since_for_app(app_id, channel_id, 0)
        .updates
        .is_empty());
}
