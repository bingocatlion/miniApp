//! Compatibility contact RPCs and their host storage boundary.

use std::collections::BTreeSet;
use std::time::Duration;

use im_protocol::protocol::{
    contact, contacts_blocked, contacts_contacts, contacts_imported_contacts, imported_contact,
    input_contact, peer, peer_blocked, user, ApiMethodId, Contact, ContactCtor,
    ContactsBlockRequest, ContactsBlockResponse, ContactsBlocked, ContactsBlockedCtor,
    ContactsBlockedSliceCtor, ContactsContacts, ContactsContactsCtor,
    ContactsDeleteContactsRequest, ContactsDeleteContactsResponse, ContactsGetBlockedRequest,
    ContactsGetBlockedResponse, ContactsGetContactsRequest, ContactsGetContactsResponse,
    ContactsGetStatusesRequest, ContactsImportContactsRequest, ContactsImportContactsResponse,
    ContactsImportedContacts, ContactsImportedContactsCtor, ContactsUnblockRequest,
    ContactsUnblockResponse, ImportedContact, ImportedContactCtor, InputPeer, Peer, PeerBlocked,
    PeerBlockedCtor, PeerUserCtor, User, UserEmptyCtor,
};
use im_protocol::{server::rpc::RpcHandler, ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::{
    message_mutations::empty_updates_at, user_profile::extract_input_user_id,
    user_state_query_pending,
};
use crate::routing::{resolve_input_peer_with_default, MethodMeta};

/// Storage operations for the authenticated compatibility account.
pub trait ContactStore {
    /// Returns the account's contacts in repository order.
    fn list_contacts(&self, user_id: i64) -> ProtocolResult<Vec<i64>>;
    /// Checks whether an account has the given contact.
    fn has_contact(&self, user_id: i64, contact_id: i64) -> ProtocolResult<bool>;
    /// Adds contact IDs and returns the stored IDs.
    fn add_contacts(&self, user_id: i64, ids: Vec<i64>) -> ProtocolResult<Vec<i64>>;
    /// Removes the supplied contact IDs.
    fn remove_contacts(&self, user_id: i64, ids: Vec<i64>) -> ProtocolResult<()>;
    /// Sets the compatibility block state of one peer.
    fn set_blocked(&self, user_id: i64, target_id: i64, blocked: bool) -> ProtocolResult<()>;
    /// Lists blocked peer IDs in repository order.
    fn list_blocked(&self, user_id: i64) -> ProtocolResult<Vec<i64>>;
}

/// Repository-backed compatibility contact operations.
#[derive(Clone, Copy, Debug)]
pub enum ContactOperation {
    List,
    Import,
    Delete,
    Block,
    Unblock,
    ListBlocked,
}

/// Dispatches a native contact operation after reading the authenticated account.
pub fn handle_contacts(
    host: &impl ContactStore,
    operation: ContactOperation,
    context: &RpcContext,
    params: &[u8],
    clock: impl FnOnce() -> i64,
) -> ProtocolResult<Vec<u8>> {
    let caller = require_user_id(context)?;
    let app_id = context.app_id().filter(|id| *id > 0);
    tracing::debug!(
        caller,
        ?app_id,
        ?operation,
        "handling compatibility contacts"
    );
    match operation {
        ContactOperation::List => {
            decode::<ContactsGetContactsRequest>(params)?;
            list_contacts(host, caller)
        }
        ContactOperation::Import => import_contacts(host, caller, decode(params)?),
        ContactOperation::Delete => delete_contacts(host, caller, decode(params)?, clock),
        ContactOperation::Block => {
            let request = decode::<ContactsBlockRequest>(params)?;
            let target = block_target(request.id, caller, app_id, "contacts.block")?;
            host.set_blocked(caller, target, true)?;
            Ok(ContactsBlockResponse { result: true }.encode_to_vec())
        }
        ContactOperation::Unblock => {
            let request = decode::<ContactsUnblockRequest>(params)?;
            let target = block_target(request.id, caller, app_id, "contacts.unblock")?;
            host.set_blocked(caller, target, false)?;
            Ok(ContactsUnblockResponse { result: true }.encode_to_vec())
        }
        ContactOperation::ListBlocked => list_blocked(host, caller, app_id, decode(params)?, clock),
    }
}

/// Reads the account identity before any request decode or storage operation.
fn require_user_id(context: &RpcContext) -> ProtocolResult<i64> {
    context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))
}

/// Parses a compatibility request with the original decoding error shape.
fn decode<T: Message + Default>(params: &[u8]) -> ProtocolResult<T> {
    T::decode(params).map_err(|error| ProtocolError::DecodingError(error.to_string()))
}

/// Encodes compatibility lists without requiring profile storage.
fn empty_user(id: i64) -> User {
    User {
        kind: Some(user::Kind::UserEmpty(UserEmptyCtor { id })),
    }
}

/// Lists the account's stored contacts and checks the reverse relation of each.
fn list_contacts(host: &impl ContactStore, caller: i64) -> ProtocolResult<Vec<u8>> {
    let ids = host.list_contacts(caller)?;
    let contacts = ids
        .iter()
        .copied()
        .map(|id| Contact {
            kind: Some(contact::Kind::Contact(ContactCtor {
                user_id: id,
                mutual: host.has_contact(id, caller).unwrap_or(false),
            })),
        })
        .collect();
    let result = ContactsContactsCtor {
        saved_count: ids.len() as i32,
        contacts,
        users: ids.into_iter().map(empty_user).collect(),
    };
    Ok(ContactsGetContactsResponse {
        result: Some(ContactsContacts {
            kind: Some(contacts_contacts::Kind::ContactsContacts(result)),
        }),
    }
    .encode_to_vec())
}

/// Splits sorted, unique import IDs from entries returned in the retry list.
fn import_contacts(
    host: &impl ContactStore,
    caller: i64,
    request: ContactsImportContactsRequest,
) -> ProtocolResult<Vec<u8>> {
    let mut ids = BTreeSet::new();
    let mut retry_contacts = Vec::new();
    for input in request.contacts {
        let client_id = match input.kind {
            Some(input_contact::Kind::InputPhoneContact(contact)) => contact.client_id,
            None => 0,
        };
        if client_id > 0 {
            ids.insert(client_id);
        } else {
            retry_contacts.push(client_id);
        }
    }
    let stored = host.add_contacts(caller, ids.into_iter().collect())?;
    let imported = stored
        .iter()
        .copied()
        .map(|id| ImportedContact {
            kind: Some(imported_contact::Kind::ImportedContact(
                ImportedContactCtor {
                    user_id: id,
                    client_id: id,
                },
            )),
        })
        .collect();
    Ok(ContactsImportContactsResponse {
        result: Some(ContactsImportedContacts {
            kind: Some(contacts_imported_contacts::Kind::ContactsImportedContacts(
                ContactsImportedContactsCtor {
                    imported,
                    popular_invites: Vec::new(),
                    retry_contacts,
                    users: stored.into_iter().map(empty_user).collect(),
                },
            )),
        }),
    }
    .encode_to_vec())
}

/// Filters unusable selectors and acknowledges the completed native deletion.
fn delete_contacts(
    host: &impl ContactStore,
    caller: i64,
    request: ContactsDeleteContactsRequest,
    clock: impl FnOnce() -> i64,
) -> ProtocolResult<Vec<u8>> {
    let ids: Vec<_> = request
        .id
        .iter()
        .filter_map(extract_input_user_id)
        .filter(|id| *id > 0 && *id != caller)
        .collect();
    if !ids.is_empty() {
        host.remove_contacts(caller, ids)?;
    }
    Ok(ContactsDeleteContactsResponse {
        result: Some(empty_updates_at(clock())),
    }
    .encode_to_vec())
}

/// Resolves a block or unblock target while preserving method-specific validation errors.
fn block_target(
    input: Option<InputPeer>,
    caller: i64,
    app_id: Option<i64>,
    method: &str,
) -> ProtocolResult<i64> {
    let input = input.ok_or_else(|| ProtocolError::RpcError {
        code: 400,
        message: format!("missing peer for {method}"),
    })?;
    let (peer, is_channel) = resolve_input_peer_with_default(&input, caller, app_id)?;
    if is_channel {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: format!("{method} only supports user peer"),
        });
    }
    match peer.kind {
        Some(peer::Kind::PeerUser(user)) if user.user_id > 0 && user.user_id != caller => {
            Ok(user.user_id)
        }
        _ => Err(ProtocolError::RpcError {
            code: 400,
            message: format!("invalid user peer for {method}"),
        }),
    }
}

/// Projects a full or partial blocked-user page in repository order.
fn list_blocked(
    host: &impl ContactStore,
    caller: i64,
    app_id: Option<i64>,
    request: ContactsGetBlockedRequest,
    clock: impl FnOnce() -> i64,
) -> ProtocolResult<Vec<u8>> {
    let ids = host.list_blocked(caller)?;
    let offset = request.offset.max(0) as usize;
    let limit = request.limit.max(1) as usize;
    let page: Vec<_> = ids.iter().skip(offset).take(limit).copied().collect();
    let now = clock() as i32;
    let blocked: Vec<_> = page
        .iter()
        .copied()
        .map(|user_id| PeerBlocked {
            kind: Some(peer_blocked::Kind::PeerBlocked(PeerBlockedCtor {
                peer_id: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor { user_id, app_id })),
                }),
                date: now,
            })),
        })
        .collect();
    let users = page.into_iter().map(empty_user).collect();
    let kind = if offset + blocked.len() < ids.len() {
        contacts_blocked::Kind::ContactsBlockedSlice(ContactsBlockedSliceCtor {
            count: ids.len() as i32,
            blocked,
            chats: Vec::new(),
            users,
        })
    } else {
        contacts_blocked::Kind::ContactsBlocked(ContactsBlockedCtor {
            blocked,
            chats: Vec::new(),
            users,
        })
    };
    Ok(ContactsGetBlockedResponse {
        result: Some(ContactsBlocked { kind: Some(kind) }),
    }
    .encode_to_vec())
}

/// Rejects status lookups until a scoped status store is available.
#[derive(Default)]
pub struct ContactsGetStatusesHandler;

impl ContactsGetStatusesHandler {
    /// Creates the stateless compatibility handler.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for ContactsGetStatusesHandler {
    /// Preserves authentication and decoding before rejection.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        decode::<ContactsGetStatusesRequest>(params)?;
        Err(user_state_query_pending("contacts.getStatuses"))
    }

    /// Returns the registered method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsGetstatuses as i32
    }

    /// Returns the existing route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Native handlers supplied by the compatibility contacts host.
pub struct ContactHandlers {
    pub list: Box<dyn RpcHandler>,
    pub import: Box<dyn RpcHandler>,
    pub delete: Box<dyn RpcHandler>,
    pub block: Box<dyn RpcHandler>,
    pub unblock: Box<dyn RpcHandler>,
}

impl ContactHandlers {
    /// Builds the compatibility contacts group in its original order.
    pub fn entries(self) -> [(MethodMeta, Box<dyn RpcHandler>); 6] {
        use ApiMethodId::*;
        [
            (
                ApiContactsGetstatuses,
                "contacts.getStatuses",
                false,
                Box::new(ContactsGetStatusesHandler::new()) as Box<dyn RpcHandler>,
            ),
            (
                ApiContactsGetcontacts,
                "contacts.getContacts",
                false,
                self.list,
            ),
            (
                ApiContactsImportcontacts,
                "contacts.importContacts",
                true,
                self.import,
            ),
            (
                ApiContactsDeletecontacts,
                "contacts.deleteContacts",
                true,
                self.delete,
            ),
            (ApiContactsBlock, "contacts.block", true, self.block),
            (ApiContactsUnblock, "contacts.unblock", true, self.unblock),
        ]
        .map(|(id, name, mutating, handler)| (contact_meta(id, name, mutating), handler))
    }
}

/// Builds the blocked-list entry at its existing position in the account catalog.
pub fn blocked_entry(handler: Box<dyn RpcHandler>) -> (MethodMeta, Box<dyn RpcHandler>) {
    (
        contact_meta(
            ApiMethodId::ApiContactsGetblocked,
            "contacts.getBlocked",
            false,
        ),
        handler,
    )
}

/// Marks a contact entry as requiring authenticated account context.
fn contact_meta(id: ApiMethodId, name: &str, mutating: bool) -> MethodMeta {
    MethodMeta {
        method_id: id as i32,
        name: name.into(),
        mutating,
        requires_auth: true,
        revoke_time_limit: None,
    }
}

#[cfg(test)]
mod tests;
