//! AB-H-23 / AB-H-24: `messages.sendMessage` is one PostgreSQL transaction and idempotent by `random_id`
//! (design: docs/agent-base/detailed-design/services/ab-im-legacy-send-fix.md, requirements R1–R7).
//!
//! Real PG only: a fully migrated throwaway database per test (tests/support/pg_test_db.rs; needs
//! TEST_DATABASE_URL or DATABASE_URL, e.g. `eval "$(scripts/migrate/test-env.sh up)"`). The handler runs with the
//! production wiring: Diesel repositories and an `UpdatesManager` on the Diesel updates backend with
//! `FollowStorage` counters. Failures are injected with `BEFORE INSERT` triggers.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

#[path = "support/send_fixture.rs"]
mod send_fixture;

use std::ops::Deref;
use std::sync::Arc;

use im_protocol::protocol::ApiMethodId;
use im_protocol::protocol::{
    uk_message, uk_update, uk_updates, InputPeer, MessagesSendMessageRequest,
    MessagesSendMessageResponse,
};
use im_protocol::server::RpcHandler;
use im_protocol::ProtocolError;
use mp_server::messaging::message_ops_handlers::MessagesSendMessageHandler;
use prost::Message as _;
use send_fixture::{chat_peer, user_peer, Fixture as Base, OTHER_SENDER, RECIPIENT, SENDER};

/// The shared fixture plus a `sendMessage` handler.
struct Fixture {
    base: Base,
    handler: Arc<MessagesSendMessageHandler>,
}

impl Deref for Fixture {
    type Target = Base;
    fn deref(&self) -> &Base {
        &self.base
    }
}

impl Fixture {
    fn new(label: &str) -> Self {
        let base = Base::new(label);
        let handler = Arc::new(base.send_message_handler());
        Self { base, handler }
    }

    fn send(
        &self,
        sender: i64,
        peer: InputPeer,
        text: &str,
        random_id: i64,
    ) -> Result<i32, ProtocolError> {
        send_with(&self.handler, &self.base, sender, peer, text, random_id)
    }
}

/// Sends one text message and returns the message id the client sees (`MessageZymix.id`).
fn send_with(
    handler: &MessagesSendMessageHandler,
    base: &Base,
    sender: i64,
    peer: InputPeer,
    text: &str,
    random_id: i64,
) -> Result<i32, ProtocolError> {
    let req = MessagesSendMessageRequest {
        peer: Some(peer),
        message: text.to_string(),
        random_id,
        ..Default::default()
    };
    let context = base.context(sender, ApiMethodId::ApiMessagesSendmessage);
    let bytes = handler.handle(&context, &req.encode_to_vec())?;
    let response = MessagesSendMessageResponse::decode(bytes.as_slice()).expect("decode response");
    let Some(uk_updates::Kind::Updates(updates)) = response.result.and_then(|r| r.kind) else {
        panic!("sendMessage returns Updates");
    };
    let id = updates.updates.iter().find_map(|u| match u.kind.as_ref() {
        Some(uk_update::Kind::UpdateNewMessage(m)) => {
            match m.message.as_ref().and_then(|m| m.kind.as_ref()) {
                Some(uk_message::Kind::MessageZymix(z)) => Some(z.id),
                _ => None,
            }
        }
        _ => None,
    });
    Ok(id.expect("UpdateNewMessage with MessageZymix"))
}

// ---------------------------------------------------------------- AB-H-24: idempotency (R4–R7)

#[test]
fn should_store_one_message_and_return_same_id_when_random_id_is_retried() {
    // given
    let fx = Fixture::new("h24_retry");
    let first = fx
        .send(SENDER, user_peer(RECIPIENT), "hello", 7001)
        .expect("first send");
    let counter_after_first = fx.highest_counter();
    // when
    let retry = fx
        .send(SENDER, user_peer(RECIPIENT), "hello", 7001)
        .expect("retry is not an error");
    // then
    assert_eq!(retry, first, "the retry returns the original message id");
    assert_eq!(fx.messages(), 1, "one protocol_messages row");
    assert_eq!(fx.pts_rows(SENDER), 1, "the sender pts advanced once");
    assert_eq!(fx.pts_rows(RECIPIENT), 1, "the recipient got one update");
    assert_eq!(
        fx.highest_counter(),
        counter_after_first,
        "a retry allocates no pts"
    );
}

#[test]
fn should_return_conflict_and_write_nothing_when_random_id_is_reused_with_other_content() {
    // given
    let fx = Fixture::new("h24_conflict");
    fx.send(SENDER, user_peer(RECIPIENT), "hello", 7002)
        .expect("first send");
    let rows_before = fx.all_pts_rows();
    // when
    let err = fx
        .send(SENDER, user_peer(RECIPIENT), "something else", 7002)
        .expect_err("conflict");
    // then
    assert!(format!("{err:?}").contains("REQUEST_CONFLICT"), "{err:?}");
    assert_eq!(fx.messages(), 1);
    assert_eq!(
        fx.all_pts_rows(),
        rows_before,
        "a conflicting retry writes no update"
    );
}

#[test]
fn should_store_one_message_when_the_same_random_id_is_sent_concurrently() {
    // given
    let fx = Fixture::new("h24_concurrent");
    let handler = Arc::clone(&fx.handler);
    let base = &fx.base;
    // when
    let ids: Vec<i32> = std::thread::scope(|s| {
        let joins: Vec<_> = (0..8)
            .map(|_| {
                let handler = Arc::clone(&handler);
                s.spawn(move || {
                    send_with(&handler, base, SENDER, user_peer(RECIPIENT), "hello", 7003)
                })
            })
            .collect();
        joins
            .into_iter()
            .map(|j| j.join().expect("thread").expect("every retry succeeds"))
            .collect()
    });
    // then
    assert!(
        ids.windows(2).all(|w| w[0] == w[1]),
        "every caller sees the same id: {ids:?}"
    );
    assert_eq!(fx.messages(), 1);
    assert_eq!(fx.pts_rows(SENDER), 1);
    assert_eq!(fx.pts_rows(RECIPIENT), 1);
}

#[test]
fn should_accept_both_messages_when_two_senders_with_equal_pts_write_to_one_recipient() {
    // given: both senders are at pts 0, so both messages get id 1
    let fx = Fixture::new("h24_collision_user");
    // when
    let a = fx.send(SENDER, user_peer(RECIPIENT), "from a", 7004);
    let b = fx.send(OTHER_SENDER, user_peer(RECIPIENT), "from b", 7004);
    // then
    assert!(a.is_ok() && b.is_ok(), "a={a:?} b={b:?}");
    assert_eq!(fx.messages(), 2);
    assert_eq!(fx.pts_rows(RECIPIENT), 2);
}

#[test]
fn should_accept_both_messages_when_two_members_with_equal_pts_write_to_one_chat() {
    // given: a chat message advances every member's pts, so the members' pts are first moved apart with
    // direct messages: SENDER reaches 5, sends to the chat as id 6 (OTHER_SENDER goes 0 → 1), then OTHER_SENDER
    // reaches 5 and its chat message is also id 6.
    let fx = Fixture::new("h24_collision_chat");
    let chat = fx.create_chat_with_members(&[SENDER, OTHER_SENDER, RECIPIENT]);
    const ELSEWHERE: i64 = 40;
    const ELSEWHERE_TOO: i64 = 41; // a different recipient, so the direct messages themselves cannot collide
    for i in 0..5 {
        fx.send(SENDER, user_peer(ELSEWHERE), "dm", 7010 + i)
            .expect("dm");
    }
    let a = fx.send(SENDER, chat_peer(chat), "from a", 7005);
    for i in 0..4 {
        fx.send(OTHER_SENDER, user_peer(ELSEWHERE_TOO), "dm", 7020 + i)
            .expect("dm");
    }
    // when
    let b = fx.send(OTHER_SENDER, chat_peer(chat), "from b", 7006);
    // then
    assert_eq!(a.as_ref().ok(), Some(&6), "a={a:?}");
    assert!(b.is_ok(), "b={b:?}");
    assert_eq!(fx.messages(), 11);
}

// ---------------------------------------------------------------- AB-H-23: atomicity (R1–R3)

#[test]
fn should_write_no_update_and_publish_nothing_when_storing_the_message_fails() {
    // given
    let fx = Fixture::new("h23_message_fails");
    fx.fail_inserts("protocol_messages", "NEW.content = 'boom'");
    // when
    let result = fx.send(SENDER, user_peer(RECIPIENT), "boom", 7101);
    // then
    assert!(result.is_err(), "the failure reaches the caller");
    assert_eq!(fx.messages(), 0);
    assert_eq!(fx.all_pts_rows(), 0, "no pts update without its message");
    assert_eq!(fx.highest_counter(), 0, "no pts allocated");
    assert_eq!(fx.published(), 0, "nothing pushed");
}

#[test]
fn should_return_error_and_store_nothing_when_the_recipient_update_fails() {
    // given
    let fx = Fixture::new("h23_update_fails");
    fx.fail_inserts("pts_messages", &format!("NEW.user_id = {RECIPIENT}"));
    // when
    let result = fx.send(SENDER, user_peer(RECIPIENT), "hello", 7102);
    // then
    assert!(result.is_err(), "a failed update write is not swallowed");
    assert_eq!(fx.messages(), 0, "no message without its updates");
    assert_eq!(fx.all_pts_rows(), 0, "the sender update rolled back too");
    assert_eq!(fx.outbox(), 0);
    assert_eq!(fx.published(), 0);
}

#[test]
fn should_leave_no_trace_when_the_last_statement_before_commit_fails() {
    // given: the outbox insert stands in for a crash right before commit
    let fx = Fixture::new("h23_last_statement");
    fx.fail_inserts("domain_outbox", "true");
    // when
    let result = fx.send(SENDER, user_peer(RECIPIENT), "hello", 7103);
    // then
    assert!(result.is_err());
    assert_eq!(fx.messages(), 0);
    assert_eq!(fx.all_pts_rows(), 0);
    assert_eq!(fx.highest_counter(), 0);
    assert_eq!(
        fx.count("SELECT count(*)::bigint AS n FROM im_send_dedup"),
        0
    );
    assert_eq!(fx.published(), 0);
}

#[test]
fn should_commit_message_updates_and_outbox_together_and_publish_after_commit_when_send_succeeds() {
    // given
    let fx = Fixture::new("h23_success");
    // when
    let id = fx
        .send(SENDER, user_peer(RECIPIENT), "hello", 7104)
        .expect("send");
    // then
    assert_eq!(id, 1);
    assert_eq!(fx.messages(), 1);
    assert_eq!(fx.pts_rows(SENDER), 1);
    assert_eq!(fx.pts_rows(RECIPIENT), 1);
    assert_eq!(fx.outbox(), 1);
    assert_eq!(
        fx.count(
            "SELECT count(*)::bigint AS n FROM im_send_dedup WHERE client_message_id = '7104'"
        ),
        1
    );
    assert_eq!(
        fx.published(),
        2,
        "one push per recipient of an update, after commit"
    );
}
