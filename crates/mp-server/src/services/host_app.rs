//! Host registration and credential lifecycle.

use std::sync::Arc;

use argon2::{password_hash::SaltString, Argon2, PasswordHasher};
use chrono::{DateTime, TimeDelta, Utc};
use diesel::{
    pg::PgConnection,
    sql_types::{BigInt, Bool, Integer, Nullable, Text, Uuid as SqlUuid},
    OptionalExtension, QueryableByName, RunQueryDsl,
};
use mp_kernel::{
    clock::{Clock, SystemClock},
    host_key::{derive_sign_key, GeneratedHostKey},
    ids::PublicIdKind,
};
use mp_observability::types::Secret;
use rand::{rngs::OsRng, RngCore};
use serde_json::{json, Value};
use uuid::Uuid;
use zeroize::Zeroizing;

#[cfg(feature = "redis-cache")]
use mp_infra::cache::CacheClient;

use crate::{
    audit::{AuditDetails, AuditEntry, AuditWriter},
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    outbox::TenantTxConn,
    repository::{
        diesel_impl::TenantTx, HostApp, HostAppRepository, HostKey, HostKeyTarget, NewHostApp,
        NewHostKey, RepositoryError,
    },
    security::kms::KmsEnvelope,
};

#[cfg(feature = "redis-cache")]
use crate::{monitoring::SystemMetrics, services::host_key_cache::HostKeyCache};

/// Host profile supplied by the tenant administration boundary.
pub struct CreateHostApp {
    pub name: String,
    pub platforms: Vec<String>,
    pub bundle_ids: Value,
    pub user_source: String,
}

/// Host keys for test and live deployments occupy separate slots.
#[derive(Clone, Copy)]
pub enum HostKeyEnvironment {
    Sandbox,
    Production,
}

impl HostKeyEnvironment {
    /// Resolve the persisted enum value for the credential's environment.
    fn as_str(self) -> &'static str {
        match self {
            Self::Sandbox => "sandbox",
            Self::Production => "production",
        }
    }
}

/// The only result that carries a host key's plain secret.
pub struct IssuedHostKey {
    pub key: HostKey,
    pub secret: Secret<Zeroizing<String>>,
}

/// Coordinates host registration and the host credential lifecycle.
pub struct HostAppService {
    pool: DbPool,
    repository: Arc<dyn HostAppRepository>,
    kms: Arc<dyn KmsEnvelope>,
    key_ref: String,
    clock: Arc<dyn Clock>,
    #[cfg(feature = "redis-cache")]
    cache: Option<HostKeyCache>,
}

impl HostAppService {
    /// Bind the identity application pool and credential provider.
    pub fn new(
        pool: DbPool,
        repository: Arc<dyn HostAppRepository>,
        kms: Arc<dyn KmsEnvelope>,
        key_ref: impl Into<String>,
    ) -> Self {
        Self {
            pool,
            repository,
            kms,
            key_ref: key_ref.into(),
            clock: Arc::new(SystemClock),
            #[cfg(feature = "redis-cache")]
            cache: None,
        }
    }

    /// Uses the supplied clock for the host credential lifecycle.
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// Send credential invalidations through the configured deployment cache namespace.
    #[cfg(feature = "redis-cache")]
    pub fn with_redis(mut self, client: CacheClient, metrics: Arc<SystemMetrics>) -> Self {
        self.cache = Some(HostKeyCache::new(client, metrics));
        self
    }

    /// Register a host within its tenant's transactional allowance.
    pub async fn create(
        &self,
        tenant_id: Uuid,
        data: CreateHostApp,
    ) -> Result<HostApp, JsonApiError> {
        self.in_tenant_transaction(tenant_id, move |conn, repo, clock| {
            HostAppQuotaGuard::check(conn, tenant_id)?;
            let id = Uuid::now_v7();
            let host = repo.create_host_with_id(
                conn,
                tenant_id,
                id,
                &NewHostApp {
                    host_ref: PublicIdKind::Host.encode(id.as_u128()),
                    name: data.name,
                    platforms: data.platforms,
                    bundle_ids: data.bundle_ids,
                    user_source: data.user_source,
                },
            )?;
            audit_host_creation(conn, &host, clock.now())?;
            tracing::debug!(%tenant_id, host_app_id = %host.id, "host app registered");
            Ok(host)
        })
        .await
    }

    /// Suspends a tenant-owned host, preventing signed access and queuing R8.
    pub async fn suspend(&self, tenant_id: Uuid, host_app_id: Uuid) -> Result<bool, JsonApiError> {
        self.set_suspended(tenant_id, host_app_id, true).await
    }

    /// Re-enables a tenant-owned host without restoring its revoked credentials.
    pub async fn unsuspend(
        &self,
        tenant_id: Uuid,
        host_app_id: Uuid,
    ) -> Result<bool, JsonApiError> {
        self.set_suspended(tenant_id, host_app_id, false).await
    }

    /// Runs a host state transition in the caller's authenticated tenant.
    async fn set_suspended(
        &self,
        tenant_id: Uuid,
        host_app_id: Uuid,
        suspended: bool,
    ) -> Result<bool, JsonApiError> {
        self.in_tenant_transaction(tenant_id, move |conn, repo, clock| {
            match repo.set_suspended(conn, tenant_id, host_app_id, suspended) {
                Ok(changed) => {
                    if changed {
                        let (action, from, to, reason) = if suspended {
                            ("host_app.suspend", "active", "suspended", "host_suspended")
                        } else {
                            (
                                "host_app.unsuspend",
                                "suspended",
                                "active",
                                "host_unsuspended",
                            )
                        };
                        write_audit(
                            conn,
                            tenant_id,
                            action,
                            PublicIdKind::Host.encode(host_app_id.as_u128()),
                            AuditDetails::State {
                                before: json!({"from": from}),
                                after: json!({"to": to, "reason": reason}),
                            },
                            clock.now(),
                        )?;
                    }
                    Ok(changed)
                }
                Err(RepositoryError::NotFound(_)) => {
                    Err(JsonApiError::new(ErrorCode::ResourceNotFound).into())
                }
                Err(error) => Err(error.into()),
            }
        })
        .await
    }

    /// Issue the active key for a tenant-owned host and one environment.
    pub async fn create_key(
        &self,
        tenant_id: Uuid,
        host_app_id: Uuid,
        environment: HostKeyEnvironment,
    ) -> Result<IssuedHostKey, JsonApiError> {
        let environment = environment.as_str();
        self.in_tenant_transaction(tenant_id, move |conn, repo, _| {
            require_open_key_slot(conn, repo, tenant_id, host_app_id, environment)
        })
        .await?;

        let (data, secret) = self.prepare_host_key(environment).await?;
        let key = self.in_tenant_transaction(tenant_id, move |conn, repo, clock| {
            repo.lock_host(conn, tenant_id, host_app_id)?;
            require_open_key_slot(conn, repo, tenant_id, host_app_id, environment)?;
            let key = repo.insert_key(conn, tenant_id, host_app_id, &data)?;
            audit_key_change(conn, tenant_id, "host_key.create", key.id, key.id, clock.now())?;
            tracing::debug!(%tenant_id, %host_app_id, key_id = %key.id, environment, "host key issued");
            Ok(key)
        }).await?;
        Ok(IssuedHostKey { key, secret })
    }

    /// Replace the specified active key while giving it one grace period.
    pub async fn rotate_key(
        &self,
        tenant_id: Uuid,
        key_id: Uuid,
    ) -> Result<IssuedHostKey, JsonApiError> {
        let target = self
            .in_tenant_transaction(tenant_id, move |conn, repo, _| {
                let target = find_key_target(conn, repo, tenant_id, key_id)?;
                require_rotation_target(&target)?;
                Ok(target.key)
            })
            .await?;
        let (data, secret) = self.prepare_host_key(&target.environment).await?;

        let host_app_id = target.host_app_id;
        let (key, changed) = self
            .in_tenant_transaction(tenant_id, move |conn, repo, clock| {
                repo.lock_host(conn, tenant_id, host_app_id)?;
                let target = find_key_target(conn, repo, tenant_id, key_id)?;
                require_rotation_target(&target)?;
                let now = clock.now();
                let expires_at =
                    now.checked_add_signed(TimeDelta::hours(168))
                        .ok_or_else(|| {
                            RepositoryError::Validation("host key rotation expiry overflow".into())
                        })?;
                let mut changed =
                    repo.retire_rotating_keys(conn, tenant_id, host_app_id, &data.environment)?;
                for retired in &changed {
                    audit_key_change(
                        conn,
                        tenant_id,
                        "host_key.revoke",
                        retired.id,
                        retired.id,
                        now,
                    )?;
                }
                if !repo.start_key_rotation(conn, tenant_id, key_id, expires_at)? {
                    return Err(JsonApiError::new(ErrorCode::HostKeyInvalid).into());
                }
                changed.push(target.key);
                let key = repo.insert_key(conn, tenant_id, host_app_id, &data)?;
                audit_key_change(conn, tenant_id, "host_key.rotate", key_id, key.id, now)?;
                Ok((key, changed))
            })
            .await?;

        self.evict_keys(&changed).await;
        tracing::debug!(%tenant_id, %host_app_id, %key_id, replacement_id = %key.id, "host key rotated");
        Ok(IssuedHostKey { key, secret })
    }

    /// Revoke the specified key under its authenticated tenant.
    pub async fn revoke_key(&self, tenant_id: Uuid, key_id: Uuid) -> Result<(), JsonApiError> {
        let key = self
            .in_tenant_transaction(tenant_id, move |conn, repo, clock| {
                let target = find_key_target(conn, repo, tenant_id, key_id)?;
                repo.lock_host(conn, tenant_id, target.key.host_app_id)?;
                let target = find_key_target(conn, repo, tenant_id, key_id)?;
                if repo.revoke_key(conn, tenant_id, key_id)? {
                    audit_key_change(
                        conn,
                        tenant_id,
                        "host_key.revoke",
                        key_id,
                        key_id,
                        clock.now(),
                    )?;
                }
                Ok(target.key)
            })
            .await?;
        self.evict_keys(std::slice::from_ref(&key)).await;
        tracing::debug!(%tenant_id, host_app_id = %key.host_app_id, %key_id, "host key revoked");
        Ok(())
    }

    /// Announce state changes only after PostgreSQL commits them.
    async fn evict_keys(&self, keys: &[HostKey]) {
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = &self.cache {
            cache.evict(keys).await;
        }
        #[cfg(not(feature = "redis-cache"))]
        let _ = keys;
    }

    /// Prepare credential material before taking the host row lock.
    async fn prepare_host_key(
        &self,
        environment: &str,
    ) -> Result<(NewHostKey, Secret<Zeroizing<String>>), JsonApiError> {
        let (credentials, verifier) = tokio::task::spawn_blocking(|| {
            let credentials =
                GeneratedHostKey::generate().map_err(|_| unavailable("host key entropy"))?;
            let mut salt = [0; 16];
            OsRng
                .try_fill_bytes(&mut salt)
                .map_err(|_| unavailable("password salt entropy"))?;
            let salt =
                SaltString::encode_b64(&salt).map_err(|_| unavailable("password salt encoding"))?;
            let verifier = Argon2::default()
                .hash_password(credentials.secret.as_bytes(), &salt)
                .map_err(|_| unavailable("host key hashing"))?
                .to_string();
            Ok::<_, JsonApiError>((credentials, verifier))
        })
        .await
        .map_err(|_| unavailable("host key hashing task"))??;
        let sign_key = derive_sign_key(&credentials.host_key, &credentials.secret);
        let sign_key_enc = self
            .kms
            .wrap(&self.key_ref, sign_key.as_slice())
            .await
            .map_err(|_| unavailable("KMS wrapping"))?;
        drop(sign_key);
        Ok((
            NewHostKey {
                host_key: credentials.host_key,
                secret_hash: verifier.into(),
                sign_key_enc: sign_key_enc.into(),
                environment: environment.to_owned(),
                expires_at: None,
            },
            credentials.secret.into(),
        ))
    }

    /// Run synchronous PostgreSQL operations away from the async runtime.
    async fn in_tenant_transaction<T, F>(
        &self,
        tenant_id: Uuid,
        operation: F,
    ) -> Result<T, JsonApiError>
    where
        T: Send + 'static,
        F: FnOnce(
                &mut PgConnection,
                &dyn HostAppRepository,
                &dyn Clock,
            ) -> Result<T, HostWriteError>
            + Send
            + 'static,
    {
        let pool = self.pool.clone();
        let repo = self.repository.clone();
        let clock = self.clock.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            conn.build_transaction().read_committed().run(|conn| {
                TenantTx::run_with(conn, tenant_id, |conn| {
                    operation(conn, repo.as_ref(), clock.as_ref())
                })
            })
        })
        .await
        .map_err(|_| unavailable("database task"))?
        .map_err(HostWriteError::into_api_error)
    }
}

/// Audits a newly registered host in the transaction that persisted it.
pub(crate) fn audit_host_creation(
    conn: &mut PgConnection,
    host: &HostApp,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    write_audit(
        conn,
        host.tenant_id,
        "host_app.create",
        host.host_ref.clone(),
        AuditDetails::State {
            before: json!({"from": "absent"}),
            after: json!({"to": host.state, "reason": "host_registered"}),
        },
        now,
    )
}

/// Records only the internal key identifiers; the audit writer supplies the mask.
fn audit_key_change(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    action: &'static str,
    resource_id: Uuid,
    key_id: Uuid,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    write_audit(
        conn,
        tenant_id,
        action,
        format!("host_key:{resource_id}"),
        AuditDetails::Secret {
            key_id: key_id.to_string(),
        },
        now,
    )
}

/// Appends the authoritative audit row for an internal host operation.
fn write_audit(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    action: &'static str,
    resource_ref: String,
    details: AuditDetails,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    AuditWriter.write_in(
        &mut TenantTxConn::new(conn, tenant_id),
        AuditEntry {
            surface: "admin".into(),
            actor_kind: "system".into(),
            actor_id: "host_identity".into(),
            action: action.into(),
            resource_ref,
            created_at: now,
            details,
        },
    )
}

#[derive(Debug, thiserror::Error)]
enum HostWriteError {
    #[error(transparent)]
    Repository(#[from] RepositoryError),
    #[error(transparent)]
    Rejected(#[from] JsonApiError),
}

impl From<diesel::result::Error> for HostWriteError {
    /// Preserve the repository error category without widening the HTTP response.
    fn from(error: diesel::result::Error) -> Self {
        Self::Repository(error.into())
    }
}

impl HostWriteError {
    /// Convert the worker-side transaction failure to the public service error.
    fn into_api_error(self) -> JsonApiError {
        match self {
            Self::Rejected(error) => error,
            Self::Repository(_) => unavailable("database"),
        }
    }
}

#[derive(QueryableByName)]
struct QuotaSnapshot {
    #[diesel(sql_type = Text)]
    tenant_state: String,
    #[diesel(sql_type = Bool)]
    assigned: bool,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    resolved_plan: Option<Uuid>,
    #[diesel(sql_type = Nullable<Integer>)]
    max_host_apps: Option<i32>,
    #[diesel(sql_type = BigInt)]
    used: i64,
}

/// The realtime host quota is held through the insert in the caller's transaction.
struct HostAppQuotaGuard;

impl HostAppQuotaGuard {
    /// Serialize registrations by tenant, then count against the currently selected plan.
    fn check(conn: &mut PgConnection, tenant_id: Uuid) -> Result<(), HostWriteError> {
        diesel::sql_query(
            "SELECT pg_advisory_xact_lock(pg_catalog.hashtextextended(
               'mp_identity.host_app.create:' || $1::uuid::text, 0))",
        )
        .bind::<SqlUuid, _>(tenant_id)
        .execute(conn)?;
        let snapshot = diesel::sql_query(
            "SELECT t.state AS tenant_state, t.plan_id IS NOT NULL AS assigned,
                    plan.id AS resolved_plan, plan.max_host_apps,
                    (SELECT count(*) FROM mp_identity.host_app AS h
                      WHERE h.tenant_id = t.id AND h.state IN ('active', 'suspended')) AS used
               FROM public.tenants AS t
               LEFT JOIN LATERAL (
                 SELECT p.id, p.max_host_apps FROM mp_saas.tenant_plan AS p
                  WHERE p.id = t.plan_id OR (t.plan_id IS NULL AND p.is_default)
                  ORDER BY p.id LIMIT 1
               ) AS plan ON true
              WHERE t.id = $1",
        )
        .bind::<SqlUuid, _>(tenant_id)
        .get_result::<QuotaSnapshot>(conn)
        .optional()?
        .ok_or_else(|| JsonApiError::new(ErrorCode::TenantNotFound))?;
        require_active_tenant(&snapshot.tenant_state)?;
        let limit = match (snapshot.resolved_plan, snapshot.assigned) {
            (Some(_), _) => snapshot.max_host_apps.map(i64::from),
            (None, false) => Some(1),
            (None, true) => return Err(unavailable("host plan resolution").into()),
        };
        if let Some(limit) = limit {
            if limit < 0 {
                return Err(unavailable("host plan limit").into());
            }
            if snapshot.used >= limit {
                return Err(quota_exceeded("max_host_apps", limit, snapshot.used).into());
            }
        }
        tracing::debug!(%tenant_id, ?limit, used = snapshot.used, "host registration quota checked");
        Ok(())
    }
}

/// Use authoritative state and refuse to replace an existing active key.
fn require_open_key_slot(
    conn: &mut PgConnection,
    repo: &dyn HostAppRepository,
    tenant_id: Uuid,
    host_app_id: Uuid,
    environment: &str,
) -> Result<(), HostWriteError> {
    let slot = repo
        .key_slot(conn, tenant_id, host_app_id, environment)?
        .ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound))?;
    require_active_host(&slot.tenant_state, &slot.host_state)?;
    if slot.has_active_key {
        return Err(quota_exceeded("host_keys", 1, 1).into());
    }
    Ok(())
}

/// Read the tenant-owned key's metadata or report an inaccessible target.
fn find_key_target(
    conn: &mut PgConnection,
    repo: &dyn HostAppRepository,
    tenant_id: Uuid,
    key_id: Uuid,
) -> Result<HostKeyTarget, HostWriteError> {
    repo.key_target(conn, tenant_id, key_id)?
        .ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound).into())
}

/// Check that the tenant and host are active and the target is still the active key.
fn require_rotation_target(target: &HostKeyTarget) -> Result<(), JsonApiError> {
    require_active_host(&target.tenant_state, &target.host_state)?;
    if target.key.state != "active" {
        return Err(JsonApiError::new(ErrorCode::HostKeyInvalid));
    }
    Ok(())
}

/// Keep quota diagnostics in the standard 1304 error envelope.
fn quota_exceeded(name: &'static str, limit: i64, used: i64) -> JsonApiError {
    JsonApiError::new(ErrorCode::TenantQuotaExceeded)
        .with_details(json!({"quota": {"name": name, "limit": limit, "used": used}}))
}

/// Interpret the current tenant status read from the database.
fn require_active_tenant(state: &str) -> Result<(), JsonApiError> {
    match state {
        "active" => Ok(()),
        "suspended" => Err(JsonApiError::new(ErrorCode::TenantSuspended)),
        "tombstoned" => Err(JsonApiError::new(ErrorCode::TenantNotFound)),
        _ => Err(JsonApiError::new(ErrorCode::TenantInactive)),
    }
}

/// Verify live tenant and host state before issuing fresh credentials.
fn require_active_host(tenant_state: &str, host_state: &str) -> Result<(), JsonApiError> {
    require_active_tenant(tenant_state)?;
    match host_state {
        "active" => Ok(()),
        "suspended" => Err(JsonApiError::new(ErrorCode::HostAppSuspended)),
        _ => Err(JsonApiError::new(ErrorCode::ResourceNotFound)),
    }
}

/// Report an unavailable operation without exposing its credentials or SQL values.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "host app dependency unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
