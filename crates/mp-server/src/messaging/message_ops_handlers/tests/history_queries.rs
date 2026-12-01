//! `message_ops_handlers` tests: history queries.

use super::*;
use im_protocol::protocol::{MessagesGetMessagesRequest, MessagesGetMessagesResponse};

#[test]
fn messages_get_history_returns_chat_for_member() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 701,
        title: "history-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 5,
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

    let handler = MessagesGetHistoryHandler::new(
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetHistoryRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: Some(1),
            })),
        }),
        offset_id: 0,
        offset_date: 0,
        add_offset: 0,
        limit: 20,
        max_id: 0,
        min_id: 0,
        hash: 0,
        ..Default::default()
    };

    let response = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGethistory as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetHistoryResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing history result");
    let messages_messages::Kind::MessagesMessages(inner) =
        result.kind.expect("missing history kind")
    else {
        panic!("unexpected history kind");
    };
    assert_eq!(inner.messages.len(), 0);
    assert_eq!(inner.chats.len(), 1);
}

#[test]
fn messages_get_history_returns_repository_messages() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 702,
        title: "history-chat-with-messages".to_string(),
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
        702,
        vec![ChatParticipantEntity {
            chat_id: 702,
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
        702,
        "history-repo-message",
        99,
        321,
        now + chrono::Duration::seconds(1),
    );

    let handler = MessagesGetHistoryHandler::new(
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        message_repo,
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetHistoryRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 702,
                app_id: Some(1),
            })),
        }),
        offset_id: 0,
        offset_date: 0,
        add_offset: 0,
        limit: 20,
        max_id: 0,
        min_id: 0,
        hash: 0,
        ..Default::default()
    };
    let response = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGethistory as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetHistoryResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing history result");
    let messages_messages::Kind::MessagesMessages(inner) =
        result.kind.expect("missing history kind")
    else {
        panic!("unexpected history kind");
    };
    assert_eq!(inner.chats.len(), 1);
    assert_eq!(inner.messages.len(), 1);
    assert!(matches!(
        inner.messages[0].kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(message))
            if message.id == 321 && message.payload == "history-repo-message"
    ));
}

#[test]
fn messages_get_history_rejects_private_peer_without_app_scoped_sender_query() {
    let handler = MessagesGetHistoryHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let request = MessagesGetHistoryRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id: 2,
                access_hash: 0,
                app_id: Some(1),
            })),
        }),
        offset_id: 0,
        offset_date: 0,
        add_offset: 0,
        limit: 20,
        max_id: 0,
        min_id: 0,
        hash: 0,
        ..Default::default()
    };

    let error = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGethistory as i32,
                Uuid::new_v4(),
            ),
            &request.encode_to_vec(),
        )
        .expect_err("private history must not query unscoped sender messages");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 501, message }
            if message == "messages.getHistory private dialog source is not implemented"
    ));
}

#[test]
fn messages_get_history_requires_explicit_app_scope_before_decoding() {
    let handler = MessagesGetHistoryHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );

    let error = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesGethistory as i32),
            &[],
        )
        .expect_err("history must not fall back to a default app");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 400, message } if message == "APP_ID_REQUIRED"
    ));
}

#[test]
fn messages_get_history_rejects_unmapped_tenant_app_before_decoding() {
    let handler = MessagesGetHistoryHandler::new(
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
                ApiMethodId::ApiMessagesGethistory as i32,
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
fn messages_get_history_rejects_cross_app_peer_scope() {
    let handler = MessagesGetHistoryHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let request = MessagesGetHistoryRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id: 99,
                access_hash: 0,
                app_id: Some(2),
            })),
        }),
        offset_id: 0,
        offset_date: 0,
        add_offset: 0,
        limit: 20,
        max_id: 0,
        min_id: 0,
        hash: 0,
        ..Default::default()
    };

    let error = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGethistory as i32,
                Uuid::nil(),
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
fn messages_get_replies_method_id() {
    let handler = MessagesGetRepliesHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetreplies as i32
    );
}

#[test]
fn messages_get_replies_returns_chat_for_member() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 701,
        title: "replies-chat".to_string(),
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

    let handler = MessagesGetRepliesHandler::new(
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetRepliesRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: Some(1),
            })),
        }),
        msg_id: 300,
        offset_id: 0,
        offset_date: 0,
        add_offset: 0,
        limit: 20,
        max_id: 0,
        min_id: 0,
        hash: 0,
    };

    let response = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetreplies as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetRepliesResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing replies result");
    let messages_messages::Kind::MessagesMessages(inner) =
        result.kind.expect("missing replies kind")
    else {
        panic!("unexpected replies kind");
    };
    assert_eq!(inner.messages.len(), 0);
    assert_eq!(inner.chats.len(), 1);
}

#[test]
fn messages_get_replies_returns_repository_messages() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 701,
        title: "replies-repo-chat".to_string(),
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
    message_repo.insert_protocol_message_with(
        "chat",
        701,
        "reply-message",
        99,
        402,
        "text",
        Some(serde_json::json!({ "reply_to_msg_id": 300 })),
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_protocol_message_with(
        "chat",
        701,
        "non-reply-message",
        99,
        403,
        "text",
        Some(serde_json::json!({ "reply_to_msg_id": 301 })),
        now + chrono::Duration::seconds(2),
    );

    let handler = MessagesGetRepliesHandler::new(
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        message_repo,
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetRepliesRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: Some(1),
            })),
        }),
        msg_id: 300,
        offset_id: 0,
        offset_date: 0,
        add_offset: 0,
        limit: 20,
        max_id: 0,
        min_id: 0,
        hash: 0,
    };

    let response = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetreplies as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetRepliesResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing replies result");
    let messages_messages::Kind::MessagesMessages(inner) =
        result.kind.expect("missing replies kind")
    else {
        panic!("unexpected replies kind");
    };
    assert_eq!(inner.messages.len(), 1);
    assert!(matches!(
        inner.messages[0].kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(message))
            if message.id == 402 && message.payload == "reply-message"
    ));
}

#[test]
fn messages_get_replies_rejects_non_positive_msg_id() {
    let handler = MessagesGetRepliesHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetRepliesRequest {
        peer: Some(make_input_peer_user(42)),
        msg_id: 0,
        offset_id: 0,
        offset_date: 0,
        add_offset: 0,
        limit: 20,
        max_id: 0,
        min_id: 0,
        hash: 0,
    };

    let err = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetreplies as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .expect_err("non-positive msg_id should fail");
    match err {
        ProtocolError::RpcError { code, message } => {
            assert_eq!(code, 400);
            assert_eq!(message, "msg_id must be positive");
        }
        other => panic!("unexpected error: {:?}", other),
    }
}

/// Private replies must come from the selected conversation in both directions.
#[test]
fn should_read_private_replies_from_both_directions_and_exclude_other_conversations() {
    let (app_id, caller, peer, outsider) = (615, 42, 77, 88);
    let repository = make_message_repo();
    for (app, sender, target, id, parent) in [
        (app_id, caller, peer, 401, 300),
        (app_id, peer, caller, 402, 300),
        (app_id, outsider, peer, 403, 300),
        (app_id, outsider, caller, 404, 300),
        (app_id + 1, peer, caller, 405, 300),
        (app_id, peer, caller, 406, 301),
    ] {
        repository.insert_app_protocol_message_with(
            app,
            "user",
            target,
            "fixture reply",
            sender,
            id,
            "text",
            Some(serde_json::json!({"reply_to_msg_id": parent})),
            Utc::now(),
        );
    }
    let handler = MessagesGetRepliesHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        repository,
        mapped_tenant_app_mappings(),
    );
    let context =
        context_for_user_with_app_and_tenant(caller, app_id, handler.method_id(), Uuid::new_v4());
    let mut request = MessagesGetRepliesRequest {
        peer: Some(make_input_peer_user(peer)),
        msg_id: 300,
        limit: 10,
        ..Default::default()
    };
    let read = |request: &MessagesGetRepliesRequest| {
        let response = handler.handle(&context, &request.encode_to_vec()).unwrap();
        let reply = MessagesGetRepliesResponse::decode(response.as_slice()).unwrap();
        let Some(messages_messages::Kind::MessagesMessages(page)) =
            reply.result.and_then(|messages| messages.kind)
        else {
            panic!("expected compatibility replies page");
        };
        page.messages
            .iter()
            .map(|message| match message.kind.as_ref() {
                Some(uk_message::Kind::MessageZymix(row)) => row.id,
                _ => panic!("expected protocol message"),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(read(&request), [402, 401]);
    request.offset_id = 402;
    assert_eq!(read(&request), [401]);
    request.add_offset = 1;
    assert!(read(&request).is_empty());
}

#[test]
fn messages_get_replies_requires_explicit_app_scope_before_decoding() {
    let handler = MessagesGetRepliesHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );

    let error = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesGetreplies as i32),
            &[],
        )
        .expect_err("replies must not fall back to a default app");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 400, message } if message == "APP_ID_REQUIRED"
    ));
}

/// A private discussion includes only the selected conversation's parent and replies.
#[test]
fn should_read_private_discussion_parent_and_bidirectional_replies() {
    let (app_id, caller, peer, outsider) = (617, 42, 77, 88);
    let repository = make_message_repo();
    for (app, sender, target, id, parent) in [
        (app_id, caller, peer, 300, None),
        (app_id, caller, peer, 401, Some(300)),
        (app_id, peer, caller, 402, Some(300)),
        (app_id, outsider, peer, 403, Some(300)),
        (app_id, outsider, caller, 404, Some(300)),
        (app_id + 1, caller, peer, 405, Some(300)),
        (app_id, peer, caller, 406, Some(301)),
    ] {
        repository.insert_app_protocol_message_with(
            app,
            "user",
            target,
            "discussion fixture",
            sender,
            id,
            "text",
            parent.map(|id| serde_json::json!({"reply_to_msg_id": id})),
            Utc::now(),
        );
    }
    let handler = MessagesGetDiscussionMessageHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        repository,
        mapped_tenant_app_mappings(),
    );
    let context =
        context_for_user_with_app_and_tenant(caller, app_id, handler.method_id(), Uuid::new_v4());
    let request = MessagesGetDiscussionMessageRequest {
        peer: Some(make_input_peer_user(peer)),
        msg_id: 300,
    };
    let response = handler.handle(&context, &request.encode_to_vec()).unwrap();
    let response = MessagesGetDiscussionMessageResponse::decode(response.as_slice()).unwrap();
    let Some(im_protocol::protocol::messages_discussion_message::Kind::MessagesDiscussionMessage(
        page,
    )) = response.result.and_then(|value| value.kind)
    else {
        panic!("expected compatibility discussion page");
    };
    let ids = page
        .messages
        .iter()
        .map(|message| match message.kind.as_ref() {
            Some(uk_message::Kind::MessageZymix(row)) => row.id,
            _ => panic!("expected protocol message"),
        })
        .collect::<Vec<_>>();
    assert_eq!(ids, [402, 401, 300]);
    assert_eq!(page.max_id, Some(402));
    assert_eq!(page.read_outbox_max_id, Some(401));
    assert_eq!(page.unread_count, 1);
}

#[test]
fn messages_get_replies_rejects_unmapped_tenant_app_before_decoding() {
    let handler = MessagesGetRepliesHandler::new(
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
                ApiMethodId::ApiMessagesGetreplies as i32,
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
fn messages_get_recent_locations_method_id() {
    let handler = MessagesGetRecentLocationsHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetrecentlocations as i32
    );
}

#[test]
fn messages_get_recent_locations_returns_chat_for_member() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 701,
        title: "recent-locations-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 15,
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
    let handler = MessagesGetRecentLocationsHandler::new(
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );

    let req = MessagesGetRecentLocationsRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: None,
            })),
        }),
        limit: 20,
        hash: 0,
    };
    let response = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetrecentlocations as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetRecentLocationsResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing recent locations result");
    let messages_messages::Kind::MessagesMessages(inner) =
        result.kind.expect("missing recent locations kind")
    else {
        panic!("unexpected recent locations kind");
    };
    assert_eq!(inner.messages.len(), 0);
    assert_eq!(inner.chats.len(), 1);
}

#[test]
fn messages_get_recent_locations_returns_repository_messages() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 701,
        title: "recent-locations-repo-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 15,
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
        "[location] room-1",
        99,
        610,
        "location",
        Some(serde_json::json!({ "latitude": 12.3, "longitude": 45.6 })),
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_protocol_message_with(
        "chat",
        701,
        "normal-text",
        99,
        611,
        "text",
        None,
        now + chrono::Duration::seconds(2),
    );

    let handler = MessagesGetRecentLocationsHandler::new(
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        message_repo,
        mapped_tenant_app_mappings(),
    );

    let req = MessagesGetRecentLocationsRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: None,
            })),
        }),
        limit: 20,
        hash: 0,
    };
    let response = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetrecentlocations as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetRecentLocationsResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing recent locations result");
    let messages_messages::Kind::MessagesMessages(inner) =
        result.kind.expect("missing recent locations kind")
    else {
        panic!("unexpected recent locations kind");
    };
    assert_eq!(inner.messages.len(), 1);
    assert!(matches!(
        inner.messages[0].kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(message))
            if message.id == 610 && message.payload == "[location] room-1"
    ));
}

/// Both private history filters select rows from the authorized participant pair.
#[test]
fn should_scope_private_mentions_and_locations_to_the_selected_dialog() {
    let (app_id, caller, peer, outsider) = (619, 42, 77, 88);
    let repository = make_message_repo();
    for (app, sender, target, id) in [
        (app_id, caller, peer, 701),
        (app_id, peer, caller, 702),
        (app_id, outsider, peer, 703),
        (app_id, outsider, caller, 704),
        (app_id + 1, peer, caller, 705),
        (app_id, peer, caller, 706),
    ] {
        repository.insert_app_protocol_message_with(
            app, "user", target, "location fixture", sender, id, "text",
            Some(serde_json::json!({"mentions": ["42"], "location": {}, "content_read_by_user_42": id == 706})), Utc::now(),
        );
    }
    let mentions = MessagesGetUnreadMentionsHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        repository.clone(),
        mapped_tenant_app_mappings(),
    );
    let locations = MessagesGetRecentLocationsHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        repository,
        mapped_tenant_app_mappings(),
    );
    let tenant_id = Uuid::new_v4();
    let call = |handler: &dyn RpcHandler, bytes: Vec<u8>| {
        let context =
            context_for_user_with_app_and_tenant(caller, app_id, handler.method_id(), tenant_id);
        handler.handle(&context, &bytes).unwrap()
    };
    let mut request = MessagesGetUnreadMentionsRequest {
        peer: Some(make_input_peer_user(peer)),
        limit: 10,
        ..Default::default()
    };
    let ids = |result: Option<MessagesMessages>| {
        let Some(messages_messages::Kind::MessagesMessages(page)) =
            result.and_then(|message| message.kind)
        else {
            panic!("expected compatibility messages page");
        };
        page.messages
            .into_iter()
            .map(|message| match message.kind {
                Some(uk_message::Kind::MessageZymix(row)) => row.id,
                _ => panic!("expected protocol message"),
            })
            .collect::<Vec<_>>()
    };
    let read_mentions = |request: &MessagesGetUnreadMentionsRequest| {
        let bytes = call(&mentions, request.encode_to_vec());
        ids(MessagesGetUnreadMentionsResponse::decode(bytes.as_slice())
            .unwrap()
            .result)
    };
    let bytes = call(
        &locations,
        MessagesGetRecentLocationsRequest {
            peer: Some(make_input_peer_user(peer)),
            limit: 10,
            hash: 0,
        }
        .encode_to_vec(),
    );
    let location_ids = ids(MessagesGetRecentLocationsResponse::decode(bytes.as_slice())
        .unwrap()
        .result);
    assert_eq!(
        (read_mentions(&request), location_ids),
        (vec![702], vec![706, 702, 701])
    );
    request.top_msg_id = Some(701);
    assert!(read_mentions(&request).is_empty());
}

#[test]
fn messages_get_recent_locations_requires_explicit_app_scope_before_decoding() {
    let handler = MessagesGetRecentLocationsHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );

    let error = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesGetrecentlocations as i32),
            &[],
        )
        .expect_err("recent locations must not fall back to a default app");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 400, message } if message == "APP_ID_REQUIRED"
    ));
}

#[test]
fn messages_get_recent_locations_rejects_unmapped_tenant_app_before_decoding() {
    let handler = MessagesGetRecentLocationsHandler::new(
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
                ApiMethodId::ApiMessagesGetrecentlocations as i32,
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
fn messages_get_full_chat_method_id() {
    let handler = MessagesGetFullChatHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        mapped_tenant_app_mappings(),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetfullchat as i32
    );
}

#[test]
fn messages_get_full_chat_returns_chat_for_member() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 701,
        title: "full-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: Some("about-full-chat".to_string()),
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

    let handler = MessagesGetFullChatHandler::new(
        chat_repo,
        chat_participant_repo,
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetFullChatRequest { chat_id: 701 };
    let response = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                crate::config::get_default_app_id(),
                handler.method_id(),
                Uuid::now_v7(),
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetFullChatResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing full-chat result");
    let messages_chat_full::Kind::MessagesChatFull(inner) =
        result.kind.expect("missing full-chat kind");
    assert_eq!(inner.chats.len(), 1);
    assert_eq!(inner.users.len(), 1);
    match inner.users[0].kind.as_ref() {
        Some(user::Kind::UserEmpty(value)) => assert_eq!(value.id, 42),
        other => panic!("unexpected user kind: {:?}", other),
    }
    let full_chat = inner.full_chat.expect("full_chat should exist");
    match full_chat.kind {
        Some(chat_full::Kind::ChatFull(chat_full_inner)) => {
            assert_eq!(chat_full_inner.id, 701);
            assert_eq!(chat_full_inner.about, "about-full-chat");
            let participants = chat_full_inner
                .participants
                .expect("participants should exist");
            match participants.kind {
                Some(chat_participants::Kind::ChatParticipants(value)) => {
                    assert_eq!(value.chat_id, 701);
                    assert_eq!(value.participants.len(), 1);
                    assert_eq!(value.version, 8);
                    match value.participants[0].kind.as_ref() {
                        Some(chat_participant::Kind::ChatParticipant(member)) => {
                            assert_eq!(member.user_id, 42);
                        }
                        other => panic!("unexpected participant kind: {:?}", other),
                    }
                }
                other => panic!("unexpected chat participants kind: {:?}", other),
            }
        }
        other => panic!("unexpected chat_full kind: {:?}", other),
    }
}

/// One app's chat membership authorizes neither chat details nor member IDs in another app.
#[test]
fn should_scope_full_chat_details_and_member_pages_to_the_authenticated_app() {
    let (caller, chat_id) = (42, 711);
    let app_id = crate::config::get_default_app_id();
    let other_app = app_id + 1;
    let now = Utc::now();
    let chat = ChatEntity {
        id: chat_id,
        title: "current chat".into(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: Some("current app".into()),
        creator_id: caller,
        participant_count: 202,
        max_participants: 300,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 8,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let other_chat = ChatEntity {
        about: Some("other app".into()),
        ..chat.clone()
    };
    let chats = StubChatRepo::with_app_user_chats(vec![
        (app_id, caller, vec![chat]),
        (other_app, caller, vec![other_chat]),
    ]);
    let participants = (caller..caller + 202)
        .map(|user_id| ChatParticipantEntity {
            chat_id,
            user_id,
            role: ParticipantRole::Member,
            admin_rights: 0,
            banned_rights: 0,
            inviter_id: None,
            joined_at: now,
        })
        .collect();
    let handler = MessagesGetFullChatHandler::new(
        Arc::new(chats),
        Arc::new(StubChatParticipantRepo::with_participants(vec![(
            chat_id,
            participants,
        )])),
        mapped_tenant_app_mappings(),
    );
    let tenant_id = Uuid::now_v7();
    let request = MessagesGetFullChatRequest { chat_id }.encode_to_vec();
    let read = |app_id| {
        handler.handle(
            &context_for_user_with_app_and_tenant(caller, app_id, handler.method_id(), tenant_id),
            &request,
        )
    };
    assert!(matches!(
        read(other_app),
        Err(ProtocolError::RpcError { code: 403, .. })
    ));

    let bytes = read(app_id).unwrap();
    let response = MessagesGetFullChatResponse::decode(bytes.as_slice()).unwrap();
    let messages_chat_full::Kind::MessagesChatFull(page) = response.result.unwrap().kind.unwrap();
    let Some(chat_full::Kind::ChatFull(full)) = page.full_chat.and_then(|value| value.kind) else {
        panic!("expected full chat metadata");
    };
    assert_eq!(full.about, "current app");
    assert_eq!(page.users.len(), 202);
    assert!(
        matches!(page.users.last().and_then(|user| user.kind.as_ref()), Some(user::Kind::UserEmpty(member)) if member.id == caller + 201)
    );
}

#[test]
fn messages_get_messages_method_id() {
    let handler = MessagesGetMessagesHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetmessages as i32
    );
}

#[test]
fn messages_get_messages_returns_empty_payload() {
    let handler = MessagesGetMessagesHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
    );
    let req = MessagesGetMessagesRequest { id: vec![] };

    let response = handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesGetmessages as i32),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetMessagesResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing messages result");
    let messages_messages::Kind::MessagesMessages(inner) =
        result.kind.expect("missing messages kind")
    else {
        panic!("unexpected messages kind");
    };
    assert_eq!(inner.messages.len(), 0);
    assert_eq!(inner.chats.len(), 0);
}

#[test]
fn messages_get_messages_returns_requested_repository_messages() {
    let now = Utc::now();
    let message_repo = make_message_repo();
    message_repo.insert_app_protocol_message(
        1,
        "user",
        42,
        "direct-message",
        88,
        9001,
        now + chrono::Duration::seconds(2),
    );
    let handler = MessagesGetMessagesHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        message_repo,
    );
    let req = MessagesGetMessagesRequest {
        id: vec![im_protocol::protocol::InputMessage {
            kind: Some(im_protocol::protocol::input_message::Kind::InputMessageId(
                im_protocol::protocol::InputMessageIdCtor { id: 9001 },
            )),
        }],
    };

    let response = handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesGetmessages as i32),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetMessagesResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing messages result");
    let messages_messages::Kind::MessagesMessages(inner) =
        result.kind.expect("missing messages kind")
    else {
        panic!("unexpected messages kind");
    };
    assert_eq!(inner.messages.len(), 1);
    assert!(matches!(
        inner.messages[0].kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(message))
            if message.id == 9001 && message.payload == "direct-message"
    ));
}

#[test]
fn messages_get_messages_finds_older_scoped_ids_without_returning_unrelated_rows() {
    // given
    let now = Utc::now();
    let app_id = 9;
    let caller = 42;
    let messages = make_message_repo();
    messages.insert_app_protocol_message(app_id, "user", 77, "older outbound", caller, 9001, now);
    messages.insert_app_protocol_message(app_id, "user", 77, "unrelated", 88, 9002, now);
    messages.insert_app_protocol_message(10, "user", caller, "other application", 88, 9003, now);
    for index in 0..500 {
        messages.insert_app_protocol_message(
            10,
            "user",
            77,
            "later outbound",
            caller,
            index + 10_000,
            now + chrono::Duration::seconds(index + 1),
        );
    }
    let handler = MessagesGetMessagesHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        messages,
    );
    let request = MessagesGetMessagesRequest {
        id: [9002, 9001, 9003, 9001]
            .into_iter()
            .map(|id| im_protocol::protocol::InputMessage {
                kind: Some(im_protocol::protocol::input_message::Kind::InputMessageId(
                    im_protocol::protocol::InputMessageIdCtor { id },
                )),
            })
            .collect(),
    };
    let context =
        context_for_user_with_app(caller, app_id, ApiMethodId::ApiMessagesGetmessages as i32);

    // when
    let bytes = handler.handle(&context, &request.encode_to_vec()).unwrap();

    // then
    let response = MessagesGetMessagesResponse::decode(bytes.as_slice()).unwrap();
    let Some(messages_messages::Kind::MessagesMessages(page)) =
        response.result.and_then(|result| result.kind)
    else {
        panic!("expected the compatibility messages page");
    };
    assert!(
        matches!(page.messages.as_slice(), [message] if matches!(message.kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(row)) if row.id == 9001 && row.payload == "older outbound"))
    );
}

#[test]
fn should_check_current_membership_for_recent_and_indexed_outgoing_group_messages() {
    let now = Utc::now();
    let messages = make_message_repo();
    for (kind, target, id, time) in [
        ("chat", 700, 9001, now + chrono::Duration::seconds(600)),
        ("channel", 701, 9002, now),
        ("user", 77, 9003, now + chrono::Duration::seconds(600)),
    ] {
        messages.insert_app_protocol_message(9, kind, target, kind, 42, id, time);
    }
    for index in 1..=500 {
        messages.insert_app_protocol_message(
            10,
            "user",
            77,
            "other app",
            42,
            10_000 + index,
            now + chrono::Duration::seconds(index),
        );
    }
    let handler = MessagesGetMessagesHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        messages,
    );
    let request = MessagesGetMessagesRequest {
        id: [9001, 9002, 9003]
            .into_iter()
            .map(|id| im_protocol::protocol::InputMessage {
                kind: Some(im_protocol::protocol::input_message::Kind::InputMessageId(
                    im_protocol::protocol::InputMessageIdCtor { id },
                )),
            })
            .collect(),
    };
    let context = context_for_user_with_app(42, 9, handler.method_id());
    let bytes = handler.handle(&context, &request.encode_to_vec()).unwrap();
    let response = MessagesGetMessagesResponse::decode(bytes.as_slice()).unwrap();
    let Some(messages_messages::Kind::MessagesMessages(page)) =
        response.result.and_then(|result| result.kind)
    else {
        panic!("expected a private message result");
    };
    let ids: Vec<_> = page
        .messages
        .iter()
        .filter_map(|message| match message.kind.as_ref() {
            Some(uk_message::Kind::MessageZymix(message)) => Some(message.id),
            _ => None,
        })
        .collect();
    assert_eq!(ids, [9003]);
}

#[test]
fn messages_get_messages_checks_app_membership_for_indexed_chat_and_channel_rows() {
    // given
    let now = Utc::now();
    let app_id = 9;
    let caller = 42;
    let chat = ChatEntity {
        id: 701,
        title: "visible chat".into(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 88,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 1,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let channel = ChannelEntity {
        id: 702,
        title: "visible channel".into(),
        channel_type: ChannelType::Broadcast,
        username: None,
        photo_id: None,
        about: None,
        creator_id: caller,
        participant_count: 1,
        pts: 1,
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
    let messages = make_message_repo();
    messages.insert_app_protocol_message(app_id, "chat", chat.id, "chat history", 88, 9001, now);
    messages.insert_app_protocol_message(
        app_id,
        "channel",
        channel.id,
        "channel history",
        88,
        9002,
        now,
    );
    messages.insert_app_protocol_message(app_id, "chat", 703, "not in chat", 88, 9003, now);
    messages.insert_app_protocol_message(app_id, "channel", 704, "not in channel", 88, 9004, now);
    for index in 0..300 {
        let created_at = now + chrono::Duration::seconds(index + 1);
        messages.insert_app_protocol_message(
            app_id,
            "chat",
            chat.id,
            "newer",
            88,
            index + 10_000,
            created_at,
        );
        messages.insert_app_protocol_message(
            app_id,
            "channel",
            channel.id,
            "newer",
            88,
            index + 20_000,
            created_at,
        );
    }
    let handler = MessagesGetMessagesHandler::new(
        Arc::new(StubChatRepo::with_unscoped_and_app_user_chats(
            caller,
            vec![],
            vec![(app_id, caller, vec![chat])],
        )),
        Arc::new(StubChannelRepo::with_unscoped_and_app_channels(
            vec![],
            vec![(app_id, vec![channel])],
        )),
        Arc::new(StubChannelParticipantRepo::default()),
        messages,
    );
    let request = MessagesGetMessagesRequest {
        id: [9004, 9002, 9003, 9001]
            .into_iter()
            .map(|id| im_protocol::protocol::InputMessage {
                kind: Some(im_protocol::protocol::input_message::Kind::InputMessageId(
                    im_protocol::protocol::InputMessageIdCtor { id },
                )),
            })
            .collect(),
    };
    let context =
        context_for_user_with_app(caller, app_id, ApiMethodId::ApiMessagesGetmessages as i32);

    // when
    let bytes = handler.handle(&context, &request.encode_to_vec()).unwrap();

    // then
    let response = MessagesGetMessagesResponse::decode(bytes.as_slice()).unwrap();
    let Some(messages_messages::Kind::MessagesMessages(page)) =
        response.result.and_then(|result| result.kind)
    else {
        panic!("expected the compatibility messages page");
    };
    let ids: Vec<_> = page
        .messages
        .iter()
        .map(|message| match message.kind.as_ref() {
            Some(uk_message::Kind::MessageZymix(row)) => row.id,
            _ => panic!("unexpected history message"),
        })
        .collect();
    assert_eq!(ids, [9002, 9001]);
}

#[test]
fn messages_get_messages_requires_an_explicit_application_scope() {
    let handler = MessagesGetMessagesHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
    );
    let req = MessagesGetMessagesRequest { id: vec![] };

    assert!(matches!(
        handler.handle(
            &context_for_user(42, ApiMethodId::ApiMessagesGetmessages as i32),
            &req.encode_to_vec(),
        ),
        Err(ProtocolError::RpcError { code: 400, .. })
    ));
}

#[test]
fn messages_get_messages_does_not_use_same_id_chat_from_another_application() {
    let now = Utc::now();
    let message_repo = make_message_repo();
    message_repo.insert_app_protocol_message(
        2,
        "chat",
        701,
        "other-application-chat",
        88,
        9002,
        now,
    );
    let other_app_chat = ChatEntity {
        id: 701,
        title: "other-app-chat".to_string(),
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
    let chat_repo: Arc<dyn ChatRepository> =
        Arc::new(StubChatRepo::with_unscoped_and_app_user_chats(
            42,
            vec![other_app_chat.clone()],
            vec![(2, 42, vec![other_app_chat])],
        ));
    let handler = MessagesGetMessagesHandler::new(
        chat_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        message_repo,
    );
    let req = MessagesGetMessagesRequest {
        id: vec![im_protocol::protocol::InputMessage {
            kind: Some(im_protocol::protocol::input_message::Kind::InputMessageId(
                im_protocol::protocol::InputMessageIdCtor { id: 9002 },
            )),
        }],
    };

    let response = handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesGetmessages as i32),
            &req.encode_to_vec(),
        )
        .expect("scoped lookup should succeed");
    let decoded = MessagesGetMessagesResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing messages result");
    let messages_messages::Kind::MessagesMessages(inner) =
        result.kind.expect("missing messages kind")
    else {
        panic!("unexpected messages result kind");
    };
    assert!(inner.messages.is_empty());
}

#[test]
fn messages_get_messages_does_not_use_same_id_channel_from_another_application() {
    let now = Utc::now();
    let channel_id = 702;
    let message_repo = make_message_repo();
    message_repo.insert_app_protocol_message(
        2,
        "channel",
        channel_id,
        "other-application-channel",
        88,
        9003,
        now,
    );
    let other_app_channel = ChannelEntity {
        id: channel_id,
        title: "other-app-channel".to_string(),
        channel_type: ChannelType::Broadcast,
        username: None,
        photo_id: None,
        about: None,
        creator_id: 99,
        participant_count: 1,
        pts: 1,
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
    let other_app_participant = ChannelParticipantEntity {
        channel_id,
        user_id: 42,
        role: ChannelParticipantRole::Subscriber,
        admin_rights: 0,
        banned_rights: 0,
        inviter_id: None,
        joined_at: now,
        banned_until: None,
    };
    let handler = MessagesGetMessagesHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChannelRepo::with_unscoped_and_app_channels(
            vec![other_app_channel.clone()],
            vec![(2, vec![other_app_channel])],
        )),
        Arc::new(
            StubChannelParticipantRepo::with_unscoped_and_app_participants(
                vec![other_app_participant.clone()],
                vec![(2, vec![other_app_participant])],
            ),
        ),
        message_repo,
    );
    let req = MessagesGetMessagesRequest {
        id: vec![im_protocol::protocol::InputMessage {
            kind: Some(im_protocol::protocol::input_message::Kind::InputMessageId(
                im_protocol::protocol::InputMessageIdCtor { id: 9003 },
            )),
        }],
    };

    let response = handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesGetmessages as i32),
            &req.encode_to_vec(),
        )
        .expect("scoped lookup should succeed");
    let decoded = MessagesGetMessagesResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing messages result");
    let messages_messages::Kind::MessagesMessages(inner) =
        result.kind.expect("missing messages kind")
    else {
        panic!("unexpected messages result kind");
    };
    assert!(inner.messages.is_empty());
}

#[test]
fn messages_get_messages_views_returns_views_for_each_id() {
    let now = Utc::now();
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats(
        42,
        vec![ChatEntity {
            id: 701,
            title: "views-peer-chat".to_string(),
            chat_type: ChatType::Private,
            photo_id: None,
            about: None,
            creator_id: 42,
            participant_count: 2,
            max_participants: 200,
            admin_rights_default: 0,
            banned_rights_default: 0,
            pts: 5,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        }],
    ));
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

    let handler = MessagesGetMessagesViewsHandler::new(
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetMessagesViewsRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: Some(1),
            })),
        }),
        id: vec![10, 20, 30],
        increment: false,
    };

    let response = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetmessagesviews as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetMessagesViewsResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing messages views result");
    let messages_message_views::Kind::MessagesMessageViews(inner) =
        result.kind.expect("missing messages views kind");

    assert_eq!(inner.views.len(), 3);
    assert_eq!(inner.chats.len(), 1);
    assert!(inner.users.is_empty());

    for view in inner.views {
        let message_views::Kind::MessageViews(content) =
            view.kind.expect("message view kind should be present");
        assert_eq!(content.views, Some(0));
        assert_eq!(content.forwards, Some(0));
        assert!(matches!(
            content.replies.as_ref().and_then(|value| value.kind.as_ref()),
            Some(message_replies::Kind::MessageReplies(value)) if value.replies == 0
        ));
    }
}

#[test]
fn messages_get_messages_views_rejects_large_batch() {
    let handler = MessagesGetMessagesViewsHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetMessagesViewsRequest {
        peer: Some(make_input_peer_user(42)),
        id: (1..=201).collect(),
        increment: false,
    };

    let err = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetmessagesviews as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .expect_err("large message id batch should fail");

    match err {
        ProtocolError::RpcError { code, message } => {
            assert_eq!(code, 400);
            assert_eq!(message, "message id batch size cannot exceed 200");
        }
        other => panic!("unexpected error: {:?}", other),
    }
}

#[test]
fn messages_get_messages_views_requires_explicit_app_scope_before_decoding() {
    let handler = MessagesGetMessagesViewsHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );

    let error = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiMessagesGetmessagesviews as i32),
            &[],
        )
        .expect_err("messages views must not fall back to a default app");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 400, message } if message == "APP_ID_REQUIRED"
    ));
}

#[test]
fn messages_get_messages_views_rejects_unmapped_tenant_app_before_decoding() {
    let handler = MessagesGetMessagesViewsHandler::new(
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
                ApiMethodId::ApiMessagesGetmessagesviews as i32,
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
fn messages_get_messages_views_rejects_peer_from_another_application() {
    let handler = MessagesGetMessagesViewsHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let request = MessagesGetMessagesViewsRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id: 99,
                access_hash: 0,
                app_id: Some(2),
            })),
        }),
        id: vec![1],
        increment: false,
    };

    let error = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetmessagesviews as i32,
                Uuid::new_v4(),
            ),
            &request.encode_to_vec(),
        )
        .expect_err("cross-app peer must not be authorized");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 403, message }
            if message == "PEER_APP_SCOPE_MISMATCH"
    ));
}

#[test]
fn messages_get_messages_views_does_not_use_same_id_chat_from_another_application() {
    let now = Utc::now();
    let chat = ChatEntity {
        id: 702,
        title: "other-app-views-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 1,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 1,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let handler = MessagesGetMessagesViewsHandler::new(
        Arc::new(StubChatRepo::with_unscoped_and_app_user_chats(
            42,
            vec![chat.clone()],
            vec![(2, 42, vec![chat])],
        )),
        Arc::new(StubChatParticipantRepo::with_participants(vec![(
            702,
            vec![ChatParticipantEntity {
                chat_id: 702,
                user_id: 42,
                role: ParticipantRole::Member,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
            }],
        )])),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let request = MessagesGetMessagesViewsRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 702,
                app_id: Some(1),
            })),
        }),
        id: vec![1],
        increment: false,
    };

    let error = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetmessagesviews as i32,
                Uuid::new_v4(),
            ),
            &request.encode_to_vec(),
        )
        .expect_err("same-id chat in another app must not authorize views access");

    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 404, message } if message == "chat not found"
    ));
}

#[test]
fn messages_get_messages_views_increment_fails_closed_without_counter_write() {
    let handler = MessagesGetMessagesViewsHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        make_message_repo(),
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetMessagesViewsRequest {
        peer: Some(make_input_peer_user(42)),
        id: vec![1],
        increment: true,
    };

    assert!(matches!(
        handler.handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetmessagesviews as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        ),
        Err(ProtocolError::RpcError { code: 501, .. })
    ));
}

#[test]
fn messages_get_messages_views_returns_repository_counts() {
    let now = Utc::now();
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
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_user_chats(
        42,
        vec![ChatEntity {
            id: 701,
            title: "views-chat".to_string(),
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
        }],
    ));
    let message_repo = make_message_repo();
    message_repo.insert_app_protocol_message_with(
        1,
        "chat",
        701,
        "viewed-message",
        99,
        5001,
        "text",
        Some(serde_json::json!({
            "views": 12,
            "forwards": 3
        })),
        now + chrono::Duration::seconds(1),
    );
    message_repo.insert_app_protocol_message_with(
        1,
        "chat",
        701,
        "reply-one",
        100,
        5002,
        "text",
        Some(serde_json::json!({ "reply_to_msg_id": 5001 })),
        now + chrono::Duration::seconds(2),
    );

    let handler = MessagesGetMessagesViewsHandler::new(
        chat_repo,
        chat_participant_repo,
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        message_repo,
        mapped_tenant_app_mappings(),
    );
    let req = MessagesGetMessagesViewsRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 701,
                app_id: Some(1),
            })),
        }),
        id: vec![5001],
        increment: false,
    };
    let response = handler
        .handle(
            &context_for_user_with_app_and_tenant(
                42,
                1,
                ApiMethodId::ApiMessagesGetmessagesviews as i32,
                Uuid::new_v4(),
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetMessagesViewsResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing messages views result");
    let messages_message_views::Kind::MessagesMessageViews(inner) =
        result.kind.expect("missing messages views kind");
    assert_eq!(inner.views.len(), 1);
    let message_views::Kind::MessageViews(view) = inner.views[0]
        .kind
        .as_ref()
        .expect("message view kind should be present");
    assert_eq!(view.views, Some(12));
    assert_eq!(view.forwards, Some(3));
    assert!(matches!(
        view.replies.as_ref().and_then(|value| value.kind.as_ref()),
        Some(message_replies::Kind::MessageReplies(value)) if value.replies == 1
    ));
}

/// Private view counts preserve requested slots and count replies only in the same dialog.
#[test]
fn should_scope_private_message_view_counts_to_both_dialog_participants() {
    let (app_id, caller, peer, outsider) = (621, 42, 77, 88);
    let repository = make_message_repo();
    for (app, sender, target, id, metadata) in [
        (
            app_id,
            caller,
            peer,
            801,
            serde_json::json!({"views_count": "12", "forward_count": 3}),
        ),
        (
            app_id,
            peer,
            caller,
            802,
            serde_json::json!({"view_count": 20}),
        ),
        (
            app_id,
            peer,
            caller,
            803,
            serde_json::json!({"reply_to_msg_id": 801, "reply_to": {"msg_id":801}}),
        ),
        (
            app_id,
            caller,
            peer,
            804,
            serde_json::json!({"reply_to_message_id": "+0801"}),
        ),
        (
            app_id,
            outsider,
            peer,
            805,
            serde_json::json!({"reply_to_msg_id": 801, "views": 91}),
        ),
        (
            app_id,
            outsider,
            caller,
            806,
            serde_json::json!({"reply_to_msg_id": 801}),
        ),
        (
            app_id + 1,
            peer,
            caller,
            807,
            serde_json::json!({"reply_to_msg_id": 801}),
        ),
        (
            app_id,
            outsider,
            peer,
            808,
            serde_json::json!({"reply_to_msg_id": 801}),
        ),
    ] {
        repository.insert_app_protocol_message_with(
            app,
            "user",
            target,
            "views fixture",
            sender,
            id,
            "text",
            Some(metadata),
            Utc::now(),
        );
    }
    let handler = MessagesGetMessagesViewsHandler::new(
        Arc::new(StubChatRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        Arc::new(StubChannelRepo::default()),
        Arc::new(StubChannelParticipantRepo::default()),
        repository,
        mapped_tenant_app_mappings(),
    );
    let request = MessagesGetMessagesViewsRequest {
        peer: Some(make_input_peer_user(peer)),
        id: vec![802, 805, 801, 801, 999],
        increment: false,
    };
    let context =
        context_for_user_with_app_and_tenant(caller, app_id, handler.method_id(), Uuid::new_v4());
    let bytes = handler.handle(&context, &request.encode_to_vec()).unwrap();
    let response = MessagesGetMessagesViewsResponse::decode(bytes.as_slice()).unwrap();
    let Some(messages_message_views::Kind::MessagesMessageViews(page)) =
        response.result.and_then(|result| result.kind)
    else {
        panic!("expected a view counts page");
    };
    let counts = page
        .views
        .into_iter()
        .map(|row| {
            let message_views::Kind::MessageViews(view) = row.kind.unwrap();
            let message_replies::Kind::MessageReplies(replies) =
                view.replies.unwrap().kind.unwrap();
            (view.views.unwrap(), view.forwards.unwrap(), replies.replies)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        counts,
        [(20, 0, 0), (0, 0, 0), (12, 3, 2), (12, 3, 2), (0, 0, 0)]
    );
}

#[test]
fn messages_get_chats_method_id() {
    let handler = MessagesGetChatsHandler::new(Arc::new(StubChatRepo::default()));
    assert_eq!(handler.method_id(), ApiMethodId::ApiMessagesGetchats as i32);
}

#[test]
fn messages_get_chats_returns_only_accessible_requested_chats() {
    let now = Utc::now();
    let chat_a = ChatEntity {
        id: 701,
        title: "chat-a".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 5,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let chat_b = ChatEntity {
        id: 702,
        title: "chat-b".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 3,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 6,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let chat_repo: Arc<dyn ChatRepository> =
        Arc::new(StubChatRepo::with_user_chats(42, vec![chat_a, chat_b]));
    let handler = MessagesGetChatsHandler::new(chat_repo);
    let req = MessagesGetChatsRequest {
        id: vec![702, 999, 701, 702],
    };

    let response = handler
        .handle(
            &context_for_user_with_app(
                42,
                crate::config::get_default_app_id(),
                ApiMethodId::ApiMessagesGetchats as i32,
            ),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = MessagesGetChatsResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing chats result");
    let messages_chats::Kind::MessagesChats(inner) = result.kind.expect("missing chats kind")
    else {
        panic!("unexpected chats kind");
    };
    assert_eq!(inner.chats.len(), 2);
    let chat_ids = inner
        .chats
        .iter()
        .filter_map(|chat| match chat.kind.as_ref() {
            Some(chat::Kind::Chat(inner_chat)) => Some(inner_chat.id),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(chat_ids, vec![702, 701]);
}

#[test]
fn messages_get_chats_rejects_missing_app_scope() {
    let handler = MessagesGetChatsHandler::new(Arc::new(StubChatRepo::default()));
    let req = MessagesGetChatsRequest { id: vec![701] };

    assert!(matches!(
        handler.handle(
            &context_for_user(42, ApiMethodId::ApiMessagesGetchats as i32),
            &req.encode_to_vec(),
        ),
        Err(ProtocolError::RpcError { code: 400, .. })
    ));
}

#[test]
fn messages_get_chats_excludes_same_id_from_another_app() {
    let now = Utc::now();
    let current_app_chat = ChatEntity {
        id: 701,
        title: "current-app-chat".to_string(),
        chat_type: ChatType::Private,
        photo_id: None,
        about: None,
        creator_id: 42,
        participant_count: 2,
        max_participants: 200,
        admin_rights_default: 0,
        banned_rights_default: 0,
        pts: 5,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    let other_app_chat = ChatEntity {
        title: "other-app-chat".to_string(),
        ..current_app_chat.clone()
    };
    let chat_repo: Arc<dyn ChatRepository> = Arc::new(StubChatRepo::with_app_user_chats(vec![
        (1, 42, vec![current_app_chat]),
        (2, 42, vec![other_app_chat]),
    ]));
    let handler = MessagesGetChatsHandler::new(chat_repo);
    let req = MessagesGetChatsRequest { id: vec![701] };

    let response = handler
        .handle(
            &context_for_user_with_app(42, 1, ApiMethodId::ApiMessagesGetchats as i32),
            &req.encode_to_vec(),
        )
        .expect("current app chat query should succeed");
    let decoded = MessagesGetChatsResponse::decode(response.as_slice()).unwrap();
    let result = decoded.result.expect("missing chats result");
    let messages_chats::Kind::MessagesChats(inner) = result.kind.expect("missing chats kind")
    else {
        panic!("unexpected chats kind");
    };
    assert!(matches!(
        inner.chats.as_slice(),
        [Chat { kind: Some(chat::Kind::Chat(value)) }] if value.title == "current-app-chat"
    ));
}
