use super::*;
use im_protocol::protocol::{
    messages_affected_messages, uk_update, ApiMethodId, MessagesReadMessageContentsResponse,
};
use prost::Message;
use std::cell::RefCell;

#[derive(Default)]
struct Host {
    writes: RefCell<Vec<(ContentReadScope, Vec<i32>)>>,
    published: RefCell<Vec<(ContentReadScope, UpdateStateSnapshot, UkUpdate)>>,
}

impl ContentReadHost for Host {
    fn default_app_id(&self) -> i64 {
        1
    }

    fn next_state(&self, scope: ContentReadScope) -> UpdateStateSnapshot {
        UpdateStateSnapshot {
            pts: scope.app_id + 4,
            seq: 5,
            date: 171,
            ..Default::default()
        }
    }

    fn mark_contents_read(
        &self,
        scope: ContentReadScope,
        message_ids: &[i32],
    ) -> ProtocolResult<usize> {
        self.writes.borrow_mut().push((scope, message_ids.to_vec()));
        Ok(message_ids.len())
    }

    fn publish_contents_read(
        &self,
        scope: ContentReadScope,
        state: UpdateStateSnapshot,
        update: UkUpdate,
    ) {
        self.published.borrow_mut().push((scope, state, update));
    }
}

#[test]
fn should_apply_contents_read_to_the_authenticated_application_and_account() {
    // given
    let host = Host::default();
    let scope = ContentReadScope {
        app_id: 9,
        user_id: 42,
        device_id: 7,
    };
    let context = RpcContext::builder()
        .connection_id("contents-read".into())
        .session_id(1)
        .device_id(scope.device_id)
        .user_id(Some(scope.user_id))
        .app_id(Some(scope.app_id))
        .request_id(1)
        .method_id(ApiMethodId::ApiMessagesReadmessagecontents as i32)
        .build();
    let request = MessagesReadMessageContentsRequest { id: vec![77, 76] };

    // when
    let response = read_message_contents(&host, &context, &request).unwrap();

    // then
    let response = MessagesReadMessageContentsResponse::decode(response.as_slice()).unwrap();
    assert!(matches!(response.result.and_then(|result| result.kind),
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(result))
            if result.pts == 13 && result.pts_count == 2));
    assert_eq!(*host.writes.borrow(), [(scope, vec![77, 76])]);
    let events = host.published.borrow();
    let [(target, state, event)] = events.as_slice() else {
        panic!("expected one read update")
    };
    assert_eq!((*target, state.pts, state.seq), (scope, 13, 5));
    assert!(
        matches!(event.kind.as_ref(), Some(uk_update::Kind::UpdateReadMessagesContents(update))
        if update.pts == 13 && update.pts_count == 2 && update.messages == [77, 76]
            && update.date == Some(171))
    );
}
