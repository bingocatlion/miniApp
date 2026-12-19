//! Bounded TTL cleanup workers (f2 task 11.5).

use crate::{
    audit::{AuditDetails, AuditEntry, AuditLogManager, AuditWriter},
    outbox::TenantTxConn,
    worker::{Clock, Worker, WorkerCtx, WorkerError},
};
use async_trait::async_trait;
use chrono::TimeDelta;
use diesel::sql_types::{BigInt, Timestamptz, Uuid as SqlUuid};
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

const BATCH_LIMIT: usize = 1000;

/// Retains native account verification challenges for their full quota window.
pub struct NativeOtpCleaner {
    clock: Arc<dyn Clock>,
}

impl NativeOtpCleaner {
    /// Creates a cleaner with an injectable clock.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self { clock }
    }
}

#[async_trait]
impl Worker for NativeOtpCleaner {
    /// Identifies the native OTP retention lease.
    fn name(&self) -> &'static str {
        "native_otp_cleanup"
    }

    /// Uses the Auth worker role to clean across tenants.
    fn domain(&self) -> &'static str {
        "auth"
    }

    /// Sweeps expired challenges hourly.
    fn interval(&self) -> Duration {
        Duration::from_secs(3600)
    }

    /// Removes a single bounded batch under a current lease.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let cutoff = self
            .clock
            .now()
            .checked_sub_signed(TimeDelta::hours(24))
            .ok_or_else(|| WorkerError::Other("native OTP retention cutoff underflow".into()))?;
        let limit = self.batch_limit() as i64;
        let worker = ctx.name;
        ctx.tx_blocking(move |conn| {
            let deleted = sql_query(
                "WITH due AS (
                    SELECT id FROM mp_auth.native_otp_challenge
                    WHERE expires_at <= $1
                    ORDER BY expires_at, id
                    LIMIT $2 FOR UPDATE SKIP LOCKED
                 )
                 DELETE FROM mp_auth.native_otp_challenge challenge
                 USING due WHERE challenge.id = due.id",
            )
            .bind::<Timestamptz, _>(cutoff)
            .bind::<BigInt, _>(limit)
            .execute(conn)?;
            tracing::debug!(worker, %cutoff, deleted, "completed native OTP cleanup batch");
            Ok(deleted)
        })
        .await
    }
}

/// Cleans distribution credentials after their retention period.
pub struct DistributionCredentialCleaner {
    clock: Arc<dyn Clock>,
}

impl DistributionCredentialCleaner {
    /// Creates a cleaner with an injectable UTC clock.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self { clock }
    }
}

#[async_trait]
impl Worker for DistributionCredentialCleaner {
    /// Identifies the distribution TTL lease.
    fn name(&self) -> &'static str {
        "dist_credential_cleanup"
    }

    /// Uses distribution worker permissions for credential retention.
    fn domain(&self) -> &'static str {
        "dist"
    }

    /// Sweeps credentials hourly when the remaining batch is empty or partial.
    fn interval(&self) -> Duration {
        Duration::from_secs(3600)
    }

    /// Removes a bounded batch of credentials under its live lease.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let cutoff = self
            .clock
            .now()
            .checked_sub_signed(TimeDelta::hours(24))
            .ok_or_else(|| WorkerError::Other("distribution credential cutoff underflow".into()))?;
        let limit = self.batch_limit() as i64;
        tracing::debug!(worker = ctx.name, %cutoff, limit, "starting distribution credential cleanup");
        ctx.tx_blocking(move |conn| {
            // Read at most one batch from either index, then apply one aggregate delete limit.
            let result = sql_query(
                "WITH manifest_due AS (
                     SELECT tenant_id, token_hash AS digest, expires_at
                       FROM mp_dist.manifest_token
                      WHERE expires_at <= $1
                      ORDER BY expires_at, token_hash
                      LIMIT $2 FOR UPDATE SKIP LOCKED
                 ), launch_due AS (
                     SELECT tenant_id, ticket_hash AS digest, expires_at
                       FROM mp_dist.launch_ticket
                      WHERE expires_at <= $1
                      ORDER BY expires_at, ticket_hash
                      LIMIT $2 FOR UPDATE SKIP LOCKED
                 ), due AS (
                     SELECT tenant_id, digest, expires_at, false AS is_launch FROM manifest_due
                     UNION ALL
                     SELECT tenant_id, digest, expires_at, true AS is_launch FROM launch_due
                     ORDER BY expires_at, is_launch, digest
                     LIMIT $2
                 ), removed_manifest AS (
                     DELETE FROM mp_dist.manifest_token AS token USING due
                      WHERE NOT due.is_launch AND token.tenant_id = due.tenant_id
                        AND token.token_hash = due.digest
                     RETURNING 1
                 ), removed_launch AS (
                     DELETE FROM mp_dist.launch_ticket AS ticket USING due
                      WHERE due.is_launch AND ticket.tenant_id = due.tenant_id
                        AND ticket.ticket_hash = due.digest
                     RETURNING 1
                 )
                 SELECT (SELECT count(*) FROM removed_manifest)
                      + (SELECT count(*) FROM removed_launch) AS count",
            )
            .bind::<Timestamptz, _>(cutoff)
            .bind::<BigInt, _>(limit)
            .get_result::<DeletedCount>(conn)?;
            Ok(result.count as usize)
        })
        .await
    }
}

#[derive(QueryableByName)]
struct DeletedCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

/// Cleans expired idempotency keys in separate fenced batches.
pub struct IdempotencyKeyCleaner;

#[async_trait]
impl Worker for IdempotencyKeyCleaner {
    fn name(&self) -> &'static str {
        "ttl_cleaner"
    }

    fn interval(&self) -> Duration {
        Duration::from_secs(3600)
    }

    fn batch_limit(&self) -> usize {
        BATCH_LIMIT
    }

    /// Deletes at most 1000 expired idempotency keys in one fenced transaction.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        tracing::debug!(
            worker = ctx.name,
            batch_limit = BATCH_LIMIT,
            "starting idempotency TTL cleanup batch"
        );
        let count = ctx
            .tx_blocking(|connection| {
                let row = sql_query(
                    "WITH victims AS (
                         SELECT tenant_id, surface, principal, request_id
                           FROM mp_platform.idempotency_key
                          WHERE expires_at <= now()
                          ORDER BY expires_at, tenant_id, surface, principal, request_id
                          LIMIT $1
                          FOR UPDATE SKIP LOCKED
                     )
                     DELETE FROM mp_platform.idempotency_key AS key
                      USING victims
                      WHERE key.tenant_id = victims.tenant_id
                        AND key.surface = victims.surface
                        AND key.principal = victims.principal
                        AND key.request_id = victims.request_id
                     RETURNING 1::bigint AS count",
                )
                .bind::<BigInt, _>(i64::try_from(BATCH_LIMIT).unwrap_or(i64::MAX))
                .load::<DeletedCount>(connection)?;
                Ok(row.iter().map(|deleted| deleted.count).sum::<i64>() as usize)
            })
            .await?;
        tracing::debug!(
            worker = ctx.name,
            deleted = count,
            "finished idempotency TTL cleanup batch"
        );
        Ok(count)
    }
}

/// Expires pending approval records under the Audit worker lease.
pub struct ApprovalExpiryCleaner {
    clock: Arc<dyn Clock>,
    audit: Option<Arc<AuditLogManager>>,
}

impl ApprovalExpiryCleaner {
    /// Creates an approval cleaner with the supplied clock.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self { clock, audit: None }
    }

    /// Keeps expiry audits on the configured audit mirroring path.
    pub fn with_audit(mut self, audit: Option<Arc<AuditLogManager>>) -> Self {
        self.audit = audit;
        self
    }
}

#[derive(QueryableByName)]
struct ExpiredApproval {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
}

#[async_trait]
impl Worker for ApprovalExpiryCleaner {
    /// Identifies the durable expiry lease.
    fn name(&self) -> &'static str {
        "approval_expiry"
    }

    /// Uses the Audit worker's cross-tenant role for approvals and their audit rows.
    fn domain(&self) -> &'static str {
        "audit"
    }

    /// Polls once per minute when there is no full batch remaining.
    fn interval(&self) -> Duration {
        Duration::from_secs(60)
    }

    /// Caps the rows changed in one fenced transaction.
    fn batch_limit(&self) -> usize {
        BATCH_LIMIT
    }

    /// Expires only due pending approvals and records an audit for every changed row.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let now = self.clock.now();
        let audit = self.audit.clone();
        let limit = self.batch_limit() as i64;
        tracing::debug!(worker = ctx.name, %now, limit, "scanning due approvals");
        let count = ctx
            .tx_blocking(move |conn| {
                let expired = sql_query(
                    "WITH due AS (
                    SELECT id FROM mp_audit.approval
                    WHERE state='pending' AND expires_at <= $1
                    ORDER BY expires_at,id LIMIT $2 FOR UPDATE SKIP LOCKED
                 )
                 UPDATE mp_audit.approval AS approval SET state='expired'
                 FROM due WHERE approval.id=due.id RETURNING approval.id,approval.tenant_id",
                )
                .bind::<Timestamptz, _>(now)
                .bind::<BigInt, _>(limit)
                .load::<ExpiredApproval>(conn)?;
                for approval in &expired {
                    let entry = AuditEntry {
                        surface: "admin".into(),
                        actor_kind: "system".into(),
                        actor_id: "approval_expiry".into(),
                        action: "approval.expired".into(),
                        resource_ref: approval.id.to_string(),
                        created_at: now,
                        details: AuditDetails::State {
                            before: json!({"from":"pending"}),
                            after: json!({"to":"expired","reason":"deadline_elapsed"}),
                        },
                    };
                    let mut tx = TenantTxConn::new(conn, approval.tenant_id);
                    if let Some(audit) = &audit {
                        audit.write_in(&mut tx, entry)?;
                    } else {
                        AuditWriter.write_in(&mut tx, entry)?;
                    }
                }
                Ok(expired.len())
            })
            .await?;
        tracing::debug!(worker = ctx.name, count, "finished approval expiry batch");
        Ok(count)
    }
}
