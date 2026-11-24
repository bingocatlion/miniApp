//! Fenced delivery of committed audit rows to optional mirrors.

use super::{
    AuditLogBackend, AuditLogError, AuditMirrorTarget, FileAuditLogger, QuickwitAuditLogger,
};
use crate::config::{AuditConfig, FileLogConfig};
use crate::repository::diesel_impl::TenantTx;
use crate::worker::{metrics, Worker, WorkerCtx, WorkerError};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Integer, Jsonb, Text, Timestamptz, Uuid as SqlUuid};
use serde_json::Value;
use std::time::Duration;
use uuid::Uuid;

const BATCH_SIZE: usize = 8;
const DELIVERY_TIMEOUT: Duration = Duration::from_secs(2);

enum Destination {
    File(FileLogConfig),
    Quickwit(QuickwitAuditLogger),
}

impl Destination {
    /// Maps the selected sink to the durable queue's backend label.
    fn target(&self) -> AuditMirrorTarget {
        match self {
            Self::File(_) => AuditMirrorTarget::File,
            Self::Quickwit(_) => AuditMirrorTarget::Quickwit,
        }
    }

    /// Sends the canonical PostgreSQL record to one configured mirror.
    async fn deliver(&self, record: &Value) -> Result<(), AuditLogError> {
        match self {
            Self::File(config) => {
                FileAuditLogger::new(config)
                    .await?
                    .write_mirror_record(record)
                    .await
            }
            Self::Quickwit(client) => client.write_mirror_record(record).await,
        }
    }
}

#[derive(QueryableByName)]
struct MirrorJob {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = BigInt)]
    audit_id: i64,
    #[diesel(sql_type = Timestamptz)]
    audit_created_at: DateTime<Utc>,
    #[diesel(sql_type = Integer)]
    attempts: i32,
}

#[derive(QueryableByName)]
struct SourceRecord {
    #[diesel(sql_type = Jsonb)]
    record: Value,
}

/// Projects committed audit rows to the configured secondary destination.
pub struct AuditMirrorWorker {
    destination: Destination,
}

impl AuditMirrorWorker {
    /// Loads the selected destination without testing network or file access.
    pub fn from_config(config: &AuditConfig) -> Result<Option<Self>, AuditLogError> {
        if !config.is_enabled() {
            return Ok(None);
        }
        let destination = match AuditLogBackend::from_str(&config.backend) {
            Some(AuditLogBackend::File) => Destination::File(config.file.clone()),
            Some(AuditLogBackend::Quickwit) => {
                Destination::Quickwit(QuickwitAuditLogger::configured(&config.quickwit)?)
            }
            _ => return Ok(None),
        };
        Ok(Some(Self { destination }))
    }

    /// Reads due jobs under the platform role and their source rows under the audit role.
    async fn due_records(
        &self,
        ctx: &WorkerCtx,
    ) -> Result<Vec<(MirrorJob, Option<Value>)>, WorkerError> {
        let backend = self.destination.target().as_str();
        ctx.tx_blocking(move |conn| {
            let jobs = diesel::sql_query(
                "SELECT id, tenant_id, attempts, (params->>'audit_id')::bigint AS audit_id,
                        (params->>'audit_created_at')::timestamptz AS audit_created_at
                 FROM mp_platform.async_job
                 WHERE kind='audit.mirror' AND state='pending' AND params->>'backend'=$1
                   AND COALESCE((params->>'next_attempt_at')::timestamptz, created_at) <= now()
                 ORDER BY COALESCE((params->>'next_attempt_at')::timestamptz, created_at), id
                 LIMIT $2",
            )
            .bind::<Text, _>(backend)
            .bind::<BigInt, _>(BATCH_SIZE as i64)
            .load::<MirrorJob>(conn)?;
            if jobs.is_empty() {
                return Ok(Vec::new());
            }
            TenantTx::enter_worker_role(conn, "audit")?;
            jobs.into_iter()
                .map(|job| {
                    let source = diesel::sql_query(
                        "SELECT to_jsonb(a) AS record FROM mp_audit.audit_log a
                     WHERE id=$1 AND created_at=$2 AND tenant_id=$3",
                    )
                    .bind::<BigInt, _>(job.audit_id)
                    .bind::<Timestamptz, _>(job.audit_created_at)
                    .bind::<SqlUuid, _>(job.tenant_id)
                    .get_result::<SourceRecord>(conn)
                    .optional()?;
                    Ok((job, source.map(|source| source.record)))
                })
                .collect()
        })
        .await
    }

    /// Removes work only after a sink receipt or the expiration of its authoritative row.
    async fn acknowledge(ctx: &WorkerCtx, id: Uuid) -> Result<(), WorkerError> {
        ctx.tx_blocking(move |conn| {
            diesel::sql_query(
                "DELETE FROM mp_platform.async_job WHERE id=$1 AND kind='audit.mirror'",
            )
            .bind::<SqlUuid, _>(id)
            .execute(conn)?;
            Ok(())
        })
        .await
    }

    /// Persists the attempt and its backoff so a restarted worker waits for the same deadline.
    async fn postpone(ctx: &WorkerCtx, job: &MirrorJob) -> Result<(), WorkerError> {
        let id = job.id;
        let delay = (5 * 2_i32.pow(job.attempts.clamp(0, 6) as u32)).min(300);
        let attempts = job.attempts.saturating_add(1);
        ctx.tx_blocking(move |conn| {
            diesel::sql_query(
                "UPDATE mp_platform.async_job
                 SET attempts=$2, params=jsonb_set(params, '{next_attempt_at}',
                    to_jsonb(now() + $3 * interval '1 second'))
                 WHERE id=$1 AND kind='audit.mirror' AND state='pending'",
            )
            .bind::<SqlUuid, _>(id)
            .bind::<Integer, _>(attempts)
            .bind::<Integer, _>(delay)
            .execute(conn)?;
            Ok(())
        })
        .await
    }
}

#[async_trait]
impl Worker for AuditMirrorWorker {
    /// Returns the worker's lease name.
    fn name(&self) -> &'static str {
        "audit_mirror"
    }

    /// Returns the idle polling cadence.
    fn interval(&self) -> Duration {
        Duration::from_secs(1)
    }

    /// Bounds work below the worker's shutdown drain timeout.
    fn batch_limit(&self) -> usize {
        BATCH_SIZE
    }

    /// Delivers one bounded batch and persists failures separately from the audit transaction.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let records = self.due_records(ctx).await?;
        let backend = self.destination.target().as_str();
        let mut handled = 0;
        for (job, record) in records {
            if ctx.cancel.is_cancelled() {
                break;
            }
            match record {
                None => Self::acknowledge(ctx, job.id).await?,
                Some(record) => {
                    if matches!(
                        tokio::time::timeout(DELIVERY_TIMEOUT, self.destination.deliver(&record))
                            .await,
                        Ok(Ok(()))
                    ) {
                        Self::acknowledge(ctx, job.id).await?;
                    } else {
                        metrics::inc_audit_mirror_failure(backend);
                        Self::postpone(ctx, &job).await?;
                        tracing::warn!(target: "audit.mirror", job_id = %job.id, backend, "audit mirror delivery deferred");
                    }
                }
            }
            handled += 1;
        }
        Ok(handled)
    }
}
