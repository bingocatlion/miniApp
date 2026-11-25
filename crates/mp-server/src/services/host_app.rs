//! Host registration and one-time credential issuance.

use std::sync::Arc;

use argon2::{password_hash::SaltString, Argon2, PasswordHasher};
use diesel::{
    pg::PgConnection,
    sql_types::{BigInt, Bool, Integer, Nullable, Text, Uuid as SqlUuid},
    OptionalExtension, QueryableByName, RunQueryDsl,
};
use mp_kernel::host_key::{derive_sign_key, GeneratedHostKey};
use mp_observability::types::Secret;
use rand::{rngs::OsRng, RngCore};
use serde_json::{json, Value};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::{
        diesel_impl::TenantTx, HostApp, HostAppRepository, HostKey, NewHostApp, NewHostKey,
        RepositoryError,
    },
    security::kms::KmsEnvelope,
};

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
        }
    }

    /// Register a host within its tenant's transactional allowance.
    pub async fn create(
        &self,
        tenant_id: Uuid,
        data: CreateHostApp,
    ) -> Result<HostApp, JsonApiError> {
        self.in_tenant_transaction(tenant_id, move |conn, repo| {
            HostAppQuotaGuard::check(conn, tenant_id)?;
            let id = Uuid::now_v7();
            let host = repo.create_host_with_id(
                conn,
                tenant_id,
                id,
                &NewHostApp {
                    host_ref: host_ref(id),
                    name: data.name,
                    platforms: data.platforms,
                    bundle_ids: data.bundle_ids,
                    user_source: data.user_source,
                },
            )?;
            tracing::debug!(%tenant_id, host_app_id = %host.id, "host app registered");
            Ok(host)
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
        self.in_tenant_transaction(tenant_id, move |conn, repo| {
            require_open_key_slot(conn, repo, tenant_id, host_app_id, environment)
        })
        .await?;

        let (data, secret) = self.prepare_host_key(environment).await?;
        let key = self.in_tenant_transaction(tenant_id, move |conn, repo| {
            repo.lock_host(conn, tenant_id, host_app_id)?;
            require_open_key_slot(conn, repo, tenant_id, host_app_id, environment)?;
            let key = repo.insert_key(conn, tenant_id, host_app_id, &data)?;
            tracing::debug!(%tenant_id, %host_app_id, key_id = %key.id, environment, "host key issued");
            Ok(key)
        }).await?;
        Ok(IssuedHostKey { key, secret })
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
        F: FnOnce(&mut PgConnection, &dyn HostAppRepository) -> Result<T, HostWriteError>
            + Send
            + 'static,
    {
        let pool = self.pool.clone();
        let repo = self.repository.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            conn.build_transaction().read_committed().run(|conn| {
                TenantTx::run_with(conn, tenant_id, |conn| operation(conn, repo.as_ref()))
            })
        })
        .await
        .map_err(|_| unavailable("database task"))?
        .map_err(HostWriteError::into_api_error)
    }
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
    require_active_tenant(&slot.tenant_state)?;
    match slot.host_state.as_str() {
        "active" => {}
        "suspended" => return Err(JsonApiError::new(ErrorCode::HostAppSuspended).into()),
        _ => return Err(JsonApiError::new(ErrorCode::ResourceNotFound).into()),
    }
    if slot.has_active_key {
        return Err(quota_exceeded("host_keys", 1, 1).into());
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

/// Encode the stored UUIDv7 as a Crockford base32 host reference.
fn host_ref(id: Uuid) -> String {
    const DIGITS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut value = id.as_u128();
    let mut encoded = [0; 26];
    for digit in encoded.iter_mut().rev() {
        *digit = DIGITS[(value & 31) as usize];
        value >>= 5;
    }
    format!(
        "mp_host_{}",
        std::str::from_utf8(&encoded).expect("Crockford digits are ASCII")
    )
}

/// Report an unavailable operation without exposing its credentials or SQL values.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "host app dependency unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
