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

/// Both passes share membership reads and project only visible rows in request order.
#[test]
fn should_share_scoped_memberships_across_recent_and_indexed_lookup() {
    use im_protocol::protocol::{PeerChatCtor, PeerUserCtor};
    use std::cell::RefCell;

    #[derive(Default)]
    struct Host(RefCell<Vec<&'static str>>);

    impl MessageLookupHost for Host {
        type Row = (i32, i64, Peer);

        /// Makes the recent sender an actor of both an allowed and a departed chat.
        fn recent_account(
            &self,
            scope: MessageLookupScope,
            limit: u32,
        ) -> ProtocolResult<Vec<Self::Row>> {
            assert_eq!((scope.app_id, scope.user_id, limit), (9, 42, 500));
            self.0.borrow_mut().push("sent");
            Ok(vec![(54, 9, chat(1)), (12, 9, chat(2)), (77, 10, chat(1))])
        }

        /// Leaves unresolved records for the index after traversing the scoped streams.
        fn recent_target(
            &self,
            app_id: i64,
            kind: &str,
            id: i64,
            limit: u32,
        ) -> ProtocolResult<Vec<Self::Row>> {
            assert_eq!(app_id, 9);
            match (kind, id, limit) {
                ("user", 42, 500) => self.0.borrow_mut().push("inbox"),
                ("chat", 1, 300) => self.0.borrow_mut().push("chat stream"),
                _ => panic!("unexpected stream {kind}/{id}/{limit}"),
            }
            Ok(Vec::new())
        }

        /// Returns a valid older chat message, one from a departed chat, and a redundant candidate.
        fn indexed(&self, app_id: i64, ids: &[i32]) -> ProtocolResult<Vec<Self::Row>> {
            assert_eq!(app_id, 9);
            assert_eq!(ids, [77, 12]);
            self.0.borrow_mut().push("index");
            Ok(vec![(77, 9, chat(1)), (12, 9, chat(2)), (54, 9, private())])
        }

        /// Only the first chat is still visible.
        fn chat_ids(&self, scope: MessageLookupScope) -> ProtocolResult<Vec<i64>> {
            assert_eq!((scope.app_id, scope.user_id), (9, 42));
            self.0.borrow_mut().push("chat membership");
            Ok(vec![1])
        }

        /// The actor has no visible channels.
        fn channel_ids(&self, scope: MessageLookupScope) -> ProtocolResult<Vec<i64>> {
            assert_eq!((scope.app_id, scope.user_id), (9, 42));
            self.0.borrow_mut().push("channel membership");
            Ok(Vec::new())
        }

        /// All fixture rows were sent by the requesting account.
        fn identity(&self, row: &Self::Row) -> LookupIdentity {
            LookupIdentity {
                protocol_id: row.0,
                app_id: row.1,
                sender_id: 42,
            }
        }

        /// Returns the target stored in the fixture.
        fn target(&self, row: &Self::Row, app_id: i64) -> Option<Peer> {
            assert_eq!(app_id, 9);
            Some(row.2.clone())
        }

        /// Rejects any unexpected projection before checking the response.
        fn project(&self, row: &Self::Row, _: Peer, app_id: i64) -> Option<UkMessage> {
            assert_eq!(app_id, 9);
            assert!(matches!(row.0, 54 | 77) && row.1 == 9 && row.2 == chat(1));
            Some(message(row.0))
        }
    }

    fn chat(chat_id: i64) -> Peer {
        Peer {
            kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                chat_id,
                app_id: Some(9),
                ..Default::default()
            })),
        }
    }

    fn private() -> Peer {
        Peer {
            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                user_id: 42,
                app_id: Some(9),
                ..Default::default()
            })),
        }
    }

    let context = RpcContext::builder()
        .connection_id("scoped-messages".into())
        .session_id(1)
        .device_id(5)
        .user_id(Some(42))
        .app_id(Some(9))
        .request_id(1)
        .method_id(ApiMethodId::ApiMessagesGetmessages as i32)
        .build();
    let request = MessagesGetMessagesRequest {
        id: [77, 54, 12, 77]
            .into_iter()
            .map(|id| InputMessage {
                kind: Some(input_message::Kind::InputMessageId(InputMessageIdCtor {
                    id,
                })),
            })
            .collect(),
    };
    let host = Host::default();
    let payload = lookup_messages(&host, &context, &request.encode_to_vec()).unwrap();
    let result = MessagesGetMessagesResponse::decode(payload.as_slice()).unwrap();
    let Some(messages_messages::Kind::MessagesMessages(result)) =
        result.result.and_then(|value| value.kind)
    else {
        panic!("expected the resolved compatibility messages");
    };
    assert_eq!(result.messages, [message(77), message(54)]);
    assert_eq!(
        host.0.into_inner(),
        [
            "sent",
            "chat membership",
            "inbox",
            "chat stream",
            "channel membership",
            "index"
        ]
    );
}
