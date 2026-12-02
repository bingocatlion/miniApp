//! Registration for fixed compatibility chat mutation routes.

use std::time::Duration;

use im_protocol::{
    protocol::ApiMethodId, server::rpc::RpcHandler, ProtocolError, ProtocolResult, RpcContext,
};

use crate::routing::MethodMeta;

/// Keeps the existing atomicity guard for the legacy chat creation route.
pub struct CreateChatHandler;

impl RpcHandler for CreateChatHandler {
    /// Refuses creation until chat and initial membership can be committed together.
    fn handle(&self, _: &RpcContext, _: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::RpcError {
            code: 501,
            message: "CHAT_CREATION_ATOMICITY_PENDING".into(),
        })
    }

    /// Returns the legacy wire identifier for chat creation.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesCreatechat as i32
    }

    /// Preserves the current route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Rejects a mutation whose compatibility implementation is unavailable.
struct UnsupportedMutation {
    id: ApiMethodId,
    wire_name: &'static str,
}

impl RpcHandler for UnsupportedMutation {
    /// Returns the route's compatibility response without decoding the request.
    fn handle(&self, _: &RpcContext, _: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::RpcError {
            code: 501,
            message: format!("{} not implemented", self.wire_name),
        })
    }

    /// Returns the original method identifier.
    fn method_id(&self) -> i32 {
        self.id as i32
    }

    /// Preserves the compatibility mutation deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Builds the fixed compatibility routes in their established registration order.
pub fn mutation_handlers() -> Vec<(MethodMeta, Box<dyn RpcHandler>)> {
    let mut handlers = vec![registered("messages.createChat", CreateChatHandler)];
    let unsupported = [
        (ApiMethodId::ApiMessagesAddchatuser, "messages.addChatUser"),
        (
            ApiMethodId::ApiMessagesDeletechatuser,
            "messages.deleteChatUser",
        ),
        (
            ApiMethodId::ApiMessagesEditchattitle,
            "messages.editChatTitle",
        ),
        (
            ApiMethodId::ApiMessagesEditchatabout,
            "messages.editChatAbout",
        ),
        (
            ApiMethodId::ApiMessagesEditchatadmin,
            "messages.editChatAdmin",
        ),
        (ApiMethodId::ApiMessagesDeletechat, "messages.deleteChat"),
    ];
    handlers.extend(
        unsupported
            .into_iter()
            .map(|(id, wire_name)| registered(wire_name, UnsupportedMutation { id, wire_name })),
    );
    handlers
}

/// Marks each fixed mutation as authenticated and auditable.
fn registered(name: &str, handler: impl RpcHandler + 'static) -> (MethodMeta, Box<dyn RpcHandler>) {
    let metadata = MethodMeta {
        method_id: handler.method_id(),
        name: name.into(),
        mutating: true,
        requires_auth: true,
        revoke_time_limit: None,
    };
    (metadata, Box::new(handler))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An embedding host can assemble every legacy route with the original auth and failure policy.
    #[test]
    fn should_assemble_fixed_chat_routes_with_stable_order_and_policy() {
        let expected = [
            (ApiMethodId::ApiMessagesCreatechat, "messages.createChat"),
            (ApiMethodId::ApiMessagesAddchatuser, "messages.addChatUser"),
            (
                ApiMethodId::ApiMessagesDeletechatuser,
                "messages.deleteChatUser",
            ),
            (
                ApiMethodId::ApiMessagesEditchattitle,
                "messages.editChatTitle",
            ),
            (
                ApiMethodId::ApiMessagesEditchatabout,
                "messages.editChatAbout",
            ),
            (
                ApiMethodId::ApiMessagesEditchatadmin,
                "messages.editChatAdmin",
            ),
            (ApiMethodId::ApiMessagesDeletechat, "messages.deleteChat"),
        ];
        let entries = mutation_handlers();
        assert_eq!(entries.len(), expected.len());
        for ((metadata, handler), (method, wire_name)) in entries.into_iter().zip(expected) {
            let method_id = method as i32;
            assert_eq!(metadata.method_id, method_id);
            assert_eq!(handler.method_id(), method_id);
            assert_eq!(metadata.name, wire_name);
            assert!(metadata.requires_auth && metadata.mutating);
            assert_eq!(metadata.revoke_time_limit, None);

            let (seconds, reason) = if method == ApiMethodId::ApiMessagesCreatechat {
                (10, "CHAT_CREATION_ATOMICITY_PENDING".into())
            } else {
                (5, format!("{wire_name} not implemented"))
            };
            assert_eq!(handler.timeout(), Duration::from_secs(seconds));
            let context = RpcContext::builder()
                .connection_id("legacy-chat-contract".into())
                .session_id(1)
                .device_id(2)
                .user_id(Some(3))
                .app_id(Some(4))
                .request_id(5)
                .method_id(method_id)
                .build();
            assert!(matches!(
                handler.handle(&context, &[0xff]),
                Err(ProtocolError::RpcError { code: 501, message }) if message == reason
            ));
        }
    }
}
