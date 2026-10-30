//! contacts.getStatuses / getContacts / importContacts / deleteContacts / block / unblock / getBlocked handlers.
//!
//! Split out of `message_ops_handlers.rs` (Phase 2 refactor, no behavior change).

use super::*;

#[derive(Default)]
pub struct ContactsGetStatusesHandler;

impl ContactsGetStatusesHandler {
    /// Creates a new `ContactsGetStatusesHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for ContactsGetStatusesHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = ContactsGetStatusesRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_query_pending("contacts.getStatuses"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsGetstatuses as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct ContactsGetContactsHandler {
    pub(super) contact_repo: Arc<dyn ContactRepository>,
}

impl ContactsGetContactsHandler {
    /// Creates a new `ContactsGetContactsHandler`.
    pub fn new(contact_repo: Arc<dyn ContactRepository>) -> Self {
        Self { contact_repo }
    }
}

impl RpcHandler for ContactsGetContactsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let _req = ContactsGetContactsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let contact_ids = block_on_repo(self.contact_repo.get_contacts(caller_id))?;

        let contacts = contact_ids
            .iter()
            .copied()
            .map(|user_id| Contact {
                kind: Some(contact::Kind::Contact(ContactCtor {
                    user_id,
                    mutual: block_on_repo(self.contact_repo.has_contact(user_id, caller_id))
                        .unwrap_or(false),
                })),
            })
            .collect::<Vec<_>>();

        let users = contact_ids
            .into_iter()
            .map(|id| User {
                kind: Some(user::Kind::UserEmpty(UserEmptyCtor { id })),
            })
            .collect::<Vec<_>>();

        let resp = ContactsGetContactsResponse {
            result: Some(ContactsContacts {
                kind: Some(contacts_contacts::Kind::ContactsContacts(
                    ContactsContactsCtor {
                        saved_count: users.len() as i32,
                        contacts,
                        users,
                    },
                )),
            }),
        };
        Ok(resp.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsGetcontacts as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct ContactsImportContactsHandler {
    pub(super) contact_repo: Arc<dyn ContactRepository>,
}

impl ContactsImportContactsHandler {
    /// Creates a new `ContactsImportContactsHandler`.
    pub fn new(contact_repo: Arc<dyn ContactRepository>) -> Self {
        Self { contact_repo }
    }
}

impl RpcHandler for ContactsImportContactsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = ContactsImportContactsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let mut imported_ids = BTreeSet::new();
        let mut retry_contacts = Vec::new();

        for input in req.contacts {
            match extract_input_contact_client_id(&input) {
                Some(id) if id > 0 => {
                    imported_ids.insert(id);
                }
                Some(id) => retry_contacts.push(id),
                None => retry_contacts.push(0),
            }
        }

        let imported_ids = block_on_repo(
            self.contact_repo
                .add_contacts(caller_id, imported_ids.into_iter().collect()),
        )?;

        let imported = imported_ids
            .iter()
            .copied()
            .map(|user_id| ImportedContact {
                kind: Some(imported_contact::Kind::ImportedContact(
                    ImportedContactCtor {
                        user_id,
                        client_id: user_id,
                    },
                )),
            })
            .collect::<Vec<_>>();

        let users = imported_ids
            .into_iter()
            .map(|id| User {
                kind: Some(user::Kind::UserEmpty(UserEmptyCtor { id })),
            })
            .collect::<Vec<_>>();

        let resp = ContactsImportContactsResponse {
            result: Some(ContactsImportedContacts {
                kind: Some(contacts_imported_contacts::Kind::ContactsImportedContacts(
                    ContactsImportedContactsCtor {
                        imported,
                        popular_invites: vec![],
                        retry_contacts,
                        users,
                    },
                )),
            }),
        };
        Ok(resp.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsImportcontacts as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct ContactsDeleteContactsHandler {
    pub(super) contact_repo: Arc<dyn ContactRepository>,
}

impl ContactsDeleteContactsHandler {
    /// Creates a new `ContactsDeleteContactsHandler`.
    pub fn new(contact_repo: Arc<dyn ContactRepository>) -> Self {
        Self { contact_repo }
    }
}

impl RpcHandler for ContactsDeleteContactsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = ContactsDeleteContactsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let delete_ids = req
            .id
            .into_iter()
            .filter_map(|item| extract_input_user_id(&item))
            .filter(|uid| *uid > 0 && *uid != caller_id)
            .collect::<Vec<_>>();

        if !delete_ids.is_empty() {
            block_on_repo(self.contact_repo.remove_contacts(caller_id, delete_ids))?;
        }

        let resp = ContactsDeleteContactsResponse {
            result: Some(empty_uk_updates()),
        };
        Ok(resp.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsDeletecontacts as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct ContactsBlockHandler {
    pub(super) contact_repo: Arc<dyn ContactRepository>,
}

impl ContactsBlockHandler {
    /// Creates a new `ContactsBlockHandler`.
    pub fn new(contact_repo: Arc<dyn ContactRepository>) -> Self {
        Self { contact_repo }
    }
}

impl RpcHandler for ContactsBlockHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = ContactsBlockRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let input_peer = req.id.ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "missing peer for contacts.block".to_string(),
        })?;

        let (peer, is_channel) = resolve_input_peer_with_default(
            &input_peer,
            caller_id,
            normalized_context_app_id(context),
        )?;
        if is_channel {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "contacts.block only supports user peer".to_string(),
            });
        }

        let target_user_id = match peer.kind {
            Some(peer::Kind::PeerUser(u)) if u.user_id > 0 && u.user_id != caller_id => u.user_id,
            _ => {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "invalid user peer for contacts.block".to_string(),
                })
            }
        };

        block_on_repo(
            self.contact_repo
                .block_users(caller_id, vec![target_user_id]),
        )?;
        Ok(ContactsBlockResponse { result: true }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsBlock as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct ContactsUnblockHandler {
    pub(super) contact_repo: Arc<dyn ContactRepository>,
}

impl ContactsUnblockHandler {
    /// Creates a new `ContactsUnblockHandler`.
    pub fn new(contact_repo: Arc<dyn ContactRepository>) -> Self {
        Self { contact_repo }
    }
}

impl RpcHandler for ContactsUnblockHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = ContactsUnblockRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let input_peer = req.id.ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "missing peer for contacts.unblock".to_string(),
        })?;

        let (peer, is_channel) = resolve_input_peer_with_default(
            &input_peer,
            caller_id,
            normalized_context_app_id(context),
        )?;
        if is_channel {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "contacts.unblock only supports user peer".to_string(),
            });
        }

        let target_user_id = match peer.kind {
            Some(peer::Kind::PeerUser(u)) if u.user_id > 0 && u.user_id != caller_id => u.user_id,
            _ => {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "invalid user peer for contacts.unblock".to_string(),
                })
            }
        };

        block_on_repo(
            self.contact_repo
                .unblock_users(caller_id, vec![target_user_id]),
        )?;
        Ok(ContactsUnblockResponse { result: true }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsUnblock as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct ContactsGetBlockedHandler {
    pub(super) contact_repo: Arc<dyn ContactRepository>,
}

impl ContactsGetBlockedHandler {
    /// Creates a new `ContactsGetBlockedHandler`.
    pub fn new(contact_repo: Arc<dyn ContactRepository>) -> Self {
        Self { contact_repo }
    }
}

impl RpcHandler for ContactsGetBlockedHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = ContactsGetBlockedRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let blocked_users = block_on_repo(self.contact_repo.get_blocked_users(caller_id))?;
        let total = blocked_users.len() as i32;
        let offset = req.offset.max(0) as usize;
        let limit = req.limit.max(1) as usize;
        let paged_blocked_users = blocked_users
            .iter()
            .skip(offset)
            .take(limit)
            .copied()
            .collect::<Vec<_>>();

        let now = chrono::Utc::now().timestamp() as i32;
        let blocked = paged_blocked_users
            .iter()
            .copied()
            .map(|user_id| PeerBlocked {
                kind: Some(im_protocol::protocol::peer_blocked::Kind::PeerBlocked(
                    PeerBlockedCtor {
                        peer_id: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id,
                                app_id: normalized_context_app_id(context),
                            })),
                        }),
                        date: now,
                    },
                )),
            })
            .collect::<Vec<_>>();
        let users = paged_blocked_users
            .into_iter()
            .map(|id| User {
                kind: Some(user::Kind::UserEmpty(UserEmptyCtor { id })),
            })
            .collect::<Vec<_>>();

        let result = if (offset + blocked.len()) < blocked_users.len() {
            ContactsBlocked {
                kind: Some(contacts_blocked::Kind::ContactsBlockedSlice(
                    ContactsBlockedSliceCtor {
                        count: total,
                        blocked,
                        chats: vec![],
                        users,
                    },
                )),
            }
        } else {
            ContactsBlocked {
                kind: Some(contacts_blocked::Kind::ContactsBlocked(
                    ContactsBlockedCtor {
                        blocked,
                        chats: vec![],
                        users,
                    },
                )),
            }
        };

        Ok(ContactsGetBlockedResponse {
            result: Some(result),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsGetblocked as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}
