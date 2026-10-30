#![cfg(feature = "scylla-backend")]

use chrono::{Duration as ChronoDuration, Utc};
use mp_server::repository::scylla_impl::ScyllaAuthRefreshSessionRepository;
use mp_server::repository::scylla_impl::ScyllaAuthSessionOutboxRepository;
use mp_server::repository::{
    AuthRefreshSessionRepository, AuthSessionOutboxEventKind, AuthSessionOutboxRepository,
    AuthSessionOutboxStatus, AuthSessionScope, NewAuthRefreshSessionEntity,
};
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;
use std::env;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

const NODE_RESTART_PHASE_ENV: &str = "AUTH_SESSION_OUTBOX_RESTART_PHASE";
const NODE_RESTART_RUN_ID_ENV: &str = "AUTH_SESSION_OUTBOX_RESTART_RUN_ID";

struct NodeRestartContext {
    phase: String,
    keyspace: String,
    scope: AuthSessionScope,
}

fn unique_i64(offset: i64) -> i64 {
    // SystemTime has microsecond resolution on macOS: parallel tests in the same microsecond would get the same
    // keyspace and steal each other's due events. A per-process counter keeps every call distinct.
    static NEXT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let bounded = (nanos % 9_000_000_000_000_000_000u128) as i64;
    let sequence = NEXT.fetch_add(1_000, std::sync::atomic::Ordering::Relaxed);
    bounded
        .saturating_add(sequence)
        .saturating_add(offset)
        .saturating_add(1_000_000)
}

fn keyspace_name() -> String {
    format!("uak_auth_session_outbox_{}", unique_i64(0))
}

fn node_restart_context() -> Option<NodeRestartContext> {
    let phase = env::var(NODE_RESTART_PHASE_ENV).ok()?;
    let run_id = env::var(NODE_RESTART_RUN_ID_ENV).ok()?;
    let seed = run_id.parse::<i64>().unwrap_or_else(|error| {
        panic!("{NODE_RESTART_RUN_ID_ENV} must be a positive i64: {error}")
    });
    assert!(seed > 0, "{NODE_RESTART_RUN_ID_ENV} must be positive");
    let base = seed % 1_000_000_000_000_000;
    Some(NodeRestartContext {
        phase,
        // Cassandra keyspaces permit only lowercase letters, digits, and underscores.
        keyspace: format!("uak_outbox_restart_{base}"),
        scope: AuthSessionScope {
            tenant_id: Uuid::from_u128(seed as u128),
            app_id: base.saturating_add(1_000_000),
            user_id: base.saturating_add(1_000_001),
            device_id: base.saturating_add(1_000_002),
            protocol_session_id: base.saturating_add(1_000_003),
            auth_session_id: Uuid::from_u128(seed.saturating_add(1) as u128),
        },
    })
}

/// Only the throwaway Scylla of `MP_TEST_ENV_SCYLLA=1 scripts/migrate/test-env.sh run -- ...`: no fallback to a
/// developer node on 9042 and no skip when it is missing (AI-TDD strict mode).
const SCYLLA_CONTACT_POINTS_REQUIRED: &str =
    "SCYLLA_CONTACT_POINTS must point at a throwaway Scylla (MP_TEST_ENV_SCYLLA=1 scripts/migrate/test-env.sh)";

async fn scylla_session() -> Option<(Arc<Session>, String)> {
    let contact_points = env::var("SCYLLA_CONTACT_POINTS").expect(SCYLLA_CONTACT_POINTS_REQUIRED);
    let nodes = contact_points.split(',').collect::<Vec<_>>();
    match SessionBuilder::new().known_nodes(&nodes).build().await {
        Ok(admin_session) => {
            let keyspace = keyspace_name();
            admin_session
                .query_unpaged(
                    format!(
                        "CREATE KEYSPACE IF NOT EXISTS {keyspace} \
                         WITH replication = {{'class': 'SimpleStrategy', 'replication_factor': 1}}"
                    ),
                    &[],
                )
                .await
                .expect("create Scylla outbox keyspace");
            let session = SessionBuilder::new()
                .known_nodes(&nodes)
                .use_keyspace(&keyspace, true)
                .build()
                .await
                .expect("create Scylla outbox session");
            Some((Arc::new(session), keyspace))
        }
        Err(error) => panic!("Scylla outbox contract requires a live database: {error:?}"),
    }
}

/// Open a new client session to an existing isolated contract keyspace.
async fn reconnect_to_keyspace(keyspace: &str) -> Arc<Session> {
    let contact_points = env::var("SCYLLA_CONTACT_POINTS").expect(SCYLLA_CONTACT_POINTS_REQUIRED);
    let nodes = contact_points.split(',').collect::<Vec<_>>();
    Arc::new(
        SessionBuilder::new()
            .known_nodes(&nodes)
            .use_keyspace(keyspace, true)
            .build()
            .await
            .expect("reconnect to Scylla outbox keyspace"),
    )
}

/// Connect to an explicitly named isolated keyspace, creating it only for a
/// node-restart write phase.
async fn scylla_session_for_keyspace(keyspace: &str, create: bool) -> Option<Arc<Session>> {
    let contact_points = env::var("SCYLLA_CONTACT_POINTS").expect(SCYLLA_CONTACT_POINTS_REQUIRED);
    let nodes = contact_points.split(',').collect::<Vec<_>>();
    let admin_session = match SessionBuilder::new().known_nodes(&nodes).build().await {
        Ok(session) => session,
        Err(error) => panic!("Scylla node-restart contract requires a live database: {error:?}"),
    };
    if create {
        admin_session
            .query_unpaged(
                format!(
                    "CREATE KEYSPACE IF NOT EXISTS {keyspace} \
                     WITH replication = {{'class': 'SimpleStrategy', 'replication_factor': 1}}"
                ),
                &[],
            )
            .await
            .expect("create Scylla node-restart contract keyspace");
    }
    Some(reconnect_to_keyspace(keyspace).await)
}

async fn seed_session(
    repository: &ScyllaAuthRefreshSessionRepository,
    scope: &AuthSessionScope,
    token_hash: &str,
) {
    repository
        .upsert(NewAuthRefreshSessionEntity {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            user_id: scope.user_id,
            device_id: scope.device_id,
            protocol_session_id: scope.protocol_session_id,
            auth_session_id: scope.auth_session_id,
            token_hash: token_hash.to_owned(),
            token_prefix: format!("scylla-outbox-{}", scope.app_id),
            user_agent: None,
            platform_id: None,
            ip: None,
            expires_at: Utc::now() + ChronoDuration::hours(1),
        })
        .await
        .expect("seed authoritative Scylla session");
}

#[tokio::test]
async fn scylla_outbox_commits_exact_revoke_two_intents_and_recovers_leases() {
    let Some((session, keyspace)) = scylla_session().await else {
        return;
    };
    let scope = AuthSessionScope {
        tenant_id: Uuid::new_v4(),
        app_id: unique_i64(1),
        user_id: unique_i64(2),
        device_id: unique_i64(3),
        protocol_session_id: unique_i64(4),
        auth_session_id: Uuid::new_v4(),
    };
    let sibling_device = AuthSessionScope {
        device_id: unique_i64(5),
        protocol_session_id: unique_i64(6),
        auth_session_id: Uuid::new_v4(),
        ..scope.clone()
    };
    let sibling_app = AuthSessionScope {
        app_id: unique_i64(7),
        protocol_session_id: unique_i64(5),
        auth_session_id: Uuid::new_v4(),
        ..scope.clone()
    };
    let refresh = ScyllaAuthRefreshSessionRepository::new(Arc::clone(&session));
    let outbox = ScyllaAuthSessionOutboxRepository::new(Arc::clone(&session));
    seed_session(&refresh, &scope, "scylla-outbox-primary-token").await;
    seed_session(
        &refresh,
        &sibling_device,
        "scylla-outbox-sibling-device-token",
    )
    .await;
    seed_session(&refresh, &sibling_app, "scylla-outbox-sibling-app-token").await;

    assert!(outbox
        .revoke_current_session_with_outbox(&scope, "user_logout")
        .await
        .expect("atomic scoped revoke"));
    assert!(!refresh
        .validate_active(&scope)
        .await
        .expect("revoked scope inactive"));
    assert!(refresh
        .validate_active(&sibling_device)
        .await
        .expect("same-app sibling device remains active"));
    assert!(refresh
        .validate_active(&sibling_app)
        .await
        .expect("same-user sibling app remains active"));
    assert!(!outbox
        .revoke_current_session_with_outbox(&scope, "user_logout")
        .await
        .expect("idempotent repeat"));

    let intents = outbox
        .list_by_authorization_session(scope.app_id, scope.auth_session_id)
        .await
        .expect("read two exact intents");
    assert_eq!(intents.len(), 2);
    assert_eq!(
        intents
            .iter()
            .map(|event| event.event_kind)
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from([
            AuthSessionOutboxEventKind::DeviceLogout,
            AuthSessionOutboxEventKind::AuthorizationSessionRevoked,
        ])
    );
    assert!(outbox
        .list_by_authorization_session(sibling_device.app_id, sibling_device.auth_session_id)
        .await
        .expect("read sibling-device intents")
        .is_empty());
    assert!(outbox
        .list_by_authorization_session(sibling_app.app_id, sibling_app.auth_session_id)
        .await
        .expect("read sibling-app intents")
        .is_empty());

    let claimed = outbox
        .claim_due("dispatcher-a", Utc::now(), Duration::from_secs(0), 10)
        .await
        .expect("claim both due events");
    assert_eq!(claimed.len(), 2);
    assert!(claimed.iter().all(|event| {
        event.status == AuthSessionOutboxStatus::Leased
            && event.lease_owner.as_deref() == Some("dispatcher-a")
    }));
    let first = claimed.first().expect("first claimed event");
    let stale_token = first.lease_token.expect("initial lease token");

    let recovered = outbox
        .claim_due("dispatcher-b", Utc::now(), Duration::from_secs(30), 10)
        .await
        .expect("reclaim expired leases");
    assert_eq!(recovered.len(), 2);
    let replacement = recovered
        .iter()
        .find(|event| event.event_id == first.event_id)
        .expect("reclaim the same event");
    assert_ne!(replacement.lease_token, Some(stale_token));
    assert!(outbox
        .mark_delivery_failed(
            scope.app_id,
            first.event_id,
            "dispatcher-a",
            &stale_token.to_string(),
            "stale lease must fail",
            Utc::now(),
        )
        .await
        .is_err());

    let missing_scope = AuthSessionScope {
        protocol_session_id: unique_i64(6),
        auth_session_id: Uuid::new_v4(),
        ..scope
    };
    assert!(!outbox
        .revoke_current_session_with_outbox(&missing_scope, "user_logout")
        .await
        .expect("missing scope must not create intents"));
    assert!(outbox
        .list_by_authorization_session(missing_scope.app_id, missing_scope.auth_session_id)
        .await
        .expect("read missing scope intents")
        .is_empty());

    session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {keyspace}"), &[])
        .await
        .expect("drop Scylla outbox keyspace");
}

#[tokio::test]
async fn scylla_outbox_claims_each_event_once_and_keeps_apps_isolated() {
    let Some((session, keyspace)) = scylla_session().await else {
        return;
    };
    let first_scope = AuthSessionScope {
        tenant_id: Uuid::new_v4(),
        app_id: unique_i64(11),
        user_id: unique_i64(12),
        device_id: unique_i64(13),
        protocol_session_id: unique_i64(14),
        auth_session_id: Uuid::new_v4(),
    };
    let second_scope = AuthSessionScope {
        app_id: unique_i64(15),
        ..first_scope.clone()
    };
    let refresh = ScyllaAuthRefreshSessionRepository::new(Arc::clone(&session));
    let outbox = Arc::new(ScyllaAuthSessionOutboxRepository::new(Arc::clone(&session)));
    seed_session(&refresh, &first_scope, "scylla-outbox-concurrent-first").await;
    seed_session(&refresh, &second_scope, "scylla-outbox-concurrent-second").await;
    outbox
        .revoke_current_session_with_outbox(&first_scope, "user_logout")
        .await
        .expect("persist first app intents");
    outbox
        .revoke_current_session_with_outbox(&second_scope, "user_logout")
        .await
        .expect("persist second app intents");

    let barrier = Arc::new(tokio::sync::Barrier::new(3));
    let first_outbox = Arc::clone(&outbox);
    let first_barrier = Arc::clone(&barrier);
    let first = tokio::spawn(async move {
        first_barrier.wait().await;
        first_outbox
            .claim_due("dispatcher-one", Utc::now(), Duration::from_secs(30), 2)
            .await
    });
    let second_outbox = Arc::clone(&outbox);
    let second_barrier = Arc::clone(&barrier);
    let second = tokio::spawn(async move {
        second_barrier.wait().await;
        second_outbox
            .claim_due("dispatcher-two", Utc::now(), Duration::from_secs(30), 2)
            .await
    });
    barrier.wait().await;
    let first_claim = first
        .await
        .expect("first dispatcher task")
        .expect("first claim");
    let second_claim = second
        .await
        .expect("second dispatcher task")
        .expect("second claim");
    let mut claimed = first_claim
        .iter()
        .chain(second_claim.iter())
        .map(|event| event.event_id)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        first_claim.len() + second_claim.len(),
        claimed.len(),
        "an event must not be leased by both dispatchers"
    );
    let remaining = outbox
        .claim_due("dispatcher-three", Utc::now(), Duration::from_secs(30), 10)
        .await
        .expect("claim candidates left after concurrent contention");
    assert!(remaining.iter().all(|event| claimed.insert(event.event_id)));
    assert_eq!(
        claimed.len(),
        4,
        "each due event must be leased exactly once"
    );

    let first_event = first_claim
        .iter()
        .chain(second_claim.iter())
        .chain(remaining.iter())
        .find(|event| event.app_id == first_scope.app_id)
        .expect("claim first app event");
    let first_token = first_event
        .lease_token
        .expect("claim lease token")
        .to_string();
    outbox
        .mark_delivery_failed(
            first_scope.app_id,
            first_event.event_id,
            first_event.lease_owner.as_deref().expect("claim owner"),
            &first_token,
            "broker unavailable",
            Utc::now() - ChronoDuration::seconds(1),
        )
        .await
        .expect("schedule retry");
    let retried = outbox
        .claim_due("dispatcher-retry", Utc::now(), Duration::from_secs(30), 10)
        .await
        .expect("claim retry");
    let retry = retried
        .iter()
        .find(|event| event.event_id == first_event.event_id)
        .expect("retried event");
    assert_eq!(retry.retry_count, 1);
    outbox
        .mark_delivered(
            first_scope.app_id,
            retry.event_id,
            retry.lease_owner.as_deref().expect("retry owner"),
            &retry.lease_token.expect("retry token").to_string(),
        )
        .await
        .expect("complete delivery");
    assert!(
        outbox
            .claim_due(
                "dispatcher-after-delivery",
                Utc::now(),
                Duration::from_secs(30),
                10
            )
            .await
            .expect("claim remaining due events")
            .iter()
            .all(|event| event.event_id != retry.event_id),
        "delivered event must leave the due locator"
    );
    assert_eq!(
        outbox
            .list_by_authorization_session(first_scope.app_id, first_scope.auth_session_id)
            .await
            .expect("list first app intents")
            .len(),
        2
    );
    assert_eq!(
        outbox
            .list_by_authorization_session(second_scope.app_id, second_scope.auth_session_id)
            .await
            .expect("list second app intents")
            .len(),
        2
    );

    session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {keyspace}"), &[])
        .await
        .expect("drop Scylla outbox keyspace");
}

#[tokio::test]
async fn scylla_outbox_recovers_retryable_events_after_client_restart() {
    let Some((session, keyspace)) = scylla_session().await else {
        return;
    };
    let scope = AuthSessionScope {
        tenant_id: Uuid::new_v4(),
        app_id: unique_i64(21),
        user_id: unique_i64(22),
        device_id: unique_i64(23),
        protocol_session_id: unique_i64(24),
        auth_session_id: Uuid::new_v4(),
    };
    let refresh = ScyllaAuthRefreshSessionRepository::new(Arc::clone(&session));
    let outbox = ScyllaAuthSessionOutboxRepository::new(Arc::clone(&session));
    seed_session(&refresh, &scope, "scylla-outbox-restart-token").await;
    outbox
        .revoke_current_session_with_outbox(&scope, "user_logout")
        .await
        .expect("persist logout intents before restart");

    let initial = outbox
        .claim_due(
            "dispatcher-before-restart",
            Utc::now(),
            Duration::from_secs(0),
            10,
        )
        .await
        .expect("claim events before restart");
    assert_eq!(initial.len(), 2);
    for event in &initial {
        outbox
            .mark_delivery_failed(
                scope.app_id,
                event.event_id,
                event.lease_owner.as_deref().expect("initial lease owner"),
                &event.lease_token.expect("initial lease token").to_string(),
                "transport interrupted during restart",
                Utc::now() - ChronoDuration::seconds(1),
            )
            .await
            .expect("persist retry before restart");
    }

    drop(outbox);
    drop(refresh);
    drop(session);

    let restarted_session = reconnect_to_keyspace(&keyspace).await;
    let restarted_refresh = ScyllaAuthRefreshSessionRepository::new(Arc::clone(&restarted_session));
    let restarted_outbox = ScyllaAuthSessionOutboxRepository::new(Arc::clone(&restarted_session));
    assert!(!restarted_refresh
        .validate_active(&scope)
        .await
        .expect("revocation survives client restart"));
    let recovered = restarted_outbox
        .claim_due(
            "dispatcher-after-restart",
            Utc::now(),
            Duration::from_secs(30),
            10,
        )
        .await
        .expect("reclaim persisted retries after restart");
    assert_eq!(recovered.len(), 2);
    assert!(recovered.iter().all(|event| {
        event.status == AuthSessionOutboxStatus::Leased
            && event.lease_owner.as_deref() == Some("dispatcher-after-restart")
            && event.retry_count == 1
    }));

    restarted_session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {keyspace}"), &[])
        .await
        .expect("drop Scylla outbox keyspace");
}

#[tokio::test]
async fn scylla_outbox_survives_node_restart_between_write_and_read_phases() {
    let Some(context) = node_restart_context() else {
        eprintln!(
            "skip Scylla node-restart contract: set {NODE_RESTART_PHASE_ENV} and {NODE_RESTART_RUN_ID_ENV}"
        );
        return;
    };
    let create_keyspace = match context.phase.as_str() {
        "write" => true,
        "read" => false,
        _ => panic!("{NODE_RESTART_PHASE_ENV} must be write or read"),
    };
    let session = scylla_session_for_keyspace(&context.keyspace, create_keyspace)
        .await
        .expect("connect to the node-restart contract keyspace");
    let refresh = ScyllaAuthRefreshSessionRepository::new(Arc::clone(&session));
    let outbox = ScyllaAuthSessionOutboxRepository::new(Arc::clone(&session));

    if context.phase == "write" {
        seed_session(&refresh, &context.scope, "scylla-outbox-node-restart-token").await;
        assert!(outbox
            .revoke_current_session_with_outbox(&context.scope, "user_logout")
            .await
            .expect("persist atomic revoke before node restart"));
        let initial = outbox
            .claim_due(
                "dispatcher-before-node-restart",
                Utc::now(),
                Duration::from_secs(0),
                10,
            )
            .await
            .expect("claim intents before node restart");
        assert_eq!(initial.len(), 2);
        for event in &initial {
            outbox
                .mark_delivery_failed(
                    context.scope.app_id,
                    event.event_id,
                    event.lease_owner.as_deref().expect("lease owner"),
                    &event.lease_token.expect("lease token").to_string(),
                    "transport interrupted before node restart",
                    Utc::now() - ChronoDuration::seconds(1),
                )
                .await
                .expect("persist retry before node restart");
        }
        assert_eq!(
            outbox
                .list_by_authorization_session(context.scope.app_id, context.scope.auth_session_id)
                .await
                .expect("read persisted intents before node restart")
                .len(),
            2
        );
        return;
    }

    assert!(!refresh
        .validate_active(&context.scope)
        .await
        .expect("revocation survives node restart"));
    assert_eq!(
        outbox
            .list_by_authorization_session(context.scope.app_id, context.scope.auth_session_id)
            .await
            .expect("read intents after node restart")
            .len(),
        2
    );
    let recovered = outbox
        .claim_due(
            "dispatcher-after-node-restart",
            Utc::now(),
            Duration::from_secs(30),
            10,
        )
        .await
        .expect("reclaim persisted retries after node restart");
    assert_eq!(recovered.len(), 2);
    assert!(recovered.iter().all(|event| {
        event.status == AuthSessionOutboxStatus::Leased
            && event.lease_owner.as_deref() == Some("dispatcher-after-node-restart")
            && event.retry_count == 1
    }));
    session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {}", context.keyspace), &[])
        .await
        .expect("drop Scylla node-restart contract keyspace");
}
