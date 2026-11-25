//! Leased PostgreSQL cleanup for P2P call lifecycle state.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use diesel::{sql_query, sql_types::BigInt, RunQueryDsl};

use super::call::P2pCallCleanupWorkerConfig;
use crate::worker::{Clock, Worker, WorkerCtx, WorkerError};

/// Removes expired call state across PostgreSQL host apps.
pub struct P2pCallStateCleaner {
    clock: Arc<dyn Clock>,
    retention: Duration,
    interval: Duration,
}

impl P2pCallStateCleaner {
    /// Builds a cleaner with an injected UTC clock and retention window.
    pub fn new(clock: Arc<dyn Clock>, retention: Duration, interval: Duration) -> Self {
        Self {
            clock,
            retention,
            interval,
        }
    }

    /// Enables fleet-wide cleanup only when the configured scope permits it.
    pub fn from_env(clock: Arc<dyn Clock>) -> Option<Self> {
        let config = P2pCallCleanupWorkerConfig::from_env_with_default_app_ids(Vec::new());
        if !P2pCallCleanupWorkerConfig::enabled_from_env()
            || P2pCallCleanupWorkerConfig::requires_explicit_app_ids_from_env()
            || !config.app_ids.is_empty()
        {
            return None;
        }
        Some(Self::new(
            clock,
            Duration::from_millis(config.retention_ms as u64),
            P2pCallCleanupWorkerConfig::interval_from_env(),
        ))
    }
}

#[async_trait]
impl Worker for P2pCallStateCleaner {
    /// Identifies the shared lease for call expiry.
    fn name(&self) -> &'static str {
        "p2p_call_state_cleanup"
    }

    /// Runs under the IM worker role.
    fn domain(&self) -> &'static str {
        "ab_im"
    }

    /// Returns the idle interval.
    fn interval(&self) -> Duration {
        self.interval
    }

    /// Deletes a limited batch under its lease fence.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let retention_ms = i64::try_from(self.retention.as_millis()).unwrap_or(i64::MAX);
        let cutoff = self
            .clock
            .now()
            .timestamp_millis()
            .saturating_sub(retention_ms);
        let batch_limit = self.batch_limit() as i64;
        tracing::debug!(
            worker = ctx.name,
            cutoff,
            batch_limit,
            "starting call state expiry batch"
        );
        ctx.tx_blocking(move |conn| {
            Ok(sql_query(
                "WITH expired AS (
                    SELECT tenant_id, app_id, call_id
                    FROM ab_im.p2p_call_states
                    WHERE updated_at < $1
                    ORDER BY updated_at, app_id, call_id
                    LIMIT $2 FOR UPDATE SKIP LOCKED
                )
                DELETE FROM ab_im.p2p_call_states AS call
                USING expired
                WHERE call.tenant_id = expired.tenant_id
                  AND call.app_id = expired.app_id
                  AND call.call_id = expired.call_id",
            )
            .bind::<BigInt, _>(cutoff)
            .bind::<BigInt, _>(batch_limit)
            .execute(conn)?)
        })
        .await
    }
}
