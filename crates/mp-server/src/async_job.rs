//! Durable tenant-scoped async jobs (f2 task 11.3).

use crate::repository::RepositoryError;
use crate::worker::{Worker, WorkerCtx, WorkerError};
use async_trait::async_trait;
use diesel::sql_types::{BigInt, Integer, Jsonb, Nullable, Text, Uuid as SqlUuid};
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// A claimed async job passed to its domain handler.
#[derive(Debug, Clone)]
pub struct AsyncJob {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub kind: String,
    pub params: Value,
    /// Number of times this job has been claimed, including this execution.
    pub attempts: u32,
}

/// Data needed to enqueue a durable job in the caller's tenant transaction.
pub struct NewAsyncJob {
    pub kind: String,
    pub params: Value,
    pub created_by: Option<i64>,
}

/// Inserts async work using the same tenant transaction as the business change.
pub struct AsyncJobWriter;

impl AsyncJobWriter {
    /// Enqueues a job and returns its database generated identifier.
    pub fn enqueue(
        &self,
        tx: &mut crate::outbox::TenantTxConn<'_>,
        job: NewAsyncJob,
    ) -> Result<Uuid, RepositoryError> {
        #[derive(QueryableByName)]
        struct Inserted {
            #[diesel(sql_type = SqlUuid)]
            id: Uuid,
        }

        let row = sql_query(
            "INSERT INTO mp_platform.async_job (tenant_id, kind, params, created_by) \
             VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind::<SqlUuid, _>(tx.tenant_id())
        .bind::<Text, _>(job.kind)
        .bind::<Jsonb, _>(job.params)
        .bind::<Nullable<BigInt>, _>(job.created_by)
        .get_result::<Inserted>(tx.connection())?;
        tracing::debug!(target: "async_job.writer", job_id = %row.id, tenant_id = %tx.tenant_id(), "async job enqueued");
        Ok(row.id)
    }
}

/// Executes one job kind. Implementations should make side effects idempotent by job ID.
#[async_trait]
pub trait AsyncJobHandler: Send + Sync {
    /// Runs a claimed job and returns an optional durable result reference.
    async fn execute(&self, job: AsyncJob) -> Result<Option<String>, String>;
}

#[derive(QueryableByName)]
struct ClaimedJob {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Jsonb)]
    params: Value,
    #[diesel(sql_type = Integer)]
    attempts: i32,
}

/// Worker that recovers abandoned running jobs, claims a bounded batch and records each result.
pub struct AsyncJobRunner {
    handler: Arc<dyn AsyncJobHandler>,
    batch_limit: usize,
    only_kind: Option<&'static str>,
}

impl AsyncJobRunner {
    /// Builds a runner with the framework's default bounded batch size.
    pub fn new(handler: Arc<dyn AsyncJobHandler>) -> Self {
        Self {
            handler,
            batch_limit: crate::worker::DEFAULT_BATCH_LIMIT,
            only_kind: None,
        }
    }

    /// Builds a runner with a smaller bounded batch, useful for controlled deployments and tests.
    pub fn with_batch_limit(mut self, batch_limit: usize) -> Self {
        self.batch_limit = batch_limit.max(1);
        self
    }

    /// Restricts both abandoned-claim recovery and new claims to the handler's job kind.
    #[cfg(feature = "im")]
    pub(crate) fn only_kind(mut self, kind: &'static str) -> Self {
        self.only_kind = Some(kind);
        self
    }

    /// Recovers and claims jobs owned by this runner under the platform lease.
    async fn claim(&self, ctx: &WorkerCtx) -> Result<Vec<AsyncJob>, WorkerError> {
        let limit = i64::try_from(self.batch_limit).unwrap_or(i64::MAX);
        let only_kind = self.only_kind;
        ctx.tx_blocking(move |connection| {
            // The worker lease makes any remaining running row abandoned by the previous holder.
            sql_query(
                "UPDATE mp_platform.async_job SET state='pending'
                 WHERE state='running' AND kind <> 'audit.mirror'
                   AND ($1::text IS NULL OR kind = $1)",
            )
            .bind::<Nullable<Text>, _>(only_kind)
            .execute(connection)?;
            let rows = sql_query(
                "WITH picked AS (\
                   SELECT id FROM mp_platform.async_job WHERE state='pending' AND kind <> 'audit.mirror' \
                   AND ($2::text IS NULL OR kind = $2) \
                   AND (kind <> 'im.device_ready' OR params -> 'response_enqueued' = 'true'::jsonb) \
                   ORDER BY (kind = 'im.device_ready') DESC, created_at, id FOR UPDATE SKIP LOCKED LIMIT $1\
                 ) \
                 UPDATE mp_platform.async_job AS job \
                 SET state='running', attempts=job.attempts+1 \
                 FROM picked WHERE job.id=picked.id \
                 RETURNING job.id, job.tenant_id, job.kind, job.params, job.attempts",
            )
            .bind::<BigInt, _>(limit)
            .bind::<Nullable<Text>, _>(only_kind)
            .load::<ClaimedJob>(connection)?;
            Ok(rows
                .into_iter()
                .map(|row| AsyncJob {
                    id: row.id,
                    tenant_id: row.tenant_id,
                    kind: row.kind,
                    params: row.params,
                    attempts: row.attempts.max(0) as u32,
                })
                .collect())
        })
        .await
    }

    async fn finish(
        &self,
        ctx: &WorkerCtx,
        job: &AsyncJob,
        result: Result<Option<String>, String>,
    ) -> Result<(), WorkerError> {
        let id = job.id;
        let attempts = i32::try_from(job.attempts).unwrap_or(i32::MAX);
        match result {
            Ok(result_ref) => {
                ctx.tx_blocking(move |connection| {
                    sql_query(
                        "UPDATE mp_platform.async_job SET state='done', result_ref=$2, finished_at=now() \
                         WHERE id=$1 AND state='running'",
                    )
                    .bind::<SqlUuid, _>(id)
                    .bind::<Nullable<Text>, _>(result_ref)
                    .execute(connection)?;
                    Ok(())
                })
                .await?;
                tracing::debug!(target: "async_job.runner", job_id = %id, attempts, "async job completed");
            }
            Err(_error) => {
                let terminal = job.attempts >= 3;
                ctx.tx_blocking(move |connection| {
                    sql_query(
                        "UPDATE mp_platform.async_job SET \
                         state=CASE WHEN $2 THEN 'failed' ELSE 'pending' END, \
                         finished_at=CASE WHEN $2 THEN now() ELSE NULL END \
                         WHERE id=$1 AND state='running'",
                    )
                    .bind::<SqlUuid, _>(id)
                    .bind::<diesel::sql_types::Bool, _>(terminal)
                    .execute(connection)?;
                    Ok(())
                })
                .await?;
                tracing::warn!(target: "async_job.runner", job_id = %id, attempts, terminal, "async job handler failed");
            }
        }
        Ok(())
    }
}

#[async_trait]
impl Worker for AsyncJobRunner {
    fn name(&self) -> &'static str {
        "async_job_runner"
    }

    fn interval(&self) -> Duration {
        Duration::from_secs(1)
    }

    fn batch_limit(&self) -> usize {
        self.batch_limit
    }

    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let jobs = self.claim(ctx).await?;
        let handled = jobs.len();
        for job in jobs {
            let result = self.handler.execute(job.clone()).await;
            self.finish(ctx, &job, result).await?;
        }
        tracing::debug!(target: "async_job.runner", handled, "async job tick finished");
        Ok(handled)
    }
}
