use std::cell::Cell;
use std::time::Duration;

use im_protocol::protocol::{
    uk_updates, ApiMethodId, InputPeer, MessagesUpdatePinnedMessageRequest,
    MessagesUpdatePinnedMessageResponse,
};
use im_protocol::ProtocolError;
use prost::Message;

use super::*;

struct Delete;

impl RpcHandler for Delete {
    /// Makes the injected delete handler identifiable in the catalog.
    fn handle(&self, _: &RpcContext, _: &[u8]) -> ProtocolResult<Vec<u8>> {
        Ok(vec![42])
    }

    /// Returns the deletion method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesDeletemessages as i32
    }

    /// Preserves the host's deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(7)
    }
}

struct Pin;

impl RpcHandler for Pin {
    /// Uses the shared pin workflow with a local audit callback and clock.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let audited = Cell::new(false);
        update_pinned_message(
            context,
            params,
            |event| {
                assert_eq!(
                    event,
                    PinAudit {
                        caller_id: 42,
                        message_id: 72,
                        unpin: false,
                        silent: true
                    }
                );
                audited.set(true);
            },
            || {
                assert!(audited.get());
                1234
            },
        )
    }

    /// Returns the pin method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesUpdatepinnedmessage as i32
    }

    /// Preserves the host's deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(7)
    }
}

/// Checks fixed write availability, binding order, and the pin audit and empty Updates response.
#[test]
fn should_keep_the_compatibility_message_mutation_catalog_and_pin_receipt() {
    use ApiMethodId::*;
    let entries = message_mutation_entries(Box::new(Delete), Box::new(Pin));
    let expected = [
        (
            ApiMessagesDeletemessages,
            "messages.deleteMessages",
            7,
            Some(120),
        ),
        (ApiMessagesEditmessage, "messages.editMessage", 5, None),
        (
            ApiMessagesUpdatepinnedmessage,
            "messages.updatePinnedMessage",
            7,
            None,
        ),
        (ApiMessagesSendreaction, "messages.sendReaction", 5, None),
    ];
    for ((meta, handler), (id, name, timeout, revoke_time_limit)) in entries.iter().zip(expected) {
        assert_eq!(meta.method_id, id as i32);
        assert_eq!(handler.method_id(), id as i32);
        assert_eq!(meta.name, name);
        assert_eq!(meta.revoke_time_limit, revoke_time_limit);
        assert!(meta.requires_auth && meta.mutating);
        assert_eq!(handler.timeout(), Duration::from_secs(timeout));
        let context = RpcContext::builder()
            .connection_id("message-mutations".into())
            .session_id(1)
            .request_id(1)
            .method_id(id as i32)
            .device_id(1)
            .app_id(Some(401))
            .user_id(Some(42))
            .build();
        match id {
            ApiMessagesDeletemessages => assert_eq!(handler.handle(&context, &[]).unwrap(), [42]),
            ApiMessagesUpdatepinnedmessage => {
                assert!(
                    matches!(handler.handle(&context, &[]), Err(ProtocolError::RpcError { code: 400, message })
                    if message == "message id must be positive")
                );
                let request = MessagesUpdatePinnedMessageRequest {
                    silent: Some(true),
                    peer: Some(InputPeer { kind: None }),
                    id: 72,
                    ..Default::default()
                };
                let bytes = handler.handle(&context, &request.encode_to_vec()).unwrap();
                let response =
                    MessagesUpdatePinnedMessageResponse::decode(bytes.as_slice()).unwrap();
                assert!(
                    matches!(response.result.unwrap().kind, Some(uk_updates::Kind::Updates(updates))
                    if updates.date == 1234 && updates.seq == 0 && updates.updates.is_empty()
                        && updates.chats.is_empty() && updates.users.is_empty())
                );
            }
            _ => assert!(matches!(handler.handle(&context, &[0xff]),
                Err(ProtocolError::RpcError { code: 501, message }) if message == format!("{name} not implemented"))),
        }
    }
}
