use std::time::Duration;

use im_protocol::protocol::{
    input_peer, received_notify_message, ApiMethodId, InputPeer, InputPeerUserCtor,
    MessagesReadMentionsRequest, MessagesReceivedMessagesRequest, MessagesReceivedMessagesResponse,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::*;

struct NativeHandler(ApiMethodId);

impl RpcHandler for NativeHandler {
    /// Distinguishes each native callback in the registry contract.
    fn handle(&self, _: &RpcContext, _: &[u8]) -> ProtocolResult<Vec<u8>> {
        Ok(self.method_id().to_le_bytes().into())
    }

    /// Keeps the native route ID.
    fn method_id(&self) -> i32 {
        self.0 as i32
    }

    /// Makes the host deadline distinguishable from the fixed handlers.
    fn timeout(&self) -> Duration {
        Duration::from_secs(7)
    }
}

/// Exercises the exported catalog with native callbacks and both fixed handlers.
#[test]
fn should_assemble_compatibility_read_state_routes_with_their_original_behavior() {
    use ApiMethodId::*;
    let entries = MessageReadStateHandlers {
        discussion_message: Box::new(NativeHandler(ApiMessagesGetdiscussionmessage)),
        read_discussion: Box::new(NativeHandler(ApiMessagesReaddiscussion)),
        full_chat: Box::new(NativeHandler(ApiMessagesGetfullchat)),
        read_history: Box::new(NativeHandler(ApiMessagesReadhistory)),
        read_contents: Box::new(NativeHandler(ApiMessagesReadmessagecontents)),
        typing: Box::new(NativeHandler(ApiMessagesSettyping)),
    }
    .entries();
    let expected = [
        (
            ApiMessagesGetdiscussionmessage,
            "messages.getDiscussionMessage",
            false,
        ),
        (ApiMessagesReaddiscussion, "messages.readDiscussion", true),
        (ApiMessagesReadmentions, "messages.readMentions", true),
        (ApiMessagesGetfullchat, "messages.getFullChat", false),
        (ApiMessagesReadhistory, "messages.readHistory", true),
        (
            ApiMessagesReceivedmessages,
            "messages.receivedMessages",
            true,
        ),
        (
            ApiMessagesReadmessagecontents,
            "messages.readMessageContents",
            true,
        ),
        (ApiMessagesSettyping, "messages.setTyping", true),
    ];

    for ((meta, handler), (id, name, mutating)) in entries.iter().zip(expected) {
        assert_eq!(meta.method_id, id as i32);
        assert_eq!(handler.method_id(), id as i32);
        assert_eq!(meta.name, name);
        assert_eq!(meta.mutating, mutating);
        assert!(meta.requires_auth);
        assert_eq!(meta.revoke_time_limit, None);
        let context = RpcContext::builder()
            .connection_id("compatibility-read".into())
            .session_id(1)
            .request_id(1)
            .method_id(id as i32)
            .device_id(2)
            .user_id(Some(42))
            .app_id(Some(401))
            .build();
        match id {
            ApiMessagesReadmentions => {
                assert_eq!(handler.timeout(), Duration::from_secs(10));
                let request = MessagesReadMentionsRequest {
                    peer: Some(InputPeer {
                        kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                            user_id: 43,
                            ..Default::default()
                        })),
                    }),
                    ..Default::default()
                };
                let error = handler
                    .handle(&context, &request.encode_to_vec())
                    .unwrap_err();
                assert!(
                    matches!(error, ProtocolError::RpcError { code: 501, message }
                    if message == "messages.readMentions user state mutation is not implemented")
                );
            }
            ApiMessagesReceivedmessages => {
                assert_eq!(handler.timeout(), Duration::from_secs(10));
                let request = MessagesReceivedMessagesRequest { max_id: 91 };
                let data = handler.handle(&context, &request.encode_to_vec()).unwrap();
                let response = MessagesReceivedMessagesResponse::decode(data.as_slice()).unwrap();
                assert_eq!(response.result.len(), 1);
                assert!(matches!(&response.result[0].kind,
                    Some(received_notify_message::Kind::ReceivedNotifyMessage(receipt))
                        if receipt.id == 91 && receipt.flags == 0));
                assert!(matches!(
                    handler.handle(&context, &[]),
                    Err(ProtocolError::RpcError { code: 400, .. })
                ));
            }
            _ => {
                assert_eq!(handler.timeout(), Duration::from_secs(7));
                assert_eq!(
                    handler.handle(&context, &[]).unwrap(),
                    (id as i32).to_le_bytes()
                );
            }
        }
    }
}
