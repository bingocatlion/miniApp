use std::sync::Arc;
use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::ApiMethodId;
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;

use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::protocol_id_allocator::ProtocolIdAllocator;
use crate::repository::chat_channel_traits::ContactRepository;
use crate::repository::traits::UserRepository;

use super::gateway::method_registry::{MethodMeta, MethodRegistry};

struct ContactsUsersNotImplementedHandler {
    method_id: i32,
    method_name: &'static str,
}

impl ContactsUsersNotImplementedHandler {
    fn new(method_id: i32, method_name: &'static str) -> Self {
        Self {
            method_id,
            method_name,
        }
    }
}

impl RpcHandler for ContactsUsersNotImplementedHandler {
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::RpcError {
            code: 501,
            message: format!("{} not implemented", self.method_name),
        })
    }

    fn method_id(&self) -> i32 {
        self.method_id
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub fn register_contacts_users_handlers(
    registry: &mut MethodRegistry,
    _contact_repo: Arc<dyn ContactRepository>,
    _user_repo: Arc<dyn UserRepository>,
    _connection_manager: Arc<ConnectionManager>,
    _protocol_id_allocator: Arc<ProtocolIdAllocator>,
) {
    let methods: Vec<(i32, &'static str, bool)> = vec![
        (
            ApiMethodId::ApiContactsAcceptcontact as i32,
            "contacts.acceptContact",
            true,
        ),
        (
            ApiMethodId::ApiContactsAddcontact as i32,
            "contacts.addContact",
            true,
        ),
        (
            ApiMethodId::ApiContactsBlockfromreplies as i32,
            "contacts.blockFromReplies",
            true,
        ),
        (
            ApiMethodId::ApiContactsDeletebyphones as i32,
            "contacts.deleteByPhones",
            true,
        ),
        (
            ApiMethodId::ApiContactsEditclosefriends as i32,
            "contacts.editCloseFriends",
            true,
        ),
        (
            ApiMethodId::ApiContactsExportcontacttoken as i32,
            "contacts.exportContactToken",
            false,
        ),
        (
            ApiMethodId::ApiContactsGetbirthdays as i32,
            "contacts.getBirthdays",
            false,
        ),
        (
            ApiMethodId::ApiContactsGetcontactids as i32,
            "contacts.getContactIDs",
            false,
        ),
        (
            ApiMethodId::ApiContactsGetlocated as i32,
            "contacts.getLocated",
            false,
        ),
        (
            ApiMethodId::ApiContactsGetsaved as i32,
            "contacts.getSaved",
            false,
        ),
        (
            ApiMethodId::ApiContactsGetsponsoredpeers as i32,
            "contacts.getSponsoredPeers",
            false,
        ),
        (
            ApiMethodId::ApiContactsGettoppeers as i32,
            "contacts.getTopPeers",
            false,
        ),
        (
            ApiMethodId::ApiContactsImportcontacttoken as i32,
            "contacts.importContactToken",
            true,
        ),
        (
            ApiMethodId::ApiContactsResetsaved as i32,
            "contacts.resetSaved",
            true,
        ),
        (
            ApiMethodId::ApiContactsResettoppeerrating as i32,
            "contacts.resetTopPeerRating",
            true,
        ),
        (
            ApiMethodId::ApiContactsResolvephone as i32,
            "contacts.resolvePhone",
            false,
        ),
        (
            ApiMethodId::ApiContactsResolveusername as i32,
            "contacts.resolveUsername",
            false,
        ),
        (
            ApiMethodId::ApiContactsSearch as i32,
            "contacts.search",
            false,
        ),
        (
            ApiMethodId::ApiContactsSetblocked as i32,
            "contacts.setBlocked",
            true,
        ),
        (
            ApiMethodId::ApiContactsToggletoppeers as i32,
            "contacts.toggleTopPeers",
            true,
        ),
        (
            ApiMethodId::ApiContactsUpdatecontactnote as i32,
            "contacts.updateContactNote",
            true,
        ),
        (
            ApiMethodId::ApiUsersGetrequirementstocontact as i32,
            "users.getRequirementsToContact",
            false,
        ),
        (
            ApiMethodId::ApiUsersGetsavedmusic as i32,
            "users.getSavedMusic",
            false,
        ),
        (
            ApiMethodId::ApiUsersGetsavedmusicbyid as i32,
            "users.getSavedMusicByID",
            false,
        ),
        (
            ApiMethodId::ApiUsersGetusers as i32,
            "users.getUsers",
            false,
        ),
        (
            ApiMethodId::ApiUsersSetsecurevalueerrors as i32,
            "users.setSecureValueErrors",
            true,
        ),
        (
            ApiMethodId::ApiUsersSuggestbirthday as i32,
            "users.suggestBirthday",
            true,
        ),
    ];

    for (method_id, method_name, mutating) in methods {
        registry.register(
            MethodMeta {
                method_id,
                name: method_name.to_string(),
                mutating,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ContactsUsersNotImplementedHandler::new(
                method_id,
                method_name,
            )),
        );
    }
}

#[cfg(test)]
mod tests {
    use prost::Message;

    use super::*;

    fn test_context(method_id: i32) -> RpcContext {
        RpcContext::builder()
            .connection_id("contacts-users-test".to_string())
            .session_id(1)
            .device_id(1)
            .request_id(1)
            .method_id(method_id)
            .build()
    }

    #[test]
    fn contacts_unimplemented_handler_preserves_fixed_wire_method_id() {
        let handler = ContactsUsersNotImplementedHandler::new(
            ApiMethodId::ApiContactsGetcontactids as i32,
            "contacts.getContactIDs",
        );

        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiContactsGetcontactids as i32
        );
        assert!(matches!(
            handler.handle(&test_context(handler.method_id()), &[]),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }

    #[test]
    fn users_unimplemented_handler_rejects_even_decodable_requests() {
        let handler = ContactsUsersNotImplementedHandler::new(
            ApiMethodId::ApiUsersGetusers as i32,
            "users.getUsers",
        );
        let payload = im_protocol::protocol::UsersGetUsersRequest { id: vec![] }.encode_to_vec();

        assert!(matches!(
            handler.handle(&test_context(handler.method_id()), &payload),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }
}
