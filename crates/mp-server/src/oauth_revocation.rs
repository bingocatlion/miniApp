//! Fenced PostgreSQL worker for platform credential revocation.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{BigInt, Jsonb, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use crate::{
    repository::RepositoryError,
    worker::{Clock, Worker, WorkerCtx, WorkerError},
};

const WORKER_NAME: &str = "oauth_revocation";
const FAMILY_BATCH: i64 = 1_000;
const HOST_SUSPENDED: &str = "host_app_suspended";

/// Executes a batch of pending platform revocations.
pub struct OAuthRevocationWorker {
    clock: Arc<dyn Clock>,
}

impl OAuthRevocationWorker {
    /// Constructs the worker with the clock used for completed tasks.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self { clock }
    }
}

#[derive(QueryableByName)]
struct PendingJob {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = Jsonb)]
    scope: Value,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
}

#[derive(Deserialize)]
struct HostScope {
    host_app_id: Uuid,
}

#[derive(QueryableByName)]
struct FamilyCount {
    #[diesel(sql_type = BigInt)]
    candidates: i64,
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
        let now = self.clock.now();
        ctx.tx_blocking(move |conn| process_batch(conn, now)).await
    }
}

/// Locks the next host job and processes one batch under the worker lease.
fn process_batch(conn: &mut PgConnection, now: DateTime<Utc>) -> Result<usize, RepositoryError> {
    let job = diesel::sql_query(
        "SELECT id, tenant_id, scope, created_at FROM mp_auth.revocation_job
         WHERE state = 'pending' AND reason = 'host_app_suspended'
         ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED /* system */",
    )
    .get_result::<PendingJob>(conn)
    .optional()?;
    let Some(job) = job else {
        return Ok(0);
    };
    let scope: HostScope = serde_json::from_value(job.scope.clone()).map_err(|_| {
        RepositoryError::Validation(format!("revocation job {} host scope", job.id))
    })?;
    let candidates = revoke_host_families(conn, &job, scope.host_app_id, now)?;
    let complete = candidates <= FAMILY_BATCH;
    if complete {
        finish_host_job(conn, &job, scope.host_app_id, now)?;
    }
    let families = candidates.min(FAMILY_BATCH) as usize;
    tracing::debug!(job_id = job.id, tenant_id = %job.tenant_id, families, complete,
        "OAuth host revocation batch applied");
    Ok(families.max(1))
}

/// Revokes a bounded set of families and their access tokens, with one extra candidate for completion.
fn revoke_host_families(
    conn: &mut PgConnection,
    job: &PendingJob,
    host_app_id: Uuid,
    now: DateTime<Utc>,
) -> Result<i64, RepositoryError> {
    let row = diesel::sql_query(
        "WITH candidates AS MATERIALIZED (
            SELECT f.id FROM mp_auth.refresh_family f
            JOIN mp_auth.device_key d ON d.id = f.device_key_id AND d.tenant_id = f.tenant_id
            WHERE f.tenant_id = $1 AND d.host_app_id = $2 AND f.created_at <= $3 AND f.state = 'active'
            ORDER BY f.id LIMIT $6 + 1
         ), batch AS MATERIALIZED (
            SELECT id FROM candidates ORDER BY id LIMIT $6
         ), revoked_families AS (
            UPDATE mp_auth.refresh_family SET state = 'revoked', revoked_reason = $4
            WHERE tenant_id = $1 AND id IN (SELECT id FROM batch) AND state = 'active'
         ), revoked_access AS (
            UPDATE mp_auth.access_token SET revoked_at = $5
            WHERE tenant_id = $1 AND refresh_family_id IN (SELECT id FROM batch) AND revoked_at IS NULL
         )
         SELECT count(*) AS candidates FROM candidates",
    )
    .bind::<SqlUuid, _>(job.tenant_id)
    .bind::<SqlUuid, _>(host_app_id)
    .bind::<Timestamptz, _>(job.created_at)
    .bind::<Text, _>(HOST_SUSPENDED)
    .bind::<Timestamptz, _>(now)
    .bind::<BigInt, _>(FAMILY_BATCH)
    .get_result::<FamilyCount>(conn)?;
    Ok(row.candidates)
}

/// Revokes remaining credentials of the affected host and finishes the locked job.
fn finish_host_job(
    conn: &mut PgConnection,
    job: &PendingJob,
    host_app_id: Uuid,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    diesel::sql_query("SELECT mp_dist.revoke_host_manifest_for_job($1, $2)")
        .bind::<BigInt, _>(job.id)
        .bind::<Timestamptz, _>(now)
        .execute(conn)?;
    diesel::sql_query(
        "WITH devices AS MATERIALIZED (
            SELECT id FROM mp_auth.device_key WHERE tenant_id = $1 AND host_app_id = $2
         ), revoked_access AS (
            UPDATE mp_auth.access_token SET revoked_at = $4
            WHERE tenant_id = $1 AND revoked_at IS NULL AND refresh_family_id IN (
                SELECT id FROM mp_auth.refresh_family
                WHERE tenant_id = $1 AND device_key_id IN (SELECT id FROM devices) AND created_at <= $3
            )
         )
         UPDATE mp_auth.device_session SET revoked_at = $4
         WHERE tenant_id = $1 AND device_key_id IN (SELECT id FROM devices)
           AND created_at <= $3 AND revoked_at IS NULL",
    )
    .bind::<SqlUuid, _>(job.tenant_id)
    .bind::<SqlUuid, _>(host_app_id)
    .bind::<Timestamptz, _>(job.created_at)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    diesel::sql_query(
        "UPDATE mp_auth.revocation_job SET state = 'done', done_at = $3
         WHERE tenant_id = $1 AND id = $2 AND state = 'pending'",
    )
    .bind::<SqlUuid, _>(job.tenant_id)
    .bind::<BigInt, _>(job.id)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    Ok(())
}
