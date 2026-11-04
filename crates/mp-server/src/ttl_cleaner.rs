//! Bounded TTL cleanup workers (f2 task 11.5).

use crate::worker::{Worker, WorkerCtx, WorkerError};
use async_trait::async_trait;
use diesel::sql_types::BigInt;
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use std::time::Duration;

const BATCH_LIMIT: usize = 1000;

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
