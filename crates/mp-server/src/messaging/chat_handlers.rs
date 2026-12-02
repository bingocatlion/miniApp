//! Platform registration for shared compatibility chat mutations.

use std::sync::Arc;

use mp_im::protocol::legacy_chat::mutation_handlers;
pub use mp_im::protocol::legacy_chat::CreateChatHandler;

use super::gateway::method_registry::MethodRegistry;
use crate::repository::chat_channel_traits::{ChatParticipantRepository, ChatRepository};

/// Preserves the registration interface of existing compatibility callers.
pub fn register_chat_handlers(
    registry: &mut MethodRegistry,
    _chat_repo: Arc<dyn ChatRepository>,
    _participant_repo: Arc<dyn ChatParticipantRepository>,
) {
    register_legacy_chat_routes(registry);
}

/// Attaches the shared group routes to the platform catalog.
pub(super) fn register_legacy_chat_routes(registry: &mut MethodRegistry) {
    for (meta, handler) in mutation_handlers() {
        registry.register(meta, handler);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messaging::gateway::{
        audit::GatewayAuditLogger,
        rate_limiter::{RateLimitConfig, RateLimiter},
    };
    use chrono::Utc;
    use im_protocol::{protocol::ApiMethodId, server::rpc::RpcHandler, ProtocolError, RpcContext};

    fn build_context(user_id: i64) -> RpcContext {
        RpcContext::builder()
            .connection_id("test-conn".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(user_id))
            .request_id(1)
            .method_id(0)
            .timestamp(Utc::now().timestamp())
            .build()
    }

    #[test]
    fn chat_mutations_are_fixed_routes_and_fail_closed() {
        let context = build_context(100);
        let create = CreateChatHandler;
        let error = create
            .handle(&context, &[0xff])
            .expect_err("create must not decode before atomicity is available");
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 501, message }
                if message == "CHAT_CREATION_ATOMICITY_PENDING"
        ));

        for (method_id, method_name) in [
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
        ] {
            let (_, handler) = mutation_handlers()
                .into_iter()
                .find(|(meta, _)| meta.name == method_name)
                .expect("legacy chat mutation is registered");
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "chat mutation must not decode or write before its state service exists",
            );
            assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
        }
    }

    /// The platform catalog authenticates each shared group route before dispatch.
    #[test]
    fn registered_chat_mutations_check_authentication_before_returning_the_legacy_status() {
        let mut registry = MethodRegistry::new(
            Arc::new(RateLimiter::new(RateLimitConfig::default())),
            Arc::new(GatewayAuditLogger::new()),
        );
        register_legacy_chat_routes(&mut registry);
        assert_eq!(registry.method_ids().len(), 7);
        let anonymous = RpcContext::builder()
            .connection_id("anonymous-chat-contract".into())
            .session_id(1)
            .device_id(1)
            .request_id(1)
            .method_id(0)
            .build();
        let signed_in = build_context(100);
        for method_id in registry.method_ids() {
            assert!(matches!(
                registry.handle_request(&anonymous, method_id, &[0xff]),
                Err(ProtocolError::AuthenticationFailed(_))
            ));
            assert!(matches!(
                registry.handle_request(&signed_in, method_id, &[0xff]),
                Err(ProtocolError::RpcError { code: 501, .. })
            ));
        }
    }
}
