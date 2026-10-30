//! Chat (≤200人群组) RPC 处理器
//!
//! 实现设计文档 §5 群聊核心方法，写扩散模型。
//! 所有 handler 遵循 im-protocol `RpcHandler` trait，由 `MethodRegistry` 网关层统一调度。

use std::sync::Arc;
use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::ApiMethodId;
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;

use crate::repository::chat_channel_traits::*;

// ============================================================================
// messages.createChat
// ============================================================================

pub struct CreateChatHandler;

impl RpcHandler for CreateChatHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _ = (context, params);
        Err(ProtocolError::RpcError {
            code: 501,
            message: "CHAT_CREATION_ATOMICITY_PENDING".to_string(),
        })
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesCreatechat as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Rejects legacy Chat mutations until their shared state service is complete.
struct ChatMutationNotImplementedHandler {
    method_id: i32,
    method_name: &'static str,
}

impl RpcHandler for ChatMutationNotImplementedHandler {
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

// ============================================================================
// 注册辅助
// ============================================================================

use super::gateway::method_registry::{MethodMeta, MethodRegistry};

pub fn register_chat_handlers(
    registry: &mut MethodRegistry,
    _chat_repo: Arc<dyn ChatRepository>,
    _participant_repo: Arc<dyn ChatParticipantRepository>,
) {
    let methods: Vec<(MethodMeta, Box<dyn RpcHandler>)> = vec![
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesCreatechat as i32,
                name: "messages.createChat".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(CreateChatHandler),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesAddchatuser as i32,
                name: "messages.addChatUser".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChatMutationNotImplementedHandler {
                method_id: ApiMethodId::ApiMessagesAddchatuser as i32,
                method_name: "messages.addChatUser",
            }),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesDeletechatuser as i32,
                name: "messages.deleteChatUser".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChatMutationNotImplementedHandler {
                method_id: ApiMethodId::ApiMessagesDeletechatuser as i32,
                method_name: "messages.deleteChatUser",
            }),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesEditchattitle as i32,
                name: "messages.editChatTitle".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChatMutationNotImplementedHandler {
                method_id: ApiMethodId::ApiMessagesEditchattitle as i32,
                method_name: "messages.editChatTitle",
            }),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesEditchatabout as i32,
                name: "messages.editChatAbout".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChatMutationNotImplementedHandler {
                method_id: ApiMethodId::ApiMessagesEditchatabout as i32,
                method_name: "messages.editChatAbout",
            }),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesEditchatadmin as i32,
                name: "messages.editChatAdmin".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChatMutationNotImplementedHandler {
                method_id: ApiMethodId::ApiMessagesEditchatadmin as i32,
                method_name: "messages.editChatAdmin",
            }),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesDeletechat as i32,
                name: "messages.deleteChat".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChatMutationNotImplementedHandler {
                method_id: ApiMethodId::ApiMessagesDeletechat as i32,
                method_name: "messages.deleteChat",
            }),
        ),
    ];

    for (meta, handler) in methods {
        registry.register(meta, handler);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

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
            let handler = ChatMutationNotImplementedHandler {
                method_id: method_id as i32,
                method_name,
            };
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "chat mutation must not decode or write before its state service exists",
            );
            assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
        }
    }
}
