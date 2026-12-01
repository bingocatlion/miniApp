//! S4-C01/C02 (P2-IM): ab_im schema placement, TenantTx and row-level security on a fully migrated PostgreSQL
//! database (tests/support/pg_test_db.rs; needs TEST_DATABASE_URL or DATABASE_URL of a throwaway server).
//!
//! Contract:
//! * IM tables live in schema `ab_im` and resolve unqualified through the default search_path.
//! * `TenantTx` pins `ab.tenant_id` as the first statement of its transaction and the setting never outlives it.
//! * `ab_im.derive_tenant_id()` fills `tenant_id` from the app binding and rejects contradictions.
//! * For the service role `ab_im_app`, RLS shows nothing without a transaction tenant and only the tenant's rows
//!   inside `TenantTx`; cross-tenant writes are rejected.
#![cfg(feature = "diesel-backend")]

#[allow(dead_code)]
#[path = "support/device_token_endpoint_sql_contract.rs"]
mod device_token_contract;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::connection::{InstrumentationEvent, SimpleConnection};
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::sql_types::{BigInt, Text};
use diesel::{Connection, PgConnection, QueryableByName, RunQueryDsl};
use mp_server::repository::dialog_repository::DialogRepository;
use mp_server::repository::diesel_impl::tenant_tx::{current_tenant, resolve_app_tenant};
use mp_server::repository::diesel_impl::{
    DieselDeviceTokenEndpointRepository, DieselDialogRepository, DieselMessageRepository, TenantTx,
};
use mp_server::repository::{
    DeviceTokenEndpointRepository, DeviceTokenOwnerRelation, HistoryDeleteScope, MessageRepository,
    PrivateHistoryQuery, RepositoryError,
};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

#[derive(QueryableByName)]
struct TextRow {
    #[diesel(sql_type = Text)]
    v: String,
}

/// Fresh migrated database and a connection to it.
fn migrated(label: &str) -> PgConnection {
    let url = pg_test_db::fresh_database_url(label);
    PgConnection::establish(&url).expect("connect to migrated test database")
}

/// Bind `app_id` to `tenant_id` (tenant_app_id_mappings, interim ab_app_id binding).
fn bind_app(conn: &mut PgConnection, tenant_id: Uuid, app_id: i64) {
    conn.batch_execute(&format!(
        "INSERT INTO tenant_app_id_mappings (tenant_id, app_id, label, ab_app_id, environment) \
         VALUES ('{tenant_id}', {app_id}, 'test', ab_im.legacy_ab_app_id('{tenant_id}', {app_id}), 'sandbox')"
    ))
    .expect("bind app to tenant");
}

fn count(conn: &mut PgConnection, sql: &str) -> i64 {
    diesel::sql_query(sql)
        .get_result::<CountRow>(conn)
        .expect("count query")
        .n
}

fn db_error_message(err: &diesel::result::Error) -> String {
    match err {
        diesel::result::Error::DatabaseError(_, info) => info.message().to_string(),
        other => other.to_string(),
    }
}

#[test]
fn im_tables_live_in_ab_im_and_resolve_unqualified() {
    let mut conn = migrated("im_schema");
    // ADR-0007: core tables (users, auth_refresh_sessions, auth_session_outbox) stay in public.
    let n = count(
        &mut conn,
        "SELECT count(*)::bigint AS n FROM pg_tables WHERE schemaname = 'public' AND tablename = 'users'",
    );
    assert_eq!(n, 1, "users stays in public (ADR-0007)");
    for table in [
        "protocol_messages",
        "chats",
        "dialogs",
        "pts_counters",
        "tenant_app_id_mappings",
    ] {
        let n = count(
            &mut conn,
            &format!("SELECT count(*)::bigint AS n FROM pg_tables WHERE schemaname = 'ab_im' AND tablename = '{table}'"),
        );
        assert_eq!(n, 1, "{table} must live in schema ab_im");
        let n = count(
            &mut conn,
            &format!("SELECT count(*)::bigint AS n FROM pg_tables WHERE schemaname = 'public' AND tablename = '{table}'"),
        );
        assert_eq!(n, 0, "{table} must no longer be in public");
    }
    // unqualified names resolve for a new session (database default search_path)
    let v = diesel::sql_query("SELECT current_setting('search_path') AS v")
        .get_result::<TextRow>(&mut conn)
        .expect("search_path")
        .v;
    assert!(
        v.starts_with("ab_im"),
        "search_path starts with ab_im, got {v}"
    );
    // unqualified names resolve: IM tables to ab_im, core tables to public (no seed rows since ADR-0007)
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*)::bigint AS n FROM pg_class c JOIN pg_namespace s ON s.oid = c.relnamespace \
             WHERE c.oid IN ('protocol_messages'::regclass, 'users'::regclass) \
               AND (s.nspname, c.relname) IN (('ab_im', 'protocol_messages'), ('public', 'users'))"
        ),
        2
    );
}

#[test]
fn tenant_tx_pins_the_transaction_tenant_and_discards_it_after_commit() {
    let mut conn = migrated("tenant_tx_pin");
    let tenant = Uuid::now_v7();
    bind_app(&mut conn, tenant, 101);

    let seen = TenantTx::run_for_app(&mut conn, 101, |c, t| {
        assert_eq!(t, tenant);
        current_tenant(c)
    })
    .expect("tenant tx");
    assert_eq!(seen, Some(tenant), "ab.tenant_id inside the transaction");
    assert_eq!(
        current_tenant(&mut conn).expect("after"),
        None,
        "setting must not outlive the transaction"
    );

    let failure = TenantTx::run_for_app(&mut conn, 101, |c, _| {
        c.batch_execute("CREATE TEMP TABLE rollback_probe (n bigint)")?;
        Err::<(), _>(RepositoryError::Validation("rollback probe".into()))
    });
    assert!(
        matches!(failure, Err(RepositoryError::Validation(message)) if message == "rollback probe")
    );
    assert_eq!(current_tenant(&mut conn).expect("after rollback"), None);
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(to_regclass('pg_temp.rollback_probe'))::bigint AS n"
        ),
        0
    );

    let err = TenantTx::run_for_app(&mut conn, 999, |_, _| -> Result<(), RepositoryError> {
        panic!("an unbound app must not run the operation")
    })
    .expect_err("unbound app");
    assert!(
        matches!(err, RepositoryError::Validation(_)),
        "unbound app fails closed: {err:?}"
    );
    assert_eq!(resolve_app_tenant(&mut conn, 999).expect("resolve"), None);
}

#[test]
fn tenant_tx_first_statement_is_set_config() {
    let mut conn = migrated("tenant_tx_instr");
    let tenant = Uuid::now_v7();
    bind_app(&mut conn, tenant, 102);
    let events: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = events.clone();
    conn.set_instrumentation(move |event: InstrumentationEvent<'_>| {
        let line = match event {
            InstrumentationEvent::BeginTransaction { .. } => Some("BEGIN".to_string()),
            InstrumentationEvent::StartQuery { query, .. } => Some(query.to_string()),
            _ => None,
        };
        if let Some(line) = line {
            sink.lock().expect("events").push(line);
        }
    });
    TenantTx::run_for_app(&mut conn, 102, |c, bound_tenant| {
        assert_eq!(bound_tenant, tenant);
        diesel::sql_query("SELECT 1::bigint AS n").get_result::<CountRow>(c)?;
        Ok(())
    })
    .expect("tenant tx");
    let events = events.lock().expect("events").clone();
    let begin = events
        .iter()
        .position(|e| e == "BEGIN")
        .expect("transaction began");
    let first = events
        .iter()
        .skip(begin + 1)
        .find(|e| !e.trim().is_empty() && !e.starts_with("BEGIN"))
        .expect("statement");
    assert!(
        first.contains("set_config"),
        "first statement in the transaction pins the tenant: {events:?}"
    );
}

#[test]
fn derive_tenant_id_fills_from_the_app_binding_and_rejects_contradictions() {
    let mut conn = migrated("derive_tenant");
    let tenant = Uuid::now_v7();
    let other = Uuid::now_v7();
    bind_app(&mut conn, tenant, 103);
    bind_app(&mut conn, other, 104);

    conn.batch_execute(
        "INSERT INTO user_contacts (app_id, owner_user_id, contact_user_id) VALUES (103, 1, 2)",
    )
    .expect("insert without tenant_id");
    let filled =
        diesel::sql_query("SELECT tenant_id::text AS v FROM user_contacts WHERE app_id = 103")
            .get_result::<TextRow>(&mut conn)
            .expect("row")
            .v;
    assert_eq!(
        filled,
        tenant.to_string(),
        "tenant_id derived from the app binding"
    );

    let err = conn
        .batch_execute(
            "INSERT INTO user_contacts (app_id, owner_user_id, contact_user_id) VALUES (105, 1, 2)",
        )
        .expect_err("unbound app must be rejected");
    assert!(
        db_error_message(&err).contains("AB_TENANT_UNRESOLVED"),
        "{err}"
    );

    let err = conn
        .batch_execute(&format!(
            "INSERT INTO user_contacts (tenant_id, app_id, owner_user_id, contact_user_id) VALUES ('{other}', 103, 1, 3)"
        ))
        .expect_err("tenant contradicting the app binding must be rejected");
    assert!(
        db_error_message(&err).contains("AB_TENANT_MISMATCH"),
        "{err}"
    );
}

#[test]
fn rls_shows_only_the_transaction_tenant_to_ab_im_app_and_rejects_cross_tenant_writes() {
    let mut conn = migrated("rls_im_app");
    let tenant_a = Uuid::now_v7();
    let tenant_b = Uuid::now_v7();
    bind_app(&mut conn, tenant_a, 201);
    bind_app(&mut conn, tenant_b, 202);
    conn.batch_execute(
        "INSERT INTO user_contacts (app_id, owner_user_id, contact_user_id) VALUES (201, 1, 2), (201, 1, 3), (202, 5, 6)",
    )
    .expect("seed as owner");
    conn.batch_execute("SET ROLE ab_im_app")
        .expect("switch to the IM service role");

    assert_eq!(
        count(&mut conn, "SELECT count(*)::bigint AS n FROM user_contacts"),
        0,
        "no tenant = no rows"
    );

    let visible = TenantTx::run(&mut conn, tenant_a, |c| {
        Ok(count(c, "SELECT count(*)::bigint AS n FROM user_contacts"))
    })
    .expect("tenant A read");
    assert_eq!(visible, 2, "only tenant A rows are visible");

    let err = TenantTx::run(&mut conn, tenant_a, |c| {
        c.batch_execute(
            "INSERT INTO user_contacts (app_id, owner_user_id, contact_user_id) VALUES (202, 7, 8)",
        )?;
        Ok(())
    })
    .expect_err("cross-tenant insert must be rejected");
    assert!(
        matches!(
            err,
            RepositoryError::Query(_)
                | RepositoryError::Internal(_)
                | RepositoryError::Validation(_)
                | RepositoryError::AlreadyExists(_)
        ),
        "{err:?}"
    );
    conn.batch_execute("RESET ROLE").expect("reset role");
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*)::bigint AS n FROM user_contacts WHERE app_id = 202"
        ),
        1,
        "nothing written"
    );
}

/// Checks that endpoint material, owners, locks and outbox rows share the same tenant policy.
#[tokio::test]
async fn should_hide_other_tenants_push_tokens_and_delivery_records() {
    let url = pg_test_db::fresh_database_url("push_token_rls");
    let mut conn = PgConnection::establish(&url).unwrap();
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    let repository = DieselDeviceTokenEndpointRepository::new(pool);
    let a = device_token_contract::key(501, 2, true, "same-fixture-token-hash");
    let b = device_token_contract::key(502, 2, true, "same-fixture-token-hash");
    let caller = DeviceTokenOwnerRelation {
        user_id: 91,
        device_id: 92,
    };
    for key in [&a, &b] {
        bind_app(&mut conn, key.tenant_id, key.app_id);
        repository
            .register(device_token_contract::request(key.clone(), caller))
            .await
            .unwrap();
    }

    let tables = [
        "device_token_endpoints",
        "device_token_endpoint_owners",
        "device_token_endpoint_locks",
        "device_token_endpoint_outbox",
    ];
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    for table in tables {
        assert_eq!(
            count(
                &mut conn,
                &format!("SELECT count(*) AS n FROM ab_im.{table}")
            ),
            0,
            "{table} without a tenant"
        );
    }
    for (own, foreign) in [(&a, &b), (&b, &a)] {
        TenantTx::run_for_app(&mut conn, own.app_id, |db, tenant| {
            assert_eq!(tenant, own.tenant_id);
            for table in tables {
                assert_eq!(
                    count(
                        db,
                        &format!(
                            "SELECT count(*) AS n FROM ab_im.{table} WHERE app_id = {}",
                            own.app_id
                        )
                    ),
                    1,
                    "{table} own tenant"
                );
                assert_eq!(
                    count(
                        db,
                        &format!(
                            "SELECT count(*) AS n FROM ab_im.{table} WHERE tenant_id = '{}'",
                            foreign.tenant_id
                        )
                    ),
                    0,
                    "{table} foreign tenant"
                );
                assert_eq!(
                    diesel::sql_query(format!(
                        "DELETE FROM ab_im.{table} WHERE tenant_id = '{}'",
                        foreign.tenant_id
                    ))
                    .execute(db)?,
                    0,
                    "{table} foreign delete"
                );
            }
            Ok(())
        })
        .unwrap();
    }
}

/// Exercises legacy dialog entry points on the same restricted connection captured by Diesel.
#[test]
fn should_scope_legacy_dialog_operations_to_the_apps_tenant() {
    let url = pg_test_db::fresh_database_url("legacy_dialog_sql_scope");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    {
        let mut connection = pool.get().unwrap();
        bind_app(&mut connection, Uuid::now_v7(), 301);
        bind_app(&mut connection, Uuid::now_v7(), 302);
        connection.batch_execute(
            "INSERT INTO ab_im.dialogs (app_id, owner_user_id, peer_type, peer_id, unread_count, pinned_order)
             VALUES (301, 0, 'user', 71, 3, 1), (301, 0, 'chat', 72, 0, NULL),
                    (302, 0, 'user', 71, 9, 8);
             SET ROLE ab_im_app;"
        ).unwrap();
        assert_eq!(
            count(
                &mut connection,
                "SELECT count(*)::bigint AS n FROM ab_im.dialogs"
            ),
            0
        );
    }
    let repository = DieselDialogRepository::new(pool.clone());

    mp_server::assert_tenant_predicate!(pool, {
        let own = repository
            .get_dialog(301, "user", 71)
            .unwrap()
            .expect("mapped app dialog must be visible to ab_im_app");
        assert_eq!(own.unread_count, 3);
        assert_eq!(repository.count_dialogs(301).unwrap(), 2);
        assert_eq!(repository.get_pinned_dialogs(301, 10).unwrap().len(), 1);
        assert_eq!(repository.get_next_pinned_order(301).unwrap(), 2);

        repository
            .update_pinned_order(301, "user", 71, Some(3))
            .unwrap();
        repository
            .bulk_update_pinned_orders(301, vec![("user".into(), 71, 4)])
            .unwrap();
        assert_eq!(repository.get_next_pinned_order(301).unwrap(), 5);
        repository
            .update_dialog_fields(301, "user", 71, Some(2), Some(10), Some(11), Some(1))
            .unwrap();
        let changed = repository.get_dialog(301, "user", 71).unwrap().unwrap();
        assert_eq!(
            (
                changed.unread_count,
                changed.read_inbox_max,
                changed.pts,
                changed.folder_id
            ),
            (2, 10, 11, 1)
        );

        repository
            .delete_dialog_for_owner(301, Some(44), "user", 71)
            .unwrap();
        repository.delete_dialog(301, "chat", 72).unwrap();
        assert_eq!(repository.count_dialogs(301).unwrap(), 0);
        assert!(repository
            .update_pinned_order(399, "user", 71, Some(1))
            .is_err());
        let other = repository.get_dialog(302, "user", 71).unwrap().unwrap();
        assert_eq!((other.unread_count, other.pinned_order), (9, Some(8)));
    });
}

/// Manual unread marks are isolated per app and keep concurrent per-peer changes.
#[tokio::test]
async fn should_keep_dialog_unread_marks_scoped_and_preserve_concurrent_peer_changes() {
    use diesel::r2d2::{CustomizeConnection, Error};
    use mp_im::routing::dialog_unread::DIALOG_UNREAD_MARKS_KEY;
    use mp_server::repository::diesel_impl::DieselContactRepository;
    use mp_server::repository::ContactRepository;

    #[derive(Debug)]
    struct ImAppRole;
    impl CustomizeConnection<PgConnection, Error> for ImAppRole {
        fn on_acquire(&self, conn: &mut PgConnection) -> Result<(), Error> {
            conn.batch_execute("SET ROLE ab_im_app")
                .map_err(Error::QueryError)
        }
    }

    let url = pg_test_db::fresh_database_url("legacy_unread_mark_scope");
    let default_app = mp_server::config::get_default_app_id();
    let another_app = default_app + 731;
    let foreign_app = default_app + 732;
    let user = 11;
    {
        let mut conn = PgConnection::establish(&url).unwrap();
        let tenant = resolve_app_tenant(&mut conn, default_app).unwrap().unwrap();
        bind_app(&mut conn, tenant, another_app);
        bind_app(&mut conn, Uuid::now_v7(), foreign_app);
        conn.batch_execute(&format!(
            "INSERT INTO ab_im.user_privacy_rules (app_id, owner_user_id, privacy_key, rule_order, rule_variant) \
             VALUES ({default_app}, {user}, '{DIALOG_UNREAD_MARKS_KEY}', 0, 'peer:user:12'), \
                    ({default_app}, {user}, '{DIALOG_UNREAD_MARKS_KEY}', 1, 'folder:3')"
        ))
        .unwrap();
    }
    let pool = Pool::builder()
        .max_size(3)
        .connection_customizer(Box::new(ImAppRole))
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    let repository = DieselContactRepository::new(pool.clone());

    assert_eq!(
        repository
            .get_dialog_unread_marks(default_app, user)
            .await
            .unwrap()
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from(["folder:3".to_string(), "peer:user:12".to_string()])
    );
    assert!(repository
        .get_dialog_unread_marks(another_app, user)
        .await
        .unwrap()
        .is_empty());
    assert!(repository
        .get_dialog_unread_marks(foreign_app, user)
        .await
        .unwrap()
        .is_empty());
    let (first, second, third) = tokio::join!(
        repository.set_dialog_unread_mark(another_app, user, "peer:user:12", true),
        repository.set_dialog_unread_mark(another_app, user, "folder:3", true),
        repository.set_dialog_unread_mark(default_app, user, "peer:user:12", false),
    );
    first.unwrap();
    second.unwrap();
    third.unwrap();
    assert_eq!(
        repository
            .get_dialog_unread_marks(default_app, user)
            .await
            .unwrap(),
        ["folder:3"]
    );
    assert_eq!(
        repository
            .get_dialog_unread_marks(another_app, user)
            .await
            .unwrap()
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from(["folder:3".to_string(), "peer:user:12".to_string()])
    );
    assert!(repository
        .get_dialog_unread_marks(foreign_app, user)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        count(
            &mut pool.get().unwrap(),
            "SELECT count(*)::bigint AS n FROM ab_im.dialog_unread_marks"
        ),
        0
    );
}

/// Indexed tops and group metadata remain in the pinned conversation's application.
#[test]
fn should_load_authorized_pinned_snapshots_and_exact_tops_under_the_im_app_role() {
    use im_protocol::protocol::{
        dialog, messages_peer_dialogs, peer, uk_message, MessagesGetPinnedDialogsRequest,
        MessagesGetPinnedDialogsResponse,
    };
    use im_protocol::server::rpc::RpcHandler;
    use im_protocol::RpcContext;
    use mp_server::messaging::message_ops_handlers::MessagesGetPinnedDialogsHandler;
    use mp_server::repository::diesel_impl::{
        DieselChannelParticipantRepository, DieselChannelRepository,
        DieselChatParticipantRepository, DieselChatRepository,
    };
    use prost::Message;

    let url = pg_test_db::fresh_database_url("legacy_pinned_snapshot_scope");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    let tenant = Uuid::now_v7();
    {
        let mut conn = pool.get().unwrap();
        bind_app(&mut conn, tenant, 431);
        bind_app(&mut conn, tenant, 432);
        conn.batch_execute(r#"
            INSERT INTO ab_im.chats (id, app_id, title, creator_id, max_participants)
            VALUES (717, 431, 'Own app group', 10, 200), (719, 431, 'Unrelated group', 99, 200);
            INSERT INTO ab_im.chat_participants (app_id, chat_id, user_id)
            VALUES (431, 717, 10);
            INSERT INTO ab_im.channels (id, app_id, title, channel_type, creator_id)
            VALUES (717, 431, 'Own app channel', 'broadcast', 10);
            INSERT INTO ab_im.dialogs (app_id, owner_user_id, peer_type, peer_id, top_message, pinned_order)
            VALUES (431, 10, 'user', 20, 31, 1),
                   (431, 0, 'chat', 717, 0, 2), (431, 0, 'channel', 717, 0, 3),
                   (431, 0, 'chat', 719, 0, 4), (431, 0, 'user', 25, 0, 5),
                   (431, 10, 'user', 24, 0, 6),
                   (432, 0, 'chat', 717, 0, 1), (432, 0, 'channel', 717, 0, 2);
            INSERT INTO ab_im.protocol_messages (
                id, app_id, sender_protocol_user_id, target_type, target_id, message_type,
                protocol_message_id, client_message_id, content, content_hash, created_at
            )
            SELECT mp_platform.uuid_v7(), app, sender, 'user', target, 'text',
                31, body, body, sha256(body::bytea), now() - interval '3 days' + age * interval '1 second'
            FROM (VALUES
                (431, 20, '10', 'stored inbound top', 1),
                (431, 99, '20', 'unrelated same-ID row', 2),
                (432, 20, '10', 'other-app same-ID row', 3)
            ) AS fixture(app, sender, target, body, age)
            UNION ALL
            SELECT mp_platform.uuid_v7(), 431, 10, 'user', '20', 'text',
                id, id::text, id::text, sha256(id::text::bytea), now() + id * interval '1 second'
            FROM generate_series(100, 1420) AS recent(id)
            UNION ALL
            SELECT mp_platform.uuid_v7(), 431, sender, 'user', target, 'text',
                id, body, body, sha256(body::bytea), now() + delta * interval '1 second'
            FROM (VALUES
                (10, '24', 2000, 'earlier second dialog', 1),
                (24, '10', 41, 'latest second dialog', 2)
            ) AS recent(sender, target, id, body, delta);
            SET ROLE ab_im_app;
        "#).unwrap();
    }
    let handler = MessagesGetPinnedDialogsHandler::new(
        Arc::new(DieselDialogRepository::new(pool.clone())),
        Arc::new(DieselChatRepository::new(pool.clone())),
        Arc::new(DieselChatParticipantRepository::new(pool.clone())),
        Arc::new(DieselChannelRepository::new(pool.clone())),
        Arc::new(DieselChannelParticipantRepository::new(pool.clone())),
        Arc::new(DieselMessageRepository::new(pool)),
    );
    let request = MessagesGetPinnedDialogsRequest { folder_id: 0 }.encode_to_vec();
    let read = |app| {
        let context = RpcContext::builder()
            .connection_id("pinned-scope".into())
            .session_id(1)
            .device_id(7)
            .user_id(Some(10))
            .app_id(Some(app))
            .tenant_id(Some(tenant.to_string()))
            .request_id(1)
            .method_id(handler.method_id())
            .build();
        let bytes = handler.handle(&context, &request).unwrap();
        let response = MessagesGetPinnedDialogsResponse::decode(bytes.as_slice()).unwrap();
        let Some(messages_peer_dialogs::Kind::MessagesPeerDialogs(result)) =
            response.result.and_then(|wrapper| wrapper.kind)
        else {
            panic!("expected legacy pinned dialog response");
        };
        result
    };

    let home = read(431);
    assert_eq!(home.dialogs.len(), 4);
    assert_eq!(home.chats.len(), 2);
    let Some(dialog::Kind::Dialog(private)) = home.dialogs[0].kind.as_ref() else {
        panic!("expected private dialog first");
    };
    assert!(
        matches!(private.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
        Some(peer::Kind::PeerUser(user)) if user.app_id == Some(431) && user.user_id == 20)
    );
    assert_eq!(private.top_message, 31);
    let [message, latest] = home.messages.as_slice() else {
        panic!("expected a top for each visible private conversation");
    };
    assert!(matches!(message.kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(row)) if row.id == 31 && row.payload == "stored inbound top"));
    assert!(matches!(latest.kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(row)) if row.id == 41 && row.payload == "latest second dialog"));
    assert!(matches!(home.dialogs[3].kind.as_ref(),
        Some(dialog::Kind::Dialog(value)) if value.top_message == 41));
    let other = read(432);
    assert!(other.dialogs.is_empty());
    assert!(other.messages.is_empty());
    assert!(other.chats.is_empty());
}

/// Both pin write methods enforce all app-bound permissions before changing ranks or updates.
#[test]
fn should_authorize_legacy_pin_writes_and_roll_back_a_failed_postgres_reorder() {
    use im_protocol::protocol::{
        input_dialog_peer, input_peer, InputDialogPeer, InputDialogPeerCtor, InputPeer,
        InputPeerChannelCtor, InputPeerChatCtor, MessagesReorderPinnedDialogsRequest,
        MessagesToggleDialogPinRequest,
    };
    use im_protocol::server::rpc::RpcHandler;
    use im_protocol::{ProtocolError, RpcContext};
    use mp_server::messaging::message_ops_handlers::{
        DialogPinPeerAccess, MessagesReorderPinnedDialogsHandler, MessagesToggleDialogPinHandler,
    };
    use mp_server::messaging::update_state::UpdateStateManager;
    use mp_server::monitoring::SystemMetrics;
    use mp_server::repository::diesel_impl::{
        DieselChannelParticipantRepository, DieselChannelRepository,
        DieselChatParticipantRepository, DieselChatRepository, DieselContactRepository,
    };
    use mp_server::repository::ObservedDialogRepository;
    use mp_server::updates::manager::UpdatesManager;
    use prost::Message;

    let url = pg_test_db::fresh_database_url("legacy_pin_write_scope");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    let tenant = Uuid::now_v7();
    {
        let mut conn = pool.get().unwrap();
        bind_app(&mut conn, tenant, 441);
        bind_app(&mut conn, tenant, 442);
        conn.batch_execute(r#"
            INSERT INTO ab_im.chats (id, app_id, title, creator_id)
            VALUES (810, 441, 'Local group', 10), (812, 442, 'Other app group', 10);
            INSERT INTO ab_im.chat_participants (app_id, chat_id, user_id)
            VALUES (441, 810, 10), (442, 812, 10);
            INSERT INTO ab_im.channels (id, app_id, title, channel_type, creator_id)
            VALUES (811, 441, 'Local channel', 'broadcast', 10);
            INSERT INTO ab_im.dialogs (app_id, owner_user_id, peer_type, peer_id, pinned_order)
            VALUES (441, 0, 'chat', 810, 4), (441, 99, 'chat', 810, 11),
                   (441, 0, 'channel', 811, 6), (441, 0, 'chat', 812, 8);
            CREATE FUNCTION ab_im.test_reject_legacy_pin_rank() RETURNS trigger
            LANGUAGE plpgsql AS $$
            BEGIN
                IF NEW.peer_type = 'chat' AND NEW.peer_id = 810 AND NEW.pinned_order = 1 THEN
                    RAISE EXCEPTION 'injected reorder write failure';
                END IF;
                RETURN NEW;
            END; $$;
            CREATE TRIGGER test_reject_legacy_pin_rank BEFORE UPDATE OF pinned_order ON ab_im.dialogs
            FOR EACH ROW EXECUTE FUNCTION ab_im.test_reject_legacy_pin_rank();
            SET ROLE ab_im_app;
        "#).unwrap();
    }

    let dialogs: Arc<dyn DialogRepository> = Arc::new(ObservedDialogRepository::new(
        Arc::new(DieselDialogRepository::new(pool.clone())),
        "postgresql",
        Arc::new(SystemMetrics::default()),
    ));
    let contacts: Arc<dyn mp_server::repository::ContactRepository> =
        Arc::new(DieselContactRepository::new(pool.clone()));
    let access = DialogPinPeerAccess::new(
        Arc::new(DieselChatRepository::new(pool.clone())),
        Arc::new(DieselChatParticipantRepository::new(pool.clone())),
        Arc::new(DieselChannelRepository::new(pool.clone())),
        Arc::new(DieselChannelParticipantRepository::new(pool)),
    );
    let updates = Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
        UpdateStateManager::new(),
    )));
    let toggle = MessagesToggleDialogPinHandler::new_with_manager(
        Arc::clone(&dialogs),
        Arc::clone(&contacts),
        Arc::clone(&updates),
    )
    .with_peer_access(access.clone());
    let reorder = MessagesReorderPinnedDialogsHandler::new_with_manager(
        Arc::clone(&dialogs),
        contacts,
        Arc::clone(&updates),
    )
    .with_peer_access(access);
    let context = |method_id| {
        RpcContext::builder()
            .connection_id("legacy-pin-write-scope".into())
            .session_id(1)
            .device_id(1)
            .user_id(Some(10))
            .app_id(Some(441))
            .tenant_id(Some(tenant.to_string()))
            .request_id(1)
            .method_id(method_id)
            .build()
    };
    let selector = |kind| InputDialogPeer {
        kind: Some(input_dialog_peer::Kind::InputDialogPeer(
            InputDialogPeerCtor {
                peer: Some(InputPeer { kind: Some(kind) }),
            },
        )),
    };
    let group = |chat_id, app_id| {
        selector(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
            chat_id,
            app_id,
        }))
    };
    let channel = || {
        selector(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
            channel_id: 811,
            access_hash: 0,
            app_id: None,
        }))
    };
    let pin = |peer| {
        toggle.handle(
            &context(toggle.method_id()),
            &MessagesToggleDialogPinRequest {
                pinned: Some(false),
                peer: Some(peer),
            }
            .encode_to_vec(),
        )
    };
    let set_order = |order, force| {
        reorder.handle(
            &context(reorder.method_id()),
            &MessagesReorderPinnedDialogsRequest {
                order,
                force: Some(force),
                folder_id: 0,
            }
            .encode_to_vec(),
        )
    };
    let rank = |owner, kind, id| {
        dialogs
            .get_dialog_for_owner(441, owner, kind, id)
            .unwrap()
            .unwrap()
            .pinned_order
    };

    assert!(matches!(
        pin(group(812, None)),
        Err(ProtocolError::RpcError { code: 403, .. })
    ));
    assert!(matches!(
        pin(group(810, Some(442))),
        Err(ProtocolError::RpcError { code: 403, .. })
    ));
    assert!(matches!(
        set_order(vec![channel(), group(812, None)], true),
        Err(ProtocolError::RpcError { code: 403, .. })
    ));
    assert_eq!(rank(None, "chat", 812), Some(8));
    assert_eq!(rank(None, "channel", 811), Some(6));
    assert_eq!(updates.compute_get_state(441, 10, 1).pts, 0);

    set_order(vec![channel()], false).expect("merge visible pins");
    assert_eq!(rank(None, "channel", 811), Some(1));
    assert_eq!(rank(None, "chat", 810), Some(2));
    assert_eq!(rank(Some(99), "chat", 810), Some(11));
    assert_eq!(rank(None, "chat", 812), Some(8));
    let pts = updates.compute_get_state(441, 10, 1).pts;
    assert_eq!(pts, 3);

    let failed = set_order(vec![group(810, None), channel()], true);
    assert!(matches!(failed, Err(ProtocolError::InternalError(message))
        if message.contains("injected reorder write failure")));
    assert_eq!(rank(None, "channel", 811), Some(1));
    assert_eq!(rank(None, "chat", 810), Some(2));
    assert_eq!(updates.compute_get_state(441, 10, 1).pts, pts);

    pin(group(810, None)).expect("authorized unpin");
    assert_eq!(rank(None, "chat", 810), None);
    assert_eq!(rank(Some(99), "chat", 810), Some(11));
}

/// Folder edits commit as a scoped batch through the instrumented repository.
#[test]
fn should_authorize_folder_edits_and_publish_only_after_the_postgres_batch_commits() {
    use im_protocol::protocol::{
        input_folder_peer, input_peer, uk_update, uk_updates, FoldersEditPeerFoldersRequest,
        FoldersEditPeerFoldersResponse, InputFolderPeer, InputFolderPeerCtor, InputPeer,
        InputPeerChannelCtor, InputPeerChatCtor, InputPeerUserCtor,
    };
    use im_protocol::server::rpc::RpcHandler;
    use im_protocol::{ProtocolError, RpcContext};
    use mp_server::messaging::message_ops_handlers::{
        DialogPeerAccess, FoldersEditPeerFoldersHandler,
    };
    use mp_server::messaging::update_state::UpdateStateManager;
    use mp_server::monitoring::SystemMetrics;
    use mp_server::repository::diesel_impl::{
        DieselChannelParticipantRepository, DieselChannelRepository,
        DieselChatParticipantRepository, DieselChatRepository,
    };
    use mp_server::repository::ObservedDialogRepository;
    use mp_server::updates::manager::UpdatesManager;
    use prost::Message;

    let url = pg_test_db::fresh_database_url("legacy_folder_batch_scope");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    let tenant = Uuid::now_v7();
    {
        let mut conn = pool.get().unwrap();
        bind_app(&mut conn, tenant, 451);
        bind_app(&mut conn, tenant, 452);
        conn.batch_execute(r#"
            INSERT INTO ab_im.chats (id, app_id, title, creator_id)
            VALUES (812, 452, 'Other app group', 10);
            INSERT INTO ab_im.chat_participants (app_id, chat_id, user_id)
            VALUES (452, 812, 10);
            INSERT INTO ab_im.channels (id, app_id, title, channel_type, creator_id)
            VALUES (818, 451, 'Local channel', 'broadcast', 10);
            INSERT INTO ab_im.dialogs (app_id, owner_user_id, peer_type, peer_id, folder_id, pinned_order, unread_count)
            VALUES (451, 10, 'user', 20, 0, 4, 7),
                   (451, 99, 'user', 20, 11, NULL, 0),
                   (451, 0, 'channel', 818, 1, NULL, 0),
                   (451, 0, 'chat', 812, 6, NULL, 0),
                   (452, 0, 'chat', 812, 8, NULL, 0);
            CREATE FUNCTION ab_im.test_reject_folder_assignment() RETURNS trigger
            LANGUAGE plpgsql AS $$
            BEGIN
                IF NEW.peer_type = 'user' AND NEW.owner_user_id = 10 AND NEW.folder_id = 9 THEN
                    RAISE EXCEPTION 'injected folder write failure';
                END IF;
                RETURN NEW;
            END; $$;
            CREATE TRIGGER test_reject_folder_assignment BEFORE UPDATE OF folder_id ON ab_im.dialogs
            FOR EACH ROW EXECUTE FUNCTION ab_im.test_reject_folder_assignment();
            SET ROLE ab_im_app;
        "#).unwrap();
    }

    let dialogs: Arc<dyn DialogRepository> = Arc::new(ObservedDialogRepository::new(
        Arc::new(DieselDialogRepository::new(pool.clone())),
        "postgresql",
        Arc::new(SystemMetrics::default()),
    ));
    let updates = Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
        UpdateStateManager::new(),
    )));
    let handler =
        FoldersEditPeerFoldersHandler::new_with_manager(Arc::clone(&dialogs), Arc::clone(&updates))
            .with_peer_access(DialogPeerAccess::new(
                Arc::new(DieselChatRepository::new(pool.clone())),
                Arc::new(DieselChatParticipantRepository::new(pool.clone())),
                Arc::new(DieselChannelRepository::new(pool.clone())),
                Arc::new(DieselChannelParticipantRepository::new(pool)),
            ));
    let context = RpcContext::builder()
        .connection_id("legacy-folder-batch".into())
        .session_id(1)
        .device_id(1)
        .user_id(Some(10))
        .app_id(Some(451))
        .tenant_id(Some(tenant.to_string()))
        .request_id(1)
        .method_id(handler.method_id())
        .build();
    let selector = |kind, folder_id| InputFolderPeer {
        kind: Some(input_folder_peer::Kind::InputFolderPeer(
            InputFolderPeerCtor {
                peer: Some(InputPeer { kind: Some(kind) }),
                folder_id,
            },
        )),
    };
    let user = |folder_id, app_id| {
        selector(
            input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id: 20,
                access_hash: 0,
                app_id,
            }),
            folder_id,
        )
    };
    let channel = |folder_id| {
        selector(
            input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
                channel_id: 818,
                access_hash: 0,
                app_id: None,
            }),
            folder_id,
        )
    };
    let foreign_group = selector(
        input_peer::Kind::InputPeerChat(InputPeerChatCtor {
            chat_id: 812,
            app_id: None,
        }),
        7,
    );
    let edit = |folder_peers| {
        handler.handle(
            &context,
            &FoldersEditPeerFoldersRequest { folder_peers }.encode_to_vec(),
        )
    };
    let snapshot = |app, owner, kind, id| {
        dialogs
            .get_dialog_for_owner(app, owner, kind, id)
            .unwrap()
            .unwrap()
    };

    assert!(matches!(
        edit(vec![user(2, None), foreign_group]),
        Err(ProtocolError::RpcError { code: 403, .. })
    ));
    assert!(matches!(
        edit(vec![channel(4), user(2, Some(452))]),
        Err(ProtocolError::RpcError { code: 403, .. })
    ));
    assert_eq!(snapshot(451, Some(10), "user", 20).folder_id, 0);
    assert_eq!(snapshot(451, None, "channel", 818).folder_id, 1);
    assert_eq!(updates.compute_get_state(451, 10, 1).pts, 0);

    let failed = edit(vec![channel(8), user(9, None)]);
    assert!(matches!(failed, Err(ProtocolError::InternalError(message))
        if message.contains("injected folder write failure")));
    assert_eq!(snapshot(451, None, "channel", 818).folder_id, 1);
    assert_eq!(snapshot(451, Some(10), "user", 20).folder_id, 0);
    assert_eq!(updates.compute_get_state(451, 10, 1).pts, 0);

    let response = edit(vec![user(2, None), channel(4), user(3, None)]).unwrap();
    let decoded = FoldersEditPeerFoldersResponse::decode(response.as_slice()).unwrap();
    let Some(uk_updates::Kind::Updates(result)) = decoded.result.and_then(|result| result.kind)
    else {
        panic!("expected the compatibility batch update");
    };
    assert!(
        matches!(result.updates.as_slice(), [update] if matches!(update.kind.as_ref(),
        Some(uk_update::Kind::UpdateFolderPeers(batch)) if batch.pts_count == 3 && batch.folder_peers.len() == 3))
    );
    let own = snapshot(451, Some(10), "user", 20);
    assert_eq!(
        (own.folder_id, own.pinned_order, own.unread_count),
        (3, Some(4), 7)
    );
    assert_eq!(snapshot(451, Some(99), "user", 20).folder_id, 11);
    assert_eq!(snapshot(451, None, "channel", 818).folder_id, 4);
    assert_eq!(snapshot(451, None, "chat", 812).folder_id, 6);
    assert_eq!(snapshot(452, None, "chat", 812).folder_id, 8);
    assert_eq!(updates.compute_get_state(451, 10, 1).pts, 4);
}

/// Captures app-scoped legacy message reads and mutations under the real IM service role.
#[tokio::test]
async fn should_scope_legacy_message_ids_and_history_mutations_to_the_apps_tenant() {
    use im_protocol::protocol::{
        input_message, messages_messages, uk_message, ApiMethodId, InputMessage,
        InputMessageIdCtor, MessagesGetMessagesRequest, MessagesGetMessagesResponse,
    };
    use im_protocol::server::rpc::RpcHandler;
    use im_protocol::RpcContext;
    use mp_server::messaging::message_ops_handlers::MessagesGetMessagesHandler;
    use mp_server::monitoring::SystemMetrics;
    use mp_server::repository::diesel_impl::{
        DieselChannelParticipantRepository, DieselChannelRepository, DieselChatRepository,
    };
    use mp_server::repository::ObservedMessageRepository;
    use prost::Message;

    let url = pg_test_db::fresh_database_url("legacy_message_sql_scope");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    {
        let mut connection = pool.get().unwrap();
        bind_app(&mut connection, Uuid::now_v7(), 401);
        bind_app(&mut connection, Uuid::now_v7(), 402);
        connection.batch_execute(
            "INSERT INTO ab_im.protocol_messages (id, app_id, sender_protocol_user_id, target_type,
                  target_id, message_type, protocol_message_id, client_message_id, content, content_hash)
             SELECT mp_platform.uuid_v7(), app, sender, 'user', target, 'text', message_id,
                    message_id::text, body, sha256(body::bytea)
             FROM (VALUES (401, 10, '20', 55, 'tenant A outgoing'),
                          (401, 20, '10', 56, 'tenant A reply'),
                          (401, 30, '20', 57, 'another conversation'),
                          (402, 10, '20', 55, 'tenant B outgoing'),
                          (402, 20, '10', 56, 'tenant B reply'))
                  AS fixtures(app, sender, target, message_id, body);
             INSERT INTO ab_im.protocol_messages (id, app_id, sender_protocol_user_id, target_type,
                  target_id, message_type, client_message_id, content, content_hash, metadata)
             SELECT mp_platform.uuid_v7(), app, sender, 'user', '20', 'text', legacy_id::text,
                    body, sha256(body::bytea), jsonb_build_object('protocol_message_id', legacy_id)
             FROM (VALUES (401, 10, 58, 'tenant A legacy outgoing'),
                          (402, 10, 58, 'tenant B legacy outgoing'),
                          (402, 10, 59, 'tenant B legacy only'),
                          (401, 30, 60, 'unrelated legacy conversation'))
                  AS legacy(app, sender, legacy_id, body);
             SET ROLE ab_im_app;"
        ).unwrap();
        assert_eq!(
            count(
                &mut connection,
                "SELECT count(*)::bigint AS n FROM ab_im.protocol_messages"
            ),
            0
        );
    }
    let repository = DieselMessageRepository::new(pool.clone());
    let handler = MessagesGetMessagesHandler::new(
        Arc::new(DieselChatRepository::new(pool.clone())),
        Arc::new(DieselChannelRepository::new(pool.clone())),
        Arc::new(DieselChannelParticipantRepository::new(pool.clone())),
        Arc::new(ObservedMessageRepository::new(
            Arc::new(DieselMessageRepository::new(pool.clone())),
            "postgresql",
            Arc::new(SystemMetrics::default()),
        )),
    );
    let context = RpcContext::builder()
        .connection_id("indexed-message-sql-scope".into())
        .session_id(1)
        .device_id(5)
        .user_id(Some(10))
        .app_id(Some(401))
        .request_id(1)
        .method_id(ApiMethodId::ApiMessagesGetmessages as i32)
        .build();
    let request = MessagesGetMessagesRequest {
        id: [59, 57, 58, 60, 55]
            .into_iter()
            .map(|id| InputMessage {
                kind: Some(input_message::Kind::InputMessageId(InputMessageIdCtor {
                    id,
                })),
            })
            .collect(),
    };
    let bytes = handler.handle(&context, &request.encode_to_vec()).unwrap();
    let response = MessagesGetMessagesResponse::decode(bytes.as_slice()).unwrap();
    let Some(messages_messages::Kind::MessagesMessages(page)) =
        response.result.and_then(|value| value.kind)
    else {
        panic!("expected the compatibility messages page");
    };
    let found = page
        .messages
        .iter()
        .map(|message| match message.kind.as_ref() {
            Some(uk_message::Kind::MessageZymix(row)) => (row.id, row.payload.as_str()),
            _ => panic!("unexpected compatibility message"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        found,
        [(58, "tenant A legacy outgoing"), (55, "tenant A outgoing")]
    );

    mp_server::assert_tenant_predicate!(pool, {
        let account = repository
            .find_recent_by_user_for_app(401, 10, 500)
            .await
            .unwrap()
            .expect("PostgreSQL supports scoped account windows");
        assert_eq!(account.len(), 3);
        assert!(account.iter().all(|row| row.app_id == 401));
        let messages = repository
            .find_by_protocol_message_ids(401, &[55, 59])
            .await
            .unwrap();
        assert_eq!(
            messages.len(),
            1,
            "mapped messages must be visible to ab_im_app"
        );
        assert_eq!(messages[0].content, "tenant A outgoing");
        assert_eq!(
            repository
                .merge_metadata_by_protocol_message_id(
                    401,
                    55,
                    serde_json::json!({"read_state": "checked"})
                )
                .await
                .unwrap(),
            1
        );
        let updated = repository
            .find_by_protocol_message_ids(401, &[55])
            .await
            .unwrap();
        assert_eq!(
            updated[0].metadata.as_ref().unwrap()["read_state"],
            "checked"
        );
        let foreign = repository
            .find_by_protocol_message_ids(402, &[55])
            .await
            .unwrap();
        let selected = [updated[0].id, foreign[0].id, updated[0].id];
        assert_eq!(
            repository
                .delete_selected_messages(401, &selected)
                .await
                .unwrap(),
            [updated[0].id]
        );
        assert!(repository
            .delete_selected_messages(401, &selected)
            .await
            .unwrap()
            .is_empty());
        let deleted = repository
            .delete_history(
                HistoryDeleteScope::new(401, "user", "20", 57).for_private_participant(10),
            )
            .await
            .unwrap();
        assert_eq!(deleted.len(), 1);
        assert_eq!(deleted[0].content, "tenant A reply");
        let remaining = repository
            .find_by_protocol_message_ids(401, &[55, 56, 57])
            .await
            .unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].content, "another conversation");
        let other = repository
            .find_by_protocol_message_ids(402, &[55, 56])
            .await
            .unwrap();
        assert_eq!(other.len(), 2);
        assert!(other.iter().all(|row| row.metadata.is_none()));
        assert!(repository
            .delete_by_protocol_message_ids(499, &[55])
            .await
            .is_err());
    });
}

/// Revoking membership hides both chat and channel messages from the original sender.
#[tokio::test]
async fn should_hide_legacy_message_ids_after_current_app_group_membership_ends() {
    use im_protocol::protocol::{
        input_message, messages_messages, uk_message, ApiMethodId, InputMessage,
        InputMessageIdCtor, MessagesGetMessagesRequest, MessagesGetMessagesResponse,
    };
    use im_protocol::server::rpc::RpcHandler;
    use im_protocol::RpcContext;
    use mp_server::messaging::message_ops_handlers::MessagesGetMessagesHandler;
    use mp_server::repository::diesel_impl::{
        DieselChannelParticipantRepository, DieselChannelRepository, DieselChatRepository,
    };
    use prost::Message;

    let url = pg_test_db::fresh_database_url("legacy_message_group_scope");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    {
        let mut conn = pool.get().unwrap();
        bind_app(&mut conn, Uuid::now_v7(), 491);
        bind_app(&mut conn, Uuid::now_v7(), 492);
        conn.batch_execute(r#"
            INSERT INTO ab_im.chats (id, app_id, title, creator_id)
            VALUES (771, 491, 'current chat', 20);
            INSERT INTO ab_im.chat_participants (app_id, chat_id, user_id)
            VALUES (491, 771, 10), (492, 771, 10);
            INSERT INTO ab_im.channels (id, app_id, title, channel_type, creator_id)
            VALUES (772, 491, 'current channel', 'broadcast', 20);
            INSERT INTO ab_im.channel_participants (app_id, channel_id, user_id, role)
            VALUES (491, 772, 10, 'subscriber'), (492, 772, 10, 'subscriber');
            INSERT INTO ab_im.protocol_messages (id, app_id, sender_protocol_user_id, target_type,
                       target_id, message_type, protocol_message_id, client_message_id, content, content_hash)
            SELECT mp_platform.uuid_v7(), 491, 10, kind, target, 'text', message_id,
                   message_id::text, kind, sha256(kind::bytea)
            FROM (VALUES ('chat', '771', 55), ('channel', '772', 56), ('user', '20', 57))
                 AS fixtures(kind, target, message_id);
            SET ROLE ab_im_app;
        "#).unwrap();
    }
    let handler = MessagesGetMessagesHandler::new(
        Arc::new(DieselChatRepository::new(pool.clone())),
        Arc::new(DieselChannelRepository::new(pool.clone())),
        Arc::new(DieselChannelParticipantRepository::new(pool.clone())),
        Arc::new(DieselMessageRepository::new(pool.clone())),
    );
    let context = RpcContext::builder()
        .connection_id("legacy-message-group-scope".into())
        .session_id(1)
        .device_id(5)
        .user_id(Some(10))
        .app_id(Some(491))
        .request_id(1)
        .method_id(ApiMethodId::ApiMessagesGetmessages as i32)
        .build();
    let request = MessagesGetMessagesRequest {
        id: [55, 56, 57]
            .map(|id| InputMessage {
                kind: Some(input_message::Kind::InputMessageId(InputMessageIdCtor {
                    id,
                })),
            })
            .to_vec(),
    }
    .encode_to_vec();
    let read_ids = || {
        let bytes = handler.handle(&context, &request).unwrap();
        let response = MessagesGetMessagesResponse::decode(bytes.as_slice()).unwrap();
        let Some(messages_messages::Kind::MessagesMessages(page)) =
            response.result.and_then(|value| value.kind)
        else {
            panic!("expected the compatibility messages page");
        };
        page.messages
            .into_iter()
            .map(|message| match message.kind {
                Some(uk_message::Kind::MessageZymix(row)) => row.id,
                _ => panic!("unexpected compatibility message"),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(read_ids(), [55, 56, 57]);
    pool.get().unwrap().batch_execute(
        "RESET ROLE;
         DELETE FROM ab_im.chat_participants WHERE app_id = 491 AND chat_id = 771 AND user_id = 10;
         DELETE FROM ab_im.channel_participants WHERE app_id = 491 AND channel_id = 772 AND user_id = 10;
         SET ROLE ab_im_app;",
    ).unwrap();
    assert_eq!(read_ids(), [57]);
    assert_eq!(
        count(
            &mut pool.get().unwrap(),
            "SELECT count(*)::bigint AS n FROM ab_im.protocol_messages"
        ),
        0
    );
}

/// Checks that legacy private replies are scoped and filtered before SQL paging.
#[tokio::test]
async fn should_scope_and_page_private_replies_in_postgres_before_the_recent_window() {
    use im_protocol::protocol::{
        input_peer, message_replies, message_views, messages_message_views, InputPeer,
        InputPeerUserCtor, MessagesGetMessagesViewsRequest, MessagesGetMessagesViewsResponse,
    };
    use im_protocol::server::rpc::RpcHandler;
    use im_protocol::RpcContext;
    use mp_server::messaging::message_ops_handlers::MessagesGetMessagesViewsHandler;
    use mp_server::repository::diesel_impl::{
        DieselChannelParticipantRepository, DieselChannelRepository,
        DieselChatParticipantRepository, DieselChatRepository, DieselTenantAppMappingRepository,
    };
    use prost::Message;

    let url = pg_test_db::fresh_database_url("legacy_private_replies_scope");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    let tenant_id = Uuid::now_v7();
    {
        let mut connection = pool.get().unwrap();
        bind_app(&mut connection, tenant_id, 411);
        bind_app(&mut connection, tenant_id, 412);
        bind_app(&mut connection, Uuid::now_v7(), 413);
        connection.batch_execute(r#"
            INSERT INTO ab_im.protocol_messages (id, app_id, sender_protocol_user_id, target_type,
                target_id, message_type, protocol_message_id, client_message_id, content, content_hash, metadata, created_at)
            SELECT mp_platform.uuid_v7(), app, sender, 'user', target, 'text', id,
                id::text, id::text, sha256(id::text::bytea), meta::jsonb, now() + id * interval '1 second'
            FROM (VALUES
                (411, 10, '20', 50, '{}'),
                (411, 10, '20', 51, '{"reply_to_msg_id":50}'),
                (411, 20, '10', 52, '{"reply_to_message_id":"+050"}'),
                (411, 20, '10', 53, '{"reply_to":{"msg_id":50}}'),
                (411, 10, '20', 54, '{"reply_to_msg_id":49}'),
                (411, 30, '20', 55, '{"reply_to_msg_id":50}'),
                (411, 20, '30', 56, '{"reply_to_msg_id":50}'),
                (412, 20, '10', 57, '{"reply_to_msg_id":50}'),
                (413, 20, '10', 58, '{"reply_to_msg_id":50}'),
                (411, 10, '20', 59, '{"reply_to_msg_id":50.0}'),
                (411, 20, '10', 60, '{"reply_to_msg_id":"50-x"}'),
                (411, 30, '20', 1901, '{}'),
                (411, 30, '10', 1902, '{}'),
                (412, 20, '10', 1903, '{}'),
                (411, 20, '10', 1904, '{"views":27}'),
                (411, 10, '20', 1905, '{"reply_to_msg_id":1904}'),
                (411, 30, '20', 1906, '{"reply_to_msg_id":1904}'),
                (411, 30, '10', 1907, '{"reply_to_msg_id":1904}')
            ) AS fixture(app, sender, target, id, meta)
            UNION ALL
            SELECT mp_platform.uuid_v7(), 411, 10, 'user', '20', 'text', id,
                id::text, id::text, sha256(id::text::bytea), '{}'::jsonb, now() + id * interval '1 second'
            FROM generate_series(100, 1050) AS recent(id);
            INSERT INTO ab_im.protocol_messages (id, app_id, sender_protocol_user_id, target_type,
                target_id, message_type, client_message_id, content, content_hash, metadata)
            VALUES (mp_platform.uuid_v7(), 411, 21, 'user', '10', 'text', 'legacy-reply', '61',
                sha256('61'::bytea), '{"reply_to_msg_id":48,"protocol_message_id":61}');
            SET ROLE ab_im_app;
        "#).unwrap();
    }
    let repository = DieselMessageRepository::new(pool.clone());
    let query = PrivateHistoryQuery {
        tenant_id,
        app_id: 411,
        caller_id: 10,
        peer_id: 20,
        before_id: None,
        after_id: 0,
        skip: 0,
        limit: 2,
    };
    let read_ids = |query| {
        let repository = &repository;
        async move {
            repository
                .read_private_replies(query, 50)
                .await
                .unwrap()
                .unwrap()
                .into_iter()
                .map(|row| row.content.parse::<i32>().unwrap())
                .collect::<Vec<_>>()
        }
    };
    mp_server::assert_tenant_predicate!(pool, {
        assert_eq!(read_ids(query).await, [53, 52]);
        assert_eq!(
            read_ids(PrivateHistoryQuery {
                before_id: Some(53),
                after_id: 51,
                ..query
            })
            .await,
            [52]
        );
        assert_eq!(
            read_ids(PrivateHistoryQuery { skip: 2, ..query }).await,
            [51]
        );
        assert!(read_ids(PrivateHistoryQuery {
            app_id: 413,
            ..query
        })
        .await
        .is_empty());
        assert!(repository
            .read_private_replies(
                PrivateHistoryQuery {
                    peer_id: 21,
                    ..query
                },
                48
            )
            .await
            .unwrap()
            .is_none());
        let discussion = repository
            .read_private_discussion(
                PrivateHistoryQuery {
                    limit: 100,
                    ..query
                },
                50,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            discussion
                .into_iter()
                .map(|message| message.protocol_message_id.unwrap())
                .collect::<Vec<_>>(),
            [53, 52, 51, 50]
        );
        assert!(repository
            .read_private_discussion(
                PrivateHistoryQuery {
                    peer_id: 21,
                    ..query
                },
                61
            )
            .await
            .unwrap()
            .is_none());
        let recent = repository
            .read_recent_private_dialog(tenant_id, 411, 10, 20, 4)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            recent
                .into_iter()
                .map(|row| row.protocol_message_id.unwrap())
                .collect::<Vec<_>>(),
            [1905, 1904, 1050, 1049]
        );
        assert_eq!(
            repository
                .read_recent_private_dialog(tenant_id, 411, 10, 20, 900)
                .await
                .unwrap()
                .unwrap()
                .len(),
            900
        );
        let unindexed = repository
            .read_recent_private_dialog(tenant_id, 411, 10, 21, 1)
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(unindexed.as_slice(), [row] if row.protocol_message_id.is_none() && row.content == "61")
        );
    });

    let handler = MessagesGetMessagesViewsHandler::new(
        Arc::new(DieselChatRepository::new(pool.clone())),
        Arc::new(DieselChatParticipantRepository::new(pool.clone())),
        Arc::new(DieselChannelRepository::new(pool.clone())),
        Arc::new(DieselChannelParticipantRepository::new(pool.clone())),
        Arc::new(repository),
        Arc::new(DieselTenantAppMappingRepository::new(pool)),
    );
    let context = RpcContext::builder()
        .connection_id("private-views-sql-scope".into())
        .session_id(1)
        .device_id(5)
        .user_id(Some(10))
        .app_id(Some(411))
        .tenant_id(Some(tenant_id.to_string()))
        .request_id(1)
        .method_id(handler.method_id())
        .build();
    let request = MessagesGetMessagesViewsRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id: 20,
                access_hash: 0,
                app_id: Some(411),
            })),
        }),
        id: vec![1904, 1906, 1904, 1903],
        increment: false,
    };
    let bytes = handler.handle(&context, &request.encode_to_vec()).unwrap();
    let response = MessagesGetMessagesViewsResponse::decode(bytes.as_slice()).unwrap();
    let Some(messages_message_views::Kind::MessagesMessageViews(page)) =
        response.result.and_then(|result| result.kind)
    else {
        panic!("expected the compatibility view counts page");
    };
    let counts = page
        .views
        .into_iter()
        .map(|row| {
            let message_views::Kind::MessageViews(view) = row.kind.unwrap();
            let message_replies::Kind::MessageReplies(replies) =
                view.replies.unwrap().kind.unwrap();
            (view.views.unwrap(), replies.replies)
        })
        .collect::<Vec<_>>();
    assert_eq!(counts, [(27, 1), (0, 0), (27, 1), (0, 0)]);
}

/// Exercises the compatibility batch using the same restricted role as production reads.
#[test]
fn should_read_only_requested_app_groups_under_the_restricted_role() {
    use im_protocol::protocol::{
        chat, messages_chats, MessagesGetChatsRequest, MessagesGetChatsResponse,
    };
    use im_protocol::server::rpc::RpcHandler;
    use im_protocol::RpcContext;
    use mp_server::messaging::message_ops_handlers::MessagesGetChatsHandler;
    use mp_server::repository::diesel_impl::DieselChatRepository;
    use prost::Message;

    // given
    let url = pg_test_db::fresh_database_url("legacy_chat_batch_scope");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    let tenant = Uuid::now_v7();
    {
        let mut connection = pool.get().unwrap();
        bind_app(&mut connection, tenant, 427);
        bind_app(&mut connection, Uuid::now_v7(), 428);
        connection
            .batch_execute(
                "INSERT INTO ab_im.chats (id, app_id, title, creator_id, deleted_at)
             VALUES (711, 427, 'First', 10, NULL), (712, 427, 'Deleted', 10, now()),
                    (713, 427, 'Second', 10, NULL), (714, 428, 'Other app', 10, NULL),
                    (715, 427, 'Other account', 20, NULL);
             INSERT INTO ab_im.chat_participants (app_id, chat_id, user_id)
             VALUES (427, 711, 10), (427, 712, 10), (427, 713, 10), (428, 714, 10), (427, 715, 20);
             SET ROLE ab_im_app;",
            )
            .unwrap();
    }
    let handler = MessagesGetChatsHandler::new(Arc::new(DieselChatRepository::new(pool.clone())));
    let context = RpcContext::builder()
        .connection_id("chat-batch-sql-scope".into())
        .session_id(1)
        .device_id(5)
        .user_id(Some(10))
        .app_id(Some(427))
        .tenant_id(Some(tenant.to_string()))
        .request_id(1)
        .method_id(handler.method_id())
        .build();
    let request = MessagesGetChatsRequest {
        id: vec![713, 714, 712, 715, 711, 713],
    };

    // when
    let bytes = handler.handle(&context, &request.encode_to_vec()).unwrap();

    // then
    let response = MessagesGetChatsResponse::decode(bytes.as_slice()).unwrap();
    let Some(messages_chats::Kind::MessagesChats(page)) = response.result.unwrap().kind else {
        panic!("expected chat batch");
    };
    let ids: Vec<_> = page
        .chats
        .into_iter()
        .map(|item| match item.kind {
            Some(chat::Kind::Chat(value)) => value.id,
            _ => panic!("expected group summary"),
        })
        .collect();
    assert_eq!(ids, [713, 711]);
    assert!(current_tenant(&mut pool.get().unwrap()).unwrap().is_none());
}

/// Executes the normal group details handler with the restricted role and reused roster IDs.
#[test]
fn should_read_full_chat_and_multiple_member_pages_under_the_mapped_tenant() {
    use im_protocol::protocol::{
        chat_full, chat_participants, messages_chat_full, user, MessagesGetFullChatRequest,
        MessagesGetFullChatResponse,
    };
    use im_protocol::server::rpc::RpcHandler;
    use im_protocol::{ProtocolError, RpcContext};
    use mp_server::messaging::message_ops_handlers::MessagesGetFullChatHandler;
    use mp_server::repository::diesel_impl::{
        DieselChatParticipantRepository, DieselChatRepository, DieselTenantAppMappingRepository,
    };
    use prost::Message;

    let url = pg_test_db::fresh_database_url("legacy_full_chat_scope");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    let home_tenant = Uuid::now_v7();
    let foreign_tenant = Uuid::now_v7();
    {
        let mut connection = pool.get().unwrap();
        bind_app(&mut connection, home_tenant, 421);
        bind_app(&mut connection, foreign_tenant, 422);
        connection.batch_execute(
            "INSERT INTO ab_im.chats (id, app_id, title, about, creator_id, participant_count, max_participants, pts)
             VALUES (711, 421, 'Home chat', 'Home chat details', 10, 202, 300, 19);
             INSERT INTO ab_im.chat_participants (app_id, chat_id, user_id, role, inviter_id)
             SELECT 421, 711, member, CASE WHEN member = 10 THEN 'creator' ELSE 'member' END, 10
             FROM generate_series(10, 211) AS member;
             INSERT INTO ab_im.chat_participants (app_id, chat_id, user_id) VALUES (422, 711, 999);
             SET ROLE ab_im_app;"
        ).unwrap();
    }
    let handler = MessagesGetFullChatHandler::new(
        Arc::new(DieselChatRepository::new(pool.clone())),
        Arc::new(DieselChatParticipantRepository::new(pool.clone())),
        Arc::new(DieselTenantAppMappingRepository::new(pool.clone())),
    );
    let request = MessagesGetFullChatRequest { chat_id: 711 }.encode_to_vec();
    let read = |tenant_id: Uuid, app_id, user_id| {
        let context = RpcContext::builder()
            .connection_id("full-chat-sql-scope".into())
            .session_id(1)
            .device_id(5)
            .user_id(Some(user_id))
            .app_id(Some(app_id))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(handler.method_id())
            .build();
        handler.handle(&context, &request)
    };
    let bytes = read(home_tenant, 421, 10).unwrap();
    let response = MessagesGetFullChatResponse::decode(bytes.as_slice()).unwrap();
    let messages_chat_full::Kind::MessagesChatFull(page) = response.result.unwrap().kind.unwrap();
    let Some(chat_full::Kind::ChatFull(full)) = page.full_chat.and_then(|value| value.kind) else {
        panic!("expected full chat details");
    };
    assert_eq!(full.about, "Home chat details");
    assert!(
        matches!(full.participants.and_then(|value| value.kind), Some(chat_participants::Kind::ChatParticipants(roster)) if roster.version == 19 && roster.participants.len() == 202)
    );
    let users = page
        .users
        .into_iter()
        .map(|item| match item.kind {
            Some(user::Kind::UserEmpty(member)) => member.id,
            _ => panic!("expected a scoped member"),
        })
        .collect::<Vec<_>>();
    assert_eq!(users, (10..=211).collect::<Vec<_>>());
    assert!(matches!(
        read(foreign_tenant, 422, 10),
        Err(ProtocolError::RpcError { code: 403, .. })
    ));
    assert!(matches!(
        read(foreign_tenant, 422, 999),
        Err(ProtocolError::RpcError { code: 404, .. })
    ));
    assert!(matches!(
        read(foreign_tenant, 421, 10),
        Err(ProtocolError::AuthenticationFailed(_))
    ));
    assert!(current_tenant(&mut pool.get().unwrap()).unwrap().is_none());
}

/// Exercises legacy group list membership, count and cursor under the restricted database role.
#[test]
fn should_count_and_page_only_visible_groups_under_the_im_app_role() {
    use im_protocol::protocol::{
        chat, dialog, input_peer, messages_dialogs, peer, uk_message, InputPeer, InputPeerChatCtor,
        MessagesGetDialogsRequest, MessagesGetDialogsResponse,
    };
    use im_protocol::server::rpc::RpcHandler;
    use im_protocol::RpcContext;
    use mp_server::messaging::message_ops_handlers::MessagesGetDialogsHandler;
    use mp_server::repository::diesel_impl::{
        DieselChannelParticipantRepository, DieselChannelRepository,
        DieselChatParticipantRepository, DieselChatRepository, DieselTenantAppMappingRepository,
    };
    use prost::Message;

    let url = pg_test_db::fresh_database_url("legacy_dialog_list_scope");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    let tenant = Uuid::now_v7();
    {
        let mut conn = pool.get().unwrap();
        bind_app(&mut conn, tenant, 451);
        bind_app(&mut conn, tenant, 452);
        conn.batch_execute(
            r#"
            INSERT INTO ab_im.chats (id, app_id, title, creator_id, max_participants)
            VALUES (717, 451, 'Newer group', 7, 200), (718, 451, 'Older group', 7, 200),
                   (719, 451, 'Hidden group', 7, 200);
            INSERT INTO ab_im.chat_participants (app_id, chat_id, user_id)
            VALUES (451, 717, 10), (451, 718, 10), (452, 719, 10);
            INSERT INTO ab_im.dialogs (
                app_id, owner_user_id, peer_type, peer_id, top_message, folder_id, pinned_order, updated_at
            )
            VALUES (451, 0, 'chat', 717, 11, 2, NULL, to_timestamp(202)),
                   (451, 0, 'chat', 718, 99, 2, NULL, to_timestamp(201)),
                   (451, 0, 'chat', 719, 51, 2, 1, to_timestamp(203));
            INSERT INTO ab_im.protocol_messages (
                id, app_id, sender_protocol_user_id, target_type, target_id, message_type,
                protocol_message_id, client_message_id, content, content_hash, created_at
            )
            SELECT mp_platform.uuid_v7(), 451, 7, 'chat', target, 'text',
                   position, body, body, sha256(body::bytea), now()
            FROM (VALUES (11, '717', 'newer top'), (99, '718', 'older top'),
                         (51, '719', 'hidden top')) AS fixture(position, target, body);
            SET ROLE ab_im_app;
            "#,
        )
        .unwrap();
    }
    let handler = MessagesGetDialogsHandler::new(
        Arc::new(DieselDialogRepository::new(pool.clone())),
        Arc::new(DieselChatRepository::new(pool.clone())),
        Arc::new(DieselChannelRepository::new(pool.clone())),
        Arc::new(DieselChannelParticipantRepository::new(pool.clone())),
        Arc::new(DieselMessageRepository::new(pool.clone())),
        Arc::new(DieselTenantAppMappingRepository::new(pool.clone())),
    )
    .with_chat_participants(Arc::new(DieselChatParticipantRepository::new(pool.clone())));
    let context = RpcContext::builder()
        .connection_id("dialog-list-sql-scope".into())
        .session_id(1)
        .device_id(5)
        .user_id(Some(10))
        .app_id(Some(451))
        .tenant_id(Some(tenant.to_string()))
        .request_id(1)
        .method_id(handler.method_id())
        .build();
    let cursor = |chat_id, app_id| InputPeer {
        kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
            chat_id,
            app_id: Some(app_id),
        })),
    };
    let read = |offset_peer, offset_date| {
        let req = MessagesGetDialogsRequest {
            folder_id: Some(2),
            offset_peer,
            offset_date,
            limit: 1,
            ..Default::default()
        };
        let response = handler.handle(&context, &req.encode_to_vec()).unwrap();
        let response = MessagesGetDialogsResponse::decode(response.as_slice()).unwrap();
        let Some(messages_dialogs::Kind::MessagesDialogsSlice(page)) =
            response.result.and_then(|result| result.kind)
        else {
            panic!("expected a paginated visible group list");
        };
        assert_eq!(page.count, 2);
        page
    };
    for (offset, id, text) in [
        (None, 717, "newer top"),
        (Some(cursor(717, 451)), 718, "older top"),
    ] {
        let page = read(offset, 0);
        assert_eq!(page.dialogs.len(), 1);
        assert_eq!(page.chats.len(), 1);
        assert_eq!(page.messages.len(), 1);
        assert!(
            matches!(page.dialogs[0].kind.as_ref(), Some(dialog::Kind::Dialog(dialog))
            if matches!(dialog.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
                Some(peer::Kind::PeerChat(peer)) if peer.chat_id == id && peer.app_id == Some(451)))
        );
        assert!(
            matches!(page.chats[0].kind.as_ref(), Some(chat::Kind::Chat(chat)) if chat.id == id)
        );
        assert!(
            matches!(page.messages[0].kind.as_ref(), Some(uk_message::Kind::MessageZymix(message))
            if message.payload == text)
        );
    }
    // An unauthorized stored pin and a peer from another app cannot choose the boundary.
    for offset in [cursor(719, 451), cursor(717, 452)] {
        let page = read(Some(offset), 199);
        assert!(page.dialogs.is_empty());
        assert!(page.chats.is_empty());
        assert!(page.messages.is_empty());
    }
    assert!(current_tenant(&mut pool.get().unwrap()).unwrap().is_none());
}

/// Reads private heads under the restricted database role, including shared legacy IDs.
#[test]
fn should_read_only_the_requested_private_dialog_head_under_the_im_app_role() {
    use im_protocol::protocol::{
        dialog, input_dialog_peer, input_peer, messages_peer_dialogs, uk_message, InputDialogPeer,
        InputDialogPeerCtor, InputPeer, InputPeerUserCtor, MessagesGetPeerDialogsRequest,
        MessagesGetPeerDialogsResponse,
    };
    use im_protocol::server::rpc::RpcHandler;
    use im_protocol::RpcContext;
    use mp_server::messaging::message_ops_handlers::MessagesGetPeerDialogsHandler;
    use mp_server::repository::diesel_impl::{
        DieselChannelParticipantRepository, DieselChannelRepository,
        DieselChatParticipantRepository, DieselChatRepository, DieselTenantAppMappingRepository,
    };
    use prost::Message;

    let url = pg_test_db::fresh_database_url("private_peer_dialog_head");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    let tenant = Uuid::now_v7();
    {
        let mut conn = pool.get().unwrap();
        bind_app(&mut conn, tenant, 461);
        bind_app(&mut conn, tenant, 462);
        conn.batch_execute(
            r#"
            INSERT INTO ab_im.protocol_messages (
                id, app_id, sender_protocol_user_id, target_type, target_id, message_type,
                protocol_message_id, client_message_id, content, content_hash, metadata, created_at
            )
            SELECT mp_platform.uuid_v7(), app, sender, 'user', recipient, 'text',
                   position, body, body, sha256(body::bytea), jsonb_build_object('protocol_message_id', display_id),
                   now() + make_interval(secs => chronological_position)
            FROM (VALUES
                (461, 10, '20', 801, 801, 1, 'outbound'),
                (461, 20, '10', NULL, 802, 2, 'inbound legacy top'),
                (461, 99, '20', 803, 803, 3, 'other sender'),
                (461, 99, '10', 804, 804, 4, 'other conversation'),
                (462, 20, '10', 805, 805, 5, 'other app')
            ) AS fixture(app, sender, recipient, position, display_id, chronological_position, body);
            SET ROLE ab_im_app;
            "#,
        )
        .unwrap();
    }
    let handler = MessagesGetPeerDialogsHandler::new(
        Arc::new(DieselDialogRepository::new(pool.clone())),
        Arc::new(DieselChatRepository::new(pool.clone())),
        Arc::new(DieselChatParticipantRepository::new(pool.clone())),
        Arc::new(DieselChannelRepository::new(pool.clone())),
        Arc::new(DieselChannelParticipantRepository::new(pool.clone())),
        Arc::new(DieselMessageRepository::new(pool.clone())),
        Arc::new(DieselTenantAppMappingRepository::new(pool.clone())),
    );
    let context = RpcContext::builder()
        .connection_id("private-peer-dialog-head".into())
        .session_id(1)
        .request_id(1)
        .device_id(5)
        .user_id(Some(10))
        .app_id(Some(461))
        .tenant_id(Some(tenant.to_string()))
        .method_id(handler.method_id())
        .build();
    let selector = |user_id| InputDialogPeer {
        kind: Some(input_dialog_peer::Kind::InputDialogPeer(
            InputDialogPeerCtor {
                peer: Some(InputPeer {
                    kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                        user_id,
                        app_id: Some(461),
                        ..Default::default()
                    })),
                }),
            },
        )),
    };
    let request = MessagesGetPeerDialogsRequest {
        session_ref: None,
        peers: vec![selector(20), selector(20), selector(88)],
    };
    let response = handler.handle(&context, &request.encode_to_vec()).unwrap();
    let response = MessagesGetPeerDialogsResponse::decode(response.as_slice()).unwrap();
    let Some(messages_peer_dialogs::Kind::MessagesPeerDialogs(result)) =
        response.result.and_then(|result| result.kind)
    else {
        panic!("expected legacy peer dialogs");
    };
    assert_eq!(result.dialogs.len(), 2);
    assert!(matches!(result.dialogs[0].kind.as_ref(),
        Some(dialog::Kind::Dialog(dialog)) if dialog.top_message == 802));
    assert!(matches!(result.dialogs[1].kind.as_ref(),
        Some(dialog::Kind::Dialog(dialog)) if dialog.top_message == 0));
    assert_eq!(result.messages.len(), 1);
    assert!(matches!(result.messages[0].kind.as_ref(),
        Some(uk_message::Kind::MessageZymix(message))
            if message.id == 802 && message.payload == "inbound legacy top"));
    assert!(current_tenant(&mut pool.get().unwrap()).unwrap().is_none());
}

/// Runs both saved-dialog RPCs through the restricted role and the typed cursor.
#[test]
fn should_scope_saved_dialogs_by_app_parent_type_and_cursor_under_the_im_app_role() {
    use im_protocol::protocol::{
        input_peer, messages_saved_dialogs, peer, saved_dialog, InputPeer, InputPeerChannelCtor,
        InputPeerChatCtor, InputPeerSelfCtor, MessagesGetSavedDialogsByIdRequest,
        MessagesGetSavedDialogsByIdResponse, MessagesGetSavedDialogsRequest,
        MessagesGetSavedDialogsResponse, SavedDialog,
    };
    use im_protocol::server::rpc::RpcHandler;
    use im_protocol::{ProtocolError, RpcContext};
    use mp_server::messaging::connection_manager::ConnectionManager as ImConnectionManager;
    use mp_server::messaging::message_ops_handlers::{
        MessagesGetSavedDialogsByIdHandler, MessagesGetSavedDialogsHandler,
    };
    use mp_server::repository::diesel_impl::{
        DieselChannelParticipantRepository, DieselChannelRepository, DieselChatRepository,
    };
    use prost::Message;

    let url = pg_test_db::fresh_database_url("saved_dialog_scope");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    let tenant = Uuid::now_v7();
    {
        let mut conn = pool.get().unwrap();
        bind_app(&mut conn, tenant, 471);
        bind_app(&mut conn, tenant, 472);
        conn.batch_execute(r#"
            INSERT INTO ab_im.chats (id, app_id, title, creator_id, max_participants, pts, updated_at)
            VALUES (771, 471, 'visible group', 7, 200, 5, to_timestamp(300));
            INSERT INTO ab_im.chat_participants (app_id, chat_id, user_id) VALUES (471, 771, 10);
            INSERT INTO ab_im.channels (id, app_id, title, channel_type, creator_id, pts, updated_at)
            VALUES (771, 471, 'owned channel', 'broadcast', 10, 6, to_timestamp(200)),
                   (772, 471, 'member channel', 'broadcast', 7, 7, to_timestamp(100)),
                   (773, 471, 'hidden channel', 'broadcast', 7, 8, to_timestamp(400));
            INSERT INTO ab_im.channel_participants (app_id, channel_id, user_id, role)
            VALUES (471, 772, 10, 'subscriber'), (472, 773, 10, 'subscriber');
            SET ROLE ab_im_app;
        "#).unwrap();
    }
    let chats = Arc::new(DieselChatRepository::new(pool.clone()));
    let channels = Arc::new(DieselChannelRepository::new(pool.clone()));
    let members = Arc::new(DieselChannelParticipantRepository::new(pool.clone()));
    let messages = Arc::new(DieselMessageRepository::new(pool.clone()));
    let manager = Arc::new(ImConnectionManager::new());
    let list = MessagesGetSavedDialogsHandler::new(
        chats.clone(),
        channels.clone(),
        members.clone(),
        manager.clone(),
        messages.clone(),
    );
    let by_id =
        MessagesGetSavedDialogsByIdHandler::new(chats, channels, members, manager, messages);
    let context = |method_id| {
        RpcContext::builder()
            .connection_id("saved-dialog-scope".into())
            .session_id(1)
            .request_id(1)
            .device_id(5)
            .user_id(Some(10))
            .app_id(Some(471))
            .tenant_id(Some(tenant.to_string()))
            .method_id(method_id)
            .build()
    };
    let group = |id, app| InputPeer {
        kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
            chat_id: id,
            app_id: Some(app),
        })),
    };
    let channel = |id, app| InputPeer {
        kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
            channel_id: id,
            app_id: Some(app),
            ..Default::default()
        })),
    };
    let key = |dialog: &SavedDialog| {
        let Some(saved_dialog::Kind::SavedDialog(dialog)) = dialog.kind.as_ref() else {
            panic!("expected a saved dialog");
        };
        match dialog.peer.as_ref().and_then(|peer| peer.kind.as_ref()) {
            Some(peer::Kind::PeerChat(peer)) if peer.app_id == Some(471) => ("chat", peer.chat_id),
            Some(peer::Kind::PeerChannel(peer)) if peer.app_id == Some(471) => {
                ("channel", peer.channel_id)
            }
            _ => panic!("expected app-scoped group or channel"),
        }
    };
    let request = MessagesGetSavedDialogsRequest {
        limit: 1,
        offset_peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerSelf(InputPeerSelfCtor {})),
        }),
        ..Default::default()
    };
    let list_read = |request: &MessagesGetSavedDialogsRequest| {
        list.handle(&context(list.method_id()), &request.encode_to_vec())
    };
    let bytes = list_read(&request).unwrap();
    let response = MessagesGetSavedDialogsResponse::decode(bytes.as_slice()).unwrap();
    let Some(messages_saved_dialogs::Kind::MessagesSavedDialogsSlice(first)) =
        response.result.and_then(|value| value.kind)
    else {
        panic!("expected a slice from the visible group and channels");
    };
    assert_eq!(first.count, 3);
    assert_eq!(
        first.dialogs.iter().map(key).collect::<Vec<_>>(),
        [("chat", 771)]
    );
    let bytes = list_read(&MessagesGetSavedDialogsRequest {
        limit: 2,
        offset_peer: Some(group(771, 471)),
        ..request.clone()
    })
    .unwrap();
    let response = MessagesGetSavedDialogsResponse::decode(bytes.as_slice()).unwrap();
    let Some(messages_saved_dialogs::Kind::MessagesSavedDialogs(second)) =
        response.result.and_then(|value| value.kind)
    else {
        panic!("expected the rest of the visible list");
    };
    assert_eq!(
        second.dialogs.iter().map(key).collect::<Vec<_>>(),
        [("channel", 771), ("channel", 772)]
    );
    for (offset_date, offset_id, expected) in [
        (200, 0, vec![("channel", 772)]),
        (0, 772, vec![("chat", 771), ("channel", 771)]),
    ] {
        let bytes = list_read(&MessagesGetSavedDialogsRequest {
            limit: 10,
            offset_date,
            offset_id,
            ..request.clone()
        })
        .unwrap();
        let response = MessagesGetSavedDialogsResponse::decode(bytes.as_slice()).unwrap();
        let Some(messages_saved_dialogs::Kind::MessagesSavedDialogs(page)) =
            response.result.and_then(|value| value.kind)
        else {
            panic!("expected the complete page after the positional offset");
        };
        assert_eq!(page.dialogs.iter().map(key).collect::<Vec<_>>(), expected);
    }
    for foreign in [
        MessagesGetSavedDialogsRequest {
            offset_peer: Some(group(771, 472)),
            ..request.clone()
        },
        MessagesGetSavedDialogsRequest {
            parent_peer: Some(channel(771, 472)),
            ..request
        },
    ] {
        assert!(matches!(
            list_read(&foreign),
            Err(ProtocolError::RpcError { code: 403, .. })
        ));
    }
    let requested = MessagesGetSavedDialogsByIdRequest {
        parent_peer: Some(channel(771, 471)),
        ids: vec![
            group(771, 471),
            channel(771, 471),
            channel(771, 471),
            channel(772, 471),
        ],
    };
    let read = |request: &MessagesGetSavedDialogsByIdRequest| {
        by_id.handle(&context(by_id.method_id()), &request.encode_to_vec())
    };
    let bytes = read(&requested).unwrap();
    let response = MessagesGetSavedDialogsByIdResponse::decode(bytes.as_slice()).unwrap();
    let Some(messages_saved_dialogs::Kind::MessagesSavedDialogs(result)) =
        response.result.and_then(|value| value.kind)
    else {
        panic!("expected the only matching parent channel");
    };
    assert_eq!(
        result.dialogs.iter().map(key).collect::<Vec<_>>(),
        [("channel", 771)]
    );
    assert_eq!(result.chats.len(), 1);
    assert_eq!(result.messages.len(), 1);
    for foreign in [
        MessagesGetSavedDialogsByIdRequest {
            ids: vec![channel(771, 472)],
            ..requested.clone()
        },
        MessagesGetSavedDialogsByIdRequest {
            parent_peer: Some(channel(771, 472)),
            ..requested
        },
    ] {
        assert!(matches!(
            read(&foreign),
            Err(ProtocolError::RpcError { code: 403, .. })
        ));
    }
    assert!(current_tenant(&mut pool.get().unwrap()).unwrap().is_none());
}

/// Audits the actual Wire2 baseline, differential read and inbox statements under RLS.
#[test]
fn should_scope_wire2_baseline_difference_and_inbox_statements_to_the_apps_tenant() {
    use im_protocol::protocol::SyncState;
    use mp_server::repository::diesel_impl::envelope_difference::{
        read_envelope_difference, EnvelopeDifferenceLimits, EnvelopeDifferenceRead,
    };
    use mp_server::repository::diesel_impl::envelope_inbox::{ack_device_inbox, read_device_inbox};
    use mp_server::repository::diesel_impl::envelope_sync::begin_envelope_sync;
    use mp_server::repository::AuthSessionScope;
    use mp_server::updates::config::UpdatesConfig;

    let url = pg_test_db::fresh_database_url("wire2_sql_scope");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(url))
        .unwrap();
    let first_tenant = Uuid::now_v7();
    let other_tenant = Uuid::now_v7();
    {
        let mut connection = pool.get().unwrap();
        bind_app(&mut connection, first_tenant, 501);
        bind_app(&mut connection, other_tenant, 502);
        connection.batch_execute(&format!(
            "INSERT INTO ab_im.im_device_qts (tenant_id, app_id, user_id, device_id, last_qts)
             VALUES ('{first_tenant}', 501, 60, 61, 5), ('{other_tenant}', 502, 60, 61, 7);
             INSERT INTO ab_im.im_qts_entries
                 (tenant_id, app_id, user_id, device_id, qts, kind, gap, date_ms, expires_at)
             VALUES ('{first_tenant}', 501, 60, 61, 5, 3, decode('0801', 'hex'), 100, now() + interval '1 day'),
                    ('{other_tenant}', 502, 60, 61, 7, 3, decode('0801', 'hex'), 101, now() + interval '1 day');
             SET ROLE ab_im_app;"
        )).unwrap();
        assert_eq!(
            count(
                &mut connection,
                "SELECT count(*)::bigint AS n FROM ab_im.im_qts_entries"
            ),
            0
        );
    }
    let first = AuthSessionScope {
        tenant_id: first_tenant,
        app_id: 501,
        user_id: 60,
        device_id: 61,
        auth_session_id: Uuid::now_v7(),
        protocol_session_id: 62,
    };
    let other = AuthSessionScope {
        tenant_id: other_tenant,
        app_id: 502,
        auth_session_id: Uuid::now_v7(),
        ..first.clone()
    };

    mp_server::assert_tenant_predicate!(pool, {
        let mut connection = pool.get().unwrap();
        let baseline = begin_envelope_sync(&mut connection, &first).unwrap();
        assert!(baseline.established_baseline);
        assert_eq!(baseline.acked_qts, 0);
        let difference = read_envelope_difference(
            &mut connection,
            &first,
            &SyncState::default(),
            EnvelopeDifferenceLimits::default(),
            &UpdatesConfig::default(),
        )
        .unwrap();
        let EnvelopeDifferenceRead::Page {
            positions,
            inbox_entries,
            ..
        } = difference
        else {
            panic!("expected scoped difference page, got {difference:?}");
        };
        assert_eq!(positions.qts, 5);
        assert_eq!(inbox_entries.len(), 1);
        assert_eq!(inbox_entries[0].qts, 5);
        assert_eq!(
            ack_device_inbox(&mut connection, &first, 5, Some(5)).unwrap(),
            1
        );
        assert!(read_device_inbox(&mut connection, &first, 5, 0)
            .unwrap()
            .entries
            .is_empty());
        let untouched = read_device_inbox(&mut connection, &other, 0, 0).unwrap();
        assert_eq!(untouched.head_qts, 7);
        assert_eq!(untouched.entries.len(), 1);
        assert_eq!(untouched.entries[0].qts, 7);
        let conflicting = AuthSessionScope {
            tenant_id: first_tenant,
            ..other
        };
        assert!(begin_envelope_sync(&mut connection, &conflicting).is_err());
    });
}
