//! S4-C03..C14 (P2-IM): repository behaviour on the aligned ab_im schema (fully migrated throwaway PostgreSQL,
//! tests/support/pg_test_db.rs; needs TEST_DATABASE_URL or DATABASE_URL).
//!
//! Contract per task:
//! * C03 tenant_app_id_mappings upsert binds a platform app + environment (deterministic interim binding).
//! * C04 core users require a public tenant and do not allocate platform terminal identities.
//! * C05 messages: UUIDv7 msg_uid; idempotent send by (app, sender, client_message_id) with the same content;
//!   a different content is REQUEST_CONFLICT; im_send_dedup and domain_outbox commit with the message (C16).
//! * C06/C07 member intervals + member_revision; 201st member CutoverGroup; set-once cutover pointers.
//! * C09 contact request flow; host mirrors read-only.
//! * C10 shared dialogs (owner None) are stored with owner 0 and keep the upstream owner semantics.
//! * C11 legacy messages tables are gone.
//! * C12 runtime tables exist by migration; dead letters carry app/tenant; counters/cleanup runtime columns.
//! * C13 a pts counter reset bumps stream_epoch; the epoch never decreases.
//! * C14 per-user message hiding.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::connection::SimpleConnection;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use diesel::{QueryableByName, RunQueryDsl};
use mp_server::db::DbPool;
use mp_server::repository::dialog_repository::{DialogData, DialogRepository};
use mp_server::repository::diesel_impl::{
    DieselChatParticipantRepository, DieselContactRepository, DieselContactRequestRepository,
    DieselDialogRepository, DieselGroupMembershipRepository, DieselMessageRepository,
    DieselMessageVisibilityRepository, DieselTenantAppMappingRepository, DieselUserRepository,
};
use mp_server::repository::{
    ChatParticipantRepository, ContactRepository, ContactRequestRepository, ContactSource,
    ContactState, GroupMembershipRepository, GroupPeer, MessageRepository,
    MessageVisibilityRepository, NewChatParticipantEntity, NewMessageEntity, NewUserEntity,
    ParticipantRole, RepositoryError, TenantAppMappingRepository, UserRepository,
};
use uuid::Uuid;

#[derive(QueryableByName)]
struct N {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

#[derive(QueryableByName)]
struct T {
    #[diesel(sql_type = Nullable<Text>)]
    v: Option<String>,
}

#[derive(QueryableByName)]
struct B {
    #[diesel(sql_type = Bool)]
    b: bool,
}

fn pool(label: &str) -> DbPool {
    pg_test_db::fresh_pool(label, 4)
}

fn exec(pool: &DbPool, sql: &str) {
    pool.get()
        .expect("conn")
        .batch_execute(sql)
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
}

fn try_exec(pool: &DbPool, sql: &str) -> Result<(), diesel::result::Error> {
    pool.get().expect("conn").batch_execute(sql)
}

fn count(pool: &DbPool, sql: &str) -> i64 {
    diesel::sql_query(sql)
        .get_result::<N>(&mut pool.get().expect("conn"))
        .expect(sql)
        .n
}

fn text(pool: &DbPool, sql: &str) -> Option<String> {
    diesel::sql_query(sql)
        .get_result::<T>(&mut pool.get().expect("conn"))
        .expect(sql)
        .v
}

fn boolean(pool: &DbPool, sql: &str) -> bool {
    diesel::sql_query(sql)
        .get_result::<B>(&mut pool.get().expect("conn"))
        .expect(sql)
        .b
}

/// Binds `app_id` to a fresh tenant and returns the tenant.
fn bind_app(pool: &DbPool, app_id: i64) -> Uuid {
    let tenant = Uuid::now_v7();
    exec(
        pool,
        &format!(
            "INSERT INTO tenant_app_id_mappings (tenant_id, app_id, label, ab_app_id, environment) \
             VALUES ('{tenant}', {app_id}, 't', ab_im.legacy_ab_app_id('{tenant}', {app_id}), 'sandbox')"
        ),
    );
    tenant
}

fn message(
    app_id: i64,
    sender: i64,
    peer: i64,
    content: &str,
    protocol_id: i32,
    random_id: i64,
) -> NewMessageEntity {
    let mut m = NewMessageEntity::new(app_id, sender, "text".into(), "user".into(), content.into());
    m.target_id = Some(peer.to_string());
    m.protocol_message_id = Some(protocol_id);
    m.metadata = Some(serde_json::json!({ "protocol_sender_id": sender, "random_id": random_id }));
    m
}

// ---------------------------------------------------------------- C03 / C04

#[tokio::test]
async fn c03_mapping_upsert_binds_an_platform_app_and_environment() {
    let pool = pool("c03_mapping");
    let tenant = Uuid::now_v7();
    exec(
        &pool,
        &format!("INSERT INTO tenants (id, name, domain) VALUES ('{tenant}', 't', 'c03-{tenant}')"),
    );
    let repo = DieselTenantAppMappingRepository::new(pool.clone());
    repo.upsert(tenant, 301, Some("first".into()))
        .await
        .expect("upsert");
    repo.upsert(tenant, 301, Some("renamed".into()))
        .await
        .expect("upsert again");
    let binding = text(&pool, "SELECT ab_app_id::text || '/' || environment AS v FROM tenant_app_id_mappings WHERE app_id = 301").expect("row");
    let expected = text(
        &pool,
        &format!("SELECT ab_im.legacy_ab_app_id('{tenant}', 301)::text || '/production' AS v"),
    )
    .expect("fn");
    assert_eq!(
        binding, expected,
        "Rust and SQL interim bindings agree and a label update keeps the binding"
    );
    assert_eq!(
        mp_server::repository::diesel_impl::legacy_ab_app_id(tenant, 301).to_string(),
        expected.split('/').next().unwrap()
    );
    // one mp-platform app + environment binds exactly one protocol app_id
    let err = try_exec(
        &pool,
        &format!(
            "INSERT INTO tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment) \
             VALUES ('{tenant}', 302, ab_im.legacy_ab_app_id('{tenant}', 301), 'production')"
        ),
    );
    assert!(err.is_err(), "UNIQUE(ab_app_id, environment)");
}

/// Protects the core account and terminal identity boundary in ADR-0007.
#[tokio::test]
async fn c04_core_users_require_public_tenant_and_do_not_allocate_im_identity() {
    let pool = pool("c04_users");
    let tenant = Uuid::now_v7();
    let repo = DieselUserRepository::new(pool.clone());
    let new_user = || {
        NewUserEntity::new(
            9_001,
            tenant,
            "alice".into(),
            "alice@example.test".into(),
            "x".into(),
        )
    };
    let missing_tenant = repo.create(new_user()).await.unwrap_err();
    assert!(
        matches!(missing_tenant, RepositoryError::Query(ref message) if message.contains("users_tenant_id_fkey")),
        "unexpected missing-tenant result: {missing_tenant}"
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) AS n FROM public.users WHERE id = 9001"
        ),
        0
    );

    exec(&pool, &format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES ('{tenant}', 'Core Accounts', 'c04.example')"
    ));
    let user = repo
        .create(new_user())
        .await
        .expect("create a core user with an existing tenant");
    assert_eq!(user.id, 9_001);
    assert_eq!(user.tenant_id, tenant);
    assert_eq!(
        text(
            &pool,
            "SELECT account_kind AS v FROM public.users WHERE id = 9001 AND public_id IS NOT NULL",
        )
        .as_deref(),
        Some("developer")
    );
    for table in ["mp_auth.mp_user", "mp_im.user_map"] {
        assert_eq!(
            count(
                &pool,
                &format!("SELECT count(*) AS n FROM {table} WHERE tenant_id = '{tenant}'")
            ),
            0,
            "creating a core account must not insert into {table}"
        );
    }
}

// ---------------------------------------------------------------- C05 / C16

#[tokio::test]
async fn c05_send_is_idempotent_by_client_message_id_and_writes_dedup_and_outbox_in_one_tx() {
    let pool = pool("c05_send");
    let tenant = bind_app(&pool, 501);
    let repo = DieselMessageRepository::new(pool.clone());

    let first = repo
        .create(message(501, 11, 12, "hello", 1, 777))
        .await
        .expect("send");
    assert_eq!(first.id.get_version_num(), 7, "msg_uid is UUIDv7");
    let retry = repo
        .create(message(501, 11, 12, "hello", 1, 777))
        .await
        .expect("idempotent retry");
    assert_eq!(
        retry.id, first.id,
        "same client id + same content returns the first message"
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*)::bigint AS n FROM protocol_messages WHERE app_id = 501"
        ),
        1
    );

    let conflict = repo
        .create(message(501, 11, 12, "different", 2, 777))
        .await
        .expect_err("conflict");
    assert!(
        matches!(&conflict, RepositoryError::AlreadyExists(m) if m.starts_with("REQUEST_CONFLICT")),
        "{conflict:?}"
    );

    let row = text(
        &pool,
        &format!(
            "SELECT m.tenant_id::text || '/' || m.client_message_id || '/' || (m.content_hash = sha256('hello'::bytea))::text \
             || '/' || d.msg_uid::text AS v FROM protocol_messages m JOIN im_send_dedup d ON d.msg_uid = m.id WHERE m.id = '{}'",
            first.id
        ),
    )
    .expect("row");
    assert_eq!(row, format!("{tenant}/777/true/{}", first.id));
    assert_eq!(
        count(&pool, &format!("SELECT count(*)::bigint AS n FROM domain_outbox WHERE event_type = 'im.message.accepted' AND aggregate_ref = '{}' AND tenant_id = '{tenant}'", first.id)),
        1,
        "domain event written once with the message"
    );
    assert!(
        try_exec(&pool, "UPDATE im_send_dedup SET protocol_message_id = 9").is_err(),
        "dedup registry is append-only"
    );
}

#[tokio::test]
async fn c05_send_for_an_unbound_app_fails_closed_and_writes_nothing() {
    let pool = pool("c05_unbound");
    let repo = DieselMessageRepository::new(pool.clone());
    let err = repo
        .create(message(599, 11, 12, "x", 1, 1))
        .await
        .expect_err("unbound app");
    assert!(matches!(err, RepositoryError::Validation(_)), "{err:?}");
    assert_eq!(
        count(&pool, "SELECT count(*)::bigint AS n FROM protocol_messages"),
        0
    );
    assert_eq!(
        count(&pool, "SELECT count(*)::bigint AS n FROM domain_outbox"),
        0
    );
}

// ---------------------------------------------------------------- C06 / C07

fn create_chat(pool: &DbPool, app_id: i64, max: i32) -> i64 {
    count(
        pool,
        &format!(
            "INSERT INTO chats (title, chat_type, creator_id, max_participants, app_id, pts) \
             VALUES ('g', 'private', 1, {max}, {app_id}, 40) RETURNING id AS n"
        ),
    )
}

#[tokio::test]
async fn c07_join_and_leave_open_and_close_member_intervals_and_bump_member_revision() {
    let pool = pool("c07_periods");
    let app_id = mp_server::config::get_default_app_id(); // bound by pg_test_db (default test app)
    let chat = create_chat(&pool, app_id, 200);
    let participants = DieselChatParticipantRepository::new(pool.clone());
    let membership = DieselGroupMembershipRepository::new(pool.clone());

    participants
        .add_for_app(
            app_id,
            NewChatParticipantEntity {
                chat_id: chat,
                user_id: 7,
                role: ParticipantRole::Member,
                inviter_id: None,
            },
        )
        .await
        .expect("join");
    exec(
        &pool,
        &format!("UPDATE chats SET pts = 50 WHERE id = {chat}"),
    );
    participants
        .remove_for_app(app_id, chat, 7)
        .await
        .expect("leave");
    exec(
        &pool,
        &format!("UPDATE chats SET pts = 60 WHERE id = {chat}"),
    );
    participants
        .add_for_app(
            app_id,
            NewChatParticipantEntity {
                chat_id: chat,
                user_id: 7,
                role: ParticipantRole::Member,
                inviter_id: None,
            },
        )
        .await
        .expect("rejoin");

    let periods = membership
        .member_periods(app_id, GroupPeer::Chat(chat), 7)
        .await
        .expect("periods");
    assert_eq!(periods.len(), 2, "rejoin opens a new interval");
    assert_eq!(
        (
            periods[0].joined_pts,
            periods[0].left_pts,
            periods[0].state.as_str()
        ),
        (40, Some(50), "left")
    );
    assert_eq!(
        (
            periods[1].joined_pts,
            periods[1].left_pts,
            periods[1].state.as_str()
        ),
        (60, None, "joined")
    );
    assert!(membership
        .is_visible_to_member(app_id, GroupPeer::Chat(chat), 7, 45)
        .await
        .unwrap());
    assert!(
        !membership
            .is_visible_to_member(app_id, GroupPeer::Chat(chat), 7, 55)
            .await
            .unwrap(),
        "gap between intervals"
    );
    assert!(membership
        .is_visible_to_member(app_id, GroupPeer::Chat(chat), 7, 61)
        .await
        .unwrap());
    assert_eq!(
        count(
            &pool,
            &format!("SELECT member_revision AS n FROM chats WHERE id = {chat}")
        ),
        3
    );
    assert!(
        try_exec(
            &pool,
            &format!("UPDATE chats SET member_revision = 0 WHERE id = {chat}")
        )
        .is_err(),
        "monotonic"
    );
}

#[tokio::test]
async fn c06_the_201st_member_cuts_the_chat_over_to_a_megagroup_channel_once() {
    let pool = pool("c06_cutover");
    let app_id = mp_server::config::get_default_app_id(); // bound by pg_test_db (default test app)
    let chat = create_chat(&pool, app_id, 200);
    exec(
        &pool,
        &format!(
            "INSERT INTO chat_participants (chat_id, user_id, role, app_id) \
             SELECT {chat}, g, CASE WHEN g = 1 THEN 'creator' ELSE 'member' END, {app_id} FROM generate_series(1, 200) g"
        ),
    );
    let participants = DieselChatParticipantRepository::new(pool.clone());
    participants
        .add_for_app(
            app_id,
            NewChatParticipantEntity {
                chat_id: chat,
                user_id: 201,
                role: ParticipantRole::Member,
                inviter_id: None,
            },
        )
        .await
        .expect("201st member");

    let channel = count(
        &pool,
        &format!("SELECT migrated_to_channel_id AS n FROM chats WHERE id = {chat}"),
    );
    assert_eq!(
        count(
            &pool,
            &format!("SELECT cut_message_id AS n FROM chats WHERE id = {chat}")
        ),
        40
    );
    assert_eq!(
        text(&pool, &format!("SELECT channel_type || '/' || migrated_from_chat_id AS v FROM channels WHERE id = {channel}")).unwrap(),
        format!("megagroup/{chat}")
    );
    assert_eq!(count(&pool, &format!("SELECT count(*)::bigint AS n FROM channel_participants WHERE channel_id = {channel}")), 201);
    assert_eq!(
        text(&pool, &format!("SELECT role AS v FROM channel_participants WHERE channel_id = {channel} AND user_id = 1")).unwrap(),
        "creator"
    );
    assert_eq!(
        text(&pool, &format!("SELECT state || '/' || route_epoch AS v FROM group_migration WHERE chat_id = {chat}")).unwrap(),
        "metadata_committed/1"
    );
    assert!(
        try_exec(&pool, &format!("UPDATE chats SET migrated_to_channel_id = migrated_to_channel_id + 1 WHERE id = {chat}")).is_err(),
        "cutover pointers are set once"
    );
    let again = DieselGroupMembershipRepository::new(pool.clone())
        .cutover_chat_to_channel(app_id, chat)
        .await;
    assert!(
        matches!(again, Err(RepositoryError::AlreadyExists(_))),
        "no repeated cutover / downgrade: {again:?}"
    );
}

// ---------------------------------------------------------------- C09

#[tokio::test]
async fn c09_contact_request_flow_and_read_only_host_mirrors() {
    let pool = pool("c09_contacts");
    let app_id = mp_server::config::get_default_app_id(); // bound by pg_test_db (default test app)
    let requests = DieselContactRequestRepository::new(pool.clone());
    let contacts = DieselContactRepository::new(pool.clone());

    let pending = requests
        .request_contact(app_id, 1, 2)
        .await
        .expect("request");
    assert_eq!(
        (pending.state, pending.source, pending.revision),
        (ContactState::Requested, ContactSource::Native, 0)
    );
    assert!(
        !contacts.has_contact(1, 2).await.unwrap(),
        "a pending request is not a contact yet"
    );
    let accepted = requests
        .respond_contact(app_id, 2, 1, true)
        .await
        .expect("accept");
    assert_eq!(
        (accepted.state, accepted.revision),
        (ContactState::Accepted, 1)
    );
    assert!(
        contacts.has_contact(1, 2).await.unwrap() && contacts.has_contact(2, 1).await.unwrap(),
        "both directions"
    );

    requests
        .request_contact(app_id, 3, 4)
        .await
        .expect("request");
    let declined = requests
        .respond_contact(app_id, 4, 3, false)
        .await
        .expect("decline");
    assert_eq!(declined.state, ContactState::Declined);
    assert!(
        matches!(
            requests.respond_contact(app_id, 4, 3, true).await,
            Err(RepositoryError::NotFound(_))
        ),
        "nothing pending"
    );

    exec(&pool, &format!("INSERT INTO user_contacts (app_id, owner_user_id, contact_user_id, source) VALUES ({app_id}, 5, 6, 'host_mirror')"));
    assert!(
        matches!(
            requests.request_contact(app_id, 5, 6).await,
            Err(RepositoryError::Validation(_))
        ),
        "host mirror read-only"
    );
    contacts
        .remove_contacts(5, vec![6])
        .await
        .expect("native remove ignores host mirrors");
    assert_eq!(
        count(
            &pool,
            "SELECT count(*)::bigint AS n FROM user_contacts WHERE owner_user_id = 5"
        ),
        1
    );
}

// ---------------------------------------------------------------- C10 / C11

#[tokio::test]
async fn c10_shared_dialogs_are_stored_with_owner_zero_and_keep_owner_semantics() {
    let pool = pool("c10_dialogs");
    bind_app(&pool, 1001);
    let repo = DieselDialogRepository::new(pool.clone());
    let shared = DialogData {
        app_id: 1001,
        owner_user_id: None,
        peer_type: "chat".into(),
        peer_id: 3001,
        top_message: 5,
        read_inbox_max: 0,
        unread_count: 0,
        pts: 5,
        folder_id: 0,
        pinned_order: None,
        notify_settings: None,
        notify_settings_from: None,
        updated_at: 1_700_000_000,
    };
    repo.upsert_dialog(&shared).expect("shared dialog");
    assert_eq!(
        count(
            &pool,
            "SELECT owner_user_id AS n FROM dialogs WHERE peer_id = 3001"
        ),
        0
    );
    let listed = repo
        .list_all_dialogs_for_owner(1001, 42, 0, 10)
        .expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(
        listed[0].owner_user_id, None,
        "stored 0 reads back as the shared owner"
    );
    assert!(try_exec(&pool, "INSERT INTO dialogs (app_id, owner_user_id, peer_type, peer_id) VALUES (1001, NULL, 'user', 1)").is_err());
}

#[test]
fn c11_legacy_message_tables_are_dropped() {
    let pool = pool("c11_legacy");
    assert!(!boolean(
        &pool,
        "SELECT to_regclass('messages') IS NOT NULL AS b"
    ));
    assert!(!boolean(
        &pool,
        "SELECT to_regclass('message_deliveries') IS NOT NULL AS b"
    ));
}

// ---------------------------------------------------------------- C12 / C13

#[test]
fn c12_runtime_tables_come_from_migrations_and_dead_letters_carry_their_tenant() {
    let pool = pool("c12_runtime");
    for t in ["device_ids", "device_records", "randoms", "p2p_call_states"] {
        assert!(
            boolean(
                &pool,
                &format!("SELECT to_regclass('ab_im.{t}') IS NOT NULL AS b")
            ),
            "{t}"
        );
    }
    for t in ["device_push_tokens", "device_push_token_records"] {
        assert!(
            !boolean(
                &pool,
                &format!("SELECT to_regclass('{t}') IS NOT NULL AS b")
            ),
            "{t} retired"
        );
    }
    let tenant = bind_app(&pool, 1201);
    exec(&pool, "INSERT INTO updates_dead_letters (id, event_payload, retry_count, reason, created_at, app_id, status) VALUES ('d1', 'p', 3, 'r', 1, 1201, 'pending')");
    assert_eq!(
        text(
            &pool,
            "SELECT tenant_id::text AS v FROM updates_dead_letters WHERE id = 'd1'"
        )
        .unwrap(),
        tenant.to_string()
    );
    exec(&pool, "INSERT INTO cleanup_tasks (id, partition_key, task_type, status, shard_id, parameters, retry_count, created_at) VALUES ('t1', 'pk', 'pts', 'pending', 2, '', 0, 1)");
    exec(&pool, "INSERT INTO pts_counters (partition_key, counter_value, deleted_value, confirmed_value) VALUES ('pk', 5, 1, 2)");
}

#[test]
fn c13_counter_reset_bumps_stream_epoch_which_never_decreases() {
    let pool = pool("c13_epoch");
    exec(
        &pool,
        "INSERT INTO pts_counters (partition_key, counter_value) VALUES ('p', 10)",
    );
    exec(
        &pool,
        "UPDATE pts_counters SET counter_value = 11 WHERE partition_key = 'p'",
    );
    assert_eq!(
        count(
            &pool,
            "SELECT stream_epoch::bigint AS n FROM pts_counters WHERE partition_key = 'p'"
        ),
        0
    );
    exec(
        &pool,
        "UPDATE pts_counters SET counter_value = 0 WHERE partition_key = 'p'",
    );
    assert_eq!(
        count(
            &pool,
            "SELECT stream_epoch::bigint AS n FROM pts_counters WHERE partition_key = 'p'"
        ),
        1,
        "reset starts a new epoch"
    );
    assert!(
        try_exec(
            &pool,
            "UPDATE pts_counters SET stream_epoch = 0 WHERE partition_key = 'p'"
        )
        .is_err(),
        "monotonic"
    );
}

// ---------------------------------------------------------------- C14

#[tokio::test]
async fn c14_hiding_messages_for_one_user_leaves_them_for_everyone_else() {
    let pool = pool("c14_hide");
    let tenant = bind_app(&pool, 1401);
    let messages = DieselMessageRepository::new(pool.clone());
    let a = messages
        .create(message(1401, 11, 12, "a", 1, 1))
        .await
        .expect("a");
    let b = messages
        .create(message(1401, 11, 12, "b", 2, 2))
        .await
        .expect("b");
    let hide = DieselMessageVisibilityRepository::new(pool.clone());

    assert_eq!(
        hide.hide_messages_for_user(1401, 12, vec![a.id, a.id])
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        hide.hide_messages_for_user(1401, 12, vec![a.id])
            .await
            .unwrap(),
        0,
        "idempotent"
    );
    assert_eq!(
        hide.hidden_message_ids(1401, 12, vec![a.id, b.id])
            .await
            .unwrap(),
        vec![a.id]
    );
    assert!(
        hide.hidden_message_ids(1401, 11, vec![a.id, b.id])
            .await
            .unwrap()
            .is_empty(),
        "other users unaffected"
    );
    assert_eq!(
        text(&pool, "SELECT tenant_id::text AS v FROM im_message_hidden").unwrap(),
        tenant.to_string()
    );
    assert_eq!(
        hide.unhide_messages_for_user(1401, 12, vec![a.id])
            .await
            .unwrap(),
        1
    );
    assert!(hide
        .hidden_message_ids(1401, 12, vec![a.id])
        .await
        .unwrap()
        .is_empty());
    hide.hide_messages_for_user(1401, 12, vec![b.id])
        .await
        .unwrap();
    exec(
        &pool,
        &format!("DELETE FROM protocol_messages WHERE id = '{}'", b.id),
    );
    assert_eq!(
        count(&pool, "SELECT count(*)::bigint AS n FROM im_message_hidden"),
        0,
        "removed with the message"
    );
}
