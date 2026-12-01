#![cfg(feature = "server")]

use std::cell::RefCell;

use im_protocol::protocol::{
    input_peer, messages_messages, peer, uk_message, InputPeer, InputPeerUserCtor,
    MessageZymixCtor, MessagesGetHistoryRequest, MessagesGetHistoryResponse, Peer, UkMessage,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use mp_im::routing::history::read::{
    read_message_history, HistoryReadHost, HistoryScope, LegacyRoomHistory,
};
use mp_im::routing::history::LegacyHistoryWindow;
use prost::Message;
use uuid::Uuid;

#[derive(Default)]
struct HistoryFixture {
    authorized: RefCell<Option<HistoryScope>>,
    query: RefCell<Option<(HistoryScope, i64, LegacyHistoryWindow, usize)>>,
    canonical: RefCell<Option<MessagesGetHistoryRequest>>,
}

impl HistoryReadHost for HistoryFixture {
    type Row = i32;

    /// Records the application's authenticated coordinates before any read.
    fn require_tenant_app(&self, scope: HistoryScope) -> ProtocolResult<()> {
        self.authorized.replace(Some(scope));
        Ok(())
    }

    /// Records the intact canonical request after tenant binding.
    fn read_canonical(
        &self,
        context: &RpcContext,
        request: &MessagesGetHistoryRequest,
    ) -> ProtocolResult<Vec<u8>> {
        assert_eq!(
            self.authorized.borrow().expect("tenant binding").app_id,
            context.app_id().unwrap()
        );
        self.canonical.replace(Some(request.clone()));
        Ok(MessagesGetHistoryResponse {
            top_conv_seq: 221,
            ..Default::default()
        }
        .encode_to_vec())
    }

    /// Returns an already paged private history and records its scoped coordinates.
    fn read_private(
        &self,
        scope: HistoryScope,
        peer_id: i64,
        window: LegacyHistoryWindow,
        limit: usize,
    ) -> ProtocolResult<Option<Vec<i32>>> {
        assert_eq!(*self.authorized.borrow(), Some(scope));
        self.query.replace(Some((scope, peer_id, window, limit)));
        Ok(Some(vec![9]))
    }

    /// Fails if the caller tries to read private messages through a room query.
    fn read_room(
        &self,
        _: HistoryScope,
        _: &Peer,
        _: usize,
    ) -> ProtocolResult<LegacyRoomHistory<i32>> {
        panic!("private history used a room lookup")
    }

    /// Fails if the shared path reapplies the SQL window to a private page.
    fn message_id(&self, _: &i32) -> i32 {
        panic!("private history page was filtered again")
    }

    /// Projects the returned row and checks the normalized dialog peer.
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

/// Creates a fully initialized history RPC context for one mapped tenant and app.
fn history_context(tenant_id: Uuid) -> RpcContext {
    RpcContext::builder()
        .connection_id("history-connection".into())
        .session_id(1)
        .request_id(1)
        .method_id(im_protocol::protocol::ApiMethodId::ApiMessagesGethistory as i32)
        .device_id(3)
        .user_id(Some(42))
        .app_id(Some(9))
        .tenant_id(Some(tenant_id.to_string()))
        .build()
}

/// Routes a private compatibility read into the scoped repository with its original bounds.
#[test]
fn should_query_the_scoped_private_dialog_when_legacy_history_has_a_user_peer() {
    // given
    let host = HistoryFixture::default();
    let tenant_id = Uuid::from_u128(9);
    let context = history_context(tenant_id);
    let request = MessagesGetHistoryRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id: 43,
                ..Default::default()
            })),
        }),
        max_id: 15,
        offset_id: 12,
        min_id: 8,
        add_offset: 1,
        limit: 101,
        ..Default::default()
    };

    // when
    let response = read_message_history(&host, &context, &request.encode_to_vec()).unwrap();

    // then
    assert_eq!(
        *host.query.borrow(),
        Some((
            HistoryScope {
                tenant_id,
                app_id: 9,
                caller_id: 42
            },
            43,
            LegacyHistoryWindow {
                before_id: Some(12),
                after_id: 8,
                skip: 1
            },
            100,
        ))
    );
    assert!(host.canonical.borrow().is_none());
    let page = MessagesGetHistoryResponse::decode(response.as_slice()).unwrap();
    let Some(messages_messages::Kind::MessagesMessages(messages)) =
        page.result.and_then(|result| result.kind)
    else {
        panic!("expected legacy history page");
    };
    assert_eq!(messages.messages.len(), 1);
    assert!(matches!(&messages.messages[0].kind,
        Some(uk_message::Kind::MessageZymix(message)) if message.id == 9));
}

/// Dispatches explicit canonical selectors without treating conversation positions as legacy IDs.
#[test]
fn should_delegate_explicit_conversation_coordinates_without_legacy_lookup() {
    // given
    let host = HistoryFixture::default();
    let context = history_context(Uuid::from_u128(9));
    let request = MessagesGetHistoryRequest {
        before_conv_seq: i64::from(i32::MAX) + 8,
        offset_id: 12,
        limit: 10,
        ..Default::default()
    };

    // when
    let response = read_message_history(&host, &context, &request.encode_to_vec()).unwrap();

    // then
    assert_eq!(host.canonical.borrow().as_ref(), Some(&request));
    assert!(host.query.borrow().is_none());
    assert_eq!(
        MessagesGetHistoryResponse::decode(response.as_slice())
            .unwrap()
            .top_conv_seq,
        221
    );
}

/// A private peer cannot change the scoped application used for the native repository query.
#[test]
fn should_reject_a_legacy_peer_from_another_application_before_reading_rows() {
    // given
    let host = HistoryFixture::default();
    let context = history_context(Uuid::from_u128(9));
    let request = MessagesGetHistoryRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id: 43,
                app_id: Some(99),
                ..Default::default()
            })),
        }),
        ..Default::default()
    };

    // when
    let error = read_message_history(&host, &context, &request.encode_to_vec()).unwrap_err();

    // then
    assert!(
        matches!(error, ProtocolError::RpcError { code: 403, message } if message == "PEER_APP_SCOPE_MISMATCH")
    );
    assert!(host.query.borrow().is_none());
    assert!(host.canonical.borrow().is_none());
}
