//! AB-H-23 / AB-H-24 follow-up (user decision 2026-10-29 "先补频道和媒体路径"): channel sends, `sendMedia`,
//! `sendMultiMedia`, `forwardMessages` and `sendScreenshotNotification` are one PostgreSQL transaction and
//! idempotent by `random_id` (design: docs/detailed-design/services/ab-im-legacy-send-fix.md §5).
//!
//! Real PG only (see tests/support/send_fixture.rs). Failures are injected with `BEFORE INSERT` triggers.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;
#[path = "support/send_fixture.rs"]
mod send_fixture;

use im_protocol::protocol::{
    input_media, input_reply_to, input_single_media, uk_message, uk_update, uk_updates,
    ApiMethodId, InputMedia, InputMediaDiceCtor, InputPeer, InputReplyTo, InputReplyToMessageCtor,
    InputSingleMedia, InputSingleMediaCtor, MessagesForwardMessagesRequest,
    MessagesSendMediaRequest, MessagesSendMessageRequest, MessagesSendMultiMediaRequest,
    MessagesSendScreenshotNotificationRequest, MessagesSendScreenshotNotificationResponse,
};
use im_protocol::server::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult};
use prost::Message as _;
use send_fixture::{channel_peer, chat_peer, user_peer, Fixture, OTHER_SENDER, RECIPIENT, SENDER};

const CHANNEL: i64 = 900;

fn dice() -> Option<InputMedia> {
    Some(InputMedia {
        kind: Some(input_media::Kind::InputMediaDice(InputMediaDiceCtor {
            emoticon: "dice".into(),
        })),
    })
}

fn send_text(fx: &Fixture, peer: InputPeer, random_id: i64) -> ProtocolResult<Vec<u8>> {
    let req = MessagesSendMessageRequest {
        peer: Some(peer),
        message: "hello".into(),
        random_id,
        ..Default::default()
    };
    fx.send_message_handler().handle(
        &fx.context(SENDER, ApiMethodId::ApiMessagesSendmessage),
        &req.encode_to_vec(),
    )
}

fn send_media(fx: &Fixture, peer: InputPeer, random_id: i64) -> ProtocolResult<Vec<u8>> {
    let req = MessagesSendMediaRequest {
        peer: Some(peer),
        media: dice(),
        message: "caption".into(),
        random_id,
        ..Default::default()
    };
    fx.send_media_handler().handle(
        &fx.context(SENDER, ApiMethodId::ApiMessagesSendmedia),
        &req.encode_to_vec(),
    )
}

fn send_multi(fx: &Fixture, peer: InputPeer, random_ids: &[i64]) -> ProtocolResult<Vec<u8>> {
    let multi_media = random_ids
        .iter()
        .map(|random_id| InputSingleMedia {
            kind: Some(input_single_media::Kind::InputSingleMedia(
                InputSingleMediaCtor {
                    media: dice(),
                    random_id: *random_id,
                    message: format!("item {random_id}"),
                    entities: vec![],
                },
            )),
        })
        .collect();
    let req = MessagesSendMultiMediaRequest {
        peer: Some(peer),
        multi_media,
        ..Default::default()
    };
    fx.send_multi_media_handler().handle(
        &fx.context(SENDER, ApiMethodId::ApiMessagesSendmultimedia),
        &req.encode_to_vec(),
    )
}

fn forward(
    fx: &Fixture,
    to: InputPeer,
    ids: &[i32],
    random_ids: &[i64],
) -> ProtocolResult<Vec<u8>> {
    let req = MessagesForwardMessagesRequest {
        from_peer: Some(user_peer(OTHER_SENDER)),
        to_peer: Some(to),
        id: ids.to_vec(),
        random_id: random_ids.to_vec(),
        ..Default::default()
    };
    fx.forward_handler().handle(
        &fx.context(SENDER, ApiMethodId::ApiMessagesForwardmessages),
        &req.encode_to_vec(),
    )
}

fn screenshot(fx: &Fixture, random_id: i64) -> ProtocolResult<Vec<u8>> {
    let req = MessagesSendScreenshotNotificationRequest {
        peer: Some(user_peer(RECIPIENT)),
        reply_to: Some(InputReplyTo {
            kind: Some(input_reply_to::Kind::InputReplyToMessage(
                InputReplyToMessageCtor {
                    reply_to_msg_id: 1,
                    ..Default::default()
                },
            )),
        }),
        random_id,
    };
    fx.screenshot_handler().handle(
        &fx.context(SENDER, ApiMethodId::ApiMessagesSendscreenshotnotification),
        &req.encode_to_vec(),
    )
}

fn distinct_message_ids(fx: &Fixture) -> i64 {
    fx.count("SELECT count(DISTINCT protocol_message_id)::bigint AS n FROM protocol_messages")
}

// ---------------------------------------------------------------- channels

#[test]
fn should_leave_no_channel_update_when_storing_a_channel_message_fails() {
    // given
    let fx = Fixture::new("h23_channel_fails");
    fx.fail_inserts("protocol_messages", "true");
    // when
    let result = send_text(&fx, channel_peer(CHANNEL), 8001);
    // then
    assert!(result.is_err(), "the failure reaches the caller");
    assert_eq!(
        fx.channel_rows(),
        0,
        "no channel update without its message"
    );
    assert_eq!(fx.highest_counter(), 0, "no channel pts allocated");
    assert_eq!(fx.published(), 0, "nothing published");
}

#[test]
fn should_store_one_channel_message_and_allocate_no_channel_pts_when_random_id_is_retried() {
    // given
    let fx = Fixture::new("h24_channel_retry");
    send_text(&fx, channel_peer(CHANNEL), 8002).expect("first send");
    let counter_after_first = fx.highest_counter();
    // when
    let retry = send_text(&fx, channel_peer(CHANNEL), 8002);
    // then
    assert!(retry.is_ok(), "{retry:?}");
    assert_eq!(fx.messages(), 1);
    assert_eq!(
        fx.highest_counter(),
        counter_after_first,
        "the retry allocates no channel pts"
    );
}

#[test]
fn should_commit_channel_message_and_channel_pts_together_and_keep_the_channel_log_rule_when_channel_send_succeeds(
) {
    // given: sendMessage answers a channel send with UpdateChannelTooLong, which has no delivery class; the channel
    // log only takes channel-class updates (record_channel_update_for_app_device), so before AB-H-23 a channel send
    // wrote no channel row and published no channel event. That rule is kept.
    let fx = Fixture::new("h23_channel_ok");
    // when
    send_text(&fx, channel_peer(CHANNEL), 8003).expect("send");
    // then
    assert_eq!(fx.messages(), 1);
    assert_eq!(fx.outbox(), 1);
    assert_eq!(
        fx.highest_counter(),
        1,
        "one channel pts, committed with the message"
    );
    assert_eq!(
        fx.channel_rows(),
        0,
        "no row for an unclassified channel update"
    );
    assert_eq!(
        fx.published(),
        0,
        "no event for an unclassified channel update"
    );
}

// ---------------------------------------------------------------- sendMedia

#[test]
fn should_allocate_no_pts_and_publish_nothing_when_storing_a_media_message_fails() {
    // given
    let fx = Fixture::new("h23_media_fails");
    fx.fail_inserts("protocol_messages", "true");
    // when
    let result = send_media(&fx, user_peer(RECIPIENT), 8101);
    // then
    assert!(result.is_err());
    assert_eq!(fx.highest_counter(), 0, "no pts allocated");
    assert_eq!(fx.published(), 0);
}

#[test]
fn should_store_one_media_message_and_allocate_no_pts_when_random_id_is_retried() {
    // given
    let fx = Fixture::new("h24_media_retry");
    send_media(&fx, user_peer(RECIPIENT), 8102).expect("first send");
    let counter_after_first = fx.highest_counter();
    // when
    let retry = send_media(&fx, user_peer(RECIPIENT), 8102);
    // then
    assert!(retry.is_ok(), "{retry:?}");
    assert_eq!(fx.messages(), 1);
    assert_eq!(fx.highest_counter(), counter_after_first);
}

#[test]
fn should_store_no_pts_row_for_pts_changed_updates_when_media_is_sent() {
    // given: media sends notify with UpdatePtsChanged (pts_count 0), which the update log never stored
    let fx = Fixture::new("h23_media_pts_changed");
    // when
    send_media(&fx, user_peer(RECIPIENT), 8103).expect("send");
    // then
    assert_eq!(fx.messages(), 1);
    assert_eq!(
        fx.all_pts_rows(),
        0,
        "pts-changed notifications stay out of pts_messages"
    );
}

// ---------------------------------------------------------------- sendMultiMedia

#[test]
fn should_give_every_item_its_own_id_when_two_multi_media_sends_follow_each_other() {
    // given
    let fx = Fixture::new("h24_multi_ids");
    send_multi(&fx, user_peer(RECIPIENT), &[8201, 8202]).expect("first album");
    // when
    let second = send_multi(&fx, user_peer(RECIPIENT), &[8203, 8204]);
    // then
    assert!(second.is_ok(), "{second:?}");
    assert_eq!(fx.messages(), 4);
    assert_eq!(
        distinct_message_ids(&fx),
        4,
        "no item reuses another item's id"
    );
}

#[test]
fn should_store_the_album_once_when_multi_media_random_ids_are_retried() {
    // given
    let fx = Fixture::new("h24_multi_retry");
    send_multi(&fx, user_peer(RECIPIENT), &[8211, 8212]).expect("first album");
    // when
    let retry = send_multi(&fx, user_peer(RECIPIENT), &[8211, 8212]);
    // then
    assert!(retry.is_ok(), "{retry:?}");
    assert_eq!(fx.messages(), 2);
}

/// A partial retry conflicts before the transaction allocates or writes anything.
#[test]
fn should_leave_storage_unchanged_when_an_album_partially_reuses_random_ids() {
    // given
    let fx = Fixture::new("legacy_album_partial_retry");
    send_multi(&fx, user_peer(RECIPIENT), &[8221, 8222]).expect("first album");
    let before = (
        fx.messages(),
        fx.highest_counter(),
        fx.outbox(),
        fx.published(),
    );

    // when
    let result = send_multi(&fx, user_peer(RECIPIENT), &[8221, 8223]);

    // then
    assert!(
        matches!(result, Err(ProtocolError::RpcError { code: 409, message }) if message.contains("part of the client message ids were already used"))
    );
    assert_eq!(
        (
            fx.messages(),
            fx.highest_counter(),
            fx.outbox(),
            fx.published()
        ),
        before
    );
}

// ---------------------------------------------------------------- forwardMessages

/// Group forwards use the connection app for both endpoints before accepting a write.
#[test]
fn should_authorize_both_group_forward_endpoints_in_the_connection_app() {
    let fx = Fixture::new("legacy_forward_group_app_scope");
    let source = fx.create_chat_with_members(&[SENDER, OTHER_SENDER]);
    let destination = fx.create_chat_with_members(&[SENDER, RECIPIENT]);
    let foreign_only = fx.create_chat_with_members(&[OTHER_SENDER]);
    let other_app = fx.app_id + 811;
    pg_test_db::bind_test_apps(&fx.pool, &[other_app]);
    fx.exec(&format!(
        "INSERT INTO ab_im.chat_participants (app_id, chat_id, user_id) \
         VALUES ({other_app}, {foreign_only}, {SENDER})"
    ));
    let handler = fx.forward_handler();
    let context = fx.context(SENDER, ApiMethodId::ApiMessagesForwardmessages);
    let forward_group = |from, to, random_id| {
        let request = MessagesForwardMessagesRequest {
            from_peer: Some(chat_peer(from)),
            to_peer: Some(chat_peer(to)),
            id: vec![55],
            random_id: vec![random_id],
            ..Default::default()
        };
        handler.handle(&context, &request.encode_to_vec())
    };

    for (from, to) in [(foreign_only, destination), (source, foreign_only)] {
        assert!(matches!(
            forward_group(from, to, 8350),
            Err(ProtocolError::RpcError { code: 403, .. })
        ));
    }
    assert_eq!(fx.messages(), 0);
    assert_eq!(fx.highest_counter(), 0);
    assert_eq!(fx.all_pts_rows(), 0);
    assert_eq!(fx.outbox(), 0);
    assert_eq!(fx.published(), 0);

    forward_group(source, destination, 8350).expect("forward between authorized groups");
    let published = fx.published();
    forward_group(source, destination, 8350).expect("idempotent group forward retry");
    assert_eq!(fx.messages(), 1);
    // Compatibility forwards allocate an ID and notify the sender with UpdatePtsChanged.
    assert_eq!(fx.highest_counter(), 1);
    assert_eq!(
        fx.count("SELECT count(*)::bigint AS n FROM pts_counters"),
        1
    );
    assert_eq!(fx.all_pts_rows(), 0);
    assert_eq!(fx.outbox(), 1);
    assert_eq!(fx.published(), published);
    assert_eq!(
        fx.count(&format!(
            "SELECT count(*)::bigint AS n FROM protocol_messages \
             WHERE app_id = {} AND target_id = '{destination}' AND content = 'forward:{source}:55'",
            fx.app_id
        )),
        1
    );
}

#[test]
fn should_give_every_forwarded_message_its_own_id_when_two_forwards_follow_each_other() {
    // given
    let fx = Fixture::new("h24_forward_ids");
    forward(&fx, user_peer(RECIPIENT), &[1, 2], &[8301, 8302]).expect("first forward");
    // when
    let second = forward(&fx, user_peer(RECIPIENT), &[3, 4], &[8303, 8304]);
    // then
    assert!(second.is_ok(), "{second:?}");
    assert_eq!(fx.messages(), 4);
    assert_eq!(distinct_message_ids(&fx), 4);
}

#[test]
fn should_allocate_no_pts_when_storing_a_forwarded_message_fails() {
    // given
    let fx = Fixture::new("h23_forward_fails");
    fx.fail_inserts("protocol_messages", "true");
    // when
    let result = forward(&fx, user_peer(RECIPIENT), &[1, 2], &[8311, 8312]);
    // then
    assert!(result.is_err());
    assert_eq!(fx.highest_counter(), 0);
    assert_eq!(fx.published(), 0);
}

/// Checks the post-commit branch for compatibility forwards into a channel.
#[test]
fn should_commit_channel_forward_without_updating_dialogs() {
    // given
    let fx = Fixture::new("legacy_channel_forward_dialogs");

    // when
    forward(&fx, channel_peer(CHANNEL), &[55], &[8381]).expect("channel forward");

    // then
    assert_eq!(fx.messages(), 1);
    assert_eq!(fx.highest_counter(), 1);
    assert_eq!(fx.outbox(), 1);
    assert_eq!(
        fx.count(&format!(
            "SELECT count(*)::bigint AS n FROM ab_im.dialogs WHERE app_id = {}",
            fx.app_id
        )),
        0
    );
}

// ---------------------------------------------------------------- sendScreenshotNotification

#[test]
fn should_reuse_the_screenshot_receipt_without_publishing_another_update() {
    let fx = Fixture::new("h24_screenshot_retry");
    let receipt = |bytes: Vec<u8>| {
        let response =
            MessagesSendScreenshotNotificationResponse::decode(bytes.as_slice()).unwrap();
        let Some(uk_updates::Kind::Updates(updates)) = response.result.unwrap().kind else {
            panic!("screenshot returns Updates");
        };
        let [update] = updates.updates.as_slice() else {
            panic!("screenshot returns a single update");
        };
        let Some(uk_update::Kind::UpdateNewMessage(new)) = &update.kind else {
            panic!("screenshot returns a new-message update");
        };
        let Some(uk_message::Kind::MessageService(service)) = &new.message.as_ref().unwrap().kind
        else {
            panic!("screenshot returns a service message");
        };
        assert_eq!(service.out, Some(true));
        (service.id, updates.seq)
    };

    let first = receipt(screenshot(&fx, 8402).expect("first screenshot notification"));
    assert!(first.0 > 0);
    let counter = fx.highest_counter();
    let published = fx.published();
    assert!(published > 0);

    let retry = receipt(screenshot(&fx, 8402).expect("idempotent screenshot retry"));
    assert_eq!(retry, (first.0, 0));
    assert_eq!(fx.messages(), 1);
    assert_eq!(fx.pts_rows(SENDER), 1);
    assert_eq!(fx.pts_rows(RECIPIENT), 1);
    assert_eq!(fx.outbox(), 1);
    assert_eq!(fx.highest_counter(), counter);
    assert_eq!(fx.published(), published);
}

#[test]
fn should_write_no_update_when_storing_a_screenshot_notification_fails() {
    // given
    let fx = Fixture::new("h23_screenshot_fails");
    fx.fail_inserts("protocol_messages", "true");
    // when
    let result = screenshot(&fx, 8401);
    // then
    assert!(result.is_err());
    assert_eq!(fx.all_pts_rows(), 0);
    assert_eq!(fx.highest_counter(), 0);
    assert_eq!(fx.published(), 0);
}
