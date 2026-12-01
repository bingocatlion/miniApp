#![cfg(feature = "server")]

use std::cell::{Cell, RefCell};

use im_protocol::protocol::UkUpdate;
use im_protocol::ProtocolResult;
use mp_im::routing::send::store::{
    accept_non_transactional, ExistingSendMessage, NonTransactionalSendBackend, SendPlan,
};
use mp_im::routing::send::{pts_changed_update, SendOutcome, SendTarget};
use mp_im::routing::update_state::ChannelStateSnapshot;
use mp_im::updates::types::{UpdateStateSnapshot, WritePtsResult};

#[derive(Debug, PartialEq, Eq)]
enum Operation {
    Allocate(i64),
    WriteMessage(&'static str, i64),
    WriteUpdate(i64, i64, i64),
}

#[derive(Default)]
struct RecordingBackend {
    position: Cell<i64>,
    operations: RefCell<Vec<Operation>>,
}

impl NonTransactionalSendBackend<&'static str> for RecordingBackend {
    fn next_user_state(&self, app_id: i64, user_id: i64) -> ProtocolResult<UpdateStateSnapshot> {
        assert_eq!(app_id, 411);
        self.operations
            .borrow_mut()
            .push(Operation::Allocate(user_id));
        let pts = self.position.get() + 1;
        self.position.set(pts);
        Ok(UpdateStateSnapshot {
            pts,
            seq: pts + 100,
            date: 250,
            ..Default::default()
        })
    }

    fn next_channel_state(
        &self,
        _app_id: i64,
        _channel_id: i64,
    ) -> ProtocolResult<ChannelStateSnapshot> {
        panic!("account sends use account positions")
    }

    fn write_message(
        &self,
        message: &&'static str,
        id: i64,
    ) -> ProtocolResult<Option<ExistingSendMessage>> {
        self.operations
            .borrow_mut()
            .push(Operation::WriteMessage(message, id));
        Ok(None)
    }

    fn write_user_update(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        state: UpdateStateSnapshot,
        _update: UkUpdate,
    ) -> ProtocolResult<WritePtsResult> {
        assert_eq!(app_id, 411);
        self.operations
            .borrow_mut()
            .push(Operation::WriteUpdate(user_id, device_id, state.pts));
        Ok(WritePtsResult {
            app_id,
            user_id,
            device_id,
            pts: state.pts,
            seq: state.seq,
        })
    }

    fn write_channel_update(
        &self,
        _app_id: i64,
        _channel_id: i64,
        _device_id: i64,
        _pts: i64,
        _update: UkUpdate,
    ) {
        panic!("account sends write account updates")
    }
}

#[test]
fn should_write_ordered_messages_before_fanout_when_using_separate_stores() {
    // given
    let backend = RecordingBackend::default();
    let plan = SendPlan {
        app_id: 411,
        sender_id: 42,
        sender_device_id: 21,
        target: SendTarget::Users {
            recipients: vec![7, 42, 3, 7],
        },
        messages: vec!["cover", "detail"],
        build_update: &|target| {
            assert_eq!(target.message_id, 1);
            pts_changed_update()
        },
    };

    // when
    let outcome = accept_non_transactional(&backend, &plan).unwrap();

    // then
    let SendOutcome::Accepted {
        message_ids,
        updates,
        publish_pending,
    } = outcome
    else {
        panic!("expected a new send");
    };
    assert_eq!(message_ids, [1, 2]);
    assert_eq!(
        updates
            .iter()
            .map(|update| update.user_id)
            .collect::<Vec<_>>(),
        [42, 3, 7]
    );
    assert!(!publish_pending);
    assert_eq!(
        backend.operations.into_inner(),
        [
            Operation::Allocate(42),
            Operation::Allocate(42),
            Operation::WriteMessage("cover", 1),
            Operation::WriteMessage("detail", 2),
            Operation::WriteUpdate(42, 21, 2),
            Operation::Allocate(3),
            Operation::WriteUpdate(3, 0, 3),
            Operation::Allocate(7),
            Operation::WriteUpdate(7, 0, 4),
        ]
    );
}
