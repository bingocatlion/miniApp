use super::*;
use im_protocol::protocol::{
    input_peer, InputPeer, InputPeerChannelCtor, InputPeerChatCtor, InputPeerUserCtor,
};
use std::cell::{Cell, RefCell};

#[derive(Default)]
struct Host {
    snapshot: Option<DialogData>,
    deny_membership: bool,
    fail_write: bool,
    writes: RefCell<Vec<(LegacyReadDialog, i64, i64)>>,
    published: RefCell<Vec<(LegacyReadDialog, UkUpdate)>>,
    next_positions: Cell<usize>,
}

impl LegacyReadHistoryHost for Host {
    fn default_app_id(&self) -> i64 {
        1
    }

    fn require_chat_participant(&self, _dialog: LegacyReadDialog) -> ProtocolResult<()> {
        if self.deny_membership {
            return Err(ProtocolError::RpcError {
                code: 403,
                message: "membership required".into(),
            });
        }
        Ok(())
    }

    fn get_dialog(&self, _dialog: LegacyReadDialog) -> ProtocolResult<Option<DialogData>> {
        Ok(self.snapshot.clone())
    }

    fn next_state(&self, _dialog: LegacyReadDialog) -> UpdateStateSnapshot {
        self.next_positions.set(self.next_positions.get() + 1);
        UpdateStateSnapshot {
            pts: 15,
            seq: 2,
            ..Default::default()
        }
    }

    fn update_dialog(
        &self,
        dialog: LegacyReadDialog,
        max_id: i64,
        pts: i64,
    ) -> ProtocolResult<(i32, Option<DialogData>)> {
        if self.fail_write {
            return Err(ProtocolError::InternalError("write failed".into()));
        }
        self.writes.borrow_mut().push((dialog, max_id, pts));
        Ok((2, None))
    }

    fn publish_read(
        &self,
        dialog: LegacyReadDialog,
        _state: UpdateStateSnapshot,
        update: UkUpdate,
        _snapshot: Option<&DialogData>,
    ) {
        self.published.borrow_mut().push((dialog, update));
    }
}

fn context(user_id: Option<i64>, app_id: Option<i64>) -> RpcContext {
    RpcContext::builder()
        .connection_id("legacy-read".into())
        .session_id(1)
        .device_id(7)
        .user_id(user_id)
        .app_id(app_id)
        .request_id(1)
        .method_id(im_protocol::protocol::ApiMethodId::ApiMessagesReadhistory as i32)
        .build()
}

fn request(kind: input_peer::Kind, max_id: i32) -> MessagesReadHistoryRequest {
    MessagesReadHistoryRequest {
        peer: Some(InputPeer { kind: Some(kind) }),
        max_id,
        ..Default::default()
    }
}

fn user() -> input_peer::Kind {
    input_peer::Kind::InputPeerUser(InputPeerUserCtor {
        user_id: 54,
        ..Default::default()
    })
}

fn receipt(response: &[u8]) -> MessagesAffectedMessagesCtor {
    let result = MessagesReadHistoryResponse::decode(response)
        .unwrap()
        .result
        .unwrap();
    let Some(messages_affected_messages::Kind::MessagesAffectedMessages(result)) = result.kind
    else {
        panic!("expected an affected-messages response");
    };
    result
}

#[test]
fn should_record_read_for_current_app_and_owner_when_private_position_advances() {
    // given
    let host = Host::default();
    let context = context(Some(42), Some(9));
    let request = request(user(), 8);

    // when
    let response = read_legacy_history(&host, &context, &request).unwrap();

    // then
    let scope = LegacyReadDialog {
        app_id: 9,
        user_id: 42,
        device_id: 7,
        peer_type: "user",
        peer_id: 54,
        owner_user_id: Some(42),
    };
    assert_eq!(*host.writes.borrow(), [(scope, 8, 15)]);
    let published = host.published.borrow();
    let [(target, update)] = published.as_slice() else {
        panic!("expected one inbox update");
    };
    assert_eq!(*target, scope);
    assert!(matches!(
        update.kind,
        Some(uk_update::Kind::UpdateReadHistoryInbox(
            UpdateReadHistoryInboxCtor {
                max_id: 8,
                still_unread_count: 2,
                pts: 15,
                pts_count: 1,
                ..
            }
        ))
    ));
    let result = receipt(&response);
    assert_eq!((result.pts, result.pts_count), (15, 1));
}

#[test]
fn should_return_existing_position_when_read_is_older_than_watermark() {
    // given
    let host = Host {
        snapshot: Some(DialogData {
            app_id: 9,
            owner_user_id: Some(42),
            peer_type: "user".into(),
            peer_id: 54,
            top_message: 12,
            read_inbox_max: 10,
            unread_count: 2,
            pts: i64::from(i32::MAX) + 1,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        }),
        ..Default::default()
    };

    // when
    let response =
        read_legacy_history(&host, &context(Some(42), Some(9)), &request(user(), 8)).unwrap();

    // then
    let result = receipt(&response);
    assert_eq!((result.pts, result.pts_count), (i64::from(i32::MAX), 0));
    assert_eq!(host.next_positions.get(), 0);
    assert!(host.writes.borrow().is_empty());
    assert!(host.published.borrow().is_empty());
}

#[test]
fn should_reject_read_before_allocating_position_when_membership_is_denied() {
    // given
    let host = Host {
        deny_membership: true,
        ..Default::default()
    };
    let chat = input_peer::Kind::InputPeerChat(InputPeerChatCtor {
        chat_id: 61,
        ..Default::default()
    });

    // when
    let result = read_legacy_history(&host, &context(Some(42), Some(9)), &request(chat, 8));

    // then
    assert!(matches!(
        result,
        Err(ProtocolError::RpcError { code: 403, .. })
    ));
    assert_eq!(host.next_positions.get(), 0);
    assert!(host.published.borrow().is_empty());
}

#[test]
fn should_return_storage_error_without_publishing_when_dialog_write_fails() {
    // given
    let host = Host {
        fail_write: true,
        ..Default::default()
    };

    // when
    let result = read_legacy_history(&host, &context(Some(42), Some(9)), &request(user(), 8));

    // then
    assert!(
        matches!(result, Err(ProtocolError::InternalError(message)) if message == "write failed")
    );
    assert!(host.published.borrow().is_empty());
}

#[rstest::rstest]
#[case::no_peer(MessagesReadHistoryRequest::default(), "peer is required")]
#[case::nonpositive(request(user(), 0), "max_id must be positive")]
#[case::channel(request(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
    channel_id: 51, ..Default::default()
}), 8), "channel read acknowledgements are not supported")]
fn should_reject_read_before_allocating_position_when_request_is_invalid(
    #[case] request: MessagesReadHistoryRequest,
    #[case] expected_error: &str,
) {
    // given
    let host = Host::default();

    // when
    let result = read_legacy_history(&host, &context(Some(42), Some(9)), &request);

    // then
    assert!(
        matches!(result, Err(ProtocolError::RpcError { code: 400, message }) if message == expected_error)
    );
    assert_eq!(host.next_positions.get(), 0);
}

#[test]
fn should_use_default_app_for_storage_when_legacy_connection_omits_app() {
    // given
    let host = Host::default();

    // when
    read_legacy_history(&host, &context(Some(42), None), &request(user(), 8)).unwrap();

    // then
    assert_eq!(host.writes.borrow()[0].0.app_id, 1);
}

#[test]
fn should_reject_unauthenticated_history_before_allocating_position() {
    // given
    let host = Host::default();

    // when
    let result = read_legacy_history(&host, &context(None, Some(9)), &request(user(), 8));

    // then
    assert!(matches!(
        result,
        Err(ProtocolError::AuthenticationFailed(_))
    ));
    assert_eq!(host.next_positions.get(), 0);
}
