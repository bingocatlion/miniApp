use super::*;
use im_protocol::protocol::{
    input_message, messages_messages, uk_message, ApiMethodId, InputMessage, InputMessageIdCtor,
    MessageEmptyCtor, MessagesGetMessagesRequest, MessagesGetMessagesResponse,
};
use prost::Message;

/// Creates a wire message with an ID that can be verified in the result order.
fn message(id: i32) -> UkMessage {
    UkMessage {
        kind: Some(uk_message::Kind::MessageEmpty(MessageEmptyCtor {
            id,
            ..Default::default()
        })),
    }
}

#[test]
fn should_fill_only_missing_ids_and_preserve_order_within_connected_application() {
    // given
    let scope = MessageLookupScope {
        app_id: 9,
        user_id: 42,
    };
    let context = RpcContext::builder()
        .connection_id("message-lookup".into())
        .session_id(1)
        .device_id(5)
        .user_id(Some(scope.user_id))
        .app_id(Some(scope.app_id))
        .request_id(1)
        .method_id(ApiMethodId::ApiMessagesGetmessages as i32)
        .build();
    let request = MessagesGetMessagesRequest {
        id: [77, 54, 77, 12]
            .into_iter()
            .map(|id| InputMessage {
                kind: Some(input_message::Kind::InputMessageId(InputMessageIdCtor {
                    id,
                })),
            })
            .collect(),
    };

    // when
    let response = get_messages(
        &context,
        &request.encode_to_vec(),
        |target, ids| {
            assert_eq!(target, scope);
            assert_eq!(ids, [77, 54, 12]);
            Ok(HashMap::from([(54, message(54))]))
        },
        |target, ids| {
            assert_eq!(target, scope);
            assert_eq!(ids, [77, 12]);
            Ok(HashMap::from([(77, message(77)), (54, message(99))]))
        },
    )
    .unwrap();

    // then
    let response = MessagesGetMessagesResponse::decode(response.as_slice()).unwrap();
    let Some(messages_messages::Kind::MessagesMessages(result)) =
        response.result.and_then(|value| value.kind)
    else {
        panic!("expected a compatibility messages response");
    };
    assert_eq!(result.messages, [message(77), message(54)]);
}
