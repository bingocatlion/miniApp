#![cfg(feature = "server")]

use std::cell::RefCell;

use im_protocol::protocol::{
    input_peer, messages_messages, peer, uk_message, ApiMethodId, InputPeer, InputPeerUserCtor,
    MessageZymixCtor, MessagesGetRepliesRequest, MessagesGetRepliesResponse, Peer, UkMessage,
};
use im_protocol::{ProtocolResult, RpcContext};
use mp_im::routing::history::legacy_queries::{
    read_legacy_history_query, LegacyHistoryMethod, LegacyHistoryQueryHost,
    NativePrivateHistoryQuery,
};
use mp_im::routing::history::read::{HistoryScope, LegacyRoomHistory};
use mp_im::routing::history::recent::LegacyRecentMessage;
use mp_im::routing::history::LegacyHistoryWindow;
use prost::Message;
use uuid::Uuid;

#[derive(Default)]
struct HistoryFixture {
    authorized: RefCell<Option<HistoryScope>>,
    native_query: RefCell<Option<(HistoryScope, i64, NativePrivateHistoryQuery)>>,
}

impl LegacyHistoryQueryHost for HistoryFixture {
    type Row = i32;

    /// Captures the connection's tenant and app before invoking a repository.
    fn require_tenant_app(&self, scope: HistoryScope) -> ProtocolResult<()> {
        self.authorized.replace(Some(scope));
        Ok(())
    }

    /// Returns an already filtered and paged native result.
    fn read_native_private(
        &self,
        scope: HistoryScope,
        peer_id: i64,
        query: NativePrivateHistoryQuery,
    ) -> ProtocolResult<Option<Vec<i32>>> {
        assert_eq!(*self.authorized.borrow(), Some(scope));
        self.native_query.replace(Some((scope, peer_id, query)));
        Ok(Some(vec![41]))
    }

    /// Native pages never enter the legacy fallback.
    fn read_compat_private(&self, _: HistoryScope, _: i64, _: usize) -> ProtocolResult<Vec<i32>> {
        panic!("native history should not read legacy candidates")
    }

    /// A private peer must never query a room.
    fn read_room(
        &self,
        _: HistoryScope,
        _: &Peer,
        _: usize,
    ) -> ProtocolResult<LegacyRoomHistory<i32>> {
        panic!("private replies should not read a room")
    }

    /// Detects a second application of reply filters to a native page.
    fn describe<'a>(&self, _: &'a i32) -> LegacyRecentMessage<'a> {
        panic!("native reply page should not be filtered again")
    }

    /// The replies endpoint does not compute discussion positions.
    fn sender_id(&self, _: &i32) -> i64 {
        panic!("replies should not compute discussion positions")
    }

    /// Encodes the returned row with the authorized private peer.
    fn project_row(&self, row: &i32, peer: Option<&Peer>, app_id: i64) -> Option<UkMessage> {
        assert_eq!(app_id, 9);
        assert!(matches!(peer.and_then(|peer| peer.kind.as_ref()),
            Some(peer::Kind::PeerUser(peer)) if peer.user_id == 43 && peer.app_id == Some(9)));
        Some(UkMessage {
            kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
                id: *row,
                ..Default::default()
            })),
        })
    }
}

/// Uses one native scoped query and preserves its already paginated reply page.
#[test]
fn should_preserve_native_reply_pagination_and_scope() {
    // given
    let host = HistoryFixture::default();
    let tenant_id = Uuid::from_u128(9);
    let context = RpcContext::builder()
        .connection_id("legacy-history".into())
        .session_id(1)
        .request_id(1)
        .method_id(ApiMethodId::ApiMessagesGetreplies as i32)
        .device_id(3)
        .user_id(Some(42))
        .app_id(Some(9))
        .tenant_id(Some(tenant_id.to_string()))
        .build();
    let request = MessagesGetRepliesRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id: 43,
                ..Default::default()
            })),
        }),
        msg_id: 40,
        offset_id: 50,
        add_offset: 1,
        limit: 20,
        ..Default::default()
    };

    // when
    let response = read_legacy_history_query(
        &host,
        &context,
        LegacyHistoryMethod::Replies,
        &request.encode_to_vec(),
    )
    .unwrap();

    // then
    assert_eq!(
        *host.native_query.borrow(),
        Some((
            HistoryScope {
                tenant_id,
                app_id: 9,
                caller_id: 42
            },
            43,
            NativePrivateHistoryQuery::Replies {
                parent_id: 40,
                limit: 20,
                window: LegacyHistoryWindow {
                    before_id: Some(50),
                    after_id: 0,
                    skip: 1
                }
            }
        ))
    );
    let page = MessagesGetRepliesResponse::decode(response.as_slice()).unwrap();
    let Some(messages_messages::Kind::MessagesMessages(messages)) =
        page.result.and_then(|result| result.kind)
    else {
        panic!("expected legacy reply page");
    };
    assert_eq!(messages.messages.len(), 1);
    assert!(matches!(&messages.messages[0].kind,
        Some(uk_message::Kind::MessageZymix(message)) if message.id == 41));
}
