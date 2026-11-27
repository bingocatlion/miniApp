//! ScyllaDB auth refresh session repository.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures_util::TryStreamExt;
use scylla::client::session::Session;
use scylla::statement::{unprepared::Statement, Consistency};
use scylla::SerializeRow;
use std::collections::BTreeSet;
use std::sync::Arc;
use tokio::sync::OnceCell;
use uuid::Uuid;

use super::authorization_policy::{
    authorization_policy_denies_session, delete_authorization_policy_session_scope,
    ensure_authorization_policy_schema, upsert_authorization_policy_session_scope,
    ScyllaAuthorizationPolicyExpiryRepository,
};

use crate::repository::{
    auth_refresh_session_repository_slow_query_threshold,
    log_auth_refresh_session_repository_slow_operation, AuthRefreshSessionEntity,
    AuthRefreshSessionFilter, AuthRefreshSessionRepository, AuthSessionScope,
    AuthorizationPolicyScope, DevicePushTokenScope, NewAuthRefreshSessionEntity, PagedResult,
    Pagination, RepositoryError,
};

pub(crate) const SESSION_ROW_KIND: &str = "session";
/// Aggregate rows use a non-null event key so strict Scylla materialized views
/// can index event rows without allowing nullable primary-key columns.
pub(crate) const SESSION_EVENT_ID: Uuid = Uuid::nil();

pub(crate) async fn ensure_auth_session_aggregate_schema(
    session: &Session,
) -> Result<(), RepositoryError> {
    session
        .query_unpaged(
            "CREATE TABLE IF NOT EXISTS auth_session_aggregate (\
                tenant_id uuid,\
                app_id bigint,\
                user_id bigint,\
                device_id bigint,\
                protocol_session_id bigint,\
                auth_session_id uuid,\
                row_kind text,\
                token_hash text,\
                token_prefix text,\
                ip text,\
                user_agent text,\
                platform_id text,\
                created_at timestamp,\
                last_seen_at timestamp,\
                expires_at timestamp,\
                revoked_at timestamp,\
                active boolean,\
                event_id uuid,\
                event_kind text,\
                payload_reason text,\
                status text,\
                retry_count int,\
                next_attempt_at timestamp,\
                lease_owner text,\
                lease_token uuid,\
                lease_expires_at timestamp,\
                last_error text,\
                event_created_at timestamp,\
                delivered_at timestamp,\
                due_shard tinyint,\
                due_at timestamp,\
                PRIMARY KEY ((tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id), row_kind, due_shard, event_id)\
            )",
            &[],
        )
        .await?;
    session
        .query_unpaged(
            "CREATE MATERIALIZED VIEW IF NOT EXISTS auth_session_aggregate_by_event AS \
             SELECT * FROM auth_session_aggregate \
             WHERE event_id IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL \
             AND user_id IS NOT NULL AND device_id IS NOT NULL AND protocol_session_id IS NOT NULL \
             AND auth_session_id IS NOT NULL AND row_kind IS NOT NULL AND due_shard IS NOT NULL \
             PRIMARY KEY ((app_id, event_id), tenant_id, user_id, device_id, protocol_session_id, auth_session_id, row_kind, due_shard)",
            &[],
        )
        .await?;
    session
        .query_unpaged(
            "CREATE MATERIALIZED VIEW IF NOT EXISTS auth_session_aggregate_due AS \
             SELECT * FROM auth_session_aggregate \
             WHERE event_id IS NOT NULL AND due_shard IS NOT NULL AND due_at IS NOT NULL AND tenant_id IS NOT NULL \
             AND app_id IS NOT NULL AND user_id IS NOT NULL AND device_id IS NOT NULL \
             AND protocol_session_id IS NOT NULL AND auth_session_id IS NOT NULL AND row_kind IS NOT NULL \
             PRIMARY KEY ((due_shard), due_at, tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, row_kind, event_id)",
            &[],
        )
        .await?;
    Ok(())
}

type RefreshRow = (
    String,
    Uuid,
    i64,
    i64,
    i64,
    i64,
    Uuid,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    DateTime<Utc>,
    DateTime<Utc>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
);

/// Aggregate session write parameters exceed Scylla's tuple implementation limit.
#[derive(SerializeRow)]
#[scylla(crate = scylla)]
struct AggregateSessionRow<'a> {
    tenant_id: Uuid,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    protocol_session_id: i64,
    auth_session_id: Uuid,
    row_kind: &'a str,
    due_shard: i8,
    event_id: Uuid,
    token_hash: &'a str,
    token_prefix: &'a str,
    ip: Option<&'a str>,
    user_agent: Option<&'a str>,
    platform_id: Option<&'a str>,
    created_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    revoked_at: Option<DateTime<Utc>>,
    active: bool,
}

/// ScyllaDB-backed auth refresh session repository.
pub struct ScyllaAuthRefreshSessionRepository {
    session: Arc<Session>,
    device_owner_view_ready: OnceCell<()>,
}

impl ScyllaAuthRefreshSessionRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self {
            session,
            device_owner_view_ready: OnceCell::new(),
        }
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_auth_refresh_session_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            auth_refresh_session_repository_slow_query_threshold(),
        );
        result
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        ensure_auth_session_aggregate_schema(self.session.as_ref()).await?;
        // Authorization reads consult the policy partition. Create it together
        // with session storage so an unset policy remains an allowed state.
        ensure_authorization_policy_schema(self.session.as_ref()).await?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS auth_refresh_sessions (\
                    token_hash text PRIMARY KEY,\
                    tenant_id uuid,\
                    app_id bigint,\
                    user_id bigint,\
                    device_id bigint,\
                    protocol_session_id bigint,\
                    auth_session_id uuid,\
                    token_prefix text,\
                    ip text,\
                    user_agent text,\
                    platform_id text,\
                    created_at timestamp,\
                    last_seen_at timestamp,\
                    expires_at timestamp,\
                    revoked_at timestamp\
                )",
                &[],
            )
            .await?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS auth_refresh_sessions_by_scope (\
                    tenant_id uuid,\
                    app_id bigint,\
                    user_id bigint,\
                    device_id bigint,\
                    protocol_session_id bigint,\
                    auth_session_id uuid,\
                    token_hash text,\
                    token_prefix text,\
                    ip text,\
                    user_agent text,\
                    platform_id text,\
                    created_at timestamp,\
                    last_seen_at timestamp,\
                    expires_at timestamp,\
                    revoked_at timestamp,\
                    PRIMARY KEY ((tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id))\
                )",
                &[],
            )
            .await?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS auth_refresh_sessions_by_user (\
                    user_id bigint,\
                    token_hash text,\
                    PRIMARY KEY ((user_id), token_hash)\
                )",
                &[],
            )
            .await?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS auth_refresh_sessions_all (\
                    bucket tinyint,\
                    token_hash text,\
                    PRIMARY KEY ((bucket), token_hash)\
                )",
                &[],
            )
            .await?;
        Ok(())
    }

    async fn load_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT token_hash, tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, token_prefix, ip, user_agent, platform_id, created_at, last_seen_at, expires_at, revoked_at \
                 FROM auth_refresh_sessions WHERE token_hash = ?",
                (token_hash,),
            )
            .await?;
        let rows = result
            .into_rows_result()
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        rows.maybe_first_row::<RefreshRow>()
            .map_err(|err| RepositoryError::Query(err.to_string()))?
            .map(row_to_entity)
            .transpose()
    }

    /// Load an exact session through the scope partition, never by scanning.
    async fn load_by_scope(
        &self,
        scope: &AuthSessionScope,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT token_hash, tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, token_prefix, ip, user_agent, platform_id, created_at, last_seen_at, expires_at, revoked_at \
                 FROM auth_session_aggregate \
                 WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND device_id = ? AND protocol_session_id = ? AND auth_session_id = ? AND row_kind = ? AND due_shard = ? AND event_id = ?",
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
        let rows = result
            .into_rows_result()
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        rows.maybe_first_row::<RefreshRow>()
            .map_err(|err| RepositoryError::Query(err.to_string()))?
            .map(row_to_entity)
            .transpose()
    }

    /// Check the same activity and policy fences for both the caller and sibling accounts.
    async fn load_active_by_scope(
        &self,
        scope: &AuthSessionScope,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
        let Some(session) = self.load_by_scope(scope).await? else {
            return Ok(None);
        };
        let now = Utc::now();
        if session.revoked_at.is_some()
            || session.expires_at <= now
            || authorization_policy_denies_session(
                self.session.as_ref(),
                scope,
                session.last_seen_at,
                now,
            )
            .await?
        {
            return Ok(None);
        }
        Ok(Some(session))
    }

    /// Accept owner proofs once the device view has finished rebuilding on the known replicas.
    async fn check_device_owner_view(&self) -> Result<(), RepositoryError> {
        let keyspace = self.session.get_keyspace().ok_or_else(|| {
            RepositoryError::Configuration("Scylla device owner lookup requires a keyspace".into())
        })?;
        let topology = self.session.get_cluster_state();
        let mut status_query = Statement::new(
            "SELECT host_id, status FROM system_distributed.view_build_status \
             WHERE keyspace_name = ? AND view_name = ?",
        );
        // The system keyspace has RF 3 even on a supported single-node cluster.
        // The host IDs below still require a positive readiness record for every node.
        status_query.set_consistency(Consistency::LocalOne);
        let result = self
            .session
            .query_unpaged(
                status_query,
                (keyspace.as_str(), "auth_session_aggregate_by_device"),
            )
            .await?
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?;
        let mut ready = BTreeSet::new();
        for row in result
            .rows::<(Uuid, String)>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
        {
            let (host_id, status) =
                row.map_err(|error| RepositoryError::Query(error.to_string()))?;
            if status == "SUCCESS" {
                ready.insert(host_id);
            }
        }
        let nodes = topology.get_nodes_info();
        if nodes.is_empty() || nodes.iter().any(|node| !ready.contains(&node.host_id)) {
            return Err(RepositoryError::Configuration(
                "Scylla device owner index is still building".into(),
            ));
        }
        Ok(())
    }

    /// Issue active sibling IDs from one tenant, app and device partition.
    pub(crate) async fn active_device_push_owner_ids(
        &self,
        caller: &AuthSessionScope,
    ) -> Result<Option<Vec<i64>>, RepositoryError> {
        self.observe_slow_query(
            "auth_refresh_session_repository.scylladb.active_device_push_owner_ids",
            async {
                caller.validate().map_err(RepositoryError::Validation)?;
                self.init_schema().await?;
                if self.load_active_by_scope(caller).await?.is_none() {
                    return Ok(None);
                }
                self.device_owner_view_ready
                    .get_or_try_init(|| self.check_device_owner_view())
                    .await?;
                let mut candidates = self
                    .session
                    .query_iter(
                        "SELECT user_id, protocol_session_id, auth_session_id \
                     FROM auth_session_aggregate_by_device \
                     WHERE tenant_id = ? AND app_id = ? AND device_id = ? AND row_kind = ?",
                        (
                            caller.tenant_id,
                            caller.app_id,
                            caller.device_id,
                            SESSION_ROW_KIND,
                        ),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?
                    .rows_stream::<(i64, i64, Uuid)>()
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;

                let mut owners = BTreeSet::new();
                while let Some((user_id, protocol_session_id, auth_session_id)) = candidates
                    .try_next()
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?
                {
                    if user_id == caller.user_id || owners.contains(&user_id) {
                        continue;
                    }
                    let scope = AuthSessionScope {
                        user_id,
                        protocol_session_id,
                        auth_session_id,
                        ..caller.clone()
                    };
                    if self.load_active_by_scope(&scope).await?.is_some() {
                        owners.insert(user_id);
                    }
                }
                Ok(Some(owners.into_iter().collect()))
            },
        )
        .await
    }

    async fn load_all(&self) -> Result<Vec<AuthRefreshSessionEntity>, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT token_hash FROM auth_refresh_sessions_all WHERE bucket = ?",
                (0i8,),
            )
            .await?;
        let rows = result
            .into_rows_result()
            .map_err(|err| RepositoryError::Query(err.to_string()))?;
        let mut items = Vec::new();
        for row in rows
            .rows::<(String,)>()
            .map_err(|err| RepositoryError::Query(err.to_string()))?
        {
            let (token_hash,) = row.map_err(|err| RepositoryError::Query(err.to_string()))?;
            if let Some(entity) = self.load_by_hash(&token_hash).await? {
                items.push(entity);
            }
        }
        Ok(items)
    }
}

#[async_trait]
impl AuthRefreshSessionRepository for ScyllaAuthRefreshSessionRepository {
    async fn upsert(
        &self,
        session: NewAuthRefreshSessionEntity,
    ) -> Result<AuthRefreshSessionEntity, RepositoryError> {
        self.observe_slow_query(
            "auth_refresh_session_repository.scylladb.upsert",
            async move {
                self.init_schema().await?;
                let now = Utc::now();
                let existing = self.load_by_hash(&session.token_hash).await?;
                if let Some(previous) = existing.as_ref() {
                    if previous.tenant_id != session.tenant_id
                        || previous.app_id != session.app_id
                        || previous.user_id != session.user_id
                        || previous.device_id != session.device_id
                        || previous.protocol_session_id != session.protocol_session_id
                        || previous.auth_session_id != session.auth_session_id
                    {
                        self.delete_scope_entity(previous).await?;
                        delete_authorization_policy_session_scope(
                            self.session.as_ref(),
                            &AuthSessionScope {
                                tenant_id: previous.tenant_id,
                                app_id: previous.app_id,
                                user_id: previous.user_id,
                                device_id: previous.device_id,
                                protocol_session_id: previous.protocol_session_id,
                                auth_session_id: previous.auth_session_id,
                            },
                        )
                        .await?;
                    }
                }
                let entity = AuthRefreshSessionEntity {
                    tenant_id: session.tenant_id,
                    app_id: session.app_id,
                    user_id: session.user_id,
                    device_id: session.device_id,
                    protocol_session_id: session.protocol_session_id,
                    auth_session_id: session.auth_session_id,
                    token_hash: session.token_hash,
                    token_prefix: session.token_prefix,
                    user_agent: session.user_agent,
                    platform_id: session.platform_id,
                    ip: session.ip,
                    created_at: existing.as_ref().map(|item| item.created_at).unwrap_or(now),
                    last_seen_at: now,
                    expires_at: session.expires_at,
                    revoked_at: None,
                };
                self.session
                    .query_unpaged(
                        "INSERT INTO auth_refresh_sessions \
                         (token_hash, tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, token_prefix, ip, user_agent, platform_id, created_at, last_seen_at, expires_at, revoked_at) \
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                        (
                            entity.token_hash.as_str(),
                            entity.tenant_id,
                            entity.app_id,
                            entity.user_id,
                            entity.device_id,
                            entity.protocol_session_id,
                            entity.auth_session_id,
                            entity.token_prefix.as_str(),
                            entity.ip.as_deref(),
                            entity.user_agent.as_deref(),
                            entity.platform_id.as_deref(),
                            entity.created_at,
                            entity.last_seen_at,
                            entity.expires_at,
                            entity.revoked_at,
                        ),
                    )
                    .await?;
                self.upsert_scope_entity(&entity).await?;
                self.upsert_aggregate_session(&entity).await?;
                upsert_authorization_policy_session_scope(
                    self.session.as_ref(),
                    &AuthSessionScope {
                        tenant_id: entity.tenant_id,
                        app_id: entity.app_id,
                        user_id: entity.user_id,
                        device_id: entity.device_id,
                        protocol_session_id: entity.protocol_session_id,
                        auth_session_id: entity.auth_session_id,
                    },
                )
                .await?;
                self.session
                    .query_unpaged(
                        "INSERT INTO auth_refresh_sessions_by_user (user_id, token_hash) VALUES (?, ?)",
                        (entity.user_id, entity.token_hash.as_str()),
                    )
                    .await?;
                self.session
                    .query_unpaged(
                        "INSERT INTO auth_refresh_sessions_all (bucket, token_hash) VALUES (?, ?)",
                        (0i8, entity.token_hash.as_str()),
                    )
                    .await?;
                ScyllaAuthorizationPolicyExpiryRepository::new(self.session.clone())
                    .reschedule_scope(
                        &AuthorizationPolicyScope {
                            tenant_id: entity.tenant_id,
                            app_id: entity.app_id,
                            user_id: entity.user_id,
                        },
                        now,
                    )
                    .await?;
                Ok(entity)
            },
        )
        .await
    }

    async fn touch(&self, token_hash: &str) -> Result<bool, RepositoryError> {
        self.observe_slow_query(
            "auth_refresh_session_repository.scylladb.touch",
            async move {
                self.init_schema().await?;
                let Some(token_projection) = self.load_by_hash(token_hash).await? else {
                    return Ok(false);
                };
                // The aggregate scope row is the revocation authority. Hash rows
                // are rebuildable locators and must not reactivate a logout.
                let scope = AuthSessionScope {
                    tenant_id: token_projection.tenant_id,
                    app_id: token_projection.app_id,
                    user_id: token_projection.user_id,
                    device_id: token_projection.device_id,
                    protocol_session_id: token_projection.protocol_session_id,
                    auth_session_id: token_projection.auth_session_id,
                };
                let Some(mut entity) = self.load_by_scope(&scope).await? else {
                    return Err(RepositoryError::Query(
                        "refresh token projection references a missing authoritative session"
                            .to_string(),
                    ));
                };
                if entity.revoked_at.is_some() || entity.expires_at <= Utc::now() {
                    return Ok(false);
                }
                entity.last_seen_at = Utc::now();
                let policy_scope = AuthorizationPolicyScope {
                    tenant_id: entity.tenant_id,
                    app_id: entity.app_id,
                    user_id: entity.user_id,
                };
                self.upsert_entity(entity).await?;
                ScyllaAuthorizationPolicyExpiryRepository::new(self.session.clone())
                    .reschedule_scope(&policy_scope, Utc::now())
                    .await?;
                Ok(true)
            },
        )
        .await
    }

    async fn revoke_by_hash(&self, token_hash: &str) -> Result<bool, RepositoryError> {
        self.observe_slow_query(
            "auth_refresh_session_repository.scylladb.revoke_by_hash",
            async move {
                self.init_schema().await?;
                let Some(mut entity) = self.load_by_hash(token_hash).await? else {
                    return Ok(false);
                };
                self.revoke_loaded_entity(&mut entity).await
            },
        )
        .await
    }

    async fn revoke_for_user(&self, user_id: i64) -> Result<usize, RepositoryError> {
        self.observe_slow_query(
            "auth_refresh_session_repository.scylladb.revoke_for_user",
            async move {
                self.init_schema().await?;
                let result = self
                    .session
                    .query_unpaged(
                        "SELECT token_hash FROM auth_refresh_sessions_by_user WHERE user_id = ?",
                        (user_id,),
                    )
                    .await?;
                let rows = result
                    .into_rows_result()
                    .map_err(|err| RepositoryError::Query(err.to_string()))?;
                let mut revoked = 0usize;
                for row in rows
                    .rows::<(String,)>()
                    .map_err(|err| RepositoryError::Query(err.to_string()))?
                {
                    let (token_hash,) =
                        row.map_err(|err| RepositoryError::Query(err.to_string()))?;
                    let Some(mut entity) = self.load_by_hash(&token_hash).await? else {
                        continue;
                    };
                    if self.revoke_loaded_entity(&mut entity).await? {
                        revoked += 1;
                    }
                }
                Ok(revoked)
            },
        )
        .await
    }

    async fn find_active_by_scope(
        &self,
        scope: &AuthSessionScope,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
        self.observe_slow_query(
            "auth_refresh_session_repository.scylladb.find_active_by_scope",
            async move {
                scope.validate().map_err(RepositoryError::Validation)?;
                self.init_schema().await?;
                self.load_active_by_scope(scope).await
            },
        )
        .await
    }

    async fn validate_active(&self, scope: &AuthSessionScope) -> Result<bool, RepositoryError> {
        Ok(self.find_active_by_scope(scope).await?.is_some())
    }

    /// Resolves replacement sessions through the scoped device view and rechecks the primary row.
    async fn has_active_device_owner(
        &self,
        scope: &DevicePushTokenScope,
    ) -> Result<bool, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        self.init_schema().await?;
        self.device_owner_view_ready
            .get_or_try_init(|| self.check_device_owner_view())
            .await?;
        let mut candidates = self.session
            .query_iter(
                "SELECT protocol_session_id, auth_session_id
                 FROM auth_session_aggregate_by_device
                 WHERE tenant_id = ? AND app_id = ? AND device_id = ? AND row_kind = ? AND user_id = ?",
                (scope.tenant_id, scope.app_id, scope.device_id, SESSION_ROW_KIND, scope.user_id),
            )
            .await
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .rows_stream::<(i64, Uuid)>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?;
        while let Some((protocol_session_id, auth_session_id)) = candidates
            .try_next()
            .await
            .map_err(|error| RepositoryError::Query(error.to_string()))?
        {
            let candidate = AuthSessionScope {
                tenant_id: scope.tenant_id,
                app_id: scope.app_id,
                user_id: scope.user_id,
                device_id: scope.device_id,
                protocol_session_id,
                auth_session_id,
            };
            if self.load_active_by_scope(&candidate).await?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn revoke_current_session(
        &self,
        scope: &AuthSessionScope,
        _reason: &str,
    ) -> Result<bool, RepositoryError> {
        self.observe_slow_query(
            "auth_refresh_session_repository.scylladb.revoke_current_session",
            async move {
                scope.validate().map_err(RepositoryError::Validation)?;
                self.init_schema().await?;
                let Some(mut entity) = self.load_by_scope(scope).await? else {
                    return Ok(false);
                };
                if entity.revoked_at.is_some() || entity.expires_at <= Utc::now() {
                    return Ok(false);
                }

                // LWT serializes the transition for this exact scope. The
                // same condition is applied to the canonical row below.
                let now = Utc::now();
                let applied = self.apply_scope_revoke(scope, now).await?;
                if !applied {
                    return Ok(false);
                }
                entity.revoked_at = Some(now);
                self.upsert_aggregate_session(&entity).await?;
                self.apply_hash_revoke(&entity.token_hash, now).await?;
                Ok(true)
            },
        )
        .await
    }

    async fn get_by_token_prefix(
        &self,
        token_prefix: &str,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
        self.observe_slow_query(
            "auth_refresh_session_repository.scylladb.get_by_token_prefix",
            async move {
                self.init_schema().await?;
                let mut items = self
                    .load_all()
                    .await?
                    .into_iter()
                    .filter(|item| {
                        item.token_prefix == token_prefix
                            || item.token_hash.starts_with(token_prefix)
                    })
                    .collect::<Vec<_>>();
                if items.len() > 1 {
                    return Err(RepositoryError::Query(
                        "refresh session identifier is ambiguous".to_string(),
                    ));
                }
                Ok(items.pop())
            },
        )
        .await
    }

    async fn list(
        &self,
        filter: AuthRefreshSessionFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<AuthRefreshSessionEntity>, RepositoryError> {
        self.observe_slow_query(
            "auth_refresh_session_repository.scylladb.list",
            async move {
                self.init_schema().await?;
                let mut items = self.load_all().await?;
                apply_filter(&mut items, filter);
                items.sort_by(|a, b| {
                    b.last_seen_at
                        .cmp(&a.last_seen_at)
                        .then(b.created_at.cmp(&a.created_at))
                });
                let page = pagination.page.max(1);
                let page_size = pagination.page_size.max(1);
                let total = items.len() as i64;
                let items = items
                    .into_iter()
                    .skip(((page - 1) * page_size) as usize)
                    .take(page_size as usize)
                    .collect();
                Ok(PagedResult::new(
                    items,
                    total,
                    &Pagination::new(page, page_size),
                ))
            },
        )
        .await
    }
}

impl ScyllaAuthRefreshSessionRepository {
    async fn revoke_loaded_entity(
        &self,
        entity: &mut AuthRefreshSessionEntity,
    ) -> Result<bool, RepositoryError> {
        if entity.revoked_at.is_some() {
            return Ok(false);
        }
        entity.revoked_at = Some(Utc::now());
        self.upsert_entity(entity.clone()).await?;
        Ok(true)
    }

    async fn upsert_entity(&self, entity: AuthRefreshSessionEntity) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "INSERT INTO auth_refresh_sessions \
                 (token_hash, tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, token_prefix, ip, user_agent, platform_id, created_at, last_seen_at, expires_at, revoked_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                (
                    entity.token_hash.as_str(),
                    entity.tenant_id,
                    entity.app_id,
                    entity.user_id,
                    entity.device_id,
                    entity.protocol_session_id,
                    entity.auth_session_id,
                    entity.token_prefix.as_str(),
                    entity.ip.as_deref(),
                    entity.user_agent.as_deref(),
                    entity.platform_id.as_deref(),
                    entity.created_at,
                    entity.last_seen_at,
                    entity.expires_at,
                    entity.revoked_at,
                ),
            )
            .await?;
        self.upsert_scope_entity(&entity).await?;
        self.upsert_aggregate_session(&entity).await?;
        Ok(())
    }

    /// Persist the materialized exact-scope lookup row alongside the canonical
    /// token-hash row. Scope reads cannot be served by a global scan in Scylla.
    async fn upsert_scope_entity(
        &self,
        entity: &AuthRefreshSessionEntity,
    ) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "INSERT INTO auth_refresh_sessions_by_scope \
                 (tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, token_hash, token_prefix, ip, user_agent, platform_id, created_at, last_seen_at, expires_at, revoked_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                (
                    entity.tenant_id,
                    entity.app_id,
                    entity.user_id,
                    entity.device_id,
                    entity.protocol_session_id,
                    entity.auth_session_id,
                    entity.token_hash.as_str(),
                    entity.token_prefix.as_str(),
                    entity.ip.as_deref(),
                    entity.user_agent.as_deref(),
                    entity.platform_id.as_deref(),
                    entity.created_at,
                    entity.last_seen_at,
                    entity.expires_at,
                    entity.revoked_at,
                ),
            )
            .await?;
        Ok(())
    }

    async fn upsert_aggregate_session(
        &self,
        entity: &AuthRefreshSessionEntity,
    ) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "INSERT INTO auth_session_aggregate \
                (tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, row_kind, due_shard, event_id, token_hash, token_prefix, ip, user_agent, platform_id, created_at, last_seen_at, expires_at, revoked_at, active) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                AggregateSessionRow {
                    tenant_id: entity.tenant_id,
                    app_id: entity.app_id,
                    user_id: entity.user_id,
                    device_id: entity.device_id,
                    protocol_session_id: entity.protocol_session_id,
                    auth_session_id: entity.auth_session_id,
                    row_kind: SESSION_ROW_KIND,
                    due_shard: 0,
                    event_id: SESSION_EVENT_ID,
                    token_hash: entity.token_hash.as_str(),
                    token_prefix: entity.token_prefix.as_str(),
                    ip: entity.ip.as_deref(),
                    user_agent: entity.user_agent.as_deref(),
                    platform_id: entity.platform_id.as_deref(),
                    created_at: entity.created_at,
                    last_seen_at: entity.last_seen_at,
                    expires_at: entity.expires_at,
                    revoked_at: entity.revoked_at,
                    active: entity.revoked_at.is_none(),
                },
            )
            .await?;
        Ok(())
    }

    async fn delete_scope_entity(
        &self,
        entity: &AuthRefreshSessionEntity,
    ) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "DELETE FROM auth_refresh_sessions_by_scope \
                 WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND device_id = ? AND protocol_session_id = ? AND auth_session_id = ?",
                (
                    entity.tenant_id,
                    entity.app_id,
                    entity.user_id,
                    entity.device_id,
                    entity.protocol_session_id,
                    entity.auth_session_id,
                ),
            )
            .await?;
        Ok(())
    }

    async fn apply_scope_revoke(
        &self,
        scope: &AuthSessionScope,
        revoked_at: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "UPDATE auth_refresh_sessions_by_scope SET revoked_at = ? \
                 WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND device_id = ? AND protocol_session_id = ? AND auth_session_id = ? \
                 IF revoked_at = null",
                (
                    revoked_at,
                    scope.tenant_id,
                    scope.app_id,
                    scope.user_id,
                    scope.device_id,
                    scope.protocol_session_id,
                    scope.auth_session_id,
                ),
            )
            .await?;
        parse_lwt_applied(result)
    }

    async fn apply_hash_revoke(
        &self,
        token_hash: &str,
        revoked_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "UPDATE auth_refresh_sessions SET revoked_at = ? WHERE token_hash = ?",
                (revoked_at, token_hash),
            )
            .await?;
        Ok(())
    }
}

fn row_to_entity(row: RefreshRow) -> Result<AuthRefreshSessionEntity, RepositoryError> {
    Ok(AuthRefreshSessionEntity {
        token_hash: row.0,
        tenant_id: row.1,
        app_id: row.2,
        user_id: row.3,
        device_id: row.4,
        protocol_session_id: row.5,
        auth_session_id: row.6,
        token_prefix: row.7,
        ip: row.8,
        user_agent: row.9,
        platform_id: row.10,
        created_at: row.11,
        last_seen_at: row.12,
        expires_at: row.13,
        revoked_at: row.14,
    })
}

fn parse_lwt_applied(
    result: scylla::response::query_result::QueryResult,
) -> Result<bool, RepositoryError> {
    let rows = result
        .into_rows_result()
        .map_err(|err| RepositoryError::Query(err.to_string()))?;
    if let Ok(Some((applied, _))) = rows.maybe_first_row::<(bool, Option<DateTime<Utc>>)>() {
        return Ok(applied);
    }
    if let Ok(Some((applied,))) = rows.maybe_first_row::<(bool,)>() {
        return Ok(applied);
    }
    Err(RepositoryError::Query(
        "unable to decode Scylla lightweight transaction result".to_string(),
    ))
}

fn apply_filter(items: &mut Vec<AuthRefreshSessionEntity>, filter: AuthRefreshSessionFilter) {
    if let Some(tenant_id) = filter.tenant_id {
        items.retain(|item| item.tenant_id == tenant_id);
    }
    if let Some(app_id) = filter.app_id {
        items.retain(|item| item.app_id == app_id);
    }
    if let Some(user_id) = filter.user_id {
        items.retain(|item| item.user_id == user_id);
    }
    if let Some(device_id) = filter.device_id {
        items.retain(|item| item.device_id == device_id);
    }
    if let Some(revoked) = filter.revoked {
        items.retain(|item| item.revoked_at.is_some() == revoked);
    }
    if let Some(active) = filter.active {
        let now = Utc::now();
        items.retain(|item| (item.revoked_at.is_none() && item.expires_at > now) == active);
    }
}
