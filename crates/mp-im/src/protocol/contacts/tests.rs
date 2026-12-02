use std::sync::{Arc, Mutex};
use std::time::Duration;

use im_protocol::protocol::{
    contact, contacts_blocked, contacts_contacts, contacts_imported_contacts, input_contact,
    input_peer, input_user, peer, peer_blocked, uk_updates, ApiMethodId, ContactsBlockRequest,
    ContactsBlockResponse, ContactsDeleteContactsRequest, ContactsDeleteContactsResponse,
    ContactsGetBlockedRequest, ContactsGetBlockedResponse, ContactsGetContactsResponse,
    ContactsImportContactsRequest, ContactsImportContactsResponse, ContactsUnblockRequest,
    ContactsUnblockResponse, InputContact, InputPeer, InputPeerUserCtor, InputPhoneContactCtor,
    InputUser, InputUserCtor,
};
use im_protocol::ProtocolError;
use prost::Message;

use super::*;

#[derive(Debug, PartialEq, Eq)]
enum Call {
    List(i64),
    Mutual(i64, i64),
    Import(i64, Vec<i64>),
    Delete(i64, Vec<i64>),
    Block(i64, i64, bool),
    ListBlocked(i64),
}

#[derive(Default)]
struct Store(Mutex<Vec<Call>>);

impl ContactStore for Store {
    /// Supplies the stored contacts in native order.
    fn list_contacts(&self, user_id: i64) -> ProtocolResult<Vec<i64>> {
        self.0.lock().unwrap().push(Call::List(user_id));
        Ok(vec![61, 62])
    }

    /// Reports a mutual contact and a native lookup failure.
    fn has_contact(&self, user_id: i64, contact_id: i64) -> ProtocolResult<bool> {
        self.0
            .lock()
            .unwrap()
            .push(Call::Mutual(user_id, contact_id));
        if user_id == 62 {
            return Err(ProtocolError::InternalError("lookup unavailable".into()));
        }
        Ok(true)
    }

    /// Captures the normalized import and returns the stored identifiers.
    fn add_contacts(&self, user_id: i64, ids: Vec<i64>) -> ProtocolResult<Vec<i64>> {
        self.0
            .lock()
            .unwrap()
            .push(Call::Import(user_id, ids.clone()));
        Ok(ids)
    }

    /// Captures the filtered request passed to the native deletion.
    fn remove_contacts(&self, user_id: i64, ids: Vec<i64>) -> ProtocolResult<()> {
        self.0.lock().unwrap().push(Call::Delete(user_id, ids));
        Ok(())
    }

    /// Captures only valid, authenticated block and unblock requests.
    fn set_blocked(&self, user_id: i64, target_id: i64, blocked: bool) -> ProtocolResult<()> {
        self.0
            .lock()
            .unwrap()
            .push(Call::Block(user_id, target_id, blocked));
        Ok(())
    }

    /// Supplies enough rows to distinguish full and sliced responses.
    fn list_blocked(&self, user_id: i64) -> ProtocolResult<Vec<i64>> {
        self.0.lock().unwrap().push(Call::ListBlocked(user_id));
        Ok(vec![61, 62, 63])
    }
}

struct Binding(Arc<Store>, ContactOperation, ApiMethodId);

impl RpcHandler for Binding {
    /// Dispatches the registered request into the shared protocol.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        handle_contacts(&*self.0, self.1, context, params, || 1000)
    }

    /// Identifies the native handler.
    fn method_id(&self) -> i32 {
        self.2 as i32
    }

    /// Preserves the compatibility timeout.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Supplies authenticated coordinates used by the contact projection.
fn context(method: i32) -> RpcContext {
    RpcContext::builder()
        .connection_id("contacts".into())
        .session_id(1)
        .request_id(1)
        .method_id(method)
        .device_id(1)
        .app_id(Some(401))
        .user_id(Some(42))
        .build()
}

/// Creates an input phone contact with the legacy client ID.
fn phone_contact(client_id: i64) -> InputContact {
    InputContact {
        kind: Some(input_contact::Kind::InputPhoneContact(
            InputPhoneContactCtor {
                client_id,
                ..Default::default()
            },
        )),
    }
}

/// Creates a user selector for contact deletion.
fn input_user(user_id: i64) -> InputUser {
    InputUser {
        kind: Some(input_user::Kind::InputUser(InputUserCtor {
            user_id,
            ..Default::default()
        })),
    }
}

/// Checks the production catalog and all shared request paths against an independent host.
#[test]
fn should_preserve_the_contact_catalog_and_account_scoped_wire_contract() {
    use ApiMethodId::*;
    let store = Arc::new(Store::default());
    let bind = |op, id| Box::new(Binding(Arc::clone(&store), op, id));
    let entries = ContactHandlers {
        list: bind(ContactOperation::List, ApiContactsGetcontacts),
        import: bind(ContactOperation::Import, ApiContactsImportcontacts),
        delete: bind(ContactOperation::Delete, ApiContactsDeletecontacts),
        block: bind(ContactOperation::Block, ApiContactsBlock),
        unblock: bind(ContactOperation::Unblock, ApiContactsUnblock),
    }
    .entries();
    let entries = entries.into_iter().chain([blocked_entry(bind(
        ContactOperation::ListBlocked,
        ApiContactsGetblocked,
    ))]);
    let expected = [
        (ApiContactsGetstatuses, "contacts.getStatuses", false),
        (ApiContactsGetcontacts, "contacts.getContacts", false),
        (ApiContactsImportcontacts, "contacts.importContacts", true),
        (ApiContactsDeletecontacts, "contacts.deleteContacts", true),
        (ApiContactsBlock, "contacts.block", true),
        (ApiContactsUnblock, "contacts.unblock", true),
        (ApiContactsGetblocked, "contacts.getBlocked", false),
    ];
    for ((meta, handler), (id, name, mutating)) in entries.zip(expected) {
        assert_eq!(meta.method_id, id as i32);
        assert_eq!(handler.method_id(), id as i32);
        assert_eq!(meta.name, name);
        assert_eq!(meta.mutating, mutating);
        assert!(meta.requires_auth);
        assert_eq!(meta.revoke_time_limit, None);
        assert_eq!(handler.timeout(), Duration::from_secs(5));
        let context = context(id as i32);
        assert!(matches!(
            handler.handle(&context, &[0xff]),
            Err(ProtocolError::DecodingError(_))
        ));
        match id {
            ApiContactsGetstatuses => assert!(matches!(handler.handle(&context, &[]),
                Err(ProtocolError::RpcError { code: 501, message }) if message == "contacts.getStatuses user state query is not implemented")),
            ApiContactsGetcontacts => {
                let bytes = handler.handle(&context, &[]).unwrap();
                let reply = ContactsGetContactsResponse::decode(bytes.as_slice()).unwrap();
                let Some(contacts_contacts::Kind::ContactsContacts(list)) =
                    reply.result.unwrap().kind
                else {
                    panic!("expected contact list")
                };
                assert_eq!(list.saved_count, 2);
                assert_eq!(list.users.len(), 2);
                let contacts: Vec<_> = list
                    .contacts
                    .into_iter()
                    .map(|item| {
                        let Some(contact::Kind::Contact(row)) = item.kind else {
                            panic!("expected contact row")
                        };
                        (row.user_id, row.mutual)
                    })
                    .collect();
                assert_eq!(contacts, [(61, true), (62, false)]);
            }
            ApiContactsImportcontacts => {
                let payload = ContactsImportContactsRequest {
                    contacts: vec![
                        phone_contact(62),
                        phone_contact(61),
                        phone_contact(62),
                        phone_contact(-5),
                        InputContact { kind: None },
                    ],
                }
                .encode_to_vec();
                let bytes = handler.handle(&context, &payload).unwrap();
                let reply = ContactsImportContactsResponse::decode(bytes.as_slice()).unwrap();
                let Some(contacts_imported_contacts::Kind::ContactsImportedContacts(result)) =
                    reply.result.unwrap().kind
                else {
                    panic!("expected import result")
                };
                assert_eq!(result.retry_contacts, [-5, 0]);
                assert_eq!(result.imported.len(), 2);
            }
            ApiContactsDeletecontacts => {
                handler.handle(&context, &[]).unwrap();
                let payload = ContactsDeleteContactsRequest {
                    id: vec![input_user(42), input_user(-1), input_user(61)],
                }
                .encode_to_vec();
                let bytes = handler.handle(&context, &payload).unwrap();
                let reply = ContactsDeleteContactsResponse::decode(bytes.as_slice()).unwrap();
                assert!(
                    matches!(reply.result.unwrap().kind, Some(uk_updates::Kind::Updates(update)) if update.date == 1000 && update.updates.is_empty())
                );
            }
            ApiContactsBlock | ApiContactsUnblock => {
                assert!(matches!(
                    handler.handle(&context, &[]),
                    Err(ProtocolError::RpcError { code: 400, .. })
                ));
                let peer = |user_id| {
                    Some(InputPeer {
                        kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                            user_id,
                            ..Default::default()
                        })),
                    })
                };
                if id == ApiContactsBlock {
                    let invalid = ContactsBlockRequest {
                        id: peer(42),
                        ..Default::default()
                    }
                    .encode_to_vec();
                    assert!(matches!(
                        handler.handle(&context, &invalid),
                        Err(ProtocolError::RpcError { code: 400, .. })
                    ));
                    let payload = ContactsBlockRequest {
                        id: peer(61),
                        ..Default::default()
                    }
                    .encode_to_vec();
                    let bytes = handler.handle(&context, &payload).unwrap();
                    assert!(
                        ContactsBlockResponse::decode(bytes.as_slice())
                            .unwrap()
                            .result
                    );
                } else {
                    let payload = ContactsUnblockRequest {
                        id: peer(61),
                        ..Default::default()
                    }
                    .encode_to_vec();
                    let bytes = handler.handle(&context, &payload).unwrap();
                    assert!(
                        ContactsUnblockResponse::decode(bytes.as_slice())
                            .unwrap()
                            .result
                    );
                }
            }
            ApiContactsGetblocked => {
                let payload = ContactsGetBlockedRequest {
                    offset: 1,
                    limit: 1,
                    ..Default::default()
                }
                .encode_to_vec();
                let bytes = handler.handle(&context, &payload).unwrap();
                let reply = ContactsGetBlockedResponse::decode(bytes.as_slice()).unwrap();
                let Some(contacts_blocked::Kind::ContactsBlockedSlice(result)) =
                    reply.result.unwrap().kind
                else {
                    panic!("expected blocked slice")
                };
                assert_eq!(result.count, 3);
                let Some(peer_blocked::Kind::PeerBlocked(first)) = &result.blocked[0].kind else {
                    panic!("expected blocked peer")
                };
                assert!(
                    matches!(&first.peer_id.as_ref().unwrap().kind, Some(peer::Kind::PeerUser(user))
                    if user.user_id == 62 && user.app_id == Some(401))
                );
                assert_eq!(first.date, 1000);
            }
            _ => unreachable!("only the seven registered contact methods are expected"),
        }
    }
    assert_eq!(
        *store.0.lock().unwrap(),
        [
            Call::List(42),
            Call::Mutual(61, 42),
            Call::Mutual(62, 42),
            Call::Import(42, vec![61, 62]),
            Call::Delete(42, vec![61]),
            Call::Block(42, 61, true),
            Call::Block(42, 61, false),
            Call::ListBlocked(42),
        ]
    );
}
