//! Backend-generic auth-session and authorization-policy contracts (ADR-0022 O-6, converged 2026-10-27).
//!
//! `tests/storage_parity_contract_test.rs` runs every contract with identical assertions on PostgreSQL (fresh
//! migrated database per test) and ScyllaDB (fresh keyspace per test). The assertions are the union of the
//! former per-backend suites: `auth_refresh_session_scylla_test` (CRUD) and the trait-level parts of
//! `authorization_policy_repository_{postgres,scylla}_contract_test`. Backend-only behaviour (PG transaction
//! rollback and audit SQL, Scylla repair queue, Scylla expiry lease replacement, slow-query labels, index DDL)
//! stays in those suites.
//!
//! Hooks: a test can only make a session "old" by writing `last_seen_at` directly (`Backdate`); the Scylla
//! expiry index is recomputed by an explicit reschedule, PostgreSQL recomputes it in a trigger
//! (`Reschedule` is a no-op there).

#![allow(dead_code)]

use mp_server::repository::{
    AuthRefreshSessionFilter, AuthRefreshSessionRepository, AuthSessionOutboxEventKind,
    AuthSessionOutboxRepository, AuthSessionScope, AuthorizationPolicyRepository,
    AuthorizationPolicyScope, NewAuthRefreshSessionEntity, Pagination,
};
// Policy event outbox / expiry repositories are IM-only (feature `im`, backend-copy-plan §2.4).
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use futures_util::future::BoxFuture;
#[cfg(feature = "im")]
use mp_server::repository::{
    AuthorizationPolicyEventOutboxRepository, AuthorizationPolicyEventOutboxStatus,
    AuthorizationPolicyExpiryRepository,
};
#[cfg(feature = "im")]
use std::time::Duration;
use uuid::Uuid;

/// Backend hook: overwrite `last_seen_at` of one exact session (scope + its token hash).
pub type Backdate<'a> =
    &'a (dyn Fn(AuthSessionScope, String, DateTime<Utc>) -> BoxFuture<'static, ()> + Sync);
/// Backend hook: recompute the natural-expiry deadline of one policy scope after a backdate.
pub type Reschedule<'a> =
    &'a (dyn Fn(AuthorizationPolicyScope, DateTime<Utc>) -> BoxFuture<'static, ()> + Sync);

/// Positive id unique across runs on one store.
pub fn unique_i64() -> i64 {
    1_000_000 + (Uuid::new_v4().as_u128() % 4_000_000_000_000_000) as i64
}

fn policy_scope() -> AuthorizationPolicyScope {
    AuthorizationPolicyScope {
        tenant_id: Uuid::new_v4(),
        app_id: unique_i64(),
        user_id: unique_i64(),
    }
}

fn session_scope(policy: &AuthorizationPolicyScope) -> AuthSessionScope {
    AuthSessionScope {
        tenant_id: policy.tenant_id,
        app_id: policy.app_id,
        user_id: policy.user_id,
        device_id: unique_i64(),
        protocol_session_id: unique_i64(),
        auth_session_id: Uuid::new_v4(),
    }
}

/// Seed one long-lived refresh session for `scope`; returns its token hash.
async fn seed_session(
    sessions: &dyn AuthRefreshSessionRepository,
    scope: &AuthSessionScope,
    label: &str,
) -> String {
    let token_hash = format!("{label}-{}", scope.auth_session_id);
    sessions
        .upsert(NewAuthRefreshSessionEntity {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            user_id: scope.user_id,
            device_id: scope.device_id,
            protocol_session_id: scope.protocol_session_id,
            auth_session_id: scope.auth_session_id,
            token_hash: token_hash.clone(),
            token_prefix: label.to_string(),
            user_agent: None,
            platform_id: None,
            ip: None,
            expires_at: Utc::now() + ChronoDuration::days(30),
        })
        .await
        .expect("seed authorization session");
    token_hash
}

/// Sorted outbox event kinds of one authorization session.
async fn outbox_kinds(
    outbox: &dyn AuthSessionOutboxRepository,
    scope: &AuthSessionScope,
) -> Vec<AuthSessionOutboxEventKind> {
    let mut kinds = outbox
        .list_by_authorization_session(scope.app_id, scope.auth_session_id)
        .await
        .expect("session outbox")
        .into_iter()
        .map(|event| event.event_kind)
        .collect::<Vec<_>>();
    kinds.sort();
    kinds
}

fn revoked_kinds() -> Vec<AuthSessionOutboxEventKind> {
    vec![
        AuthSessionOutboxEventKind::DeviceLogout,
        AuthSessionOutboxEventKind::AuthorizationSessionRevoked,
    ]
}

/// AuthRefreshSessionRepository: upsert keeps created_at, touch, prefix lookup, filtered list, user revoke.
pub async fn auth_refresh_session_crud_contract(repo: &dyn AuthRefreshSessionRepository) {
    let (tenant_a, tenant_b) = (Uuid::new_v4(), Uuid::new_v4());
    let (user_a, user_b) = (unique_i64(), unique_i64());
    let (app_a, app_b) = (unique_i64(), unique_i64());
    let (device_a, device_b) = (unique_i64(), unique_i64());
    let suffix = unique_i64();
    let token_a = format!("parity_refresh_hash_{suffix}_alpha");
    let token_b = format!("parity_refresh_hash_{suffix}_beta");
    let prefix_a = format!("parity_prefix_{suffix}_a");
    let auth_session_a = Uuid::new_v4();
    let protocol_session_a = unique_i64();
    let entity =
        |user_agent: &str, platform: &str, ip: &str, hours: i64| NewAuthRefreshSessionEntity {
            tenant_id: tenant_a,
            app_id: app_a,
            user_id: user_a,
            device_id: device_a,
            protocol_session_id: protocol_session_a,
            auth_session_id: auth_session_a,
            token_hash: token_a.clone(),
            token_prefix: prefix_a.clone(),
            user_agent: Some(user_agent.to_string()),
            platform_id: Some(platform.to_string()),
            ip: Some(ip.to_string()),
            expires_at: Utc::now() + ChronoDuration::hours(hours),
        };

    let inserted = repo
        .upsert(entity("parity-agent", "android", "127.0.0.1", 1))
        .await
        .expect("insert refresh session");
    let same = repo
        .upsert(entity("parity-agent-v2", "desktop", "127.0.0.2", 2))
        .await
        .expect("upsert refresh session");
    assert_eq!(
        same.created_at.timestamp_millis(),
        inserted.created_at.timestamp_millis()
    );
    assert_eq!(same.user_agent.as_deref(), Some("parity-agent-v2"));

    repo.upsert(NewAuthRefreshSessionEntity {
        tenant_id: tenant_b,
        app_id: app_b,
        user_id: user_b,
        device_id: device_b,
        protocol_session_id: unique_i64(),
        auth_session_id: Uuid::new_v4(),
        token_hash: token_b.clone(),
        token_prefix: format!("parity_prefix_{suffix}_b"),
        user_agent: None,
        platform_id: None,
        ip: None,
        expires_at: Utc::now() + ChronoDuration::hours(1),
    })
    .await
    .expect("insert second refresh session");

    assert!(repo.touch(&token_a).await.expect("touch session"));
    let resolved = repo
        .get_by_token_prefix(&prefix_a)
        .await
        .expect("lookup session by prefix")
        .expect("session exists");
    assert_eq!(resolved.token_hash, token_a);

    let filter = |revoked: bool, active: Option<bool>| AuthRefreshSessionFilter {
        tenant_id: Some(tenant_a),
        app_id: Some(app_a),
        user_id: Some(user_a),
        device_id: Some(device_a),
        revoked: Some(revoked),
        active,
    };
    let active = repo
        .list(filter(false, Some(true)), Pagination::new(1, 20))
        .await
        .expect("list active refresh sessions");
    assert_eq!(active.total, 1);
    assert_eq!(active.items[0].token_hash, token_a);

    assert_eq!(
        repo.revoke_for_user(user_a)
            .await
            .expect("revoke user sessions"),
        1
    );
    assert!(!repo.touch(&token_a).await.expect("touch revoked session"));
    let revoked = repo
        .list(filter(true, None), Pagination::new(1, 20))
        .await
        .expect("list revoked refresh sessions");
    assert_eq!(revoked.total, 1);
    assert_eq!(revoked.items[0].token_hash, token_a);
    assert!(repo
        .touch(&token_b)
        .await
        .expect("other user's session stays active"));
}

/// Result of [`policy_aggregate_revokes_only_expired_scopes_contract`] for backend-specific follow-up checks
/// (PostgreSQL also verifies its audit row).
pub struct PolicyAggregateOutcome {
    pub scope: AuthorizationPolicyScope,
    pub actor_session_id: Uuid,
    pub version: i64,
}

/// AuthorizationPolicyRepository: CAS create, then the aggregate update revokes exactly the expired session of
/// the scope (with both outbox intents); fresh and sibling-scope sessions stay active; stale CAS is rejected.
pub async fn policy_aggregate_revokes_only_expired_scopes_contract(
    policies: &dyn AuthorizationPolicyRepository,
    sessions: &dyn AuthRefreshSessionRepository,
    outbox: &dyn AuthSessionOutboxRepository,
    backdate: Backdate<'_>,
) -> PolicyAggregateOutcome {
    let primary = policy_scope();
    let sibling_policy = AuthorizationPolicyScope {
        app_id: primary.app_id + 1,
        ..primary.clone()
    };
    let actor_session_id = Uuid::new_v4();
    let initial = policies
        .compare_and_set(&primary, None, 90, actor_session_id)
        .await
        .expect("create policy")
        .expect("initial policy must match absence");
    assert_eq!(initial.version, 1);
    assert_eq!(initial.authorization_ttl_days, 90);

    let expired = session_scope(&primary);
    let fresh = session_scope(&primary);
    let sibling = session_scope(&sibling_policy);
    let expired_hash = seed_session(sessions, &expired, "parity-policy-expired").await;
    let fresh_hash = seed_session(sessions, &fresh, "parity-policy-fresh").await;
    let sibling_hash = seed_session(sessions, &sibling, "parity-policy-sibling").await;
    let now = Utc::now();
    backdate(expired.clone(), expired_hash, now - ChronoDuration::days(2)).await;
    backdate(fresh.clone(), fresh_hash, now - ChronoDuration::hours(12)).await;
    backdate(sibling.clone(), sibling_hash, now - ChronoDuration::days(3)).await;

    let outcome = policies
        .set_policy_and_revoke_expired_sessions(
            &primary,
            Some(initial.version),
            1,
            actor_session_id,
            now,
        )
        .await
        .expect("policy aggregate must commit")
        .expect("matching version must update");
    assert_eq!(outcome.policy.version, 2);
    assert_eq!(outcome.policy.authorization_ttl_days, 1);
    assert_eq!(outcome.revoked_sessions, vec![expired.clone()]);
    assert!(sessions
        .find_active_by_scope(&expired)
        .await
        .unwrap()
        .is_none());
    assert!(!sessions.validate_active(&expired).await.unwrap());
    assert!(sessions
        .find_active_by_scope(&fresh)
        .await
        .unwrap()
        .is_some());
    assert!(sessions.validate_active(&fresh).await.unwrap());
    assert!(sessions
        .find_active_by_scope(&sibling)
        .await
        .unwrap()
        .is_some());
    assert!(sessions.validate_active(&sibling).await.unwrap());
    assert_eq!(outbox_kinds(outbox, &expired).await, revoked_kinds());
    assert!(outbox_kinds(outbox, &fresh).await.is_empty());

    assert!(
        policies
            .compare_and_set(&primary, Some(initial.version), 14, actor_session_id)
            .await
            .expect("stale CAS")
            .is_none(),
        "a stale version must not overwrite the current policy"
    );
    let stored = policies
        .get(&primary)
        .await
        .expect("load policy")
        .expect("policy exists");
    assert_eq!(stored.version, 2);
    assert_eq!(stored.authorization_ttl_days, 1);
    PolicyAggregateOutcome {
        scope: primary,
        actor_session_id,
        version: outcome.policy.version,
    }
}

#[cfg(feature = "im")]
/// AuthorizationPolicyEventOutboxRepository: one pending intent per committed policy version; lease retry with a
/// rotated token, stale-token acknowledgement rejected, and a later-due sibling scope left untouched.
/// Needs a store whose global due queue holds no other test's intents (fresh database / keyspace).
pub async fn policy_event_outbox_retry_is_fenced_and_scope_isolated_contract(
    policies: &dyn AuthorizationPolicyRepository,
    events: &dyn AuthorizationPolicyEventOutboxRepository,
) {
    let primary = policy_scope();
    let sibling = AuthorizationPolicyScope {
        app_id: primary.app_id + 1,
        ..primary.clone()
    };
    let now = Utc::now();
    let primary_policy = policies
        .set_policy_and_revoke_expired_sessions(&primary, None, 30, Uuid::new_v4(), now)
        .await
        .expect("primary policy aggregate must commit")
        .expect("new primary policy")
        .policy;
    let sibling_policy = policies
        .set_policy_and_revoke_expired_sessions(
            &sibling,
            None,
            30,
            Uuid::new_v4(),
            now + ChronoDuration::hours(1),
        )
        .await
        .expect("sibling policy aggregate must commit")
        .expect("new sibling policy")
        .policy;

    let pending = events
        .list_by_policy(&primary, primary_policy.version)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].scope, primary);
    assert_eq!(pending[0].policy_version, primary_policy.version);
    assert_eq!(
        pending[0].status,
        AuthorizationPolicyEventOutboxStatus::Pending
    );
    assert_eq!(pending[0].retry_count, 0);

    let first = events
        .claim_due("node-one", now, Duration::from_secs(1), 1)
        .await
        .expect("first policy event lease")
        .pop()
        .expect("one policy event is due");
    assert_eq!(first.policy_version, primary_policy.version);
    assert_eq!(first.scope, primary);
    assert_eq!(first.status, AuthorizationPolicyEventOutboxStatus::Leased);
    let first_token = first.lease_token.expect("leased event token");
    events
        .mark_delivery_failed(
            first.event_id,
            "node-one",
            &first_token.to_string(),
            "broker unavailable",
            now + ChronoDuration::seconds(2),
        )
        .await
        .expect("failed delivery schedules retry");
    let failed = events
        .list_by_policy(&primary, primary_policy.version)
        .await
        .unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].retry_count, 1);

    let retry = events
        .claim_due(
            "node-two",
            now + ChronoDuration::seconds(3),
            Duration::from_secs(30),
            1,
        )
        .await
        .expect("retry lease")
        .pop()
        .expect("failed event becomes due again");
    let retry_token = retry.lease_token.expect("retry event token");
    assert_eq!(retry.event_id, first.event_id);
    assert_ne!(first_token, retry_token);
    assert_eq!(retry.retry_count, 1);
    assert!(
        events
            .mark_delivered(first.event_id, "node-one", &first_token.to_string())
            .await
            .is_err(),
        "a stale lease cannot acknowledge delivery"
    );
    events
        .mark_delivered(retry.event_id, "node-two", &retry_token.to_string())
        .await
        .expect("only the current lease token acknowledges delivery");

    let delivered = events
        .list_by_policy(&primary, primary_policy.version)
        .await
        .unwrap();
    assert_eq!(delivered.len(), 1);
    assert_eq!(
        delivered[0].status,
        AuthorizationPolicyEventOutboxStatus::Delivered
    );
    assert_eq!(delivered[0].retry_count, 1);
    assert!(delivered[0].delivered_at.is_some());
    let sibling_events = events
        .list_by_policy(&sibling, sibling_policy.version)
        .await
        .unwrap();
    assert_eq!(sibling_events.len(), 1);
    assert_eq!(
        sibling_events[0].status,
        AuthorizationPolicyEventOutboxStatus::Pending
    );
}

#[cfg(feature = "im")]
/// AuthorizationPolicyExpiryRepository: an expired scope is claimed once, a stale lease is reclaimable but cannot
/// process, and processing revokes exactly the expired session (with both outbox intents).
/// Needs a store whose global expiry queue holds no other test's scopes (fresh database / keyspace).
pub async fn policy_expiry_claims_once_and_recovers_stale_lease_contract(
    policies: &dyn AuthorizationPolicyRepository,
    expiry: &dyn AuthorizationPolicyExpiryRepository,
    sessions: &dyn AuthRefreshSessionRepository,
    outbox: &dyn AuthSessionOutboxRepository,
    backdate: Backdate<'_>,
    reschedule: Reschedule<'_>,
) {
    let primary = policy_scope();
    let sibling_policy = AuthorizationPolicyScope {
        app_id: primary.app_id + 1,
        ..primary.clone()
    };
    let expired = session_scope(&primary);
    let fresh = session_scope(&primary);
    let sibling = session_scope(&sibling_policy);
    let expired_hash = seed_session(sessions, &expired, "parity-expiry-expired").await;
    let fresh_hash = seed_session(sessions, &fresh, "parity-expiry-fresh").await;
    let sibling_hash = seed_session(sessions, &sibling, "parity-expiry-sibling").await;
    let now = Utc::now();
    policies
        .set_policy_and_revoke_expired_sessions(&primary, None, 1, Uuid::new_v4(), now)
        .await
        .expect("persist fresh policy")
        .expect("first policy version");
    backdate(expired.clone(), expired_hash, now - ChronoDuration::days(2)).await;
    backdate(fresh.clone(), fresh_hash, now - ChronoDuration::hours(12)).await;
    backdate(sibling.clone(), sibling_hash, now - ChronoDuration::days(3)).await;
    reschedule(primary.clone(), now).await;

    let first = expiry
        .claim_due("node-one", now, Duration::from_secs(1), 1)
        .await
        .expect("first expiry claim")
        .pop()
        .expect("expired policy scope must be claimed");
    assert_eq!(first.scope, primary);
    assert!(expiry
        .claim_due("node-two", now, Duration::from_secs(30), 1)
        .await
        .expect("active expiry lease cannot be stolen")
        .is_empty());

    let reclaim_at = now + ChronoDuration::seconds(2);
    let reclaimed = expiry
        .claim_due("node-two", reclaim_at, Duration::from_secs(30), 1)
        .await
        .expect("stale expiry lease is reclaimable")
        .pop()
        .expect("reclaimed expiry scope");
    assert_eq!(reclaimed.scope, primary);
    assert_ne!(first.lease_token, reclaimed.lease_token);
    assert!(
        expiry.process_claim(&first, reclaim_at).await.is_err(),
        "a stale lease must not process the scope"
    );

    let outcome = expiry
        .process_claim(&reclaimed, reclaim_at)
        .await
        .expect("current lease processes scope");
    assert_eq!(outcome.revoked_sessions, vec![expired.clone()]);
    assert!(
        outcome.next_due_at.is_some(),
        "the fresh session keeps a future deadline"
    );
    assert!(!sessions.validate_active(&expired).await.unwrap());
    assert!(sessions
        .find_active_by_scope(&expired)
        .await
        .unwrap()
        .is_none());
    assert!(sessions.validate_active(&fresh).await.unwrap());
    assert!(sessions.validate_active(&sibling).await.unwrap());
    assert_eq!(outbox_kinds(outbox, &expired).await, revoked_kinds());
}
