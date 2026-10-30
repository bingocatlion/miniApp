//! `message_ops_handlers` tests: contacts.

use super::*;

#[test]
fn contacts_get_statuses_method_id() {
    let handler = ContactsGetStatusesHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiContactsGetstatuses as i32
    );
}

#[test]
fn contacts_get_contacts_method_id() {
    let handler = ContactsGetContactsHandler::new(Arc::new(StubContactRepo::default()));
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiContactsGetcontacts as i32
    );
}

#[test]
fn contacts_import_contacts_method_id() {
    let handler = ContactsImportContactsHandler::new(Arc::new(StubContactRepo::default()));
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiContactsImportcontacts as i32
    );
}

#[test]
fn contacts_delete_contacts_method_id() {
    let handler = ContactsDeleteContactsHandler::new(Arc::new(StubContactRepo::default()));
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiContactsDeletecontacts as i32
    );
}

#[test]
fn contacts_block_method_id() {
    let handler = ContactsBlockHandler::new(Arc::new(StubContactRepo::default()));
    assert_eq!(handler.method_id(), ApiMethodId::ApiContactsBlock as i32);
}

#[test]
fn contacts_unblock_method_id() {
    let handler = ContactsUnblockHandler::new(Arc::new(StubContactRepo::default()));
    assert_eq!(handler.method_id(), ApiMethodId::ApiContactsUnblock as i32);
}

#[test]
fn contacts_get_blocked_method_id() {
    let handler = ContactsGetBlockedHandler::new(Arc::new(StubContactRepo::default()));
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiContactsGetblocked as i32
    );
}

#[test]
fn messages_get_peer_settings_fails_closed_without_app_scoped_contact_state() {
    let handler = MessagesGetPeerSettingsHandler::new();
    let req = MessagesGetPeerSettingsRequest {
        peer: Some(make_input_peer_user(2)),
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetpeersettings as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("user-only contact state must not construct peer settings");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn contacts_get_statuses_fails_closed_without_authoritative_user_state() {
    let handler = ContactsGetStatusesHandler::new();
    let req = ContactsGetStatusesRequest {};

    let error = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiContactsGetstatuses as i32),
            &req.encode_to_vec(),
        )
        .expect_err("unscoped contact state must not return a successful status list");
    assert!(matches!(
        error,
        ProtocolError::RpcError { code: 501, message }
            if message == "contacts.getStatuses user state query is not implemented"
    ));
}

#[test]
fn contacts_import_get_delete_roundtrip() {
    let contact_repo: Arc<dyn ContactRepository> = Arc::new(StubContactRepo::default());
    let import_handler = ContactsImportContactsHandler::new(Arc::clone(&contact_repo));
    let get_handler = ContactsGetContactsHandler::new(Arc::clone(&contact_repo));
    let delete_handler = ContactsDeleteContactsHandler::new(Arc::clone(&contact_repo));

    let import_req = ContactsImportContactsRequest {
        contacts: vec![
            make_input_phone_contact(1001, "+10000001"),
            make_input_phone_contact(1002, "+10000002"),
        ],
    };
    let import_resp = import_handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiContactsImportcontacts as i32),
            &import_req.encode_to_vec(),
        )
        .unwrap();
    let import_decoded = ContactsImportContactsResponse::decode(import_resp.as_slice()).unwrap();
    let import_result = import_decoded.result.expect("missing import result");
    match import_result.kind {
        Some(contacts_imported_contacts::Kind::ContactsImportedContacts(inner)) => {
            assert_eq!(inner.imported.len(), 2);
            for imported in inner.imported {
                match imported.kind {
                    Some(imported_contact::Kind::ImportedContact(ImportedContactCtor {
                        user_id,
                        ..
                    })) => assert!(user_id == 1001 || user_id == 1002),
                    other => panic!("unexpected imported contact: {:?}", other),
                }
            }
        }
        other => panic!("unexpected import result kind: {:?}", other),
    }

    let get_resp = get_handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiContactsGetcontacts as i32),
            &ContactsGetContactsRequest { hash: 0 }.encode_to_vec(),
        )
        .unwrap();
    let get_decoded = ContactsGetContactsResponse::decode(get_resp.as_slice()).unwrap();
    let get_result = get_decoded.result.expect("missing getContacts result");
    match get_result.kind {
        Some(contacts_contacts::Kind::ContactsContacts(inner)) => {
            assert_eq!(inner.contacts.len(), 2);
            assert_eq!(inner.users.len(), 2);
            let mut ids = inner
                .users
                .into_iter()
                .filter_map(|user| match user.kind {
                    Some(user::Kind::UserEmpty(UserEmptyCtor { id })) => Some(id),
                    _ => None,
                })
                .collect::<Vec<_>>();
            ids.sort_unstable();
            assert_eq!(ids, vec![1001, 1002]);
        }
        other => panic!("unexpected getContacts result kind: {:?}", other),
    }

    let delete_req = ContactsDeleteContactsRequest {
        id: vec![make_input_user(1002)],
    };
    let delete_resp = delete_handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiContactsDeletecontacts as i32),
            &delete_req.encode_to_vec(),
        )
        .unwrap();
    let delete_decoded = ContactsDeleteContactsResponse::decode(delete_resp.as_slice()).unwrap();
    assert!(delete_decoded.result.is_some());

    let get_resp_after = get_handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiContactsGetcontacts as i32),
            &ContactsGetContactsRequest { hash: 0 }.encode_to_vec(),
        )
        .unwrap();
    let get_decoded_after = ContactsGetContactsResponse::decode(get_resp_after.as_slice()).unwrap();
    let get_result_after = get_decoded_after
        .result
        .expect("missing getContacts result after delete");
    match get_result_after.kind {
        Some(contacts_contacts::Kind::ContactsContacts(inner)) => {
            assert_eq!(inner.contacts.len(), 1);
            assert_eq!(inner.users.len(), 1);
            match inner.users[0].kind.as_ref() {
                Some(user::Kind::UserEmpty(UserEmptyCtor { id })) => assert_eq!(*id, 1001),
                other => panic!("unexpected user kind after delete: {:?}", other),
            }
        }
        other => panic!(
            "unexpected getContacts result kind after delete: {:?}",
            other
        ),
    }
}

#[test]
fn contacts_block_rejects_invalid_user_peer() {
    let contact_repo: Arc<dyn ContactRepository> = Arc::new(StubContactRepo::default());
    let block_handler = ContactsBlockHandler::new(Arc::clone(&contact_repo));

    let block_req = ContactsBlockRequest {
        my_stories_from: Some(false),
        id: Some(make_input_peer_chat(1002)),
    };
    let err = block_handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiContactsBlock as i32),
            &block_req.encode_to_vec(),
        )
        .expect_err("chat peer must be rejected by contacts.block");

    match err {
        ProtocolError::RpcError { code, message } => {
            assert_eq!(code, 400);
            assert!(message.contains("contacts.block"));
        }
        other => panic!("unexpected error: {:?}", other),
    }

    assert!(!block_on_repo(contact_repo.is_blocked(42, 1002)).unwrap());
}

#[test]
fn contacts_unblock_rejects_invalid_user_peer() {
    let contact_repo: Arc<dyn ContactRepository> = Arc::new(StubContactRepo::default());
    let unblock_handler = ContactsUnblockHandler::new(Arc::clone(&contact_repo));

    let unblock_req = ContactsUnblockRequest {
        my_stories_from: Some(false),
        id: Some(make_input_peer_chat(1002)),
    };
    let err = unblock_handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiContactsUnblock as i32),
            &unblock_req.encode_to_vec(),
        )
        .expect_err("chat peer must be rejected by contacts.unblock");

    match err {
        ProtocolError::RpcError { code, message } => {
            assert_eq!(code, 400);
            assert!(message.contains("contacts.unblock"));
        }
        other => panic!("unexpected error: {:?}", other),
    }

    assert!(!block_on_repo(contact_repo.is_blocked(42, 1002)).unwrap());
}

#[test]
fn contacts_block_unblock_roundtrip() {
    let contact_repo: Arc<dyn ContactRepository> = Arc::new(StubContactRepo::default());
    let block_handler = ContactsBlockHandler::new(Arc::clone(&contact_repo));
    let unblock_handler = ContactsUnblockHandler::new(Arc::clone(&contact_repo));

    let block_req = ContactsBlockRequest {
        my_stories_from: Some(false),
        id: Some(make_input_peer_user(1002)),
    };
    let block_resp = block_handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiContactsBlock as i32),
            &block_req.encode_to_vec(),
        )
        .unwrap();
    let block_decoded = ContactsBlockResponse::decode(block_resp.as_slice()).unwrap();
    assert!(block_decoded.result);
    assert!(block_on_repo(contact_repo.is_blocked(42, 1002)).unwrap());

    let unblock_req = ContactsUnblockRequest {
        my_stories_from: Some(false),
        id: Some(make_input_peer_user(1002)),
    };
    let unblock_resp = unblock_handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiContactsUnblock as i32),
            &unblock_req.encode_to_vec(),
        )
        .unwrap();
    let unblock_decoded = ContactsUnblockResponse::decode(unblock_resp.as_slice()).unwrap();
    assert!(unblock_decoded.result);
    assert!(!block_on_repo(contact_repo.is_blocked(42, 1002)).unwrap());
}

#[test]
fn contacts_get_blocked_roundtrip() {
    let contact_repo: Arc<dyn ContactRepository> = Arc::new(StubContactRepo::default());
    block_on_repo(contact_repo.block_users(42, vec![1001, 1002, 1003])).unwrap();
    let handler = ContactsGetBlockedHandler::new(Arc::clone(&contact_repo));

    let req = ContactsGetBlockedRequest {
        my_stories_from: Some(false),
        offset: 1,
        limit: 1,
    };
    let resp = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiContactsGetblocked as i32),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = ContactsGetBlockedResponse::decode(resp.as_slice()).unwrap();
    let result = decoded.result.expect("missing contacts.getBlocked result");

    match result.kind {
        Some(contacts_blocked::Kind::ContactsBlockedSlice(inner)) => {
            assert_eq!(inner.count, 3);
            assert_eq!(inner.blocked.len(), 1);
            assert_eq!(inner.users.len(), 1);
        }
        other => panic!("unexpected contacts.getBlocked result: {:?}", other),
    }
}

#[test]
fn contacts_get_statuses_rejects_malformed_payload_before_querying_state() {
    let handler = ContactsGetStatusesHandler::new();
    let error = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiContactsGetstatuses as i32),
            &[0xff],
        )
        .expect_err("malformed request must be rejected before its unavailable state query");
    assert!(matches!(error, ProtocolError::DecodingError(_)));
}
