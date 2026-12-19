//! Fenced PostgreSQL worker for platform credential revocation.

#[cfg(feature = "redis-cache")]
mod notifications;

#[cfg(feature = "redis-cache")]
pub use mp_kernel::im_session::IM_REVOCATION_CHANNEL;

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Array, BigInt, Binary, Jsonb, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use crate::{
    repository::{
        diesel_impl::revocation::{
            AuthRevocationRows, CredentialDigestRow, RevokedCredentialDigests,
        },
        RepositoryError,
    },
    worker::{Clock, Worker, WorkerCtx, WorkerError},
};

const WORKER_NAME: &str = "oauth_revocation";
const FAMILY_BATCH: i64 = 1_000;
const HOST_SUSPENDED: &str = "host_app_suspended";
const TENANT_SUSPENDED: &str = "tenant_suspended";

/// Executes a batch of pending platform revocations.
pub struct OAuthRevocationWorker {
    clock: Arc<dyn Clock>,
    #[cfg(feature = "redis-cache")]
    notifications: Option<Arc<notifications::RevocationNotifications>>,
}

impl OAuthRevocationWorker {
    /// Constructs the worker with the clock used for completed tasks.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            #[cfg(feature = "redis-cache")]
            notifications: None,
        }
    }

    /// Configures delivery of completed revocations to the platform cache channel.
    #[cfg(feature = "redis-cache")]
    pub fn with_notifications(
        mut self,
        database_url: String,
        cache: mp_infra::cache::CacheClient,
    ) -> Self {
        self.notifications = Some(Arc::new(notifications::RevocationNotifications::new(
            database_url,
            cache,
        )));
        self
    }
}

#[derive(QueryableByName)]
struct PendingJob {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = Text)]
    reason: String,
    #[diesel(sql_type = Jsonb)]
    scope: Value,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
}

#[derive(Deserialize)]
struct HostScope {
    host_app_id: Uuid,
}

#[derive(Deserialize)]
struct TenantScope {
    tenant_id: Uuid,
}

impl PendingJob {
    /// Returns a specific host for R8 or no host filter for a verified tenant-wide R7 job.
    fn host_scope(&self) -> Result<Option<Uuid>, RepositoryError> {
        let invalid_scope =
            || RepositoryError::Validation(format!("revocation job {} scope", self.id));
        match self.reason.as_str() {
            HOST_SUSPENDED => {
                let scope = HostScope::deserialize(&self.scope).map_err(|_| invalid_scope())?;
                Ok(Some(scope.host_app_id))
            }
            TENANT_SUSPENDED => {
                let scope = TenantScope::deserialize(&self.scope).map_err(|_| invalid_scope())?;
                if scope.tenant_id != self.tenant_id {
                    return Err(invalid_scope());
                }
                Ok(None)
            }
            _ => Err(invalid_scope()),
        }
    }
}

#[derive(QueryableByName)]
struct FamilyBatch {
    #[diesel(sql_type = BigInt)]
    candidates: i64,
    #[diesel(sql_type = Array<Binary>)]
    access_tokens: Vec<Vec<u8>>,
}

#[async_trait]
impl Worker for OAuthRevocationWorker {
    /// Uses the platform revocation lease.
    fn name(&self) -> &'static str {
        WORKER_NAME
    }

    /// Runs credential changes as the scoped auth worker role.
    fn domain(&self) -> &'static str {
        "auth"
    }

    /// Checks for new jobs when the available batches are exhausted.
    fn interval(&self) -> Duration {
        Duration::from_secs(1)
    }

    /// Processes no more than 1,000 refresh families per tick.
    fn batch_limit(&self) -> usize {
        FAMILY_BATCH as usize
    }

    /// Applies one batch in a fenced database transaction.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        #[cfg(feature = "redis-cache")]
        let receipts = match &self.notifications {
            Some(notifications) => notifications.collect_pending().await,
            None => Vec::new(),
        };
        let now = self.clock.now();
        let (processed, _revoked) = ctx
            .tx_blocking(move |conn| process_batch(conn, now))
            .await?;
        #[cfg(feature = "redis-cache")]
        if let Some(notifications) = &self.notifications {
            notifications.evict_hints(&_revoked).await;
            notifications.forward(receipts).await;
        }
        Ok(processed)
    }
}

/// Processes a fenced batch and returns identities to evict after the transaction commits.
fn process_batch(
    conn: &mut PgConnection,
    now: DateTime<Utc>,
) -> Result<(usize, RevokedCredentialDigests), RepositoryError> {
    let job = diesel::sql_query(
        "SELECT id, tenant_id, reason, scope, created_at FROM mp_auth.revocation_job
         WHERE state = 'pending' AND reason IN ('tenant_suspended', 'host_app_suspended')
         ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED /* system */",
    )
    .get_result::<PendingJob>(conn)
    .optional()?;
    let Some(job) = job else {
        return Ok((0, RevokedCredentialDigests::default()));
    };
    let host = job.host_scope()?;
    let batch = revoke_families(conn, &job, host, now)?;
    let complete = batch.candidates <= FAMILY_BATCH;
    let mut revoked = if complete {
        finish_job(conn, &job, host, now)?
    } else {
        RevokedCredentialDigests::default()
    };
    revoked
        .access_tokens
        .extend(CredentialDigestRow::decode_hashes(batch.access_tokens)?);
    let families = batch.candidates.min(FAMILY_BATCH) as usize;
    tracing::debug!(job_id = job.id, tenant_id = %job.tenant_id, reason = %job.reason,
        families, complete, "OAuth revocation batch applied");
    Ok((families.max(1), revoked))
}

/// Revokes a bounded set of families and their access tokens, with one extra candidate for completion.
fn revoke_families(
    conn: &mut PgConnection,
    job: &PendingJob,
    host_app_id: Option<Uuid>,
    now: DateTime<Utc>,
) -> Result<FamilyBatch, RepositoryError> {
    diesel::sql_query(
        "WITH candidates AS MATERIALIZED (
            SELECT f.id FROM mp_auth.refresh_family f
            WHERE f.tenant_id = $1 AND f.created_at <= $3 AND f.state = 'active'
              AND ($2::uuid IS NULL OR EXISTS (
                 SELECT 1 FROM mp_auth.device_key d
                 WHERE d.tenant_id = $1 AND d.id = f.device_key_id AND d.host_app_id = $2))
            ORDER BY f.id LIMIT $6 + 1
         ), batch AS MATERIALIZED (
            SELECT id FROM candidates ORDER BY id LIMIT $6
         ), revoked_families AS (
            UPDATE mp_auth.refresh_family SET state = 'revoked', revoked_reason = $4
            WHERE tenant_id = $1 AND id IN (SELECT id FROM batch) AND state = 'active'
         ), revoked_access AS (
            UPDATE mp_auth.access_token SET revoked_at = $5
            WHERE tenant_id = $1 AND refresh_family_id IN (SELECT id FROM batch) AND revoked_at IS NULL
            RETURNING token_hash, expires_at
         )
         SELECT (SELECT count(*) FROM candidates) AS candidates,
            ARRAY(SELECT token_hash::bytea FROM revoked_access WHERE expires_at > $5) AS access_tokens",
    )
    .bind::<SqlUuid, _>(job.tenant_id)
    .bind::<Nullable<SqlUuid>, _>(host_app_id)
    .bind::<Timestamptz, _>(job.created_at)
    .bind::<Text, _>(&job.reason)
    .bind::<Timestamptz, _>(now)
    .bind::<BigInt, _>(FAMILY_BATCH)
    .get_result::<FamilyBatch>(conn)
    .map_err(RepositoryError::from)
}

/// Revokes remaining credentials, completes the job, and returns affected cache identities.
fn finish_job(
    conn: &mut PgConnection,
    job: &PendingJob,
    host_app_id: Option<Uuid>,
    now: DateTime<Utc>,
) -> Result<RevokedCredentialDigests, RepositoryError> {
    let manifests = if host_app_id.is_some() {
        diesel::sql_query(
            "SELECT token_hash FROM mp_dist.revoke_host_manifest_cache_keys_for_job($1, $2)",
        )
        .bind::<BigInt, _>(job.id)
        .bind::<Timestamptz, _>(now)
        .load::<CredentialDigestRow>(conn)?
        .into_iter()
        .map(CredentialDigestRow::into_digest)
        .collect::<Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };
    let remaining = diesel::sql_query(
        "WITH devices AS MATERIALIZED (
            SELECT id FROM mp_auth.device_key WHERE tenant_id = $1 AND host_app_id = $2
         ), revoked_access AS (
            UPDATE mp_auth.access_token SET revoked_at = $4
            WHERE tenant_id = $1 AND revoked_at IS NULL
              AND (($2::uuid IS NULL AND created_at <= $3) OR refresh_family_id IN (
                SELECT id FROM mp_auth.refresh_family
                WHERE tenant_id = $1 AND created_at <= $3
                  AND ($2 IS NULL OR device_key_id IN (SELECT id FROM devices))))
            RETURNING token_hash, expires_at
         ), revoked_sessions AS (
            UPDATE mp_auth.device_session SET revoked_at = $4
            WHERE tenant_id = $1 AND created_at <= $3 AND revoked_at IS NULL
              AND ($2 IS NULL OR device_key_id IN (SELECT id FROM devices))
            RETURNING token_hash, expires_at
         )
         SELECT ARRAY(SELECT token_hash::bytea FROM revoked_access WHERE expires_at > $4) AS access_tokens,
                ARRAY(SELECT token_hash::bytea FROM revoked_sessions WHERE expires_at > $4) AS device_sessions",
    )
    .bind::<SqlUuid, _>(job.tenant_id)
    .bind::<Nullable<SqlUuid>, _>(host_app_id)
    .bind::<Timestamptz, _>(job.created_at)
    .bind::<Timestamptz, _>(now)
    .get_result::<AuthRevocationRows>(conn)?;
    diesel::sql_query(
        "UPDATE mp_auth.revocation_job SET state = 'done', done_at = $3
         WHERE tenant_id = $1 AND id = $2 AND state = 'pending'",
    )
    .bind::<SqlUuid, _>(job.tenant_id)
    .bind::<BigInt, _>(job.id)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    Ok(RevokedCredentialDigests {
        manifests,
        ..remaining.into_digests()?
    })
}
