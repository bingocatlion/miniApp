//! Native PostgreSQL storage for authorization policy aggregates.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Integer, Nullable, Text};
use std::time::Duration;
use uuid::Uuid;

use super::tenant_tx::TenantTx;
use crate::db::DbPool;
use crate::repository::{
    AuthSessionOutboxEventKind, AuthSessionScope, AuthorizationPolicyEntity,
    AuthorizationPolicyEventOutboxEntity, AuthorizationPolicyEventOutboxRepository,
    AuthorizationPolicyEventOutboxStatus, AuthorizationPolicyExpiryClaim,
    AuthorizationPolicyExpiryProcessOutcome, AuthorizationPolicyExpiryRepository,
    AuthorizationPolicyRepository, AuthorizationPolicyScope, AuthorizationPolicyUpdateOutcome,
    RepositoryError,
};

#[derive(Debug, diesel::QueryableByName)]
struct PolicyEventOutboxRow {
    #[diesel(sql_type = Text)]
    event_id: String,
    #[diesel(sql_type = Text)]
    tenant_id: String,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = BigInt)]
    policy_version: i64,
    #[diesel(sql_type = Text)]
    status: String,
    #[diesel(sql_type = Integer)]
    retry_count: i32,
    #[diesel(sql_type = BigInt)]
    next_attempt_at_ms: i64,
    #[diesel(sql_type = Nullable<Text>)]
    lease_owner: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    lease_token: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    lease_expires_at_ms: Option<i64>,
    #[diesel(sql_type = Nullable<Text>)]
    last_error: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    delivered_at_ms: Option<i64>,
}

#[derive(Debug, diesel::QueryableByName)]
struct PolicyEventIdRow {
    #[diesel(sql_type = Text)]
    event_id: String,
}

#[derive(Debug, diesel::QueryableByName)]
struct PolicyRow {
    #[diesel(sql_type = Text)]
    tenant_id: String,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = Integer)]
    authorization_ttl_days: i32,
    #[diesel(sql_type = BigInt)]
    version: i64,
    #[diesel(sql_type = Text)]
    updated_at: String,
    #[diesel(sql_type = Text)]
    updated_by_session_id: String,
}

#[derive(Debug, diesel::QueryableByName)]
struct ExpiredSessionRow {
    #[diesel(sql_type = Text)]
    tenant_id: String,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = BigInt)]
    device_id: i64,
    #[diesel(sql_type = BigInt)]
    protocol_session_id: i64,
    #[diesel(sql_type = Text)]
    auth_session_id: String,
}

#[derive(Debug, diesel::QueryableByName)]
struct PolicyExpiryRow {
    #[diesel(sql_type = Text)]
    tenant_id: String,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = BigInt)]
    policy_version: i64,
    #[diesel(sql_type = BigInt)]
    due_at_ms: i64,
    #[diesel(sql_type = Nullable<Text>)]
    lease_owner: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    lease_token: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    lease_expires_at_ms: Option<i64>,
}

/// PostgreSQL repository for the complete policy/session/outbox aggregate.
pub struct PostgresAuthorizationPolicyRepository {
    pool: DbPool,
}

impl PostgresAuthorizationPolicyRepository {
    /// Create a PostgreSQL-native authorization policy repository.
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }

    /// Return the durable queue sharing this aggregate's transaction pool.
    pub fn policy_event_outbox_repository(
        &self,
    ) -> PostgresAuthorizationPolicyEventOutboxRepository {
        PostgresAuthorizationPolicyEventOutboxRepository {
            pool: self.pool.clone(),
        }
    }

    /// Return the native PostgreSQL queue for natural session expiry.
    pub fn policy_expiry_repository(&self) -> PostgresAuthorizationPolicyExpiryRepository {
        PostgresAuthorizationPolicyExpiryRepository {
            pool: self.pool.clone(),
        }
    }
}

/// PostgreSQL-native durable policy event delivery queue.
pub struct PostgresAuthorizationPolicyEventOutboxRepository {
    pool: DbPool,
}

/// PostgreSQL durable policy-scope expiry queue.
pub struct PostgresAuthorizationPolicyExpiryRepository {
    pool: DbPool,
}

#[async_trait]
impl AuthorizationPolicyExpiryRepository for PostgresAuthorizationPolicyExpiryRepository {
    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<AuthorizationPolicyExpiryClaim>, RepositoryError> {
        if lease_owner.trim().is_empty() || lease_duration.is_zero() || limit == 0 {
            return Err(RepositoryError::Validation(
                "invalid authorization policy expiry lease request".into(),
            ));
        }
        let pool = self.pool.clone();
        let owner = lease_owner.to_owned();
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection)?;
            let expires_at = now
                .checked_add_signed(
                    chrono::Duration::from_std(lease_duration)
                        .map_err(|error| RepositoryError::Validation(error.to_string()))?,
                )
                .ok_or_else(|| RepositoryError::Validation("expiry lease overflow".into()))?;
            connection.transaction::<_, RepositoryError, _>(|connection| {
                let candidates = diesel::sql_query(
                    "SELECT tenant_id::text AS tenant_id, app_id, user_id, policy_version, due_at_ms, \
                            lease_owner, lease_token::text AS lease_token, lease_expires_at_ms \
                     FROM authorization_policy_expiry \
                     WHERE (lease_token IS NULL AND due_at_ms <= $1) OR lease_expires_at_ms <= $1 \
                     ORDER BY due_at_ms, tenant_id, app_id, user_id FOR UPDATE SKIP LOCKED LIMIT $2",
                )
                .bind::<BigInt, _>(now.timestamp_millis())
                .bind::<BigInt, _>(limit as i64)
                .load::<PolicyExpiryRow>(connection)?;
                let mut claims = Vec::with_capacity(candidates.len());
                for candidate in candidates {
                    let token = Uuid::new_v4();
                    let changed = diesel::sql_query(
                        "UPDATE authorization_policy_expiry SET lease_owner = $1, lease_token = $2::uuid, lease_expires_at_ms = $3 \
                         WHERE tenant_id = $4::uuid AND app_id = $5 AND user_id = $6 AND policy_version = $7 \
                           AND ((lease_token IS NULL AND due_at_ms <= $8) OR lease_expires_at_ms <= $8)",
                    )
                    .bind::<Text, _>(&owner)
                    .bind::<Text, _>(token.to_string())
                    .bind::<BigInt, _>(expires_at.timestamp_millis())
                    .bind::<Text, _>(&candidate.tenant_id)
                    .bind::<BigInt, _>(candidate.app_id)
                    .bind::<BigInt, _>(candidate.user_id)
                    .bind::<BigInt, _>(candidate.policy_version)
                    .bind::<BigInt, _>(now.timestamp_millis())
                    .execute(connection)?;
                    if changed == 1 {
                        claims.push(AuthorizationPolicyExpiryClaim {
                            scope: AuthorizationPolicyScope {
                                tenant_id: Uuid::parse_str(&candidate.tenant_id)
                                    .map_err(|error| RepositoryError::Serialization(error.to_string()))?,
                                app_id: candidate.app_id,
                                user_id: candidate.user_id,
                            },
                            policy_version: candidate.policy_version,
                            due_at: datetime_from_millis(candidate.due_at_ms)?,
                            lease_owner: owner.clone(),
                            lease_token: token,
                            lease_expires_at: expires_at,
                        });
                    }
                }
                Ok(claims)
            })
        })
        .await
        .map_err(join_error)?
    }

    async fn process_claim(
        &self,
        claim: &AuthorizationPolicyExpiryClaim,
        now: DateTime<Utc>,
    ) -> Result<AuthorizationPolicyExpiryProcessOutcome, RepositoryError> {
        claim.validate()?;
        let pool = self.pool.clone();
        let claim = claim.clone();
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection)?;
            connection.transaction::<_, RepositoryError, _>(|connection| {
                process_policy_expiry_claim(connection, &claim, now)
            })
        })
        .await
        .map_err(join_error)?
    }
}

#[async_trait]
impl AuthorizationPolicyEventOutboxRepository for PostgresAuthorizationPolicyEventOutboxRepository {
    async fn list_by_policy(
        &self,
        scope: &AuthorizationPolicyScope,
        policy_version: i64,
    ) -> Result<Vec<AuthorizationPolicyEventOutboxEntity>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        if policy_version <= 0 {
            return Err(RepositoryError::Validation(
                "policy_version must be positive".into(),
            ));
        }
        let pool = self.pool.clone();
        let scope = scope.clone();
        tokio::task::spawn_blocking(move || {
            let mut c = pool.get()?; ensure_schema(&mut c)?;
            diesel::sql_query("SELECT event_id::text AS event_id, tenant_id::text AS tenant_id, app_id, user_id, policy_version, status, retry_count, next_attempt_at_ms, lease_owner, lease_token::text AS lease_token, lease_expires_at_ms, last_error, delivered_at_ms FROM authorization_policy_event_outbox WHERE tenant_id = $1::uuid AND app_id = $2 AND user_id = $3 AND policy_version = $4 ORDER BY event_id")
                .bind::<Text,_>(scope.tenant_id.to_string()).bind::<BigInt,_>(scope.app_id).bind::<BigInt,_>(scope.user_id).bind::<BigInt,_>(policy_version)
                .load::<PolicyEventOutboxRow>(&mut c)?.into_iter().map(policy_event_entity).collect()
        }).await.map_err(join_error)?
    }

    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<AuthorizationPolicyEventOutboxEntity>, RepositoryError> {
        if lease_owner.trim().is_empty() || limit == 0 || lease_duration.is_zero() {
            return Err(RepositoryError::Validation(
                "invalid policy event outbox lease request".into(),
            ));
        }
        let owner = lease_owner.to_string();
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut c = pool.get()?; ensure_schema(&mut c)?;
            let expires = now.checked_add_signed(chrono::Duration::from_std(lease_duration).map_err(|e| RepositoryError::Validation(e.to_string()))?).ok_or_else(|| RepositoryError::Validation("lease expiry overflow".into()))?;
            c.transaction::<_, RepositoryError, _>(|c| {
                let candidates = diesel::sql_query("SELECT event_id::text AS event_id FROM authorization_policy_event_outbox WHERE (status = 'pending' AND next_attempt_at_ms <= $1) OR (status = 'leased' AND lease_expires_at_ms <= $1) ORDER BY next_attempt_at_ms, event_id FOR UPDATE SKIP LOCKED LIMIT $2")
                    .bind::<BigInt,_>(now.timestamp_millis()).bind::<BigInt,_>(limit as i64).load::<PolicyEventIdRow>(c)?;
                let mut claimed = Vec::with_capacity(candidates.len());
                for candidate in candidates {
                    let lease_token = Uuid::new_v4();
                    let row = diesel::sql_query("UPDATE authorization_policy_event_outbox SET status = 'leased', lease_owner = $1, lease_token = $2::uuid, lease_expires_at_ms = $3, last_error = NULL WHERE event_id = $4::uuid RETURNING event_id::text AS event_id, tenant_id::text AS tenant_id, app_id, user_id, policy_version, status, retry_count, next_attempt_at_ms, lease_owner, lease_token::text AS lease_token, lease_expires_at_ms, last_error, delivered_at_ms")
                        .bind::<Text,_>(&owner).bind::<Text,_>(lease_token.to_string()).bind::<BigInt,_>(expires.timestamp_millis()).bind::<Text,_>(&candidate.event_id).get_result::<PolicyEventOutboxRow>(c)?;
                    claimed.push(policy_event_entity(row)?);
                }
                Ok(claimed)
            })
        }).await.map_err(join_error)?
    }

    async fn mark_delivery_failed(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        update_policy_event_lease(
            self.pool.clone(),
            event_id,
            lease_owner,
            lease_token,
            Some(error),
            Some(next_attempt_at),
            false,
        )
        .await
    }

    async fn mark_delivered(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), RepositoryError> {
        update_policy_event_lease(
            self.pool.clone(),
            event_id,
            lease_owner,
            lease_token,
            None,
            None,
            true,
        )
        .await
    }
}

#[async_trait]
impl AuthorizationPolicyRepository for PostgresAuthorizationPolicyRepository {
    /// Reads the migrated policy under RLS using the tenant from the validated session scope.
    async fn get(
        &self,
        scope: &AuthorizationPolicyScope,
    ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        let pool = self.pool.clone();
        let scope = scope.clone();
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            TenantTx::run(&mut connection, scope.tenant_id, |connection| {
                load_policy(connection, &scope)
            })
        })
        .await
        .map_err(join_error)?
    }

    async fn compare_and_set(
        &self,
        scope: &AuthorizationPolicyScope,
        expected_version: Option<i64>,
        authorization_ttl_days: i32,
        actor_session_id: Uuid,
    ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
        validate_update(scope, authorization_ttl_days, actor_session_id)?;
        let pool = self.pool.clone();
        let scope = scope.clone();
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection)?;
            connection.transaction::<_, RepositoryError, _>(|connection| {
                compare_and_set_in_transaction(
                    connection,
                    &scope,
                    expected_version,
                    authorization_ttl_days,
                    actor_session_id,
                )
            })
        })
        .await
        .map_err(join_error)?
    }

    async fn set_policy_and_revoke_expired_sessions(
        &self,
        scope: &AuthorizationPolicyScope,
        expected_version: Option<i64>,
        authorization_ttl_days: i32,
        actor_session_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<Option<AuthorizationPolicyUpdateOutcome>, RepositoryError> {
        validate_update(scope, authorization_ttl_days, actor_session_id)?;
        let pool = self.pool.clone();
        let scope = scope.clone();
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection)?;
            connection.transaction::<_, RepositoryError, _>(|connection| {
                set_policy_and_revoke_expired_sessions_in_transaction(
                    connection,
                    &scope,
                    expected_version,
                    authorization_ttl_days,
                    actor_session_id,
                    now,
                )
            })
        })
        .await
        .map_err(join_error)?
    }
}

fn ensure_schema(connection: &mut crate::db::DbConnection) -> Result<(), RepositoryError> {
    diesel::sql_query(
        "CREATE TABLE IF NOT EXISTS authorization_policies (\
            tenant_id UUID NOT NULL,\
            app_id BIGINT NOT NULL,\
            user_id BIGINT NOT NULL,\
            authorization_ttl_days INTEGER NOT NULL CHECK (authorization_ttl_days > 0),\
            version BIGINT NOT NULL CHECK (version > 0),\
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
            updated_by_session_id UUID NOT NULL,\
            PRIMARY KEY (tenant_id, app_id, user_id)\
        )",
    )
    .execute(connection)?;
    diesel::sql_query(
        "CREATE TABLE IF NOT EXISTS authorization_policy_audit (\
            event_id UUID PRIMARY KEY,\
            tenant_id UUID NOT NULL,\
            app_id BIGINT NOT NULL,\
            user_id BIGINT NOT NULL,\
            old_ttl_days INTEGER,\
            new_ttl_days INTEGER NOT NULL,\
            policy_version BIGINT NOT NULL,\
            actor_session_id UUID NOT NULL,\
            occurred_at TIMESTAMPTZ NOT NULL DEFAULT NOW()\
        )",
    )
    .execute(connection)?;
    diesel::sql_query(
        "CREATE TABLE IF NOT EXISTS authorization_policy_event_outbox (\
            event_id UUID PRIMARY KEY, tenant_id UUID NOT NULL, app_id BIGINT NOT NULL,\
            user_id BIGINT NOT NULL, policy_version BIGINT NOT NULL, status TEXT NOT NULL,\
            retry_count INTEGER NOT NULL DEFAULT 0, next_attempt_at_ms BIGINT NOT NULL,\
            lease_owner TEXT, lease_token UUID, lease_expires_at_ms BIGINT, last_error TEXT,\
            delivered_at_ms BIGINT, UNIQUE (tenant_id, app_id, user_id, policy_version)\
        )",
    )
    .execute(connection)?;
    diesel::sql_query("CREATE INDEX IF NOT EXISTS idx_authorization_policy_event_outbox_due ON authorization_policy_event_outbox (status, next_attempt_at_ms, lease_expires_at_ms)").execute(connection)?;
    diesel::sql_query(
        "CREATE TABLE IF NOT EXISTS authorization_policy_expiry (\
            tenant_id UUID NOT NULL, app_id BIGINT NOT NULL, user_id BIGINT NOT NULL,\
            policy_version BIGINT NOT NULL, due_at_ms BIGINT NOT NULL,\
            lease_owner TEXT, lease_token UUID, lease_expires_at_ms BIGINT,\
            PRIMARY KEY (tenant_id, app_id, user_id)\
        )",
    )
    .execute(connection)?;
    diesel::sql_query(
        "CREATE INDEX IF NOT EXISTS idx_authorization_policy_expiry_due \
         ON authorization_policy_expiry (due_at_ms, lease_expires_at_ms)",
    )
    .execute(connection)?;
    diesel::sql_query(
        "CREATE OR REPLACE FUNCTION refresh_authorization_policy_expiry() RETURNS trigger \
         LANGUAGE plpgsql SET search_path FROM CURRENT AS $$ \
         BEGIN \
           DELETE FROM authorization_policy_expiry WHERE tenant_id = NEW.tenant_id AND app_id = NEW.app_id AND user_id = NEW.user_id; \
           INSERT INTO authorization_policy_expiry (tenant_id, app_id, user_id, policy_version, due_at_ms) \
           SELECT p.tenant_id, p.app_id, p.user_id, p.version, \
                  FLOOR(EXTRACT(EPOCH FROM MIN(s.last_seen_at + p.authorization_ttl_days * INTERVAL '1 day')) * 1000)::bigint \
           FROM authorization_policies p JOIN public.auth_refresh_sessions s \
             ON s.tenant_id = p.tenant_id AND s.app_id = p.app_id AND s.user_id = p.user_id \
           WHERE p.tenant_id = NEW.tenant_id AND p.app_id = NEW.app_id AND p.user_id = NEW.user_id \
             AND s.revoked_at IS NULL AND s.expires_at > NOW() \
           GROUP BY p.tenant_id, p.app_id, p.user_id; \
           RETURN NEW; END $$",
    )
    .execute(connection)?;
    diesel::sql_query(
        "DROP TRIGGER IF EXISTS authorization_policy_expiry_after_session_write ON auth_refresh_sessions",
    )
    .execute(connection)?;
    diesel::sql_query(
        "CREATE TRIGGER authorization_policy_expiry_after_session_write \
         AFTER INSERT OR UPDATE OF last_seen_at ON auth_refresh_sessions \
         FOR EACH ROW EXECUTE FUNCTION refresh_authorization_policy_expiry()",
    )
    .execute(connection)?;
    Ok(())
}

fn validate_update(
    scope: &AuthorizationPolicyScope,
    authorization_ttl_days: i32,
    actor_session_id: Uuid,
) -> Result<(), RepositoryError> {
    scope.validate().map_err(RepositoryError::Validation)?;
    if authorization_ttl_days <= 0 {
        return Err(RepositoryError::Validation(
            "authorization_ttl_days must be positive".to_string(),
        ));
    }
    if actor_session_id.is_nil() {
        return Err(RepositoryError::Validation(
            "actor_session_id must not be nil".to_string(),
        ));
    }
    Ok(())
}

fn compare_and_set_in_transaction(
    connection: &mut crate::db::DbConnection,
    scope: &AuthorizationPolicyScope,
    expected_version: Option<i64>,
    authorization_ttl_days: i32,
    actor_session_id: Uuid,
) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
    let current = load_policy(connection, scope)?;
    if current.as_ref().map(|policy| policy.version) != expected_version {
        return Ok(None);
    }
    let changed = match expected_version {
        Some(version) => diesel::sql_query(
            "UPDATE authorization_policies \
             SET authorization_ttl_days = $1, version = $2, updated_at = NOW(), \
                 updated_by_session_id = $3::uuid \
             WHERE tenant_id = $4::uuid AND app_id = $5 AND user_id = $6 AND version = $7",
        )
        .bind::<Integer, _>(authorization_ttl_days)
        .bind::<BigInt, _>(version + 1)
        .bind::<Text, _>(actor_session_id.to_string())
        .bind::<Text, _>(scope.tenant_id.to_string())
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(version)
        .execute(connection)?,
        None => diesel::sql_query(
            "INSERT INTO authorization_policies \
             (tenant_id, app_id, user_id, authorization_ttl_days, version, updated_by_session_id) \
             VALUES ($1::uuid, $2, $3, $4, 1, $5::uuid)",
        )
        .bind::<Text, _>(scope.tenant_id.to_string())
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<Integer, _>(authorization_ttl_days)
        .bind::<Text, _>(actor_session_id.to_string())
        .execute(connection)?,
    };
    if changed != 1 {
        return Ok(None);
    }
    load_policy(connection, scope)?.map(Some).ok_or_else(|| {
        RepositoryError::Internal("authorization policy was not found after CAS write".to_string())
    })
}

fn set_policy_and_revoke_expired_sessions_in_transaction(
    connection: &mut crate::db::DbConnection,
    scope: &AuthorizationPolicyScope,
    expected_version: Option<i64>,
    authorization_ttl_days: i32,
    actor_session_id: Uuid,
    now: DateTime<Utc>,
) -> Result<Option<AuthorizationPolicyUpdateOutcome>, RepositoryError> {
    let old_policy = load_policy(connection, scope)?;
    if old_policy.as_ref().map(|policy| policy.version) != expected_version {
        return Ok(None);
    }
    let Some(policy) = compare_and_set_in_transaction(
        connection,
        scope,
        expected_version,
        authorization_ttl_days,
        actor_session_id,
    )?
    else {
        return Ok(None);
    };
    insert_audit(
        connection,
        scope,
        old_policy.as_ref(),
        &policy,
        actor_session_id,
        now,
    )?;
    insert_policy_event_intent(connection, &policy, now)?;
    let expired_sessions =
        load_expired_active_sessions(connection, scope, authorization_ttl_days, now)?;
    for session in &expired_sessions {
        revoke_exact_session(connection, session, now)?;
        for kind in [
            AuthSessionOutboxEventKind::DeviceLogout,
            AuthSessionOutboxEventKind::AuthorizationSessionRevoked,
        ] {
            insert_outbox_intent(connection, session, kind, now)?;
        }
    }
    reschedule_policy_expiry(connection, scope, policy.version)?;
    Ok(Some(AuthorizationPolicyUpdateOutcome {
        policy,
        revoked_sessions: expired_sessions,
    }))
}

fn insert_policy_event_intent(
    connection: &mut crate::db::DbConnection,
    policy: &AuthorizationPolicyEntity,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    diesel::sql_query("INSERT INTO authorization_policy_event_outbox (event_id, tenant_id, app_id, user_id, policy_version, status, retry_count, next_attempt_at_ms) VALUES ($1::uuid, $2::uuid, $3, $4, $5, 'pending', 0, $6)")
        .bind::<Text,_>(Uuid::new_v4().to_string())
        .bind::<Text,_>(policy.scope.tenant_id.to_string())
        .bind::<BigInt,_>(policy.scope.app_id)
        .bind::<BigInt,_>(policy.scope.user_id)
        .bind::<BigInt,_>(policy.version)
        .bind::<BigInt,_>(now.timestamp_millis())
        .execute(connection)?;
    Ok(())
}

fn process_policy_expiry_claim(
    connection: &mut crate::db::DbConnection,
    claim: &AuthorizationPolicyExpiryClaim,
    now: DateTime<Utc>,
) -> Result<AuthorizationPolicyExpiryProcessOutcome, RepositoryError> {
    let current = diesel::sql_query(
        "SELECT tenant_id::text AS tenant_id, app_id, user_id, policy_version, due_at_ms, \
                lease_owner, lease_token::text AS lease_token, lease_expires_at_ms \
         FROM authorization_policy_expiry WHERE tenant_id = $1::uuid AND app_id = $2 AND user_id = $3 \
           AND policy_version = $4 AND lease_owner = $5 AND lease_token = $6::uuid FOR UPDATE",
    )
    .bind::<Text, _>(claim.scope.tenant_id.to_string())
    .bind::<BigInt, _>(claim.scope.app_id)
    .bind::<BigInt, _>(claim.scope.user_id)
    .bind::<BigInt, _>(claim.policy_version)
    .bind::<Text, _>(&claim.lease_owner)
    .bind::<Text, _>(claim.lease_token.to_string())
    .get_result::<PolicyExpiryRow>(connection)
    .optional()?;
    if current.is_none() {
        return Err(RepositoryError::NotFound(
            "authorization policy expiry lease is stale or unavailable".into(),
        ));
    }
    let Some(policy) = load_policy(connection, &claim.scope)? else {
        delete_policy_expiry_claim(connection, claim)?;
        return Ok(AuthorizationPolicyExpiryProcessOutcome {
            revoked_sessions: Vec::new(),
            next_due_at: None,
        });
    };
    if policy.version != claim.policy_version {
        delete_policy_expiry_claim(connection, claim)?;
        return Ok(AuthorizationPolicyExpiryProcessOutcome {
            revoked_sessions: Vec::new(),
            next_due_at: None,
        });
    }
    let expired =
        load_expired_active_sessions(connection, &claim.scope, policy.authorization_ttl_days, now)?;
    for scope in &expired {
        revoke_exact_session(connection, scope, now)?;
        for kind in [
            AuthSessionOutboxEventKind::DeviceLogout,
            AuthSessionOutboxEventKind::AuthorizationSessionRevoked,
        ] {
            insert_outbox_intent(connection, scope, kind, now)?;
        }
    }
    let next_due_at = reschedule_claimed_policy_expiry(connection, claim, policy.version)?;
    Ok(AuthorizationPolicyExpiryProcessOutcome {
        revoked_sessions: expired,
        next_due_at,
    })
}

fn reschedule_policy_expiry(
    connection: &mut crate::db::DbConnection,
    scope: &AuthorizationPolicyScope,
    policy_version: i64,
) -> Result<Option<DateTime<Utc>>, RepositoryError> {
    diesel::sql_query(
        "DELETE FROM authorization_policy_expiry WHERE tenant_id = $1::uuid AND app_id = $2 AND user_id = $3",
    )
    .bind::<Text, _>(scope.tenant_id.to_string())
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .execute(connection)?;
    insert_policy_expiry(connection, scope, policy_version)
}

fn reschedule_claimed_policy_expiry(
    connection: &mut crate::db::DbConnection,
    claim: &AuthorizationPolicyExpiryClaim,
    policy_version: i64,
) -> Result<Option<DateTime<Utc>>, RepositoryError> {
    delete_policy_expiry_claim(connection, claim)?;
    insert_policy_expiry(connection, &claim.scope, policy_version)
}

fn delete_policy_expiry_claim(
    connection: &mut crate::db::DbConnection,
    claim: &AuthorizationPolicyExpiryClaim,
) -> Result<(), RepositoryError> {
    let changed = diesel::sql_query(
        "DELETE FROM authorization_policy_expiry WHERE tenant_id = $1::uuid AND app_id = $2 AND user_id = $3 \
         AND policy_version = $4 AND lease_owner = $5 AND lease_token = $6::uuid",
    )
    .bind::<Text, _>(claim.scope.tenant_id.to_string())
    .bind::<BigInt, _>(claim.scope.app_id)
    .bind::<BigInt, _>(claim.scope.user_id)
    .bind::<BigInt, _>(claim.policy_version)
    .bind::<Text, _>(&claim.lease_owner)
    .bind::<Text, _>(claim.lease_token.to_string())
    .execute(connection)?;
    if changed == 1 {
        Ok(())
    } else {
        Err(RepositoryError::NotFound(
            "authorization policy expiry lease is stale or unavailable".into(),
        ))
    }
}

#[derive(Debug, diesel::QueryableByName)]
struct ExpiryDueRow {
    #[diesel(sql_type = Nullable<BigInt>)]
    due_at_ms: Option<i64>,
}

fn insert_policy_expiry(
    connection: &mut crate::db::DbConnection,
    scope: &AuthorizationPolicyScope,
    policy_version: i64,
) -> Result<Option<DateTime<Utc>>, RepositoryError> {
    let policy = load_policy(connection, scope)?.ok_or_else(|| {
        RepositoryError::NotFound("authorization policy does not exist".to_string())
    })?;
    let due_at = diesel::sql_query(
        "SELECT FLOOR(EXTRACT(EPOCH FROM MIN(last_seen_at + $1::integer * INTERVAL '1 day')) * 1000)::bigint AS due_at_ms \
         FROM auth_refresh_sessions WHERE tenant_id = $2::uuid AND app_id = $3 AND user_id = $4 \
           AND revoked_at IS NULL AND expires_at > NOW()",
    )
    .bind::<Integer, _>(policy.authorization_ttl_days)
    .bind::<Text, _>(scope.tenant_id.to_string())
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .get_result::<ExpiryDueRow>(connection)?
    .due_at_ms;
    let Some(due_at) = due_at else {
        return Ok(None);
    };
    diesel::sql_query(
        "INSERT INTO authorization_policy_expiry (tenant_id, app_id, user_id, policy_version, due_at_ms) \
         VALUES ($1::uuid, $2, $3, $4, $5)",
    )
    .bind::<Text, _>(scope.tenant_id.to_string())
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(policy_version)
    .bind::<BigInt, _>(due_at)
    .execute(connection)?;
    datetime_from_millis(due_at).map(Some)
}

fn datetime_from_millis(value: i64) -> Result<DateTime<Utc>, RepositoryError> {
    DateTime::from_timestamp_millis(value)
        .ok_or_else(|| RepositoryError::Serialization("invalid policy expiry timestamp".into()))
}

fn insert_audit(
    connection: &mut crate::db::DbConnection,
    scope: &AuthorizationPolicyScope,
    old_policy: Option<&AuthorizationPolicyEntity>,
    policy: &AuthorizationPolicyEntity,
    actor_session_id: Uuid,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    use diesel::sql_types::Nullable;

    diesel::sql_query(
        "INSERT INTO authorization_policy_audit \
         (event_id, tenant_id, app_id, user_id, old_ttl_days, new_ttl_days, policy_version, \
          actor_session_id, occurred_at) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, $8::uuid, $9::timestamptz)",
    )
    .bind::<Text, _>(Uuid::new_v4().to_string())
    .bind::<Text, _>(scope.tenant_id.to_string())
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<Nullable<Integer>, _>(old_policy.map(|value| value.authorization_ttl_days))
    .bind::<Integer, _>(policy.authorization_ttl_days)
    .bind::<BigInt, _>(policy.version)
    .bind::<Text, _>(actor_session_id.to_string())
    .bind::<Text, _>(now.to_rfc3339())
    .execute(connection)?;
    Ok(())
}

fn load_expired_active_sessions(
    connection: &mut crate::db::DbConnection,
    scope: &AuthorizationPolicyScope,
    authorization_ttl_days: i32,
    now: DateTime<Utc>,
) -> Result<Vec<AuthSessionScope>, RepositoryError> {
    let rows = diesel::sql_query(
        "SELECT tenant_id::text AS tenant_id, app_id, user_id, device_id, protocol_session_id, \
                auth_session_id::text AS auth_session_id \
         FROM auth_refresh_sessions \
         WHERE tenant_id = $1::uuid AND app_id = $2 AND user_id = $3 \
           AND revoked_at IS NULL AND expires_at > $4::timestamptz \
           AND last_seen_at + ($5::integer * INTERVAL '1 day') <= $6::timestamptz \
         FOR UPDATE",
    )
    .bind::<Text, _>(scope.tenant_id.to_string())
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<Text, _>(now.to_rfc3339())
    .bind::<Integer, _>(authorization_ttl_days)
    .bind::<Text, _>(now.to_rfc3339())
    .load::<ExpiredSessionRow>(connection)?;
    rows.into_iter().map(expired_session_scope).collect()
}

fn expired_session_scope(row: ExpiredSessionRow) -> Result<AuthSessionScope, RepositoryError> {
    Ok(AuthSessionScope {
        tenant_id: Uuid::parse_str(&row.tenant_id)
            .map_err(|error| RepositoryError::Serialization(error.to_string()))?,
        app_id: row.app_id,
        user_id: row.user_id,
        device_id: row.device_id,
        protocol_session_id: row.protocol_session_id,
        auth_session_id: Uuid::parse_str(&row.auth_session_id)
            .map_err(|error| RepositoryError::Serialization(error.to_string()))?,
    })
}

fn revoke_exact_session(
    connection: &mut crate::db::DbConnection,
    scope: &AuthSessionScope,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    let changed = diesel::sql_query(
        "UPDATE auth_refresh_sessions SET revoked_at = $1::timestamptz \
         WHERE tenant_id = $2::uuid AND app_id = $3 AND user_id = $4 AND device_id = $5 \
           AND protocol_session_id = $6 AND auth_session_id = $7::uuid AND revoked_at IS NULL",
    )
    .bind::<Text, _>(now.to_rfc3339())
    .bind::<Text, _>(scope.tenant_id.to_string())
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(scope.device_id)
    .bind::<BigInt, _>(scope.protocol_session_id)
    .bind::<Text, _>(scope.auth_session_id.to_string())
    .execute(connection)?;
    if changed == 1 {
        Ok(())
    } else {
        Err(RepositoryError::Internal(
            "expired authorization session was not revoked".to_string(),
        ))
    }
}

fn insert_outbox_intent(
    connection: &mut crate::db::DbConnection,
    scope: &AuthSessionScope,
    kind: AuthSessionOutboxEventKind,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    let now_ms = now.timestamp_millis();
    diesel::sql_query(
        "INSERT INTO auth_session_outbox \
         (event_id, tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, \
          event_kind, payload_reason, status, retry_count, next_attempt_at_ms, created_at_ms) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7::uuid, $8, $9, 'pending', 0, $10, $11)",
    )
    .bind::<Text, _>(Uuid::new_v4().to_string())
    .bind::<Text, _>(scope.tenant_id.to_string())
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(scope.device_id)
    .bind::<BigInt, _>(scope.protocol_session_id)
    .bind::<Text, _>(scope.auth_session_id.to_string())
    .bind::<Text, _>(kind.as_str())
    .bind::<Text, _>("authorization_ttl_expired")
    .bind::<BigInt, _>(now_ms)
    .bind::<BigInt, _>(now_ms)
    .execute(connection)?;
    Ok(())
}

fn load_policy(
    connection: &mut crate::db::DbConnection,
    scope: &AuthorizationPolicyScope,
) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
    let row = diesel::sql_query(
        "SELECT tenant_id::text AS tenant_id, app_id, user_id, authorization_ttl_days, version, \
                to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS updated_at, \
                updated_by_session_id::text AS updated_by_session_id \
         FROM authorization_policies WHERE tenant_id = $1::uuid AND app_id = $2 AND user_id = $3",
    )
    .bind::<Text, _>(scope.tenant_id.to_string())
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .get_result::<PolicyRow>(connection)
    .optional()?;
    row.map(policy_entity).transpose()
}

fn policy_entity(row: PolicyRow) -> Result<AuthorizationPolicyEntity, RepositoryError> {
    let updated_at = DateTime::parse_from_rfc3339(&row.updated_at)
        .map(|value| value.with_timezone(&Utc))
        .map_err(|error| RepositoryError::Serialization(error.to_string()))?;
    Ok(AuthorizationPolicyEntity {
        scope: AuthorizationPolicyScope {
            tenant_id: Uuid::parse_str(&row.tenant_id)
                .map_err(|error| RepositoryError::Serialization(error.to_string()))?,
            app_id: row.app_id,
            user_id: row.user_id,
        },
        authorization_ttl_days: row.authorization_ttl_days,
        version: row.version,
        updated_at,
        updated_by_session_id: Uuid::parse_str(&row.updated_by_session_id)
            .map_err(|error| RepositoryError::Serialization(error.to_string()))?,
    })
}

fn policy_event_entity(
    row: PolicyEventOutboxRow,
) -> Result<AuthorizationPolicyEventOutboxEntity, RepositoryError> {
    let timestamp = |millis: i64| {
        DateTime::from_timestamp_millis(millis)
            .ok_or_else(|| RepositoryError::Serialization("invalid policy event timestamp".into()))
    };
    Ok(AuthorizationPolicyEventOutboxEntity {
        event_id: Uuid::parse_str(&row.event_id)
            .map_err(|e| RepositoryError::Serialization(e.to_string()))?,
        scope: AuthorizationPolicyScope {
            tenant_id: Uuid::parse_str(&row.tenant_id)
                .map_err(|e| RepositoryError::Serialization(e.to_string()))?,
            app_id: row.app_id,
            user_id: row.user_id,
        },
        policy_version: row.policy_version,
        status: AuthorizationPolicyEventOutboxStatus::parse(&row.status)?,
        retry_count: row
            .retry_count
            .try_into()
            .map_err(|_| RepositoryError::Serialization("invalid retry count".into()))?,
        next_attempt_at: timestamp(row.next_attempt_at_ms)?,
        lease_owner: row.lease_owner,
        lease_token: row
            .lease_token
            .map(|v| Uuid::parse_str(&v).map_err(|e| RepositoryError::Serialization(e.to_string())))
            .transpose()?,
        lease_expires_at: row.lease_expires_at_ms.map(timestamp).transpose()?,
        last_error: row.last_error,
        delivered_at: row.delivered_at_ms.map(timestamp).transpose()?,
    })
}

async fn update_policy_event_lease(
    pool: DbPool,
    event_id: Uuid,
    owner: &str,
    token: &str,
    error: Option<&str>,
    next: Option<DateTime<Utc>>,
    delivered: bool,
) -> Result<(), RepositoryError> {
    if owner.trim().is_empty() || Uuid::parse_str(token).is_err() {
        return Err(RepositoryError::Validation(
            "invalid policy event outbox lease capability".into(),
        ));
    }
    let owner = owner.to_string();
    let token = token.to_string();
    let error = error.map(str::to_string);
    tokio::task::spawn_blocking(move || {
        let mut c = pool.get()?; ensure_schema(&mut c)?;
        if delivered {
            let changed = diesel::sql_query("UPDATE authorization_policy_event_outbox SET status = 'delivered', delivered_at_ms = $1, lease_owner = NULL, lease_token = NULL, lease_expires_at_ms = NULL WHERE event_id = $2::uuid AND status = 'leased' AND lease_owner = $3 AND lease_token = $4::uuid")
                .bind::<BigInt,_>(Utc::now().timestamp_millis()).bind::<Text,_>(event_id.to_string()).bind::<Text,_>(&owner).bind::<Text,_>(&token).execute(&mut c)?;
            if changed == 1 { Ok(()) } else { Err(RepositoryError::NotFound("policy event outbox lease is stale or unavailable".into())) }
        } else {
            let next = next.ok_or_else(|| RepositoryError::Validation("retry time is required".into()))?;
            let row = diesel::sql_query("UPDATE authorization_policy_event_outbox SET status = 'pending', retry_count = authorization_policy_event_outbox.retry_count + 1, next_attempt_at_ms = $1, lease_owner = NULL, lease_token = NULL, lease_expires_at_ms = NULL, last_error = $2 WHERE event_id = $3::uuid AND status = 'leased' AND lease_owner = $4 AND lease_token = $5::uuid RETURNING event_id::text AS event_id, tenant_id::text AS tenant_id, app_id, user_id, policy_version, status, retry_count, next_attempt_at_ms, lease_owner, lease_token::text AS lease_token, lease_expires_at_ms, last_error, delivered_at_ms")
                .bind::<BigInt,_>(next.timestamp_millis()).bind::<Text,_>(error.unwrap_or_default()).bind::<Text,_>(event_id.to_string()).bind::<Text,_>(&owner).bind::<Text,_>(&token).get_result::<PolicyEventOutboxRow>(&mut c)
                .optional()?;
            let row = row.ok_or_else(|| RepositoryError::NotFound("policy event outbox lease is stale or unavailable".into()))?;
            let event = policy_event_entity(row)?;
            if event.retry_count == 0 || event.last_error.is_none() || event.lease_token.is_some() {
                return Err(RepositoryError::Internal(
                    "policy event retry state was not durably persisted".into(),
                ));
            }
            Ok(())
        }
    }).await.map_err(join_error)?
}

fn join_error(error: tokio::task::JoinError) -> RepositoryError {
    RepositoryError::Internal(error.to_string())
}
