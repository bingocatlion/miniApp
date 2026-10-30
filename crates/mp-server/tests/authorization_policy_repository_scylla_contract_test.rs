#![cfg(feature = "scylla-backend")]
//! Scylla-only authorization-policy behaviour (repair queue, fail-closed pending repair, expiry lease replacement).
//! The backend-generic expiry and policy-event contracts run in storage_parity_contract_test (ADR-0022 O-6).

use chrono::{Duration as ChronoDuration, Utc};
use mp_server::repository::scylla_impl::{
    ScyllaAuthRefreshSessionRepository, ScyllaAuthorizationPolicyEventOutboxRepository,
    ScyllaAuthorizationPolicyExpiryRepository, ScyllaAuthorizationPolicyRepository,
};
use mp_server::repository::{
    AuthRefreshSessionRepository, AuthSessionOutboxEventKind, AuthSessionOutboxRepository,
    AuthSessionScope, AuthorizationPolicyEventOutboxRepository,
    AuthorizationPolicyEventOutboxStatus, AuthorizationPolicyExpiryRepository,
    AuthorizationPolicyRepository, AuthorizationPolicyScope, NewAuthRefreshSessionEntity,
};
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;
use std::env;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Barrier;
use uuid::Uuid;

static KEYSPACE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn unique_i64(offset: i64) -> i64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    (nanos % 8_000_000_000_000_000_000u128) as i64 + offset + 1_000_000
}

async fn scylla_session() -> Option<(Arc<Session>, String)> {
    let required = env::var("AUTHORIZATION_POLICY_SCYLLA_REQUIRED").is_ok();
    let contact_points =
        env::var("SCYLLA_CONTACT_POINTS").unwrap_or_else(|_| "127.0.0.1:9042".to_string());
    let nodes: Vec<&str> = contact_points.split(',').collect();
    let admin = match SessionBuilder::new().known_nodes(&nodes).build().await {
        Ok(session) => session,
        Err(error) if required => {
            panic!("Scylla authorization-policy contract requires a live database: {error}")
        }
        Err(error) => {
            eprintln!("skipping Scylla authorization-policy contract: {error}");
            return None;
        }
    };
    // Tokio executes contracts concurrently. Wall-clock nanos alone can
    // collide, so include a process-local monotonic suffix in the temporary
    // keyspace name.
    let keyspace = format!(
        "uak_authorization_policy_{}_{}",
        unique_i64(0),
        KEYSPACE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    );
    admin
        .query_unpaged(
            format!(
                "CREATE KEYSPACE {keyspace} WITH replication = {{'class': 'SimpleStrategy', 'replication_factor': 1}}"
            ),
            &[],
        )
        .await
        .expect("create Scylla authorization-policy keyspace");
    let session = SessionBuilder::new()
        .known_nodes(&nodes)
        .use_keyspace(&keyspace, true)
        .build()
        .await
        .expect("open Scylla authorization-policy keyspace");
    Some((Arc::new(session), keyspace))
}

fn policy_scope() -> AuthorizationPolicyScope {
    AuthorizationPolicyScope {
        tenant_id: Uuid::new_v4(),
        app_id: unique_i64(1),
        user_id: unique_i64(2),
    }
}

fn session_scope(policy: &AuthorizationPolicyScope) -> AuthSessionScope {
    AuthSessionScope {
        tenant_id: policy.tenant_id,
        app_id: policy.app_id,
        user_id: policy.user_id,
        device_id: unique_i64(3),
        protocol_session_id: unique_i64(4),
        auth_session_id: Uuid::new_v4(),
    }
}

async fn seed_session(
    sessions: &ScyllaAuthRefreshSessionRepository,
    scope: &AuthSessionScope,
    token_label: &str,
) {
    sessions
        .upsert(NewAuthRefreshSessionEntity {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            user_id: scope.user_id,
            device_id: scope.device_id,
            protocol_session_id: scope.protocol_session_id,
            auth_session_id: scope.auth_session_id,
            token_hash: format!("{token_label}-{}", scope.auth_session_id),
            token_prefix: token_label.to_string(),
            user_agent: None,
            platform_id: None,
            ip: None,
            expires_at: Utc::now() + ChronoDuration::days(30),
        })
        .await
        .expect("seed Scylla authorization session");
}

async fn set_last_seen_at(
    session: &Session,
    scope: &AuthSessionScope,
    last_seen_at: chrono::DateTime<Utc>,
) {
    session
        .query_unpaged(
            "UPDATE auth_session_aggregate SET last_seen_at = ? WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND device_id = ? AND protocol_session_id = ? AND auth_session_id = ? AND row_kind = ? AND due_shard = ? AND event_id = ?",
            (
                last_seen_at,
                scope.tenant_id,
                scope.app_id,
                scope.user_id,
                scope.device_id,
                scope.protocol_session_id,
                scope.auth_session_id,
                "session",
                0i8,
                Uuid::nil(),
            ),
        )
        .await
        .expect("backdate exact Scylla session");
}

#[tokio::test]
async fn should_fail_closed_for_active_scylla_session_while_policy_repair_is_pending() {
    let Some((session, keyspace)) = scylla_session().await else {
        return;
    };
    let policies = ScyllaAuthorizationPolicyRepository::new(session.clone());
    let sessions = ScyllaAuthRefreshSessionRepository::new(session.clone());
    let policy_scope = policy_scope();
    let scope = session_scope(&policy_scope);
    seed_session(&sessions, &scope, "scylla-policy-session").await;
    assert!(sessions
        .validate_active(&scope)
        .await
        .expect("no policy is active"));

    let actor = Uuid::new_v4();
    let policy = policies
        .schedule_policy_repair(&policy_scope, None, 7, actor, Utc::now())
        .await
        .expect("policy schedule must persist")
        .expect("absence must match first policy version");

    assert_eq!(policy.version, 1);
    assert_eq!(policy.authorization_ttl_days, 7);
    let stored = policies
        .get(&policy_scope)
        .await
        .expect("load scheduled Scylla policy")
        .expect("scheduled policy exists");
    assert_eq!(stored.scope, policy.scope);
    assert_eq!(stored.authorization_ttl_days, policy.authorization_ttl_days);
    assert_eq!(stored.version, policy.version);
    assert_eq!(stored.updated_by_session_id, policy.updated_by_session_id);
    assert_eq!(
        stored.updated_at.timestamp_millis(),
        policy.updated_at.timestamp_millis(),
        "Scylla timestamps are persisted at millisecond precision"
    );
    assert!(!sessions
        .validate_active(&scope)
        .await
        .expect("pending policy repair must deny authorization"));
    assert!(
        policies
            .schedule_policy_repair(&policy_scope, Some(0), 14, actor, Utc::now())
            .await
            .unwrap()
            .is_none(),
        "stale version must not overwrite a pending policy"
    );
    assert_eq!(
        policies
            .repair_due_policies(Utc::now(), 8)
            .await
            .expect("durable repair queue must recover pending policy"),
        1
    );
    assert!(sessions
        .validate_active(&scope)
        .await
        .expect("completed repair reopens fresh sessions"));

    session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {keyspace}"), &[])
        .await
        .expect("drop Scylla authorization-policy keyspace");
}

#[tokio::test]
async fn should_repair_expired_scylla_sessions_with_outbox_before_reopening_policy_reads() {
    let Some((session, keyspace)) = scylla_session().await else {
        return;
    };
    let policies = ScyllaAuthorizationPolicyRepository::new(session.clone());
    let sessions = ScyllaAuthRefreshSessionRepository::new(session.clone());
    let policy_scope = policy_scope();
    let expired = session_scope(&policy_scope);
    let fresh = AuthSessionScope {
        device_id: expired.device_id + 1,
        protocol_session_id: expired.protocol_session_id + 1,
        auth_session_id: Uuid::new_v4(),
        ..expired.clone()
    };
    let sibling_policy = AuthorizationPolicyScope {
        app_id: policy_scope.app_id + 1,
        ..policy_scope.clone()
    };
    let sibling = session_scope(&sibling_policy);
    seed_session(&sessions, &expired, "expired-policy-session").await;
    seed_session(&sessions, &fresh, "fresh-policy-session").await;
    seed_session(&sessions, &sibling, "sibling-policy-session").await;
    let now = Utc::now();
    set_last_seen_at(session.as_ref(), &expired, now - ChronoDuration::days(2)).await;
    set_last_seen_at(session.as_ref(), &fresh, now - ChronoDuration::hours(12)).await;
    set_last_seen_at(session.as_ref(), &sibling, now - ChronoDuration::days(3)).await;

    let actor = Uuid::new_v4();
    let policy = policies
        .set_policy_and_revoke_expired_sessions(&policy_scope, None, 1, actor, now)
        .await
        .expect("Scylla aggregate repair must complete")
        .expect("first policy version");
    assert_eq!(policy.policy.version, 1);
    assert_eq!(policy.revoked_sessions, vec![expired.clone()]);
    assert!(!sessions.validate_active(&expired).await.unwrap());
    assert!(sessions.validate_active(&fresh).await.unwrap());
    assert!(sessions.validate_active(&sibling).await.unwrap());

    let outbox =
        mp_server::repository::scylla_impl::ScyllaAuthSessionOutboxRepository::new(session.clone());
    let mut kinds = outbox
        .list_by_authorization_session(expired.app_id, expired.auth_session_id)
        .await
        .expect("expired session outbox")
        .into_iter()
        .map(|event| event.event_kind)
        .collect::<Vec<_>>();
    kinds.sort();
    assert_eq!(
        kinds,
        vec![
            AuthSessionOutboxEventKind::DeviceLogout,
            AuthSessionOutboxEventKind::AuthorizationSessionRevoked,
        ]
    );

    let next = policies
        .schedule_policy_repair(
            &policy_scope,
            Some(policy.policy.version),
            7,
            actor,
            Utc::now(),
        )
        .await
        .unwrap()
        .unwrap();
    assert!(
        policies
            .repair_pending_policy(&policy_scope, policy.policy.version, Utc::now())
            .await
            .unwrap()
            .is_none(),
        "stale workers must not clear a later policy repair"
    );
    assert!(!sessions.validate_active(&fresh).await.unwrap());
    policies
        .repair_pending_policy(&policy_scope, next.version, Utc::now())
        .await
        .unwrap()
        .expect("current worker clears current pending policy");
    assert!(sessions.validate_active(&fresh).await.unwrap());

    session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {keyspace}"), &[])
        .await
        .expect("drop Scylla authorization-policy keyspace");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_complete_due_policy_repair_once_when_cluster_workers_race() {
    let Some((session, keyspace)) = scylla_session().await else {
        return;
    };
    let policies = Arc::new(ScyllaAuthorizationPolicyRepository::new(session.clone()));
    let scope = policy_scope();
    policies
        .schedule_policy_repair(&scope, None, 7, Uuid::new_v4(), Utc::now())
        .await
        .expect("schedule pending policy repair")
        .expect("first policy version");

    let barrier = Arc::new(Barrier::new(3));
    let first_policies = Arc::clone(&policies);
    let first_barrier = Arc::clone(&barrier);
    let first = tokio::spawn(async move {
        first_barrier.wait().await;
        first_policies
            .repair_due_policies_owned("cluster-node-one", Utc::now(), Duration::from_secs(30), 1)
            .await
    });
    let second_policies = Arc::clone(&policies);
    let second_barrier = Arc::clone(&barrier);
    let second = tokio::spawn(async move {
        second_barrier.wait().await;
        second_policies
            .repair_due_policies_owned("cluster-node-two", Utc::now(), Duration::from_secs(30), 1)
            .await
    });
    barrier.wait().await;

    let completed = first
        .await
        .expect("first worker task")
        .expect("first worker result")
        + second
            .await
            .expect("second worker task")
            .expect("second worker result");
    assert_eq!(
        completed, 1,
        "only one cluster worker may complete one due repair"
    );

    session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {keyspace}"), &[])
        .await
        .expect("drop Scylla authorization-policy keyspace");
}

#[tokio::test]
async fn should_reclaim_expired_policy_repair_lease_and_reject_stale_owner_completion() {
    let Some((session, keyspace)) = scylla_session().await else {
        return;
    };
    let policies = ScyllaAuthorizationPolicyRepository::new(session.clone());
    let sessions = ScyllaAuthRefreshSessionRepository::new(session.clone());
    let policy_scope = policy_scope();
    let scope = session_scope(&policy_scope);
    seed_session(&sessions, &scope, "repair-lease-session").await;
    let now = Utc::now();
    policies
        .schedule_policy_repair(&policy_scope, None, 7, Uuid::new_v4(), now)
        .await
        .expect("schedule pending policy repair")
        .expect("first policy version");

    let first_claim = policies
        .claim_due_policy_repairs("cluster-node-one", now, Duration::from_secs(1), 1)
        .await
        .expect("first node claims due repair")
        .pop()
        .expect("first claim exists");
    assert!(
        policies
            .claim_due_policy_repairs("cluster-node-two", now, Duration::from_secs(30), 1)
            .await
            .expect("unexpired lease lookup")
            .is_empty(),
        "another worker must not claim an unexpired repair lease"
    );

    let reclaimed = policies
        .claim_due_policy_repairs(
            "cluster-node-two",
            now + ChronoDuration::seconds(2),
            Duration::from_secs(30),
            1,
        )
        .await
        .expect("expired lease is reclaimable")
        .pop()
        .expect("second node claims expired repair");
    assert_ne!(first_claim.lease_token, reclaimed.lease_token);
    assert!(
        !policies
            .complete_claimed_policy_repair(&first_claim, now + ChronoDuration::seconds(2))
            .await
            .expect("stale completion is rejected"),
        "a stale owner must not clear pending state or delete a reclaimed due item"
    );
    assert!(!sessions
        .validate_active(&scope)
        .await
        .expect("pending policy remains fail closed after stale completion"));
    assert!(
        policies
            .complete_claimed_policy_repair(&reclaimed, now + ChronoDuration::seconds(2))
            .await
            .expect("current owner completes repair"),
        "the current owner must finish the repair"
    );
    assert!(sessions
        .validate_active(&scope)
        .await
        .expect("completed repair reopens fresh session"));

    session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {keyspace}"), &[])
        .await
        .expect("drop Scylla authorization-policy keyspace");
}

#[tokio::test]
async fn should_replace_active_scylla_expiry_lease_when_policy_version_is_superseded() {
    let Some((session, keyspace)) = scylla_session().await else {
        return;
    };
    let policies = ScyllaAuthorizationPolicyRepository::new(session.clone());
    let expiry = ScyllaAuthorizationPolicyExpiryRepository::new(session.clone());
    let sessions = ScyllaAuthRefreshSessionRepository::new(session.clone());
    let policy_scope = policy_scope();
    let scope = session_scope(&policy_scope);
    seed_session(&sessions, &scope, "scylla-expiry-superseded").await;

    let now = Utc::now();
    let first_policy = policies
        .set_policy_and_revoke_expired_sessions(&policy_scope, None, 1, Uuid::new_v4(), now)
        .await
        .expect("persist initial Scylla policy")
        .expect("first policy version");
    set_last_seen_at(session.as_ref(), &scope, now - ChronoDuration::days(2)).await;
    expiry
        .reschedule_scope(&policy_scope, now)
        .await
        .expect("schedule initial expiry scope");
    let old_claim = expiry
        .claim_due("node-one", now, Duration::from_secs(30), 1)
        .await
        .expect("claim initial expiry scope")
        .pop()
        .expect("initial scope is due");
    assert_eq!(old_claim.policy_version, first_policy.policy.version);

    let updated = policies
        .set_policy_and_revoke_expired_sessions(
            &policy_scope,
            Some(first_policy.policy.version),
            3,
            Uuid::new_v4(),
            now,
        )
        .await
        .expect("persist replacement Scylla policy")
        .expect("current policy version");
    let replacement_due_at = old_claim.due_at + ChronoDuration::days(2);
    assert_eq!(updated.policy.version, first_policy.policy.version + 1);
    assert!(updated.revoked_sessions.is_empty());
    assert!(
        expiry
            .process_claim(&old_claim, now + ChronoDuration::seconds(1))
            .await
            .is_err(),
        "the replaced lease must be fenced before it can revoke under a stale policy"
    );
    assert!(expiry
        .claim_due(
            "node-two",
            now + ChronoDuration::seconds(31),
            Duration::from_secs(30),
            1,
        )
        .await
        .expect("replacement expiry must not run early")
        .is_empty());

    let replacement_claim = expiry
        .claim_due("node-two", replacement_due_at, Duration::from_secs(30), 1)
        .await
        .expect("claim replacement expiry scope")
        .pop()
        .expect("replacement scope is due at the recomputed deadline");
    assert_eq!(replacement_claim.policy_version, updated.policy.version);

    session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {keyspace}"), &[])
        .await
        .expect("drop Scylla authorization-policy keyspace");
}

#[tokio::test]
async fn should_enqueue_scylla_policy_event_when_policy_repair_is_scheduled() {
    let Some((session, keyspace)) = scylla_session().await else {
        return;
    };
    let policies = ScyllaAuthorizationPolicyRepository::new(session.clone());
    let events = ScyllaAuthorizationPolicyEventOutboxRepository::new(session.clone());
    let scope = policy_scope();

    let policy = policies
        .schedule_policy_repair(&scope, None, 30, Uuid::new_v4(), Utc::now())
        .await
        .expect("Scylla policy scheduling must commit")
        .expect("first policy version");
    let intents = events
        .list_by_policy(&scope, policy.version)
        .await
        .expect("scheduled policy has one durable event");

    assert_eq!(intents.len(), 1);
    assert_eq!(intents[0].scope, scope);
    assert_eq!(intents[0].policy_version, policy.version);
    assert_eq!(
        intents[0].status,
        AuthorizationPolicyEventOutboxStatus::Pending
    );

    session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {keyspace}"), &[])
        .await
        .expect("drop Scylla authorization-policy keyspace");
}
