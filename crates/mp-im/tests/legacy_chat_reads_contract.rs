#![cfg(feature = "server")]

use im_protocol::protocol::{
    chat, messages_chats, Chat, ChatCtor, MessagesGetChatsRequest, MessagesGetChatsResponse,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use mp_im::routing::chat_details::{
    read_chat_batch, read_full_chat, FullChatMember, FullChatReadHost, FullChatRecord,
};
use mp_im::routing::tenant_scope::AuthenticatedAppScope;
use prost::Message;

/// Builds a connection scoped to one application and account.
fn context() -> RpcContext {
    RpcContext::builder()
        .connection_id("legacy-chat-reads".into())
        .session_id(1)
        .device_id(2)
        .user_id(Some(42))
        .app_id(Some(411))
        .tenant_id(Some("a3bf431c-dc92-4913-a8ad-3d77098e39a6".into()))
        .request_id(1)
        .method_id(1)
        .build()
}

#[test]
fn should_preserve_request_order_when_only_visible_chats_are_returned() {
    // given
    let params = MessagesGetChatsRequest {
        id: vec![713, 712, -4, 711, 713, 999],
    }
    .encode_to_vec();

    // when
    let bytes = read_chat_batch(
        &context(),
        &params,
        |app_id, caller_id| {
            assert_eq!((app_id, caller_id), (411, 42));
            Ok(vec![(711, true), (712, false), (-4, true), (713, true)])
        },
        |(id, visible)| visible.then_some(*id),
        |(id, _)| Chat {
            kind: Some(chat::Kind::Chat(ChatCtor {
                id: *id,
                ..Default::default()
            })),
        },
    )
    .unwrap();

    // then
    let result = MessagesGetChatsResponse::decode(bytes.as_slice())
        .unwrap()
        .result
        .unwrap();
    let Some(messages_chats::Kind::MessagesChats(page)) = result.kind else {
        panic!("expected chat batch");
    };
    let ids: Vec<_> = page
        .chats
        .into_iter()
        .map(|item| match item.kind {
            Some(chat::Kind::Chat(chat)) => chat.id,
            _ => panic!("expected group summary"),
        })
        .collect();
    assert_eq!(ids, [713, 711]);
}

/// Rejects the tenant binding and detects any premature group access.
struct UnmappedChatHost;

impl FullChatReadHost for UnmappedChatHost {
    fn require_tenant_app(&self, scope: AuthenticatedAppScope) -> ProtocolResult<()> {
        assert_eq!((scope.app_id, scope.caller_id), (411, 42));
        assert_eq!(
            scope.tenant_id.to_string(),
            "a3bf431c-dc92-4913-a8ad-3d77098e39a6"
        );
        Err(ProtocolError::AuthenticationFailed(
            "TENANT_APP_SCOPE_MISMATCH".into(),
        ))
    }

    fn is_member(&self, _scope: AuthenticatedAppScope, _chat_id: i64) -> ProtocolResult<bool> {
        panic!("unmapped tenant must not check group membership")
    }

    fn read_chat(
        &self,
        _scope: AuthenticatedAppScope,
        _chat_id: i64,
    ) -> ProtocolResult<Option<FullChatRecord>> {
        panic!("unmapped tenant must not read group details")
    }

    fn read_members(
        &self,
        _scope: AuthenticatedAppScope,
        _chat_id: i64,
    ) -> ProtocolResult<Vec<FullChatMember>> {
        panic!("unmapped tenant must not read group roster")
    }
}

#[test]
fn should_reject_unmapped_tenant_before_decoding_chat_details() {
    // given
    let malformed_params = [0xff];

    // when
    let result = read_full_chat(&UnmappedChatHost, &context(), &malformed_params);

    // then
    assert!(
        matches!(result, Err(ProtocolError::AuthenticationFailed(reason)) if reason == "TENANT_APP_SCOPE_MISMATCH")
    );
}
