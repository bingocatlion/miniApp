//! AB-H-23 / AB-H-24: `messages.sendMessage` is one PostgreSQL transaction and idempotent by `random_id`
//! (design: docs/detailed-design/services/ab-im-legacy-send-fix.md, requirements R1–R7).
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

#[path = "support/wire2_socket.rs"]
mod wire2_socket;

#[path = "support/welcome_acceptance.rs"]
mod welcome_acceptance;

#[path = "support/envelope_sdk_acceptance.rs"]
mod envelope_sdk_acceptance;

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

/// A welcome sent before the device's first sync must be available through DM history.
#[test]
fn should_read_plain_history_only_for_the_authenticated_app_and_dm_pair() {
    use diesel::r2d2::{ConnectionManager, Pool};
    use diesel::PgConnection;
    use im_protocol::protocol::{
        messages_messages, MessagesGetHistoryRequest, MessagesGetHistoryResponse,
    };
    use mp_server::messaging::message_ops_handlers::MessagesGetHistoryHandler;
    use mp_server::repository::diesel_impl::{
        DieselChannelParticipantRepository, DieselChannelRepository,
        DieselChatParticipantRepository, DieselChatRepository, DieselMessageRepository,
        DieselTenantAppMappingRepository,
    };

    // given
    let (base, url) = Base::with_database_url("welcome_history");
    let fx = Fixture {
        handler: Arc::new(base.send_message_handler()),
        base,
    };
    let tenant = pg_test_db::DEFAULT_TEST_TENANT;
    fx.exec(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES
         ('{tenant}', 'Welcome', 'welcome.example') ON CONFLICT (id) DO NOTHING"
    ));
    let welcome = fx
        .send(SENDER, user_peer(RECIPIENT), "welcome", 8001)
        .unwrap();
    let reply = fx
        .send(RECIPIENT, user_peer(SENDER), "reply", 8002)
        .unwrap();
    fx.send(OTHER_SENDER, user_peer(RECIPIENT), "another DM", 8003)
        .unwrap();
    fx.send(SENDER, user_peer(RECIPIENT), "removed message", 8005)
        .unwrap();
    fx.exec(
        "UPDATE ab_im.protocol_messages SET content_state = 'tombstoned', tombstoned_at = now()
         WHERE content = 'removed message'",
    );
    let foreign_app_id = fx.app_id + 1;
    let foreign_tenant = uuid::Uuid::new_v4();
    fx.exec(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES
             ('{foreign_tenant}', 'Foreign', 'foreign.example');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{foreign_tenant}', {foreign_app_id}, mp_platform.uuid_v7(), 'sandbox');"
    ));
    let foreign = Base {
        pool: fx.pool.clone(),
        manager: fx.manager.clone(),
        app_id: foreign_app_id,
    };
    send_with(
        &fx.handler,
        &foreign,
        SENDER,
        user_peer(RECIPIENT),
        "foreign app",
        8004,
    )
    .unwrap();
    let separator = if url.contains('?') { '&' } else { '?' };
    let app_url = format!("{url}{separator}options=-c%20role%3Dab_im_app");
    let read_pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::<PgConnection>::new(app_url))
        .unwrap();
    let history = MessagesGetHistoryHandler::new(
        Arc::new(DieselChatRepository::new(read_pool.clone())),
        Arc::new(DieselChatParticipantRepository::new(read_pool.clone())),
        Arc::new(DieselChannelRepository::new(read_pool.clone())),
        Arc::new(DieselChannelParticipantRepository::new(read_pool.clone())),
        Arc::new(DieselMessageRepository::new(read_pool.clone())),
        Arc::new(DieselTenantAppMappingRepository::new(read_pool)),
    );
    let history_context = |tenant: String| {
        im_protocol::RpcContext::builder()
            .connection_id("welcome-history".into())
            .session_id(1)
            .device_id(1)
            .request_id(1)
            .user_id(Some(RECIPIENT))
            .app_id(Some(fx.app_id))
            .tenant_id(Some(tenant))
            .method_id(ApiMethodId::ApiMessagesGethistory as i32)
            .build()
    };
    let context = history_context(tenant.into());
    let read = |offset_id, min_id, max_id, add_offset| {
        let request = MessagesGetHistoryRequest {
            peer: Some(user_peer(SENDER)),
            limit: 10,
            offset_id,
            min_id,
            max_id,
            add_offset,
            ..Default::default()
        };
        let bytes = history.handle(&context, &request.encode_to_vec()).unwrap();
        let result = MessagesGetHistoryResponse::decode(bytes.as_slice()).unwrap();
        let Some(messages_messages::Kind::MessagesMessages(page)) =
            result.result.and_then(|result| result.kind)
        else {
            panic!("expected private history page");
        };
        assert!(page.chats.is_empty());
        page.messages
            .into_iter()
            .map(|message| match message.kind {
                Some(uk_message::Kind::MessageZymix(message)) => (message.id, message.payload),
                kind => panic!("unexpected history message {kind:?}"),
            })
            .collect::<Vec<_>>()
    };

    // when
    let latest = read(0, 0, 0, 0);

    // then
    assert_eq!(
        latest,
        [(reply, "reply".into()), (welcome, "welcome".into())]
    );
    assert_eq!(read(reply, 0, 0, 0), [(welcome, "welcome".into())]);
    assert_eq!(read(0, welcome, 0, 0), [(reply, "reply".into())]);
    assert!(read(0, welcome, reply, 0).is_empty());
    assert_eq!(read(0, 0, 0, 1), [(welcome, "welcome".into())]);
    let denied = history.handle(&history_context(foreign_tenant.to_string()), &[]);
    assert!(
        matches!(denied, Err(ProtocolError::AuthenticationFailed(reason))
        if reason == "TENANT_APP_SCOPE_MISMATCH")
    );
}

/// A welcome written before first sync is the recipient's private dialog top message.
#[test]
fn should_list_the_pre_sync_welcome_in_the_recipient_dialog_under_rls() {
    use diesel::r2d2::{ConnectionManager, Pool};
    use diesel::PgConnection;
    use im_protocol::protocol::{
        dialog, messages_dialogs, peer, MessagesGetDialogsRequest, MessagesGetDialogsResponse,
    };
    use mp_server::messaging::message_ops_handlers::MessagesGetDialogsHandler;
    use mp_server::repository::diesel_impl::{
        DieselChannelParticipantRepository, DieselChannelRepository, DieselChatRepository,
        DieselDialogRepository, DieselMessageRepository, DieselTenantAppMappingRepository,
    };

    // given
    let (mut base, url) = Base::with_database_url("welcome_dialogs");
    base.app_id += 1;
    pg_test_db::bind_test_apps(&base.pool, &[base.app_id]);
    let fx = Fixture {
        handler: Arc::new(base.send_message_handler()),
        base,
    };
    let foreign_app_id = fx.app_id + 1;
    let foreign_tenant = uuid::Uuid::new_v4();
    fx.exec(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES ('{foreign_tenant}', 'Foreign', 'foreign.example');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{foreign_tenant}', {foreign_app_id}, mp_platform.uuid_v7(), 'sandbox');"
    ));
    let foreign = Base {
        pool: fx.pool.clone(),
        manager: fx.manager.clone(),
        app_id: foreign_app_id,
    };
    send_with(
        &fx.handler,
        &foreign,
        OTHER_SENDER,
        user_peer(RECIPIENT),
        "foreign dialog",
        8013,
    )
    .unwrap();
    let separator = if url.contains('?') { '&' } else { '?' };
    let app_url = format!("{url}{separator}options=-c%20role%3Dab_im_app");
    let read_pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::<PgConnection>::new(app_url))
        .unwrap();
    let sender = Base {
        pool: read_pool.clone(),
        manager: fx.manager.clone(),
        app_id: fx.app_id,
    };
    let send = sender.send_message_handler();
    let welcome_id = send_with(
        &send,
        &sender,
        SENDER,
        user_peer(RECIPIENT),
        "welcome",
        8011,
    )
    .unwrap();
    send_with(
        &send,
        &sender,
        SENDER,
        user_peer(OTHER_SENDER),
        "another dialog",
        8012,
    )
    .unwrap();
    let handler = MessagesGetDialogsHandler::new(
        Arc::new(DieselDialogRepository::new(read_pool.clone())),
        Arc::new(DieselChatRepository::new(read_pool.clone())),
        Arc::new(DieselChannelRepository::new(read_pool.clone())),
        Arc::new(DieselChannelParticipantRepository::new(read_pool.clone())),
        Arc::new(DieselMessageRepository::new(read_pool.clone())),
        Arc::new(DieselTenantAppMappingRepository::new(read_pool)),
    );
    let list = |user_id, folder_id| {
        let context = im_protocol::RpcContext::builder()
            .connection_id("welcome-dialogs".into())
            .session_id(1)
            .device_id(1)
            .request_id(1)
            .user_id(Some(user_id))
            .app_id(Some(fx.app_id))
            .tenant_id(Some(pg_test_db::DEFAULT_TEST_TENANT.into()))
            .method_id(ApiMethodId::ApiMessagesGetdialogs as i32)
            .build();
        let request = MessagesGetDialogsRequest {
            limit: 20,
            folder_id,
            ..Default::default()
        };
        let bytes = handler.handle(&context, &request.encode_to_vec()).unwrap();
        let response = MessagesGetDialogsResponse::decode(bytes.as_slice()).unwrap();
        match response.result.and_then(|result| result.kind).unwrap() {
            messages_dialogs::Kind::MessagesDialogs(page) => (page.dialogs, page.messages),
            messages_dialogs::Kind::MessagesDialogsSlice(page) => (page.dialogs, page.messages),
            other => panic!("unexpected dialog result {other:?}"),
        }
    };
    let is_welcome = |message: &im_protocol::protocol::UkMessage| {
        matches!(
            message.kind.as_ref(), Some(uk_message::Kind::MessageZymix(message))
            if message.id == welcome_id && message.payload == "welcome"
        )
    };

    // when and then
    let check_recipient = |folder_id| {
        let (dialogs, messages) = list(RECIPIENT, folder_id);
        assert_eq!(
            dialogs.len(),
            1,
            "only the recipient's dialog in the bound app is visible"
        );
        let Some(dialog::Kind::Dialog(entry)) = dialogs[0].kind.as_ref() else {
            panic!("expected private dialog");
        };
        assert!(
            matches!(entry.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
            Some(peer::Kind::PeerUser(user)) if user.user_id == SENDER && user.app_id == Some(fx.app_id))
        );
        assert_eq!(entry.top_message, welcome_id);
        assert_eq!(messages.len(), 1);
        assert!(is_welcome(&messages[0]));
    };
    check_recipient(None);
    check_recipient(Some(0));

    // Old messages can predate the dialog snapshots. Both sides still see their own history.
    fx.exec(&format!(
        "DELETE FROM ab_im.dialogs WHERE app_id = {}",
        fx.app_id
    ));
    check_recipient(None);
    let (sent_dialogs, sent_messages) = list(SENDER, None);
    assert_eq!(sent_dialogs.len(), 2);
    assert_eq!(
        sent_messages
            .iter()
            .filter(|message| is_welcome(message))
            .count(),
        1
    );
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

/// Group writes and their Updates use the same app even when roster rows share a chat ID.
#[test]
fn should_scope_group_send_and_revoke_to_the_same_application() {
    use im_protocol::protocol::MessagesDeleteMessagesRequest;
    use mp_server::messaging::message_ops_handlers::DeleteMessagesHandler;
    use mp_server::repository::diesel_impl::{
        DieselChatParticipantRepository, DieselDialogRepository, DieselMessageRepository,
    };

    let fx = Fixture::new("legacy_group_fanout_app_scope");
    let chat = fx.create_chat_with_members(&[SENDER, OTHER_SENDER]);
    let other_app = fx.app_id + 811;
    const OTHER_APP_MEMBER: i64 = 99;
    pg_test_db::bind_test_apps(&fx.pool, &[other_app]);
    fx.exec(&format!(
        "INSERT INTO ab_im.chat_participants (app_id, chat_id, user_id) \
         VALUES ({other_app}, {chat}, {OTHER_APP_MEMBER})"
    ));

    let id = fx
        .send(SENDER, chat_peer(chat), "scoped group message", 6210)
        .unwrap();
    assert_eq!(fx.pts_rows(OTHER_SENDER), 1);
    assert_eq!(fx.pts_rows(OTHER_APP_MEMBER), 0);
    assert!(matches!(
        fx.send(OTHER_APP_MEMBER, chat_peer(chat), "other app member", 6211),
        Err(ProtocolError::RpcError { code: 403, .. })
    ));

    let revoke = DeleteMessagesHandler::new_with_manager_and_chat_participants(
        Arc::new(send_fixture::NoAdminLog),
        Arc::new(DieselMessageRepository::new(fx.pool.clone())),
        Arc::new(DieselDialogRepository::new(fx.pool.clone())),
        fx.manager.clone(),
        Arc::new(DieselChatParticipantRepository::new(fx.pool.clone())),
    );
    let request = MessagesDeleteMessagesRequest {
        id: vec![id],
        revoke: Some(true),
    }
    .encode_to_vec();
    let read = |caller| {
        revoke.handle(
            &fx.context(caller, ApiMethodId::ApiMessagesDeletemessages),
            &request,
        )
    };
    assert!(matches!(
        read(OTHER_APP_MEMBER),
        Err(ProtocolError::RpcError { code: 403, .. })
    ));
    assert_eq!(fx.messages(), 1);
    assert_eq!(fx.pts_rows(OTHER_APP_MEMBER), 0);
    read(SENDER).unwrap();
    assert_eq!(fx.messages(), 0);
    assert!(fx.pts_rows(OTHER_SENDER) > 1);
    assert_eq!(fx.pts_rows(OTHER_APP_MEMBER), 0);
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
