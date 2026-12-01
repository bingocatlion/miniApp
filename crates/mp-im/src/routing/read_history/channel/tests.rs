use super::*;
use crate::routing::update_state::UpdateStateManager;
use im_protocol::protocol::{
    input_channel, uk_update, ApiMethodId, ChannelsReadHistoryResponse, InputChannel,
    InputChannelCtor,
};
use prost::Message;
use std::cell::RefCell;

#[derive(Default)]
struct Host {
    positions: UpdateStateManager,
    persisted: RefCell<Vec<(ChannelReadScope, i64, i64)>>,
    published: RefCell<Vec<(ChannelReadScope, i64, UkUpdate)>>,
}

impl ChannelReadHistoryHost for Host {
    fn default_app_id(&self) -> i64 {
        1
    }

    fn require_participant(&self, _scope: ChannelReadScope) -> ProtocolResult<()> {
        Ok(())
    }

    fn get_dialog(&self, _scope: ChannelReadScope) -> ProtocolResult<Option<DialogData>> {
        Ok(None)
    }

    fn next_channel_pts(&self, scope: ChannelReadScope) -> i64 {
        self.positions
            .next_channel_state_for_app(scope.app_id, scope.channel_id)
            .pts
    }

    fn update_dialog(
        &self,
        scope: ChannelReadScope,
        max_id: i64,
        pts: i64,
    ) -> ProtocolResult<(i32, Option<DialogData>)> {
        self.persisted.borrow_mut().push((scope, max_id, pts));
        Ok((3, None))
    }

    fn publish_channel_update(&self, scope: ChannelReadScope, pts: i64, update: UkUpdate) {
        self.published.borrow_mut().push((scope, pts, update));
    }

    fn publish_dialog_state(&self, _scope: ChannelReadScope, _dialog: &DialogData) {}
}

#[test]
fn should_publish_two_scoped_updates_when_channel_read_advances() {
    // given
    let host = Host::default();
    let scope = ChannelReadScope {
        app_id: 9,
        user_id: 42,
        device_id: 7,
        channel_id: 54,
    };
    host.positions
        .next_channel_state_for_app(1, scope.channel_id);
    for _ in 0..4 {
        host.positions
            .next_channel_state_for_app(scope.app_id, scope.channel_id);
    }
    let context = RpcContext::builder()
        .connection_id("channel-read".into())
        .session_id(1)
        .device_id(scope.device_id)
        .user_id(Some(scope.user_id))
        .app_id(Some(scope.app_id))
        .request_id(1)
        .method_id(ApiMethodId::ApiChannelsReadhistory as i32)
        .build();
    let request = ChannelsReadHistoryRequest {
        channel: Some(InputChannel {
            kind: Some(input_channel::Kind::InputChannel(InputChannelCtor {
                channel_id: scope.channel_id,
                ..Default::default()
            })),
        }),
        max_id: 77,
    };

    // when
    let response = read_channel_history(&host, &context, &request).unwrap();

    // then
    assert!(
        ChannelsReadHistoryResponse::decode(response.as_slice())
            .unwrap()
            .result
    );
    assert_eq!(*host.persisted.borrow(), [(scope, 77, 5)]);
    let published = host.published.borrow();
    let [(inbox_scope, inbox_pts, inbox), (contents_scope, contents_pts, contents)] =
        published.as_slice()
    else {
        panic!("expected the inbox and contents updates")
    };
    assert_eq!(
        (*inbox_scope, *inbox_pts, *contents_scope, *contents_pts),
        (scope, 5, scope, 6)
    );
    assert!(matches!(inbox.kind.as_ref(),
        Some(uk_update::Kind::UpdateReadChannelInbox(update))
            if update.channel_id == scope.channel_id && update.max_id == 77
                && update.still_unread_count == 3 && update.pts == 5));
    assert!(matches!(contents.kind.as_ref(),
        Some(uk_update::Kind::UpdateChannelReadMessagesContents(update))
            if update.channel_id == scope.channel_id && update.top_msg_id == Some(77)
                && update.messages == [77]));
    assert_eq!(
        host.positions
            .get_channel_state_for_app(1, scope.channel_id)
            .unwrap()
            .pts,
        1
    );
}
