//! Compatibility contact adapters for the host's asynchronous repository.

use super::*;
use mp_im::protocol::contacts::{handle_contacts, ContactOperation, ContactStore};

/// Bridges the legacy protocol's synchronous operations to the native contact repository.
struct ContactAccess<'a>(&'a dyn ContactRepository);

impl ContactStore for ContactAccess<'_> {
    /// Loads ordered contact IDs for the authenticated account.
    fn list_contacts(&self, user_id: i64) -> ProtocolResult<Vec<i64>> {
        block_on_repo(self.0.get_contacts(user_id))
    }

    /// Checks the reverse relation used by the compatibility mutual flag.
    fn has_contact(&self, user_id: i64, contact_id: i64) -> ProtocolResult<bool> {
        block_on_repo(self.0.has_contact(user_id, contact_id))
    }

    /// Imports the shared handler's selected compatibility IDs.
    fn add_contacts(&self, user_id: i64, ids: Vec<i64>) -> ProtocolResult<Vec<i64>> {
        block_on_repo(self.0.add_contacts(user_id, ids))
    }

    /// Removes the contact IDs selected by the shared handler.
    fn remove_contacts(&self, user_id: i64, ids: Vec<i64>) -> ProtocolResult<()> {
        block_on_repo(self.0.remove_contacts(user_id, ids))
    }

    /// Updates exactly the requested blocked user through the original persistence API.
    fn set_blocked(&self, user_id: i64, target_id: i64, blocked: bool) -> ProtocolResult<()> {
        if blocked {
            block_on_repo(self.0.block_users(user_id, vec![target_id]))?;
        } else {
            block_on_repo(self.0.unblock_users(user_id, vec![target_id]))?;
        }
        Ok(())
    }

    /// Loads blocked users in the native repository's order.
    fn list_blocked(&self, user_id: i64) -> ProtocolResult<Vec<i64>> {
        block_on_repo(self.0.get_blocked_users(user_id))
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
    /// Delegates request and response handling to the shared contacts protocol.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        handle_contacts(
            &ContactAccess(&*self.contact_repo),
            ContactOperation::List,
            context,
            params,
            || chrono::Utc::now().timestamp(),
        )
    }

    /// Returns the registered compatibility method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsGetcontacts as i32
    }

    /// Preserves the existing route deadline.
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
    /// Delegates request and response handling to the shared contacts protocol.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        handle_contacts(
            &ContactAccess(&*self.contact_repo),
            ContactOperation::Import,
            context,
            params,
            || chrono::Utc::now().timestamp(),
        )
    }

    /// Returns the registered compatibility method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsImportcontacts as i32
    }

    /// Preserves the existing route deadline.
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
    /// Delegates request and response handling to the shared contacts protocol.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        handle_contacts(
            &ContactAccess(&*self.contact_repo),
            ContactOperation::Delete,
            context,
            params,
            || chrono::Utc::now().timestamp(),
        )
    }

    /// Returns the registered compatibility method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsDeletecontacts as i32
    }

    /// Preserves the existing route deadline.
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
    /// Delegates request and response handling to the shared contacts protocol.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        handle_contacts(
            &ContactAccess(&*self.contact_repo),
            ContactOperation::Block,
            context,
            params,
            || chrono::Utc::now().timestamp(),
        )
    }

    /// Returns the registered compatibility method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsBlock as i32
    }

    /// Preserves the existing route deadline.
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
    /// Delegates request and response handling to the shared contacts protocol.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        handle_contacts(
            &ContactAccess(&*self.contact_repo),
            ContactOperation::Unblock,
            context,
            params,
            || chrono::Utc::now().timestamp(),
        )
    }

    /// Returns the registered compatibility method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsUnblock as i32
    }

    /// Preserves the existing route deadline.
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
    /// Delegates request and response handling to the shared contacts protocol.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        handle_contacts(
            &ContactAccess(&*self.contact_repo),
            ContactOperation::ListBlocked,
            context,
            params,
            || chrono::Utc::now().timestamp(),
        )
    }

    /// Returns the registered compatibility method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsGetblocked as i32
    }

    /// Preserves the existing route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}
