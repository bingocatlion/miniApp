//! ScyllaDB authorization-policy aggregate with fail-closed repair staging.
//!
//! A policy covers several authorization-session partitions. Scylla cannot
//! atomically mutate those partitions, so the policy partition is committed
//! first with `repair_pending=true`; every authorization read rejects while a
//! worker has not durably repaired all exact session partitions.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use scylla::value::{CqlValue, Row};
use scylla::SerializeRow;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

use crate::repository::{
    AuthSessionOutboxRepository, AuthSessionScope, AuthorizationPolicyEntity,
    AuthorizationPolicyEventOutboxEntity, AuthorizationPolicyEventOutboxRepository,
    AuthorizationPolicyEventOutboxStatus, AuthorizationPolicyExpiryClaim,
    AuthorizationPolicyExpiryProcessOutcome, AuthorizationPolicyExpiryRepository,
    AuthorizationPolicyRepository, AuthorizationPolicyScope, AuthorizationPolicyUpdateOutcome,
    RepositoryError,
};

use super::auth_refresh_session::{SESSION_EVENT_ID, SESSION_ROW_KIND};
use super::auth_session_outbox::ScyllaAuthSessionOutboxRepository;

const POLICY_ROW_KIND: &str = "policy";
const AUDIT_ROW_KIND: &str = "audit";
const POLICY_EVENT_ROW_KIND: &str = "event";
const POLICY_ROW_ID: Uuid = Uuid::nil();
const REPAIR_SHARD_COUNT: i8 = 16;
const POLICY_EVENT_DUE_SHARD_COUNT: i8 = 16;
const EXPIRY_DUE_SHARD_COUNT: i8 = 16;

#[derive(SerializeRow)]
#[scylla(crate = scylla, flavor = "enforce_order", skip_name_checks)]
struct InitialPolicyValues<'a> {
    policy_tenant_id: Uuid,
    policy_app_id: i64,
    policy_user_id: i64,
    policy_row_kind: &'a str,
    policy_record_id: Uuid,
    policy_ttl_days: i32,
    policy_version: i64,
    policy_updated_at: DateTime<Utc>,
    policy_actor_session_id: Uuid,
    policy_repair_pending: bool,
    policy_repair_version: i64,
    policy_repair_lease_owner: Option<&'a str>,
    policy_repair_lease_token: Option<Uuid>,
    policy_repair_lease_expires_at: Option<DateTime<Utc>>,
    audit_tenant_id: Uuid,
    audit_app_id: i64,
    audit_user_id: i64,
    audit_row_kind: &'a str,
    audit_record_id: Uuid,
    audit_old_ttl_days: Option<i32>,
    audit_new_ttl_days: i32,
    audit_policy_version: i64,
    audit_actor_session_id: Uuid,
    audit_occurred_at: DateTime<Utc>,
    event_tenant_id: Uuid,
    event_app_id: i64,
    event_user_id: i64,
    event_row_kind: &'a str,
    event_record_id: Uuid,
    event_policy_event_id: Uuid,
    event_policy_version: i64,
    event_status: &'a str,
    event_retry_count: i32,
    event_next_attempt_at: DateTime<Utc>,
    event_due_shard: i8,
    event_due_at: DateTime<Utc>,
}

#[derive(SerializeRow)]
#[scylla(crate = scylla, flavor = "enforce_order", skip_name_checks)]
struct ExistingPolicyValues<'a> {
    policy_ttl_days: i32,
    policy_version: i64,
    policy_updated_at: DateTime<Utc>,
    policy_actor_session_id: Uuid,
    policy_repair_pending: bool,
    policy_repair_version: i64,
    policy_repair_lease_owner: Option<&'a str>,
    policy_repair_lease_token: Option<Uuid>,
    policy_repair_lease_expires_at: Option<DateTime<Utc>>,
    policy_tenant_id: Uuid,
    policy_app_id: i64,
    policy_user_id: i64,
    policy_row_kind: &'a str,
    policy_record_id: Uuid,
    expected_version: i64,
    audit_tenant_id: Uuid,
    audit_app_id: i64,
    audit_user_id: i64,
    audit_row_kind: &'a str,
    audit_record_id: Uuid,
    audit_old_ttl_days: Option<i32>,
    audit_new_ttl_days: i32,
    audit_policy_version: i64,
    audit_actor_session_id: Uuid,
    audit_occurred_at: DateTime<Utc>,
    event_tenant_id: Uuid,
    event_app_id: i64,
    event_user_id: i64,
    event_row_kind: &'a str,
    event_record_id: Uuid,
    event_policy_event_id: Uuid,
    event_policy_version: i64,
    event_status: &'a str,
    event_retry_count: i32,
    event_next_attempt_at: DateTime<Utc>,
    event_due_shard: i8,
    event_due_at: DateTime<Utc>,
}

/// Native policy persistence. `schedule_policy_repair` intentionally does not
/// claim the cross-partition revocations are complete.
pub struct ScyllaAuthorizationPolicyRepository {
    session: Arc<Session>,
}

/// Native ScyllaDB durable natural-expiry queue for policy scopes.
///
/// The time-sharded due table is a discovery hint. The scope record is the
/// authority and is claimed with an LWT owner/token fence before any session
/// partition is touched.
pub struct ScyllaAuthorizationPolicyExpiryRepository {
    session: Arc<Session>,
}

impl ScyllaAuthorizationPolicyExpiryRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    fn due_shard(scope: &AuthorizationPolicyScope) -> i8 {
        (scope.user_id.unsigned_abs() as i8) & (EXPIRY_DUE_SHARD_COUNT - 1)
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        ensure_authorization_policy_schema(self.session.as_ref()).await
    }

    async fn lwt_applied(
        &self,
        query: &str,
        values: impl scylla::serialize::row::SerializeRow,
    ) -> Result<bool, RepositoryError> {
        let result = self.session.query_unpaged(query, values).await?;
        let rows = result
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?;
        let row = rows
            .maybe_first_row::<Row>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .ok_or_else(|| RepositoryError::Query("Scylla LWT returned no row".to_string()))?;
        match row.columns.first() {
            Some(Some(CqlValue::Boolean(applied))) => Ok(*applied),
            _ => Err(RepositoryError::Query(
                "Scylla LWT result did not contain [applied]".to_string(),
            )),
        }
    }

    async fn due_rows(
        &self,
        now: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<(DateTime<Utc>, AuthorizationPolicyScope, i64)>, RepositoryError> {
        let mut rows = Vec::new();
        for shard in 0..EXPIRY_DUE_SHARD_COUNT {
            if rows.len() >= limit {
                break;
            }
            let result = self
                .session
                .query_unpaged(
                    "SELECT due_at, tenant_id, app_id, user_id, policy_version \
                     FROM authorization_policy_expiry_due \
                     WHERE due_shard = ? AND due_at <= ? LIMIT ?",
                    (shard, now, (limit - rows.len()) as i32),
                )
                .await?;
            let rows_result = result
                .into_rows_result()
                .map_err(|error| RepositoryError::Query(error.to_string()))?;
            let items = rows_result
                .rows::<(DateTime<Utc>, Uuid, i64, i64, i64)>()
                .map_err(|error| RepositoryError::Query(error.to_string()))?;
            for item in items {
                let (due_at, tenant_id, app_id, user_id, policy_version) =
                    item.map_err(|error| RepositoryError::Query(error.to_string()))?;
                rows.push((
                    due_at,
                    AuthorizationPolicyScope {
                        tenant_id,
                        app_id,
                        user_id,
                    },
                    policy_version,
                ));
            }
        }
        Ok(rows)
    }

    async fn state(
        &self,
        scope: &AuthorizationPolicyScope,
    ) -> Result<
        Option<(
            i64,
            DateTime<Utc>,
            Option<String>,
            Option<Uuid>,
            Option<DateTime<Utc>>,
        )>,
        RepositoryError,
    > {
        self.session
            .query_unpaged(
                "SELECT policy_version, due_at, lease_owner, lease_token, lease_expires_at \
                 FROM authorization_policy_expiry WHERE tenant_id = ? AND app_id = ? AND user_id = ?",
                (scope.tenant_id, scope.app_id, scope.user_id),
            )
            .await?
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .maybe_first_row::<(i64, DateTime<Utc>, Option<String>, Option<Uuid>, Option<DateTime<Utc>>)>()
            .map_err(|error| RepositoryError::Query(error.to_string()))
    }

    async fn session_deadline(
        &self,
        scope: &AuthorizationPolicyScope,
        policy: &AuthorizationPolicyEntity,
        now: DateTime<Utc>,
    ) -> Result<Option<DateTime<Utc>>, RepositoryError> {
        let policies = ScyllaAuthorizationPolicyRepository::new(self.session.clone());
        let mut earliest = None;
        for session_scope in policies.list_session_scopes(scope).await? {
            let Some((last_seen_at, expires_at, revoked_at, active)) =
                policies.load_exact_session(&session_scope).await?
            else {
                continue;
            };
            if !active || revoked_at.is_some() || expires_at <= now {
                continue;
            }
            let deadline =
                last_seen_at + chrono::Duration::days(i64::from(policy.authorization_ttl_days));
            if deadline < expires_at {
                earliest =
                    Some(earliest.map_or(deadline, |current: DateTime<Utc>| current.min(deadline)));
            }
        }
        Ok(earliest)
    }

    async fn write_due_hint(
        &self,
        scope: &AuthorizationPolicyScope,
        policy_version: i64,
        due_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "INSERT INTO authorization_policy_expiry_due \
                 (due_shard, due_at, tenant_id, app_id, user_id, policy_version) \
                 VALUES (?, ?, ?, ?, ?, ?) IF NOT EXISTS",
                (
                    Self::due_shard(scope),
                    due_at,
                    scope.tenant_id,
                    scope.app_id,
                    scope.user_id,
                    policy_version,
                ),
            )
            .await?;
        Ok(())
    }

    /// Recompute only one policy scope after a policy or session lifecycle write.
    pub async fn reschedule_scope(
        &self,
        scope: &AuthorizationPolicyScope,
        now: DateTime<Utc>,
    ) -> Result<Option<DateTime<Utc>>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        self.init_schema().await?;
        let policies = ScyllaAuthorizationPolicyRepository::new(self.session.clone());
        let Some(policy) = policies.get(scope).await? else {
            self.session
                .query_unpaged(
                    "DELETE FROM authorization_policy_expiry WHERE tenant_id = ? AND app_id = ? AND user_id = ?",
                    (scope.tenant_id, scope.app_id, scope.user_id),
                )
                .await?;
            return Ok(None);
        };
        if policy.version <= 0 {
            return Ok(None);
        }
        let Some(due_at) = self.session_deadline(scope, &policy, now).await? else {
            self.session
                .query_unpaged(
                    "DELETE FROM authorization_policy_expiry WHERE tenant_id = ? AND app_id = ? AND user_id = ?",
                    (scope.tenant_id, scope.app_id, scope.user_id),
                )
                .await?;
            return Ok(None);
        };
        let previous = self.state(scope).await?;
        if let Some((version, stored_due_at, _, _, Some(lease_expires_at))) = previous.as_ref() {
            if *lease_expires_at > now {
                if *version == policy.version {
                    return Ok(Some(*stored_due_at));
                }
                // Persist discovery before changing authority so a crash cannot
                // strand the current policy behind the old lease.
                self.write_due_hint(scope, policy.version, due_at).await?;
                if !self
                    .lwt_applied(
                        "UPDATE authorization_policy_expiry SET policy_version = ?, due_at = ? \
                         WHERE tenant_id = ? AND app_id = ? AND user_id = ? \
                         IF policy_version = ? AND due_at = ?",
                        (
                            policy.version,
                            due_at,
                            scope.tenant_id,
                            scope.app_id,
                            scope.user_id,
                            *version,
                            *stored_due_at,
                        ),
                    )
                    .await?
                {
                    return Ok(self
                        .state(scope)
                        .await?
                        .filter(|(version, _, _, _, _)| *version == policy.version)
                        .map(|(_, due_at, _, _, _)| due_at));
                }
                self.session
                    .query_unpaged(
                        "DELETE FROM authorization_policy_expiry_due WHERE due_shard = ? AND due_at = ? AND tenant_id = ? AND app_id = ? AND user_id = ? AND policy_version = ?",
                        (Self::due_shard(scope), *stored_due_at, scope.tenant_id, scope.app_id, scope.user_id, *version),
                    )
                    .await?;
                return Ok(Some(due_at));
            }
        }
        self.session
            .query_unpaged(
                "INSERT INTO authorization_policy_expiry \
                 (tenant_id, app_id, user_id, policy_version, due_at, lease_owner, lease_token, lease_expires_at) \
                 VALUES (?, ?, ?, ?, ?, null, null, null)",
                (scope.tenant_id, scope.app_id, scope.user_id, policy.version, due_at),
            )
            .await?;
        self.write_due_hint(scope, policy.version, due_at).await?;
        if let Some((previous_version, previous_due_at, _, _, _)) = previous {
            if previous_version != policy.version || previous_due_at != due_at {
                self.session
                    .query_unpaged(
                        "DELETE FROM authorization_policy_expiry_due WHERE due_shard = ? AND due_at = ? AND tenant_id = ? AND app_id = ? AND user_id = ? AND policy_version = ?",
                        (Self::due_shard(scope), previous_due_at, scope.tenant_id, scope.app_id, scope.user_id, previous_version),
                    )
                    .await?;
            }
        }
        Ok(Some(due_at))
    }
}

#[async_trait]
impl AuthorizationPolicyExpiryRepository for ScyllaAuthorizationPolicyExpiryRepository {
    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<AuthorizationPolicyExpiryClaim>, RepositoryError> {
        if lease_owner.trim().is_empty() || lease_duration.is_zero() || limit == 0 {
            return Err(RepositoryError::Validation(
                "invalid authorization policy expiry lease request".to_string(),
            ));
        }
        self.init_schema().await?;
        let lease_expires_at = now
            .checked_add_signed(
                chrono::Duration::from_std(lease_duration)
                    .map_err(|error| RepositoryError::Validation(error.to_string()))?,
            )
            .ok_or_else(|| RepositoryError::Validation("expiry lease overflow".to_string()))?;
        let mut claims = Vec::new();
        for (due_at, scope, policy_version) in self.due_rows(now, limit).await? {
            if claims.len() >= limit {
                break;
            }
            let Some((stored_version, stored_due_at, _, current_token, current_expiry)) =
                self.state(&scope).await?
            else {
                continue;
            };
            if stored_version != policy_version
                || stored_due_at != due_at
                || stored_due_at > now
                || current_expiry.is_some_and(|at| at > now)
            {
                continue;
            }
            let lease_token = Uuid::new_v4();
            let applied = match (current_token, current_expiry) {
                (None, _) => self.lwt_applied(
                    "UPDATE authorization_policy_expiry SET lease_owner = ?, lease_token = ?, lease_expires_at = ? \
                     WHERE tenant_id = ? AND app_id = ? AND user_id = ? \
                     IF policy_version = ? AND due_at = ? AND lease_token = null",
                    (lease_owner, lease_token, lease_expires_at, scope.tenant_id, scope.app_id, scope.user_id, policy_version, due_at),
                ).await?,
                (Some(token), Some(expires_at)) if expires_at <= now => self.lwt_applied(
                    "UPDATE authorization_policy_expiry SET lease_owner = ?, lease_token = ?, lease_expires_at = ? \
                     WHERE tenant_id = ? AND app_id = ? AND user_id = ? \
                     IF policy_version = ? AND due_at = ? AND lease_token = ? AND lease_expires_at = ?",
                    (lease_owner, lease_token, lease_expires_at, scope.tenant_id, scope.app_id, scope.user_id, policy_version, due_at, token, expires_at),
                ).await?,
                _ => false,
            };
            if applied {
                claims.push(AuthorizationPolicyExpiryClaim {
                    scope,
                    policy_version,
                    due_at,
                    lease_owner: lease_owner.to_owned(),
                    lease_token,
                    lease_expires_at,
                });
            }
        }
        Ok(claims)
    }

    async fn process_claim(
        &self,
        claim: &AuthorizationPolicyExpiryClaim,
        now: DateTime<Utc>,
    ) -> Result<AuthorizationPolicyExpiryProcessOutcome, RepositoryError> {
        claim.validate()?;
        self.init_schema().await?;
        let Some((version, due_at, owner, token, expires_at)) = self.state(&claim.scope).await?
        else {
            return Err(RepositoryError::NotFound(
                "authorization policy expiry claim is missing".to_string(),
            ));
        };
        if version != claim.policy_version
            || due_at != claim.due_at
            || owner.as_deref() != Some(claim.lease_owner.as_str())
            || token != Some(claim.lease_token)
            || expires_at.is_none_or(|at| at <= now)
        {
            return Err(RepositoryError::NotFound(
                "authorization policy expiry claim is stale".to_string(),
            ));
        }
        let policies = ScyllaAuthorizationPolicyRepository::new(self.session.clone());
        let Some(policy) = policies.get(&claim.scope).await? else {
            self.session.query_unpaged(
                "DELETE FROM authorization_policy_expiry WHERE tenant_id = ? AND app_id = ? AND user_id = ?",
                (claim.scope.tenant_id, claim.scope.app_id, claim.scope.user_id),
            ).await?;
            return Ok(AuthorizationPolicyExpiryProcessOutcome {
                revoked_sessions: Vec::new(),
                next_due_at: None,
            });
        };
        if policy.version != claim.policy_version {
            let next_due_at = self.reschedule_scope(&claim.scope, now).await?;
            return Ok(AuthorizationPolicyExpiryProcessOutcome {
                revoked_sessions: Vec::new(),
                next_due_at,
            });
        }
        let mut revoked_sessions = Vec::new();
        let outbox = ScyllaAuthSessionOutboxRepository::new(self.session.clone());
        for scope in policies.list_session_scopes(&claim.scope).await? {
            let Some((last_seen_at, expires_at, revoked_at, active)) =
                policies.load_exact_session(&scope).await?
            else {
                continue;
            };
            if active
                && revoked_at.is_none()
                && expires_at > now
                && last_seen_at + chrono::Duration::days(i64::from(policy.authorization_ttl_days))
                    <= now
                && outbox
                    .revoke_current_session_with_outbox(&scope, "authorization_ttl_expired")
                    .await?
            {
                revoked_sessions.push(scope);
            }
        }
        let cleared = self.lwt_applied(
            "DELETE FROM authorization_policy_expiry WHERE tenant_id = ? AND app_id = ? AND user_id = ? \
             IF policy_version = ? AND due_at = ? AND lease_owner = ? AND lease_token = ? AND lease_expires_at > ?",
            (claim.scope.tenant_id, claim.scope.app_id, claim.scope.user_id, claim.policy_version, claim.due_at, claim.lease_owner.as_str(), claim.lease_token, now),
        ).await?;
        if !cleared {
            return Err(RepositoryError::NotFound(
                "authorization policy expiry claim was superseded".to_string(),
            ));
        }
        self.session.query_unpaged(
            "DELETE FROM authorization_policy_expiry_due WHERE due_shard = ? AND due_at = ? AND tenant_id = ? AND app_id = ? AND user_id = ? AND policy_version = ?",
            (Self::due_shard(&claim.scope), claim.due_at, claim.scope.tenant_id, claim.scope.app_id, claim.scope.user_id, claim.policy_version),
        ).await?;
        let next_due_at = self.reschedule_scope(&claim.scope, now).await?;
        Ok(AuthorizationPolicyExpiryProcessOutcome {
            revoked_sessions,
            next_due_at,
        })
    }
}

type PolicySessionRow = (
    i64,
    i64,
    Uuid,
    DateTime<Utc>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
    bool,
);

/// A fenced, time-bounded claim for one durable policy repair queue item.
///
/// The token is an opaque capability: only the worker that obtained this
/// exact token can clear `repair_pending` or remove the queue item.
#[derive(Debug, Clone)]
pub struct PolicyRepairClaim {
    scope: AuthorizationPolicyScope,
    repair_version: i64,
    due_at: DateTime<Utc>,
    lease_owner: String,
    pub lease_token: Uuid,
}

impl ScyllaAuthorizationPolicyRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        ensure_authorization_policy_schema(self.session.as_ref()).await
    }

    fn validate_update(
        scope: &AuthorizationPolicyScope,
        authorization_ttl_days: i32,
        actor_session_id: Uuid,
    ) -> Result<(), RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        if !(1..=3650).contains(&authorization_ttl_days) {
            return Err(RepositoryError::Validation(
                "authorization_ttl_days must be within 1..=3650".to_string(),
            ));
        }
        if actor_session_id.is_nil() {
            return Err(RepositoryError::Validation(
                "actor_session_id must not be nil".to_string(),
            ));
        }
        Ok(())
    }

    async fn lwt_applied(
        &self,
        query: &str,
        values: impl scylla::serialize::row::SerializeRow,
    ) -> Result<bool, RepositoryError> {
        let result = self.session.query_unpaged(query, values).await?;
        let rows = result
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?;
        let row = rows
            .maybe_first_row::<Row>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .ok_or_else(|| RepositoryError::Query("Scylla LWT returned no row".to_string()))?;
        match row.columns.first() {
            Some(Some(CqlValue::Boolean(applied))) => Ok(*applied),
            _ => Err(RepositoryError::Query(
                "Scylla LWT result did not contain [applied]".to_string(),
            )),
        }
    }

    fn repair_shard(scope: &AuthorizationPolicyScope) -> i8 {
        (scope.user_id.unsigned_abs() as i8) & (REPAIR_SHARD_COUNT - 1)
    }

    async fn enqueue_repair(
        &self,
        scope: &AuthorizationPolicyScope,
        repair_version: i64,
        due_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "INSERT INTO authorization_policy_repair_due \
                 (repair_shard, due_at, tenant_id, app_id, user_id, repair_version) \
                 VALUES (?, ?, ?, ?, ?, ?) IF NOT EXISTS",
                (
                    Self::repair_shard(scope),
                    due_at,
                    scope.tenant_id,
                    scope.app_id,
                    scope.user_id,
                    repair_version,
                ),
            )
            .await?;
        Ok(())
    }

    async fn delete_repair_queue_item(
        &self,
        scope: &AuthorizationPolicyScope,
        repair_version: i64,
        due_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "DELETE FROM authorization_policy_repair_due \
                 WHERE repair_shard = ? AND due_at = ? AND tenant_id = ? AND app_id = ? \
                 AND user_id = ? AND repair_version = ?",
                (
                    Self::repair_shard(scope),
                    due_at,
                    scope.tenant_id,
                    scope.app_id,
                    scope.user_id,
                    repair_version,
                ),
            )
            .await?;
        Ok(())
    }

    /// Persist a CAS policy and an audit row in one policy partition, then
    /// make all reads fail closed until repair has processed exact sessions.
    pub async fn schedule_policy_repair(
        &self,
        scope: &AuthorizationPolicyScope,
        expected_version: Option<i64>,
        authorization_ttl_days: i32,
        actor_session_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
        Self::validate_update(scope, authorization_ttl_days, actor_session_id)?;
        self.init_schema().await?;
        let current = self.get(scope).await?;
        if current.as_ref().map(|policy| policy.version) != expected_version {
            return Ok(None);
        }
        // Parity with PostgreSQL (O-6 shared contract, defect D-SCY-07): a previous writer's repair of the
        // expected version may still be pending (compare_and_set only schedules it). Finish that durable
        // repair first instead of reporting the matching version as a conflict; the repair is idempotent
        // and version-fenced, and its stale queue hint is dropped later by the repair worker.
        if let Some(expected) = expected_version {
            if let Some((_, stored_version, true, stored_repair_version)) =
                self.load_repair_state(scope).await?
            {
                if stored_version == expected && stored_repair_version == expected {
                    tracing::debug!(
                        app_id = scope.app_id,
                        version = expected,
                        "authorization policy CAS completes the pending repair of its expected version"
                    );
                    self.repair_pending_policy(scope, expected, now).await?;
                }
            }
        }
        let version = expected_version.map_or(1, |value| value + 1);
        let policy_event_id = Uuid::new_v4();
        // Queue before the policy LWT. A failed LWT leaves only a harmless
        // stale queue item; reversing this order could leave a fail-closed
        // policy with no durable recovery route after a process crash.
        self.enqueue_repair(scope, version, now).await?;
        let audit_id = Uuid::new_v4();
        let applied = match expected_version {
            None => self
                .lwt_applied(
                    "BEGIN UNLOGGED BATCH \
                     INSERT INTO authorization_policy_aggregate (tenant_id, app_id, user_id, row_kind, record_id, authorization_ttl_days, version, updated_at, updated_by_session_id, repair_pending, repair_version, repair_lease_owner, repair_lease_token, repair_lease_expires_at) \
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS; \
                     INSERT INTO authorization_policy_aggregate (tenant_id, app_id, user_id, row_kind, record_id, old_ttl_days, new_ttl_days, policy_version, actor_session_id, occurred_at) \
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS; \
                     INSERT INTO authorization_policy_aggregate (tenant_id, app_id, user_id, row_kind, record_id, policy_event_id, policy_version, policy_event_status, policy_event_retry_count, policy_event_next_attempt_at, policy_event_due_shard, policy_event_due_at) \
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS; \
                     APPLY BATCH",
                    InitialPolicyValues {
                        policy_tenant_id: scope.tenant_id,
                        policy_app_id: scope.app_id,
                        policy_user_id: scope.user_id,
                        policy_row_kind: POLICY_ROW_KIND,
                        policy_record_id: POLICY_ROW_ID,
                        policy_ttl_days: authorization_ttl_days,
                        policy_version: version,
                        policy_updated_at: now,
                        policy_actor_session_id: actor_session_id,
                        policy_repair_pending: true,
                        policy_repair_version: version,
                        policy_repair_lease_owner: None,
                        policy_repair_lease_token: None,
                        policy_repair_lease_expires_at: None,
                        audit_tenant_id: scope.tenant_id,
                        audit_app_id: scope.app_id,
                        audit_user_id: scope.user_id,
                        audit_row_kind: AUDIT_ROW_KIND,
                        audit_record_id: audit_id,
                        audit_old_ttl_days: None,
                        audit_new_ttl_days: authorization_ttl_days,
                        audit_policy_version: version,
                        audit_actor_session_id: actor_session_id,
                        audit_occurred_at: now,
                        event_tenant_id: scope.tenant_id,
                        event_app_id: scope.app_id,
                        event_user_id: scope.user_id,
                        event_row_kind: POLICY_EVENT_ROW_KIND,
                        event_record_id: policy_event_id,
                        event_policy_event_id: policy_event_id,
                        event_policy_version: version,
                        event_status: AuthorizationPolicyEventOutboxStatus::Pending.as_str(),
                        event_retry_count: 0,
                        event_next_attempt_at: now,
                        event_due_shard: ScyllaAuthorizationPolicyEventOutboxRepository::due_shard(policy_event_id),
                        event_due_at: now,
                    },
                )
                .await?,
            Some(expected) => self
                .lwt_applied(
                    "BEGIN UNLOGGED BATCH \
                     UPDATE authorization_policy_aggregate SET authorization_ttl_days = ?, version = ?, updated_at = ?, updated_by_session_id = ?, repair_pending = ?, repair_version = ?, repair_lease_owner = ?, repair_lease_token = ?, repair_lease_expires_at = ? \
                       WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ? AND record_id = ? IF version = ? AND repair_pending = false; \
                     INSERT INTO authorization_policy_aggregate (tenant_id, app_id, user_id, row_kind, record_id, old_ttl_days, new_ttl_days, policy_version, actor_session_id, occurred_at) \
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS; \
                     INSERT INTO authorization_policy_aggregate (tenant_id, app_id, user_id, row_kind, record_id, policy_event_id, policy_version, policy_event_status, policy_event_retry_count, policy_event_next_attempt_at, policy_event_due_shard, policy_event_due_at) \
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS; \
                     APPLY BATCH",
                    ExistingPolicyValues {
                        policy_ttl_days: authorization_ttl_days,
                        policy_version: version,
                        policy_updated_at: now,
                        policy_actor_session_id: actor_session_id,
                        policy_repair_pending: true,
                        policy_repair_version: version,
                        policy_repair_lease_owner: None,
                        policy_repair_lease_token: None,
                        policy_repair_lease_expires_at: None,
                        policy_tenant_id: scope.tenant_id,
                        policy_app_id: scope.app_id,
                        policy_user_id: scope.user_id,
                        policy_row_kind: POLICY_ROW_KIND,
                        policy_record_id: POLICY_ROW_ID,
                        expected_version: expected,
                        audit_tenant_id: scope.tenant_id,
                        audit_app_id: scope.app_id,
                        audit_user_id: scope.user_id,
                        audit_row_kind: AUDIT_ROW_KIND,
                        audit_record_id: audit_id,
                        audit_old_ttl_days: current.map(|policy| policy.authorization_ttl_days),
                        audit_new_ttl_days: authorization_ttl_days,
                        audit_policy_version: version,
                        audit_actor_session_id: actor_session_id,
                        audit_occurred_at: now,
                        event_tenant_id: scope.tenant_id,
                        event_app_id: scope.app_id,
                        event_user_id: scope.user_id,
                        event_row_kind: POLICY_EVENT_ROW_KIND,
                        event_record_id: policy_event_id,
                        event_policy_event_id: policy_event_id,
                        event_policy_version: version,
                        event_status: AuthorizationPolicyEventOutboxStatus::Pending.as_str(),
                        event_retry_count: 0,
                        event_next_attempt_at: now,
                        event_due_shard: ScyllaAuthorizationPolicyEventOutboxRepository::due_shard(policy_event_id),
                        event_due_at: now,
                    },
                )
                .await?,
        };
        if !applied {
            return Ok(None);
        }
        Ok(Some(AuthorizationPolicyEntity {
            scope: scope.clone(),
            authorization_ttl_days,
            version,
            updated_at: now,
            updated_by_session_id: actor_session_id,
        }))
    }

    /// Recover due policy repairs from the durable, sharded queue.
    ///
    /// Queue rows are intentionally only hints. The policy partition's LWT
    /// version is authoritative, so stale rows from a failed CAS are removed
    /// without revoking any session.
    pub async fn repair_due_policies(
        &self,
        now: DateTime<Utc>,
        limit: usize,
    ) -> Result<usize, RepositoryError> {
        self.repair_due_policies_owned(
            "legacy-repair-dispatcher",
            now,
            Duration::from_secs(30),
            limit,
        )
        .await
    }

    /// Claim and repair due policies with an owner-scoped fencing token.
    pub async fn repair_due_policies_owned(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<usize, RepositoryError> {
        let claims = self
            .claim_due_policy_repairs(lease_owner, now, lease_duration, limit)
            .await?;
        let mut completed = 0;
        for claim in claims {
            if self.complete_claimed_policy_repair(&claim, now).await? {
                completed += 1;
            }
        }
        Ok(completed)
    }

    /// Conditionally claim due repair rows. An unexpired claim is private to
    /// its owner; an expired claim can be reclaimed after a worker restart.
    pub async fn claim_due_policy_repairs(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<PolicyRepairClaim>, RepositoryError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        if lease_owner.is_empty() || lease_owner.len() > 256 {
            return Err(RepositoryError::Validation(
                "repair lease_owner must contain at most 256 bytes".to_string(),
            ));
        }
        let lease_duration = chrono::Duration::from_std(lease_duration).map_err(|error| {
            RepositoryError::Validation(format!("invalid repair lease duration: {error}"))
        })?;
        if lease_duration <= chrono::Duration::zero() {
            return Err(RepositoryError::Validation(
                "repair lease duration must be positive".to_string(),
            ));
        }
        self.init_schema().await?;
        let lease_expires_at = now + lease_duration;
        let mut claims = Vec::new();
        for shard in 0..REPAIR_SHARD_COUNT {
            if claims.len() >= limit {
                break;
            }
            let result = self
                .session
                .query_unpaged(
                    "SELECT due_at, tenant_id, app_id, user_id, repair_version \
                     FROM authorization_policy_repair_due \
                     WHERE repair_shard = ? AND due_at <= ? LIMIT ?",
                    (shard, now, (limit - claims.len()) as i32),
                )
                .await?;
            let rows = result
                .into_rows_result()
                .map_err(|error| RepositoryError::Query(error.to_string()))?;
            let items = rows
                .rows::<(DateTime<Utc>, Uuid, i64, i64, i64)>()
                .map_err(|error| RepositoryError::Query(error.to_string()))?;
            for item in items {
                if claims.len() >= limit {
                    break;
                }
                let (due_at, tenant_id, app_id, user_id, repair_version) =
                    item.map_err(|error| RepositoryError::Query(error.to_string()))?;
                let scope = AuthorizationPolicyScope {
                    tenant_id,
                    app_id,
                    user_id,
                };
                let lease_token = Uuid::new_v4();
                if self
                    .claim_policy_repair(
                        &scope,
                        repair_version,
                        lease_owner,
                        lease_token,
                        lease_expires_at,
                        now,
                    )
                    .await?
                {
                    claims.push(PolicyRepairClaim {
                        scope,
                        repair_version,
                        due_at,
                        lease_owner: lease_owner.to_owned(),
                        lease_token,
                    });
                }
            }
        }
        Ok(claims)
    }

    /// Complete a claim only while its owner/token pair still fences the
    /// aggregate row. A stale worker leaves both policy and queue fail-closed.
    pub async fn complete_claimed_policy_repair(
        &self,
        claim: &PolicyRepairClaim,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        if !self.claim_is_current(claim, now).await? {
            return Ok(false);
        }
        let Some(_) = self
            .repair_pending_policy_internal(
                &claim.scope,
                claim.repair_version,
                now,
                Some((claim.lease_owner.as_str(), claim.lease_token)),
            )
            .await?
        else {
            return Ok(false);
        };
        self.delete_repair_queue_item(&claim.scope, claim.repair_version, claim.due_at)
            .await?;
        Ok(true)
    }

    /// Complete one scheduled version through exact-scope revocations.
    ///
    /// This is deliberately a compensating state machine, rather than a
    /// claimed cross-partition transaction. New policy versions are rejected
    /// while repair is pending, so no older worker can revoke a session after
    /// a newer, looser policy has superseded it.
    pub async fn repair_pending_policy(
        &self,
        scope: &AuthorizationPolicyScope,
        repair_version: i64,
        now: DateTime<Utc>,
    ) -> Result<Option<Vec<AuthSessionScope>>, RepositoryError> {
        self.repair_pending_policy_internal(scope, repair_version, now, None)
            .await
    }

    async fn repair_pending_policy_internal(
        &self,
        scope: &AuthorizationPolicyScope,
        repair_version: i64,
        now: DateTime<Utc>,
        lease: Option<(&str, Uuid)>,
    ) -> Result<Option<Vec<AuthSessionScope>>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        if repair_version <= 0 {
            return Err(RepositoryError::Validation(
                "repair_version must be positive".to_string(),
            ));
        }
        self.init_schema().await?;
        let Some((ttl_days, stored_version, pending, stored_repair_version)) =
            self.load_repair_state(scope).await?
        else {
            return Ok(None);
        };
        if !pending || stored_version != repair_version || stored_repair_version != repair_version {
            return Ok(None);
        }

        let exact_scopes = self.list_session_scopes(scope).await?;
        let outbox = ScyllaAuthSessionOutboxRepository::new(self.session.clone());
        let mut revoked = Vec::new();
        for exact_scope in exact_scopes {
            let Some(session) = self.load_exact_session(&exact_scope).await? else {
                continue;
            };
            let (last_seen_at, expires_at, revoked_at, active) = session;
            if !active
                || revoked_at.is_some()
                || expires_at <= now
                || last_seen_at + chrono::Duration::days(i64::from(ttl_days)) > now
            {
                continue;
            }
            // The outbox repository performs the exact-session LWT together
            // with both delivery intents in that session's partition.
            if outbox
                .revoke_current_session_with_outbox(&exact_scope, "authorization_ttl_expired")
                .await?
            {
                revoked.push(exact_scope);
            }
        }

        if !self
            .clear_repair_pending_with_lease(scope, repair_version, now, lease)
            .await?
        {
            // A leased repair is owned by its fencing token. Direct legacy
            // callers may only complete an otherwise-unclaimed version.
            return Ok(None);
        }
        self.delete_repair_queue_item(scope, repair_version, now)
            .await?;
        Ok(Some(revoked))
    }

    async fn load_repair_state(
        &self,
        scope: &AuthorizationPolicyScope,
    ) -> Result<Option<(i32, i64, bool, i64)>, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT authorization_ttl_days, version, repair_pending, repair_version \
                 FROM authorization_policy_aggregate \
                 WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ? AND record_id = ?",
                (scope.tenant_id, scope.app_id, scope.user_id, POLICY_ROW_KIND, POLICY_ROW_ID),
            )
            .await?;
        result
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .maybe_first_row::<(i32, i64, bool, i64)>()
            .map_err(|error| RepositoryError::Query(error.to_string()))
    }

    async fn claim_policy_repair(
        &self,
        scope: &AuthorizationPolicyScope,
        repair_version: i64,
        lease_owner: &str,
        lease_token: Uuid,
        lease_expires_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        let Some((pending, stored_version, stored_repair_version, current_token, current_expiry)) = self
            .session
            .query_unpaged(
                "SELECT repair_pending, version, repair_version, repair_lease_token, repair_lease_expires_at \
                 FROM authorization_policy_aggregate \
                 WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ? AND record_id = ?",
                (scope.tenant_id, scope.app_id, scope.user_id, POLICY_ROW_KIND, POLICY_ROW_ID),
            )
            .await?
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .maybe_first_row::<(bool, i64, i64, Option<Uuid>, Option<DateTime<Utc>>)>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
        else {
            return Ok(false);
        };
        if !pending || stored_version != repair_version || stored_repair_version != repair_version {
            return Ok(false);
        }

        match (current_token, current_expiry) {
            (None, _) => self
                .lwt_applied(
                    "UPDATE authorization_policy_aggregate SET repair_lease_owner = ?, repair_lease_token = ?, repair_lease_expires_at = ? \
                     WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ? AND record_id = ? \
                     IF repair_pending = true AND repair_version = ? AND repair_lease_token = null",
                    (
                        lease_owner,
                        lease_token,
                        lease_expires_at,
                        scope.tenant_id,
                        scope.app_id,
                        scope.user_id,
                        POLICY_ROW_KIND,
                        POLICY_ROW_ID,
                        repair_version,
                    ),
                )
                .await,
            (Some(current_token), Some(current_expiry)) if current_expiry <= now => self
                .lwt_applied(
                    "UPDATE authorization_policy_aggregate SET repair_lease_owner = ?, repair_lease_token = ?, repair_lease_expires_at = ? \
                     WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ? AND record_id = ? \
                     IF repair_pending = true AND repair_version = ? AND repair_lease_token = ? AND repair_lease_expires_at = ?",
                    (
                        lease_owner,
                        lease_token,
                        lease_expires_at,
                        scope.tenant_id,
                        scope.app_id,
                        scope.user_id,
                        POLICY_ROW_KIND,
                        POLICY_ROW_ID,
                        repair_version,
                        current_token,
                        current_expiry,
                    ),
                )
                .await,
            _ => Ok(false),
        }
    }

    async fn clear_claimed_repair_pending(
        &self,
        claim: &PolicyRepairClaim,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        self.lwt_applied(
            "UPDATE authorization_policy_aggregate SET repair_pending = false, repair_lease_owner = null, repair_lease_token = null, repair_lease_expires_at = null \
             WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ? AND record_id = ? \
             IF repair_pending = true AND repair_version = ? AND repair_lease_owner = ? AND repair_lease_token = ? AND repair_lease_expires_at > ?",
            (
                claim.scope.tenant_id,
                claim.scope.app_id,
                claim.scope.user_id,
                POLICY_ROW_KIND,
                POLICY_ROW_ID,
                claim.repair_version,
                claim.lease_owner.as_str(),
                claim.lease_token,
                now,
            ),
        )
        .await
    }

    async fn claim_is_current(
        &self,
        claim: &PolicyRepairClaim,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        let row = self
            .session
            .query_unpaged(
                "SELECT repair_pending, repair_version, repair_lease_owner, repair_lease_token, repair_lease_expires_at \
                 FROM authorization_policy_aggregate \
                 WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ? AND record_id = ?",
                (
                    claim.scope.tenant_id,
                    claim.scope.app_id,
                    claim.scope.user_id,
                    POLICY_ROW_KIND,
                    POLICY_ROW_ID,
                ),
            )
            .await?
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .maybe_first_row::<(bool, i64, Option<String>, Option<Uuid>, Option<DateTime<Utc>>)>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?;
        Ok(
            row.is_some_and(|(pending, version, owner, token, expires_at)| {
                pending
                    && version == claim.repair_version
                    && owner.as_deref() == Some(claim.lease_owner.as_str())
                    && token == Some(claim.lease_token)
                    && expires_at.is_some_and(|expires_at| expires_at > now)
            }),
        )
    }

    async fn clear_repair_pending_with_lease(
        &self,
        scope: &AuthorizationPolicyScope,
        repair_version: i64,
        now: DateTime<Utc>,
        lease: Option<(&str, Uuid)>,
    ) -> Result<bool, RepositoryError> {
        match lease {
            None => self
                .lwt_applied(
                    "UPDATE authorization_policy_aggregate SET repair_pending = false, repair_lease_owner = null, repair_lease_token = null, repair_lease_expires_at = null \
                     WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ? AND record_id = ? \
                     IF repair_pending = true AND repair_version = ? AND repair_lease_token = null",
                    (
                        scope.tenant_id,
                        scope.app_id,
                        scope.user_id,
                        POLICY_ROW_KIND,
                        POLICY_ROW_ID,
                        repair_version,
                    ),
                )
                .await,
            Some((lease_owner, lease_token)) => self
                .lwt_applied(
                    "UPDATE authorization_policy_aggregate SET repair_pending = false, repair_lease_owner = null, repair_lease_token = null, repair_lease_expires_at = null \
                     WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ? AND record_id = ? \
                     IF repair_pending = true AND repair_version = ? AND repair_lease_owner = ? AND repair_lease_token = ? AND repair_lease_expires_at > ?",
                    (
                        scope.tenant_id,
                        scope.app_id,
                        scope.user_id,
                        POLICY_ROW_KIND,
                        POLICY_ROW_ID,
                        repair_version,
                        lease_owner,
                        lease_token,
                        now,
                    ),
                )
                .await,
        }
    }

    async fn list_session_scopes(
        &self,
        scope: &AuthorizationPolicyScope,
    ) -> Result<Vec<AuthSessionScope>, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT device_id, protocol_session_id, auth_session_id \
                 FROM authorization_policy_session_scope \
                 WHERE tenant_id = ? AND app_id = ? AND user_id = ?",
                (scope.tenant_id, scope.app_id, scope.user_id),
            )
            .await?;
        result
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .rows::<(i64, i64, Uuid)>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .map(|row| {
                let (device_id, protocol_session_id, auth_session_id) =
                    row.map_err(|error| RepositoryError::Query(error.to_string()))?;
                Ok(AuthSessionScope {
                    tenant_id: scope.tenant_id,
                    app_id: scope.app_id,
                    user_id: scope.user_id,
                    device_id,
                    protocol_session_id,
                    auth_session_id,
                })
            })
            .collect()
    }

    async fn load_exact_session(
        &self,
        scope: &AuthSessionScope,
    ) -> Result<Option<(DateTime<Utc>, DateTime<Utc>, Option<DateTime<Utc>>, bool)>, RepositoryError>
    {
        let result = self
            .session
            .query_unpaged(
                "SELECT last_seen_at, expires_at, revoked_at, active \
                 FROM auth_session_aggregate \
                 WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND device_id = ? \
                 AND protocol_session_id = ? AND auth_session_id = ? AND row_kind = ? \
                 AND due_shard = ? AND event_id = ?",
                (
                    scope.tenant_id,
                    scope.app_id,
                    scope.user_id,
                    scope.device_id,
                    scope.protocol_session_id,
                    scope.auth_session_id,
                    SESSION_ROW_KIND,
                    0i8,
                    SESSION_EVENT_ID,
                ),
            )
            .await?;
        result
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .maybe_first_row::<(DateTime<Utc>, DateTime<Utc>, Option<DateTime<Utc>>, bool)>()
            .map_err(|error| RepositoryError::Query(error.to_string()))
    }
}

/// Native durable policy-version event queue. The authoritative event row is
/// colocated with its policy aggregate; the materialized views below are only
/// discovery indexes and never authorize a state transition by themselves.
pub struct ScyllaAuthorizationPolicyEventOutboxRepository {
    session: Arc<Session>,
}

impl ScyllaAuthorizationPolicyEventOutboxRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    fn due_shard(event_id: Uuid) -> i8 {
        (event_id.as_bytes()[0] & (POLICY_EVENT_DUE_SHARD_COUNT as u8 - 1)) as i8
    }

    fn status_name(status: AuthorizationPolicyEventOutboxStatus) -> &'static str {
        match status {
            AuthorizationPolicyEventOutboxStatus::Pending => "pending",
            AuthorizationPolicyEventOutboxStatus::Leased => "leased",
            AuthorizationPolicyEventOutboxStatus::Delivered => "delivered",
        }
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        ensure_authorization_policy_schema(self.session.as_ref()).await
    }

    async fn rows(
        &self,
        result: scylla::response::query_result::QueryResult,
    ) -> Result<Vec<PolicyEventRow>, RepositoryError> {
        result
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .rows::<PolicyEventRow>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| RepositoryError::Query(error.to_string()))
    }

    fn entity(
        row: PolicyEventRow,
    ) -> Result<AuthorizationPolicyEventOutboxEntity, RepositoryError> {
        let (
            tenant_id,
            app_id,
            user_id,
            event_id,
            policy_version,
            status,
            retry_count,
            next_attempt_at,
            lease_owner,
            lease_token,
            lease_expires_at,
            last_error,
            delivered_at,
            _,
        ) = row;
        Ok(AuthorizationPolicyEventOutboxEntity {
            event_id,
            scope: AuthorizationPolicyScope {
                tenant_id,
                app_id,
                user_id,
            },
            policy_version,
            status: AuthorizationPolicyEventOutboxStatus::parse(&status)?,
            retry_count: u32::try_from(retry_count).map_err(|_| {
                RepositoryError::Serialization("negative policy event retry count".to_string())
            })?,
            next_attempt_at,
            lease_owner,
            lease_token,
            lease_expires_at,
            last_error,
            delivered_at,
        })
    }

    async fn lookup_event(
        &self,
        event_id: Uuid,
    ) -> Result<Option<AuthorizationPolicyEventOutboxEntity>, RepositoryError> {
        let rows = self
            .rows(
                self.session
                    .query_unpaged(
                        "SELECT tenant_id, app_id, user_id, policy_event_id, policy_version, policy_event_status, policy_event_retry_count, policy_event_next_attempt_at, policy_event_lease_owner, policy_event_lease_token, policy_event_lease_expires_at, policy_event_last_error, policy_event_delivered_at, policy_event_due_at \
                         FROM authorization_policy_event_by_id WHERE policy_event_id = ?",
                        (event_id,),
                    )
                    .await?,
            )
            .await?;
        rows.into_iter().next().map(Self::entity).transpose()
    }

    async fn lwt_applied(
        &self,
        query: &str,
        values: impl scylla::serialize::row::SerializeRow,
    ) -> Result<bool, RepositoryError> {
        let rows = self
            .session
            .query_unpaged(query, values)
            .await?
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?;
        let row = rows
            .maybe_first_row::<Row>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .ok_or_else(|| RepositoryError::Query("Scylla LWT returned no row".to_string()))?;
        match row.columns.first() {
            Some(Some(CqlValue::Boolean(applied))) => Ok(*applied),
            _ => Err(RepositoryError::Query(
                "Scylla LWT result did not contain [applied]".to_string(),
            )),
        }
    }

    fn stale_lease(event_id: Uuid) -> RepositoryError {
        RepositoryError::NotFound(format!(
            "authorization-policy event {event_id} has a stale lease or state"
        ))
    }
}

type PolicyEventRow = (
    Uuid,
    i64,
    i64,
    Uuid,
    i64,
    String,
    i32,
    DateTime<Utc>,
    Option<String>,
    Option<Uuid>,
    Option<DateTime<Utc>>,
    Option<String>,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
);

#[async_trait]
impl AuthorizationPolicyEventOutboxRepository for ScyllaAuthorizationPolicyEventOutboxRepository {
    async fn list_by_policy(
        &self,
        scope: &AuthorizationPolicyScope,
        policy_version: i64,
    ) -> Result<Vec<AuthorizationPolicyEventOutboxEntity>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        if policy_version <= 0 {
            return Err(RepositoryError::Validation(
                "policy version must be positive".to_string(),
            ));
        }
        self.init_schema().await?;
        let rows = self
            .rows(
                self.session
                    .query_unpaged(
                        "SELECT tenant_id, app_id, user_id, policy_event_id, policy_version, policy_event_status, policy_event_retry_count, policy_event_next_attempt_at, policy_event_lease_owner, policy_event_lease_token, policy_event_lease_expires_at, policy_event_last_error, policy_event_delivered_at, policy_event_due_at \
                         FROM authorization_policy_aggregate WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ?",
                        (scope.tenant_id, scope.app_id, scope.user_id, POLICY_EVENT_ROW_KIND),
                    )
                    .await?,
            )
            .await?;
        rows.into_iter()
            .map(Self::entity)
            .filter(|event| match event {
                Ok(event) => event.policy_version == policy_version,
                Err(_) => true,
            })
            .collect()
    }

    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<AuthorizationPolicyEventOutboxEntity>, RepositoryError> {
        if lease_owner.trim().is_empty() || lease_owner.len() > 256 || limit == 0 {
            return Err(RepositoryError::Validation(
                "policy event lease owner and positive limit are required".to_string(),
            ));
        }
        let lease_duration = chrono::Duration::from_std(lease_duration)
            .map_err(|error| RepositoryError::Validation(error.to_string()))?;
        if lease_duration <= chrono::Duration::zero() {
            return Err(RepositoryError::Validation(
                "policy event lease duration must be positive".to_string(),
            ));
        }
        self.init_schema().await?;
        let lease_expires_at = now + lease_duration;
        let mut claimed = Vec::new();
        for shard in 0..POLICY_EVENT_DUE_SHARD_COUNT {
            if claimed.len() >= limit {
                break;
            }
            let candidates = self
                .rows(
                    self.session
                        .query_unpaged(
                            "SELECT tenant_id, app_id, user_id, policy_event_id, policy_version, policy_event_status, policy_event_retry_count, policy_event_next_attempt_at, policy_event_lease_owner, policy_event_lease_token, policy_event_lease_expires_at, policy_event_last_error, policy_event_delivered_at, policy_event_due_at \
                             FROM authorization_policy_event_due WHERE policy_event_due_shard = ? AND policy_event_due_at <= ? LIMIT ? ALLOW FILTERING",
                            (shard, now, (limit - claimed.len()) as i32),
                        )
                        .await?,
                )
                .await?;
            for candidate in candidates {
                if claimed.len() >= limit {
                    break;
                }
                let mut event = Self::entity(candidate)?;
                if event.status == AuthorizationPolicyEventOutboxStatus::Delivered {
                    continue;
                }
                let due_at = match event.status {
                    AuthorizationPolicyEventOutboxStatus::Pending => event.next_attempt_at,
                    AuthorizationPolicyEventOutboxStatus::Leased => {
                        event.lease_expires_at.unwrap_or(event.next_attempt_at)
                    }
                    AuthorizationPolicyEventOutboxStatus::Delivered => continue,
                };
                if due_at > now {
                    continue;
                }
                let lease_token = Uuid::new_v4();
                if self
                    .lwt_applied(
                        "UPDATE authorization_policy_aggregate SET policy_event_status = ?, policy_event_lease_owner = ?, policy_event_lease_token = ?, policy_event_lease_expires_at = ?, policy_event_last_error = null, policy_event_due_at = ? \
                         WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ? AND record_id = ? \
                         IF policy_event_status = ? AND policy_event_due_at = ?",
                        (
                            Self::status_name(AuthorizationPolicyEventOutboxStatus::Leased),
                            lease_owner,
                            lease_token,
                            lease_expires_at,
                            lease_expires_at,
                            event.scope.tenant_id,
                            event.scope.app_id,
                            event.scope.user_id,
                            POLICY_EVENT_ROW_KIND,
                            event.event_id,
                            Self::status_name(event.status),
                            due_at,
                        ),
                    )
                    .await?
                {
                    event.status = AuthorizationPolicyEventOutboxStatus::Leased;
                    event.lease_owner = Some(lease_owner.to_string());
                    event.lease_token = Some(lease_token);
                    event.lease_expires_at = Some(lease_expires_at);
                    event.last_error = None;
                    claimed.push(event);
                }
            }
        }
        Ok(claimed)
    }

    async fn mark_delivery_failed(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        self.init_schema().await?;
        let event = self
            .lookup_event(event_id)
            .await?
            .ok_or_else(|| Self::stale_lease(event_id))?;
        let lease_token = lease_token
            .parse::<Uuid>()
            .map_err(|error| RepositoryError::Validation(error.to_string()))?;
        let applied = self
            .lwt_applied(
                "UPDATE authorization_policy_aggregate SET policy_event_status = ?, policy_event_retry_count = ?, policy_event_next_attempt_at = ?, policy_event_lease_owner = null, policy_event_lease_token = null, policy_event_lease_expires_at = null, policy_event_last_error = ?, policy_event_due_at = ? \
                 WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ? AND record_id = ? \
                 IF policy_event_status = ? AND policy_event_lease_owner = ? AND policy_event_lease_token = ?",
                (
                    Self::status_name(AuthorizationPolicyEventOutboxStatus::Pending),
                    event.retry_count.saturating_add(1) as i32,
                    next_attempt_at,
                    error.chars().take(4096).collect::<String>(),
                    next_attempt_at,
                    event.scope.tenant_id,
                    event.scope.app_id,
                    event.scope.user_id,
                    POLICY_EVENT_ROW_KIND,
                    event.event_id,
                    Self::status_name(AuthorizationPolicyEventOutboxStatus::Leased),
                    lease_owner,
                    lease_token,
                ),
            )
            .await?;
        if applied {
            Ok(())
        } else {
            Err(Self::stale_lease(event_id))
        }
    }

    async fn mark_delivered(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), RepositoryError> {
        self.init_schema().await?;
        let event = self
            .lookup_event(event_id)
            .await?
            .ok_or_else(|| Self::stale_lease(event_id))?;
        let lease_token = lease_token
            .parse::<Uuid>()
            .map_err(|error| RepositoryError::Validation(error.to_string()))?;
        let applied = self
            .lwt_applied(
                "UPDATE authorization_policy_aggregate SET policy_event_status = ?, policy_event_delivered_at = ?, policy_event_lease_owner = null, policy_event_lease_token = null, policy_event_lease_expires_at = null, policy_event_due_at = null \
                 WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ? AND record_id = ? \
                 IF policy_event_status = ? AND policy_event_lease_owner = ? AND policy_event_lease_token = ?",
                (
                    Self::status_name(AuthorizationPolicyEventOutboxStatus::Delivered),
                    Utc::now(),
                    event.scope.tenant_id,
                    event.scope.app_id,
                    event.scope.user_id,
                    POLICY_EVENT_ROW_KIND,
                    event.event_id,
                    Self::status_name(AuthorizationPolicyEventOutboxStatus::Leased),
                    lease_owner,
                    lease_token,
                ),
            )
            .await?;
        if applied {
            Ok(())
        } else {
            Err(Self::stale_lease(event_id))
        }
    }
}

#[async_trait]
impl AuthorizationPolicyRepository for ScyllaAuthorizationPolicyRepository {
    async fn get(
        &self,
        scope: &AuthorizationPolicyScope,
    ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        self.init_schema().await?;
        let result = self
            .session
            .query_unpaged(
                "SELECT authorization_ttl_days, version, updated_at, updated_by_session_id \
                 FROM authorization_policy_aggregate \
                 WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ? AND record_id = ?",
                (scope.tenant_id, scope.app_id, scope.user_id, POLICY_ROW_KIND, POLICY_ROW_ID),
            )
            .await?;
        Ok(result
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .maybe_first_row::<(i32, i64, DateTime<Utc>, Uuid)>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .map(|row| AuthorizationPolicyEntity {
                scope: scope.clone(),
                authorization_ttl_days: row.0,
                version: row.1,
                updated_at: row.2,
                updated_by_session_id: row.3,
            }))
    }

    async fn compare_and_set(
        &self,
        scope: &AuthorizationPolicyScope,
        expected_version: Option<i64>,
        authorization_ttl_days: i32,
        actor_session_id: Uuid,
    ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
        self.schedule_policy_repair(
            scope,
            expected_version,
            authorization_ttl_days,
            actor_session_id,
            Utc::now(),
        )
        .await
    }

    async fn set_policy_and_revoke_expired_sessions(
        &self,
        scope: &AuthorizationPolicyScope,
        expected_version: Option<i64>,
        authorization_ttl_days: i32,
        actor_session_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<Option<AuthorizationPolicyUpdateOutcome>, RepositoryError> {
        let Some(policy) = self
            .schedule_policy_repair(
                scope,
                expected_version,
                authorization_ttl_days,
                actor_session_id,
                now,
            )
            .await?
        else {
            return Ok(None);
        };
        let Some(revoked_sessions) = self
            .repair_pending_policy(scope, policy.version, now)
            .await?
        else {
            return Err(RepositoryError::Query(
                "Scylla authorization policy repair did not finish its scheduled version"
                    .to_string(),
            ));
        };
        self.delete_repair_queue_item(scope, policy.version, now)
            .await?;
        ScyllaAuthorizationPolicyExpiryRepository::new(self.session.clone())
            .reschedule_scope(scope, now)
            .await?;
        Ok(Some(AuthorizationPolicyUpdateOutcome {
            policy,
            revoked_sessions,
        }))
    }
}

pub(crate) async fn authorization_policy_denies_session(
    session: &Session,
    scope: &AuthSessionScope,
    last_seen_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<bool, RepositoryError> {
    let result = session
        .query_unpaged(
            "SELECT authorization_ttl_days, repair_pending \
             FROM authorization_policy_aggregate \
             WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND row_kind = ? AND record_id = ?",
            (
                scope.tenant_id,
                scope.app_id,
                scope.user_id,
                POLICY_ROW_KIND,
                POLICY_ROW_ID,
            ),
        )
        .await?;
    let row = result
        .into_rows_result()
        .map_err(|error| RepositoryError::Query(error.to_string()))?
        .maybe_first_row::<(i32, bool)>()
        .map_err(|error| RepositoryError::Query(error.to_string()))?;
    Ok(row.is_some_and(|(ttl_days, repair_pending)| {
        repair_pending || last_seen_at + chrono::Duration::days(i64::from(ttl_days)) <= now
    }))
}

pub(crate) async fn ensure_authorization_policy_schema(
    session: &Session,
) -> Result<(), RepositoryError> {
    session
        .query_unpaged(
            "CREATE TABLE IF NOT EXISTS authorization_policy_aggregate (\
                tenant_id uuid,\
                app_id bigint,\
                user_id bigint,\
                row_kind text,\
                record_id uuid,\
                authorization_ttl_days int,\
                version bigint,\
                updated_at timestamp,\
                updated_by_session_id uuid,\
                repair_pending boolean,\
                repair_version bigint,\
                repair_lease_owner text,\
                repair_lease_token uuid,\
                repair_lease_expires_at timestamp,\
                old_ttl_days int,\
                new_ttl_days int,\
                policy_version bigint,\
                actor_session_id uuid,\
                occurred_at timestamp,\
                policy_event_id uuid,\
                policy_event_status text,\
                policy_event_retry_count int,\
                policy_event_next_attempt_at timestamp,\
                policy_event_due_shard tinyint,\
                policy_event_lease_owner text,\
                policy_event_lease_token uuid,\
                policy_event_lease_expires_at timestamp,\
                policy_event_last_error text,\
                policy_event_delivered_at timestamp,\
                policy_event_due_at timestamp,\
                PRIMARY KEY ((tenant_id, app_id, user_id), row_kind, record_id)\
            )",
            &[],
        )
        .await?;
    let keyspace = session.get_keyspace().ok_or_else(|| {
        RepositoryError::Configuration(
            "Scylla authorization-policy schema requires a selected keyspace".to_string(),
        )
    })?;
    let existing_columns = session
        .query_unpaged(
            "SELECT column_name FROM system_schema.columns WHERE keyspace_name = ? AND table_name = ?",
            (keyspace.as_str(), "authorization_policy_aggregate"),
        )
        .await?
        .into_rows_result()
        .map_err(|error| RepositoryError::Query(error.to_string()))?
        .rows::<(String,)>()
        .map_err(|error| RepositoryError::Query(error.to_string()))?
        .collect::<Result<HashSet<_>, _>>()
        .map_err(|error| RepositoryError::Query(error.to_string()))?
        .into_iter()
        .map(|(column,)| column)
        .collect::<HashSet<_>>();
    for column in [
        "policy_event_id uuid",
        "policy_event_status text",
        "policy_event_retry_count int",
        "policy_event_next_attempt_at timestamp",
        "policy_event_due_shard tinyint",
        "policy_event_lease_owner text",
        "policy_event_lease_token uuid",
        "policy_event_lease_expires_at timestamp",
        "policy_event_last_error text",
        "policy_event_delivered_at timestamp",
        "policy_event_due_at timestamp",
    ] {
        let column_name = column
            .split_ascii_whitespace()
            .next()
            .expect("authorization-policy migration column name");
        if existing_columns.contains(column_name) {
            continue;
        }
        // ScyllaDB 5.4 does not support `ADD IF NOT EXISTS`. Query schema
        // metadata first so fresh keyspaces skip the ALTER and legacy
        // keyspaces receive only missing columns.
        session
            .query_unpaged(
                format!("ALTER TABLE authorization_policy_aggregate ADD {column}"),
                &[],
            )
            .await?;
    }
    session
        .query_unpaged(
            "CREATE MATERIALIZED VIEW IF NOT EXISTS authorization_policy_event_by_id AS \
             SELECT * FROM authorization_policy_aggregate \
             WHERE policy_event_id IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL \
             AND user_id IS NOT NULL AND row_kind IS NOT NULL AND record_id IS NOT NULL \
             PRIMARY KEY ((policy_event_id), tenant_id, app_id, user_id, row_kind, record_id)",
            &[],
        )
        .await?;
    session
        .query_unpaged(
            "CREATE MATERIALIZED VIEW IF NOT EXISTS authorization_policy_event_due AS \
             SELECT * FROM authorization_policy_aggregate \
             WHERE policy_event_due_shard IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL \
             AND user_id IS NOT NULL AND row_kind IS NOT NULL AND record_id IS NOT NULL \
             PRIMARY KEY ((policy_event_due_shard), tenant_id, app_id, user_id, row_kind, record_id)",
            &[],
        )
        .await?;
    session
        .query_unpaged(
            "CREATE TABLE IF NOT EXISTS authorization_policy_repair_due (\
                repair_shard tinyint,\
                due_at timestamp,\
                tenant_id uuid,\
                app_id bigint,\
                user_id bigint,\
                repair_version bigint,\
                PRIMARY KEY ((repair_shard), due_at, tenant_id, app_id, user_id, repair_version)\
            ) WITH CLUSTERING ORDER BY (due_at ASC)",
            &[],
        )
        .await?;
    session
        .query_unpaged(
            "CREATE TABLE IF NOT EXISTS authorization_policy_expiry (\
                tenant_id uuid,\
                app_id bigint,\
                user_id bigint,\
                policy_version bigint,\
                due_at timestamp,\
                lease_owner text,\
                lease_token uuid,\
                lease_expires_at timestamp,\
                PRIMARY KEY ((tenant_id, app_id, user_id))\
            )",
            &[],
        )
        .await?;
    session
        .query_unpaged(
            "CREATE TABLE IF NOT EXISTS authorization_policy_expiry_due (\
                due_shard tinyint,\
                due_at timestamp,\
                tenant_id uuid,\
                app_id bigint,\
                user_id bigint,\
                policy_version bigint,\
                PRIMARY KEY ((due_shard), due_at, tenant_id, app_id, user_id, policy_version)\
            ) WITH CLUSTERING ORDER BY (due_at ASC)",
            &[],
        )
        .await?;
    session
        .query_unpaged(
            "CREATE TABLE IF NOT EXISTS authorization_policy_session_scope (\
                tenant_id uuid,\
                app_id bigint,\
                user_id bigint,\
                device_id bigint,\
                protocol_session_id bigint,\
                auth_session_id uuid,\
                PRIMARY KEY ((tenant_id, app_id, user_id), device_id, protocol_session_id, auth_session_id)\
            )",
            &[],
        )
        .await?;
    Ok(())
}

/// Maintain the exact-scope index used by the cross-partition repair worker.
pub(crate) async fn upsert_authorization_policy_session_scope(
    session: &Session,
    scope: &AuthSessionScope,
) -> Result<(), RepositoryError> {
    session
        .query_unpaged(
            "INSERT INTO authorization_policy_session_scope \
             (tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id) \
             VALUES (?, ?, ?, ?, ?, ?)",
            (
                scope.tenant_id,
                scope.app_id,
                scope.user_id,
                scope.device_id,
                scope.protocol_session_id,
                scope.auth_session_id,
            ),
        )
        .await?;
    Ok(())
}

pub(crate) async fn delete_authorization_policy_session_scope(
    session: &Session,
    scope: &AuthSessionScope,
) -> Result<(), RepositoryError> {
    session
        .query_unpaged(
            "DELETE FROM authorization_policy_session_scope \
             WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND device_id = ? \
             AND protocol_session_id = ? AND auth_session_id = ?",
            (
                scope.tenant_id,
                scope.app_id,
                scope.user_id,
                scope.device_id,
                scope.protocol_session_id,
                scope.auth_session_id,
            ),
        )
        .await?;
    Ok(())
}
