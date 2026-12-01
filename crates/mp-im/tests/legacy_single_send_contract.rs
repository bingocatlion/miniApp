#![cfg(feature = "server")]

use std::cell::Cell;

use im_protocol::protocol::{
    input_peer, input_reply_to, message_action, message_reply_header, uk_message, uk_update,
    uk_updates, InputPeer, InputPeerUserCtor, InputReplyTo, InputReplyToMessageCtor,
    MessagesSendScreenshotNotificationRequest, MessagesSendScreenshotNotificationResponse,
};
use im_protocol::ProtocolResult;
use mp_im::routing::send::single::{execute_screenshot_send, SingleSendHost, SingleSendMessage};
use mp_im::routing::send::store::SendPlan;
use mp_im::routing::send::{LegacySendPeer, SendOutcome, SendScope, SendTarget, WrittenUpdate};
use prost::Message;

#[derive(Default)]
struct ScreenshotRetry {
    audited: Cell<bool>,
}

impl SingleSendHost for ScreenshotRetry {
    fn text_group_recipients(&self, _scope: SendScope, _chat_id: i64) -> ProtocolResult<Vec<i64>> {
        panic!("screenshot is private")
    }

    fn accept(
        &self,
        destination: LegacySendPeer,
        plan: SendPlan<'_, SingleSendMessage>,
    ) -> ProtocolResult<SendOutcome> {
        assert_eq!(destination, LegacySendPeer::User(52));
        assert_eq!(
            (plan.app_id, plan.sender_id, plan.sender_device_id),
            (411, 21, 5)
        );
        assert_eq!(
            plan.target,
            SendTarget::Users {
                recipients: vec![52]
            }
        );
        let [message] = plan.messages.as_slice() else {
            panic!("expected one message");
        };
        assert_eq!(
            (
                message.message_type,
                message.body.as_str(),
                message.random_id
            ),
            ("service", "screenshot_notification", 77)
        );
        let metadata = message.metadata.as_ref().unwrap();
        assert_eq!(metadata["reply_to_msg_id"], 13);
        assert_eq!(metadata["service_action"], "screenshot_taken");
        Ok(SendOutcome::Duplicate {
            message_ids: vec![55],
            date: 250,
        })
    }

    fn publish(&self, _updates: &[WrittenUpdate]) {
        panic!("a retry does not publish updates");
    }

    fn update_dialogs(
        &self,
        _scope: SendScope,
        _destination: LegacySendPeer,
        _top_id: i64,
        _updates: &[WrittenUpdate],
    ) -> ProtocolResult<()> {
        panic!("a retry does not update dialogs")
    }

    fn audit(
        &self,
        scope: SendScope,
        destination: LegacySendPeer,
        action: &'static str,
        payload: serde_json::Value,
    ) {
        assert_eq!(scope.app_id, 411);
        assert_eq!(destination, LegacySendPeer::User(52));
        assert_eq!(action, "messages.send_screenshot_notification");
        assert_eq!(payload["reply_to_msg_id"], 13);
        assert!(!self.audited.replace(true));
    }
}

#[test]
fn should_recover_the_original_service_receipt_when_retrying_a_screenshot() {
    // given
    let host = ScreenshotRetry::default();
    let scope = SendScope {
        app_id: 411,
        sender_id: 21,
        device_id: 5,
    };
    let params = MessagesSendScreenshotNotificationRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id: 52,
                app_id: Some(411),
                access_hash: 0,
            })),
        }),
        reply_to: Some(InputReplyTo {
            kind: Some(input_reply_to::Kind::InputReplyToMessage(
                InputReplyToMessageCtor {
                    reply_to_msg_id: 13,
                    ..Default::default()
                },
            )),
        }),
        random_id: 77,
    }
    .encode_to_vec();

    // when
    let bytes = execute_screenshot_send(&host, scope, Some(411), &params).unwrap();

    // then
    assert!(host.audited.get());
    let response = MessagesSendScreenshotNotificationResponse::decode(bytes.as_slice()).unwrap();
    let Some(uk_updates::Kind::Updates(updates)) = response.result.unwrap().kind else {
        panic!("expected a send receipt");
    };
    assert_eq!(updates.seq, 0);
    let Some(uk_update::Kind::UpdateNewMessage(update)) = updates.updates[0].kind.as_ref() else {
        panic!("expected message update");
    };
    let Some(uk_message::Kind::MessageService(message)) =
        update.message.as_ref().unwrap().kind.as_ref()
    else {
        panic!("expected screenshot service message");
    };
    assert_eq!((message.id, message.date, update.pts), (55, 250, 55));
    assert!(matches!(
        message
            .action
            .as_ref()
            .and_then(|action| action.kind.as_ref()),
        Some(message_action::Kind::MessageActionScreenshotTaken(_))
    ));
    assert!(
        matches!(message.reply_to.as_ref().and_then(|reply| reply.kind.as_ref()), Some(message_reply_header::Kind::MessageReplyHeader(reply)) if reply.reply_to_msg_id == Some(13))
    );
}
