#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{DateTime, Utc};
use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::sql_types::Bool;
use diesel::{Connection, PgConnection, QueryableByName, RunQueryDsl};
use im_protocol::protocol::{
    ApiMethodId, P2pCallDeviceTarget, P2pDevicePeer, P2pMailboxAckDeleteRequest,
    P2pMailboxAckDeleteResponse,
};
use im_protocol::rpc_context::RpcContext;
use mp_im::p2p::call::cleanup_scope::P2pCallCleanupScopes;
use mp_server::assert_tenant_predicate;
use mp_server::db::DbConnection;
use mp_server::messaging::gateway::{
    audit::GatewayAuditLogger,
    method_registry::MethodRegistry,
    rate_limiter::{RateLimitConfig, RateLimiter},
};
use mp_server::messaging::p2p_mailbox_handlers::register_p2p_mailbox_handlers;
use mp_server::p2p::call::{
    DieselP2pCallStateStore, P2pCallCleanupService, P2pCallCleanupWorker,
    P2pCallCleanupWorkerConfig, P2pCallError, P2pCallStateRecord, P2pCallStateStore,
};
use mp_server::p2p::call_cleanup::P2pCallStateCleaner;
use mp_server::p2p::mailbox::{
    DieselP2pMailboxStore, P2pMailboxCleaner, P2pMailboxError, P2pMailboxItem, P2pMailboxPullQuery,
    P2pMailboxService, P2pMailboxStore,
};
use mp_server::p2p::peer::{DieselP2pPeerStore, P2pPeerRecord, P2pPeerStore};
use mp_server::roles::RoleSet;
use mp_server::worker::{start_for_roles, Clock, Worker, DEFAULT_BATCH_LIMIT};
use prost::Message;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(QueryableByName)]
struct SqlCheck {
    #[diesel(sql_type = Bool)]
    passed: bool,
}

/// Detects both acknowledge requests waiting at PostgreSQL's real mailbox delete.
fn both_acknowledgements_waiting(conn: &mut PgConnection) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let state = diesel::sql_query(
            "SELECT count(*) = 2 AS passed FROM pg_stat_activity WHERE datname = current_database()
               AND wait_event_type = 'Lock' AND query LIKE '%DELETE FROM ab_im.p2p_mailbox_items%'",
        )
        .get_result::<SqlCheck>(conn)
        .unwrap();
        if state.passed {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// Asserts an isolation predicate against the active connection's role and tenant.
fn assert_sql(conn: &mut PgConnection, predicate: &str) {
    let check = diesel::sql_query(format!("SELECT {predicate} AS passed"))
        .get_result::<SqlCheck>(conn)
        .expect("execute isolation predicate");
    assert!(check.passed, "{predicate}");
}

/// Creates an isolated Postgres fixture with two tenants.
fn postgres_fixture(label: &str) -> (String, Uuid, Uuid) {
    let database_url = pg_test_db::fresh_database_url(label);
    let mut conn = PgConnection::establish(&database_url).expect("fixture connection");
    let first_tenant = Uuid::now_v7();
    let second_tenant = Uuid::now_v7();
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES
            ('{first_tenant}', 'First', 'p2p-first.example'),
            ('{second_tenant}', 'Second', 'p2p-second.example');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{first_tenant}', 710, mp_platform.uuid_v7(), 'sandbox'),
                ('{second_tenant}', 711, mp_platform.uuid_v7(), 'sandbox');"
    ))
    .expect("bind the app IDs to different tenants");
    (database_url, first_tenant, second_tenant)
}

/// Opens a non-owner pool with the IM app role.
fn app_pool(database_url: &str, max_size: u32) -> mp_server::db::DbPool {
    let separator = if database_url.contains('?') { '&' } else { '?' };
    let url = format!("{database_url}{separator}options=-c%20role%3Dab_im_app");
    let pool = Pool::builder()
        .max_size(max_size)
        .build(ConnectionManager::<DbConnection>::new(url))
        .expect("build non-owner pool");
    assert_sql(&mut pool.get().unwrap(), "current_user = 'ab_im_app'");
    pool
}

/// Creates an isolated two-tenant fixture and its IM app pool.
fn postgres_pool() -> (mp_server::db::DbPool, Uuid, Uuid) {
    let (database_url, first_tenant, second_tenant) = postgres_fixture("p2p_postgres");
    (app_pool(&database_url, 2), first_tenant, second_tenant)
}

fn mailbox_item(
    app_id: i64,
    item_id: &str,
    target_device_id: i64,
    created_at: i64,
) -> P2pMailboxItem {
    P2pMailboxItem {
        app_id,
        item_id: item_id.to_string(),
        sender_account_id: 1,
        sender_device_id: 11,
        target_account_id: 42,
        target_device_id,
        payload_type: 1,
        encrypted_payload: b"postgres-ciphertext".to_vec(),
        encrypted_file_refs: vec!["postgres-file-ref".to_string()],
        size_bytes: 10,
        route: 3,
        delivery_state: 1,
        trace_id: format!("postgres-trace-{item_id}"),
        created_at,
        expires_at: created_at + 1_000,
    }
}

/// Builds a peer that is independent of the tenant mapping fixture.
fn peer_record(app_id: i64) -> P2pPeerRecord {
    P2pPeerRecord {
        app_id,
        account_id: 42,
        device_id: 1001,
        endpoint_id: format!("endpoint-{app_id}"),
        endpoint_ticket: format!("test-endpoint-ticket-{app_id}"),
        relay_url: String::new(),
        direct_addrs: Vec::new(),
        device_name: "test-device".into(),
        platform: "test".into(),
        updated_at: 10,
        expires_at: 100,
        web_relay_only: false,
    }
}

/// Captures the SQL issued by real P2P repositories on the one checked-out IM app connection.
#[tokio::test]
async fn p2p_repositories_emit_tenant_predicates_for_app_scoped_operations() {
    let (database_url, _, _) = postgres_fixture("p2p_sql_scope");
    let pool = app_pool(&database_url, 1);
    let mailbox = DieselP2pMailboxStore::new(pool.clone()).unwrap();
    let peers = DieselP2pPeerStore::new(pool.clone()).unwrap();
    assert_tenant_predicate!(pool, {
        let item = mailbox_item(710, "audit", 1001, 10);
        mailbox.put_batch(vec![item]).await.unwrap();
        assert_eq!(
            mailbox.get_state(710, 42, 1001).await.unwrap().item_count,
            1
        );
        assert_eq!(mailbox.count_size(710, 42, None).await.unwrap().0, 1);
        let pulled = mailbox
            .pull(P2pMailboxPullQuery {
                app_id: 710,
                target_account_id: 42,
                target_device_id: 1001,
                limit: 10,
                include_call_state: true,
                now_ms: 12,
            })
            .await
            .unwrap();
        assert_eq!(pulled[0].item_id, "audit");
        assert_eq!(
            mailbox
                .existing_item_ids(710, 42, 1001, vec!["audit".into()])
                .await
                .unwrap(),
            vec!["audit"]
        );
        assert_eq!(
            mailbox
                .ack_delete(710, 42, 1001, vec!["audit".into()])
                .await
                .unwrap(),
            1
        );
        assert_eq!(mailbox.clear_expired_for_app(710, 1010).await.unwrap(), 0);
        let peer = peer_record(710);
        peers.upsert_peer(peer.clone()).await.unwrap();
        assert_eq!(
            peers.list_peers(710, 0, 12).await.unwrap(),
            vec![peer.clone()]
        );
        assert_eq!(
            peers.get_peer(710, 42, 1001, 12).await.unwrap(),
            Some(peer.clone())
        );
        assert!(peers
            .unregister_peer(710, 42, 1001, &peer.endpoint_id)
            .await
            .unwrap());
    });
}

/// Exercises the migrated call state repository as a non-owner IM role with equal call IDs in different apps.
#[tokio::test]
async fn p2p_postgres_call_state_is_persistent_and_tenant_scoped() {
    let (database_url, _, _) = postgres_fixture("p2p_call_state");
    let pool = app_pool(&database_url, 1);
    {
        let mut connection = pool.get().unwrap();
        assert_sql(
            &mut connection,
            "NOT has_schema_privilege('ab_im', 'CREATE')",
        );
        connection
            .batch_execute("SET search_path TO public")
            .unwrap();
    }
    let store = DieselP2pCallStateStore::new(pool.clone())
        .expect("use the existing IM migration without DDL");
    let record = |app_id, caller_account_id| P2pCallStateRecord {
        call_id: "same-call".into(),
        app_id,
        caller_account_id,
        caller_device_id: 1001,
        targets: vec![P2pCallDeviceTarget {
            call_id: "same-call".into(),
            peer: Some(P2pDevicePeer {
                app_id,
                account_id: 99,
                device_id: 1002,
                ..Default::default()
            }),
            ..Default::default()
        }],
        state: "ringing".into(),
        updated_at: 100,
    };
    assert_tenant_predicate!(pool, {
        store.upsert_call_state(record(710, 41)).await.unwrap();
        store.upsert_call_state(record(711, 42)).await.unwrap();
        assert!(store.upsert_call_state(record(999, 43)).await.is_err());
        assert_eq!(
            store.get_call_state(710, "same-call").await.unwrap(),
            Some(record(710, 41))
        );
        let accepted = store
            .transition_call_state(710, "same-call", "ringing", "connecting", 200)
            .await
            .unwrap();
        assert_eq!(
            (accepted.caller_account_id, accepted.state.as_str()),
            (41, "connecting")
        );
        assert!(matches!(
            store
                .transition_call_state(710, "same-call", "ringing", "rejected", 201)
                .await,
            Err(P2pCallError::InvalidRequest(_))
        ));
        assert!(matches!(
            store
                .transition_call_state(710, "missing", "ringing", "rejected", 201)
                .await,
            Err(P2pCallError::NotFound(_))
        ));
        assert_eq!(store.clear_expired_call_states(710, 200).await.unwrap(), 0);
        assert_eq!(store.clear_expired_call_states(710, 201).await.unwrap(), 1);
        assert!(store
            .get_call_state(710, "same-call")
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            store.get_call_state(711, "same-call").await.unwrap(),
            Some(record(711, 42))
        );
    });
    assert_sql(
        &mut pool.get().unwrap(),
        "NOT EXISTS (SELECT 1 FROM ab_im.p2p_call_states)",
    );
}

/// Returns exactly one deletion receipt when two RPCs acknowledge the same mailbox item.
#[test]
fn p2p_postgres_concurrent_acknowledgements_report_exact_deletions() {
    let (url, tenant, _) = postgres_fixture("p2p_ack_race");
    let store = DieselP2pMailboxStore::new(app_pool(&url, 2)).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime
        .block_on(store.put_batch(vec![mailbox_item(710, "one-item", 1001, 10)]))
        .unwrap();
    let mut registry = MethodRegistry::new(
        Arc::new(RateLimiter::new(RateLimitConfig::default())),
        Arc::new(GatewayAuditLogger::new()),
    );
    register_p2p_mailbox_handlers(&mut registry, Arc::new(P2pMailboxService::new(store)));
    let method_id = ApiMethodId::ApiP2pMailboxackdelete as i32;
    let ack = |request_id| {
        let context = RpcContext::builder()
            .connection_id("mailbox-ack-fixture".into())
            .session_id(1)
            .device_id(1001)
            .user_id(Some(42))
            .tenant_id(Some(tenant.to_string()))
            .app_id(Some(710))
            .request_id(request_id)
            .method_id(method_id)
            .build();
        let response = registry
            .handle_request(
                &context,
                method_id,
                &P2pMailboxAckDeleteRequest {
                    app_id: 710,
                    account_id: 42,
                    device_id: 1001,
                    item_ids: vec!["one-item".into(), "one-item".into()],
                }
                .encode_to_vec(),
            )
            .unwrap();
        P2pMailboxAckDeleteResponse::decode(response.as_slice()).unwrap()
    };
    let mut owner = PgConnection::establish(&url).unwrap();
    let mut monitor = PgConnection::establish(&url).unwrap();
    let responses = std::thread::scope(|scope| {
        let (first, second, blocked) = owner
            .transaction::<_, diesel::result::Error, _>(|conn| {
                conn.batch_execute(
                    "SELECT 1 FROM ab_im.p2p_mailbox_items WHERE item_id='one-item' FOR UPDATE",
                )?;
                let first = scope.spawn(|| ack(1));
                let second = scope.spawn(|| ack(2));
                Ok((first, second, both_acknowledgements_waiting(&mut monitor)))
            })
            .unwrap();
        let responses = [first.join().unwrap(), second.join().unwrap()];
        assert!(blocked, "both RPCs must be waiting to delete the same row");
        responses
    });
    let deleted = responses
        .iter()
        .flat_map(|receipt| receipt.deleted_item_ids.iter())
        .collect::<Vec<_>>();
    let missing = responses
        .iter()
        .flat_map(|receipt| receipt.missing_item_ids.iter())
        .collect::<Vec<_>>();
    assert_eq!(deleted, vec!["one-item"]);
    assert_eq!(missing, vec!["one-item"]);
}

/// Activates the mailbox cleaner only on a worker-capable process.
#[test]
fn p2p_mailbox_cleanup_is_scheduled_for_worker_role() {
    let worker = RoleSet::parse("worker").unwrap();
    let api = RoleSet::parse("api").unwrap();
    assert!(worker.workers().contains("p2p_mailbox_cleanup"));
    assert!(!api.workers().contains("p2p_mailbox_cleanup"));
}

struct CleanupClock(DateTime<Utc>);

impl Clock for CleanupClock {
    /// Returns the exact test expiry boundary.
    fn now(&self) -> DateTime<Utc> {
        self.0
    }
}

/// The shared app selector and restricted PostgreSQL store enforce the same gateway scope.
#[tokio::test]
async fn should_leave_unconfigured_app_state_when_explicit_cleanup_includes_another_host() {
    // given
    let (database_url, tenant, other_tenant) = postgres_fixture("p2p_gateway_explicit_scope");
    let mut owner = PgConnection::establish(&database_url).unwrap();
    owner
        .batch_execute(&format!(
            "INSERT INTO ab_im.p2p_call_states
                (app_id, call_id, caller_account_id, caller_device_id, targets_proto,
                 state, updated_at, tenant_id)
             VALUES
                (710, 'expired', 41, 1001, ''::bytea, 'ended', 50, '{tenant}'),
                (710, 'recent', 41, 1001, ''::bytea, 'ringing', 150, '{tenant}'),
                (711, 'expired', 41, 1001, ''::bytea, 'ended', 50, '{other_tenant}');",
        ))
        .unwrap();
    let hosts: std::collections::BTreeMap<_, _> = [(710, tenant)].into();
    let scopes = P2pCallCleanupScopes::new(vec![710, 711], Vec::new());
    let app_ids = scopes.select(
        || hosts.keys().copied().collect(),
        |app| hosts.contains_key(app),
    );
    let store = DieselP2pCallStateStore::new(app_pool(&database_url, 1))
        .unwrap()
        .with_cleanup_hosts(hosts);
    let worker = P2pCallCleanupWorker::new(
        P2pCallCleanupService::new(store),
        P2pCallCleanupWorkerConfig {
            app_ids,
            retention_ms: 100,
        },
    );

    // when
    let report = worker.run_once(200).await.unwrap();

    // then
    assert_eq!(report.app_count, 1);
    assert_eq!(report.removed_count, 1);
    assert_sql(
        &mut owner,
        "(SELECT array_agg(call_id::text) = ARRAY['recent']
         FROM ab_im.p2p_call_states WHERE app_id = 710)",
    );
    assert_sql(
        &mut owner,
        "(SELECT array_agg(call_id::text) = ARRAY['expired']
         FROM ab_im.p2p_call_states WHERE app_id = 711)",
    );
}

/// Bounds a gateway sweep even while another transaction updates an expired call.
#[tokio::test]
async fn should_expire_one_unlocked_batch_when_gateway_cleans_call_states() {
    // given
    let (database_url, tenant, other_tenant) = postgres_fixture("p2p_gateway_call_cleanup");
    let mut owner = PgConnection::establish(&database_url).unwrap();
    owner
        .batch_execute(&format!(
            "INSERT INTO ab_im.p2p_call_states
                (app_id, call_id, caller_account_id, caller_device_id, targets_proto,
                 state, updated_at, tenant_id)
             SELECT 710, 'expired-' || record_id, 41, 1001, ''::bytea, 'ended', record_id, '{tenant}'::uuid
             FROM generate_series(1, 1002) AS record_id
             UNION ALL
             SELECT app_id, 'untouched', 41, 1001, ''::bytea, 'ringing', updated_at, tenant_id
             FROM (VALUES (710, 1003, '{tenant}'::uuid), (711, 10, '{other_tenant}'::uuid))
                  AS fixture(app_id, updated_at, tenant_id);",
        ))
        .unwrap();
    owner
        .batch_execute(
            "BEGIN;
             SELECT 1 FROM ab_im.p2p_call_states
             WHERE app_id = 710 AND call_id = 'expired-1' FOR UPDATE;",
        )
        .unwrap();
    let pool = app_pool(&database_url, 1);
    pool.get()
        .unwrap()
        .batch_execute("SET statement_timeout = '2s'")
        .unwrap();
    let store = DieselP2pCallStateStore::new(pool)
        .unwrap()
        .with_cleanup_hosts([(710, tenant)].into());

    // when
    let deleted = store.clear_expired_call_states(710, 1003).await;

    // then
    owner.batch_execute("COMMIT").unwrap();
    assert_eq!(deleted.expect("gateway should skip the locked row"), 1000);
    assert_sql(
        &mut owner,
        "(SELECT array_agg(call_id::text ORDER BY call_id)
           = ARRAY['expired-1', 'expired-1002', 'untouched']
         FROM ab_im.p2p_call_states WHERE app_id = 710)",
    );
    assert_sql(
        &mut owner,
        "(SELECT count(*) = 1 FROM ab_im.p2p_call_states WHERE app_id = 711)",
    );
}

/// Sweeps expired state from both positive host app IDs through the production lease runner.
#[tokio::test]
async fn should_expire_call_state_across_positive_host_apps_when_worker_runs() {
    // given
    let (database_url, _, _) = postgres_fixture("p2p_call_state_cleanup");
    let mut owner = PgConnection::establish(&database_url).unwrap();
    owner
        .batch_execute(
            "INSERT INTO ab_im.p2p_call_states
                (app_id, call_id, caller_account_id, caller_device_id, targets_proto, state, updated_at)
             SELECT app_id, 'expired-' || record_id, 41, 1001, '\\x'::bytea, 'ended', 99
             FROM generate_series(1, 1001) AS record_id
             CROSS JOIN LATERAL (SELECT 710 + record_id % 2 AS app_id) AS host
             UNION ALL
             SELECT app_id, 'at-boundary', 41, 1001, '\\x'::bytea, 'ringing', 100
             FROM (VALUES (710), (711)) AS host(app_id)",
        )
        .unwrap();
    let login = format!("p2p_call_worker_{}", Uuid::now_v7().simple());
    owner
        .batch_execute(&format!(
            "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS;
             GRANT mp_platform_app TO {login};
             GRANT ab_im_worker TO {login} WITH INHERIT FALSE, SET TRUE;"
        ))
        .unwrap();
    let mut worker_url = url::Url::parse(&database_url).unwrap();
    worker_url.set_username(&login).unwrap();
    worker_url.set_password(None).unwrap();
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::<DbConnection>::new(
            worker_url.to_string(),
        ))
        .unwrap();
    let clock = CleanupClock(DateTime::from_timestamp_millis(86_400_100).unwrap());
    let cleaner: Arc<dyn Worker> = Arc::new(P2pCallStateCleaner::new(
        Arc::new(clock),
        Duration::from_secs(24 * 60 * 60),
        Duration::from_secs(60),
    ));
    let shutdown = CancellationToken::new();

    // when
    let tasks = start_for_roles(
        &RoleSet::parse("worker").unwrap(),
        &[cleaner],
        pool,
        shutdown.clone(),
    );

    // then
    assert_eq!(
        tasks.len(),
        1,
        "call expiry worker must hold a platform lease"
    );
    let outcome = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let check = diesel::sql_query(
                "SELECT NOT EXISTS (SELECT 1 FROM ab_im.p2p_call_states
                                    WHERE updated_at < 100) AS passed",
            )
            .get_result::<SqlCheck>(&mut owner)
            .unwrap();
            if check.passed {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    shutdown.cancel();
    for task in tasks {
        task.await.unwrap();
    }
    outcome.expect("both batches must run without waiting for the idle interval");
    assert_sql(
        &mut owner,
        "(SELECT count(DISTINCT app_id) = 2 FROM ab_im.p2p_call_states
           WHERE call_id = 'at-boundary')",
    );
}

/// Drives the scheduled worker through more than one expiry batch on two tenants.
#[tokio::test]
async fn p2p_mailbox_worker_deletes_expired_items_across_tenants() {
    let (database_url, _, _) = postgres_fixture("p2p_mailbox_cleanup");
    let store = DieselP2pMailboxStore::new(app_pool(&database_url, 2)).unwrap();
    let mut entries = (0..DEFAULT_BATCH_LIMIT)
        .map(|id| mailbox_item(710, &format!("expired-{id}"), 1001, 10))
        .collect::<Vec<_>>();
    entries.push(mailbox_item(711, "expires-now", 1001, 10));
    entries.push(mailbox_item(710, "live", 1001, 11));
    entries.push(mailbox_item(711, "live", 1001, 11));
    store.put_batch(entries).await.unwrap();

    let login = format!("p2p_worker_{}", Uuid::now_v7().simple());
    PgConnection::establish(&database_url)
        .unwrap()
        .batch_execute(&format!(
            "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS;
             GRANT mp_platform_app, ab_im_app TO {login};
             GRANT ab_im_worker TO {login} WITH INHERIT FALSE, SET TRUE;"
        ))
        .unwrap();
    let mut worker_url = url::Url::parse(&database_url).unwrap();
    worker_url.set_username(&login).unwrap();
    worker_url.set_password(None).unwrap();
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::<DbConnection>::new(
            worker_url.to_string(),
        ))
        .unwrap();
    assert_sql(
        &mut pool.get().unwrap(),
        "NOT EXISTS (SELECT 1 FROM ab_im.p2p_mailbox_items)",
    );

    let clock = CleanupClock(DateTime::from_timestamp_millis(1010).unwrap());
    let cleaner: Arc<dyn Worker> = Arc::new(P2pMailboxCleaner::new(Arc::new(clock)));
    let shutdown = CancellationToken::new();
    let tasks = start_for_roles(
        &RoleSet::parse("worker").unwrap(),
        &[cleaner],
        pool,
        shutdown.clone(),
    );
    assert_eq!(tasks.len(), 1);
    let cleared = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let first = store.get_state(710, 42, 1001).await.unwrap();
            let second = store.get_state(711, 42, 1001).await.unwrap();
            if first.item_count == 1 && second.item_count == 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    shutdown.cancel();
    for task in tasks {
        task.await.unwrap();
    }
    cleared.expect("both expiry batches were scheduled");
    for app_id in [710, 711] {
        let remaining = store
            .pull(P2pMailboxPullQuery {
                app_id,
                target_account_id: 42,
                target_device_id: 1001,
                limit: 10,
                include_call_state: true,
                now_ms: 0,
            })
            .await
            .unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].item_id, "live");
    }
}

/// Serializes concurrent writes under the same account quota and rolls an over-limit batch back.
#[tokio::test]
async fn p2p_mailbox_postgres_rejects_concurrent_quota_overage_atomically() {
    let (pool, _, _) = postgres_pool();
    let store = DieselP2pMailboxStore::new(pool).unwrap();
    let mut existing = mailbox_item(711, "account-usage", 1000, 10);
    existing.size_bytes = 100 * 1024 * 1024 - 20;
    store.put_batch(vec![existing]).await.unwrap();
    let incoming = |item_id, device| {
        let mut item = mailbox_item(711, item_id, device, 11);
        item.encrypted_payload = vec![1; 20];
        item.size_bytes = 0;
        item
    };
    let first = incoming("race-one", 1001);
    let second = incoming("race-two", 1002);
    let (first_result, second_result) = tokio::join!(
        store.put_batch(vec![first.clone()]),
        store.put_batch(vec![second.clone()]),
    );
    let accepted = match (first_result, second_result) {
        (Ok(()), Err(P2pMailboxError::QuotaExceeded(_))) => first,
        (Err(P2pMailboxError::QuotaExceeded(_)), Ok(())) => second,
        outcomes => panic!("exactly one device should fit the account quota: {outcomes:?}"),
    };
    store.put_batch(vec![accepted]).await.unwrap();
    let result = store
        .put_batch(vec![
            mailbox_item(710, "valid-first-app", 1001, 11),
            incoming("over-quota-last-app", 1003),
        ])
        .await;
    assert!(matches!(result, Err(P2pMailboxError::QuotaExceeded(_))));
    assert_eq!(store.get_state(710, 42, 1001).await.unwrap().item_count, 0);
    assert_eq!(store.get_state(711, 42, 1003).await.unwrap().item_count, 0);
    assert_eq!(store.count_size(711, 42, None).await.unwrap().0, 2);
}

#[tokio::test]
async fn p2p_mailbox_postgres_persists_upserts_and_deletes_by_device() {
    let (pool, _, _) = postgres_pool();
    let store = DieselP2pMailboxStore::new(pool).expect("create postgres mailbox store");
    let app_id = 710;

    let first = mailbox_item(app_id, "postgres-item-1", 1001, 10);
    let second = mailbox_item(app_id, "postgres-item-2", 1002, 11);
    store
        .put_batch(vec![first.clone(), second.clone()])
        .await
        .expect("put mailbox batch");

    let pulled = store
        .pull(P2pMailboxPullQuery {
            app_id,
            target_account_id: 42,
            target_device_id: 1001,
            limit: 10,
            include_call_state: true,
            now_ms: 20,
        })
        .await
        .expect("pull mailbox");

    assert_eq!(pulled, vec![first.clone()]);
    assert_eq!(
        store.get_state(app_id, 42, 1001).await.unwrap().item_count,
        1
    );
    assert_eq!(
        store.get_state(app_id, 42, 1002).await.unwrap().item_count,
        1
    );

    let existing = store
        .existing_item_ids(
            app_id,
            42,
            1001,
            vec![first.item_id.clone(), "missing".to_string()],
        )
        .await
        .expect("existing ids");
    assert_eq!(existing, vec![first.item_id.clone()]);

    let mut upserted = first.clone();
    upserted.encrypted_payload = b"postgres-new-ciphertext".to_vec();
    upserted.size_bytes = 23;
    store
        .put_batch(vec![upserted.clone()])
        .await
        .expect("upsert mailbox item");

    let pulled_after_upsert = store
        .pull(P2pMailboxPullQuery {
            app_id,
            target_account_id: 42,
            target_device_id: 1001,
            limit: 10,
            include_call_state: true,
            now_ms: 20,
        })
        .await
        .expect("pull upserted mailbox");
    assert_eq!(pulled_after_upsert.len(), 1);
    assert_eq!(
        pulled_after_upsert[0].encrypted_payload,
        b"postgres-new-ciphertext".to_vec()
    );
    assert_eq!(
        store
            .get_state(app_id, 42, 1001)
            .await
            .unwrap()
            .total_size_bytes,
        23
    );

    let deleted = store
        .ack_delete(app_id, 42, 1001, vec![first.item_id.clone()])
        .await
        .expect("ack delete");
    assert_eq!(deleted, 1);
    assert_eq!(
        store
            .ack_delete(app_id, 42, 1001, vec![first.item_id.clone()])
            .await
            .expect("idempotent ack delete"),
        0
    );

    let pulled_after_delete = store
        .pull(P2pMailboxPullQuery {
            app_id,
            target_account_id: 42,
            target_device_id: 1001,
            limit: 10,
            include_call_state: true,
            now_ms: 20,
        })
        .await
        .expect("pull after delete");
    assert!(pulled_after_delete.is_empty());

    assert_eq!(
        store
            .clear_expired_for_app(app_id, second.expires_at)
            .await
            .expect("clear expired for app"),
        1
    );
    assert_eq!(
        store.get_state(app_id, 42, 1002).await.unwrap().item_count,
        0
    );
}

/// Exercises real mailbox and peer repositories under RLS with equal device IDs in two apps.
#[tokio::test]
async fn p2p_postgres_scopes_peers_and_mailboxes_to_the_mapped_tenant() {
    let (pool, first_tenant, second_tenant) = postgres_pool();
    let mailbox = DieselP2pMailboxStore::new(pool.clone()).expect("migrated mailbox");
    let peers = DieselP2pPeerStore::new(pool.clone()).expect("migrated peer registry");
    for app_id in [710, 711] {
        peers
            .upsert_peer(peer_record(app_id))
            .await
            .expect("register peer within its app");
    }
    mailbox
        .put_batch(vec![
            mailbox_item(710, "first", 1001, 10),
            mailbox_item(711, "second", 1001, 11),
        ])
        .await
        .expect("persist the mixed-app store batch with separate tenant scopes");
    let error = mailbox
        .put_batch(vec![
            mailbox_item(710, "rollback", 1001, 12),
            mailbox_item(799, "unmapped", 1001, 13),
        ])
        .await
        .expect_err("unmapped app rejected");
    assert!(error.to_string().contains("not bound to a tenant"));
    assert_eq!(
        mailbox.get_state(710, 42, 1001).await.unwrap().item_count,
        1
    );
    assert_eq!(
        mailbox.get_state(711, 42, 1001).await.unwrap().item_count,
        1
    );
    assert_eq!(
        peers
            .get_peer(710, 42, 1001, 20)
            .await
            .unwrap()
            .unwrap()
            .endpoint_id,
        "endpoint-710"
    );
    assert_eq!(
        peers.list_peers(711, 42, 20).await.unwrap()[0].endpoint_id,
        "endpoint-711"
    );

    let mut conn = pool.get().expect("non-owner connection");
    for table in ["ab_im.p2p_peers", "ab_im.p2p_mailbox_items"] {
        assert_sql(&mut conn, &format!("(SELECT count(*) FROM {table}) = 0"));
        for (tenant, own, foreign) in [(first_tenant, 710, 711), (second_tenant, 711, 710)] {
            conn.batch_execute(&format!(
                "BEGIN; SELECT set_config('ab.tenant_id', '{tenant}', true)"
            ))
            .unwrap();
            assert_sql(
                &mut conn,
                &format!("(SELECT count(*) FROM {table} WHERE app_id = {own}) = 1"),
            );
            assert_sql(
                &mut conn,
                &format!("(SELECT count(*) FROM {table} WHERE app_id = {foreign}) = 0"),
            );
            conn.batch_execute("ROLLBACK").unwrap();
        }
    }
    assert!(peers
        .unregister_peer(710, 42, 1001, "endpoint-710")
        .await
        .unwrap());
    assert!(peers.get_peer(710, 42, 1001, 20).await.unwrap().is_none());
    assert_eq!(peers.list_peers(711, 42, 20).await.unwrap().len(), 1);
}
