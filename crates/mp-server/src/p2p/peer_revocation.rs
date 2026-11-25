//! Bounded cleanup of P2P peers whose platform device keys were revoked.

use crate::worker::{Worker, WorkerCtx, WorkerError, DEFAULT_BATCH_LIMIT};
use async_trait::async_trait;
use diesel::{sql_query, sql_types::BigInt, QueryableByName, RunQueryDsl};
use std::time::Duration;

#[derive(QueryableByName)]
struct RemovedPeers {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

/// Removes revoked device peers under a fenced IM worker lease.
pub struct P2pPeerRevocationWorker;

#[async_trait]
impl Worker for P2pPeerRevocationWorker {
    /// Identifies the fleet-wide revocation cleanup lease.
    fn name(&self) -> &'static str {
        "p2p_peer_revocation"
    }

    /// Switches to the existing cross-tenant IM worker role for deletion.
    fn domain(&self) -> &'static str {
        "ab_im"
    }

    /// Checks for revoked device keys twice per 60-second discovery window.
    fn interval(&self) -> Duration {
        Duration::from_secs(30)
    }

    /// Deletes a bounded batch linked to revoked keys in the same tenant and host.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let removed = ctx
            .tx_blocking(|conn| {
                let result = sql_query("SELECT mp_im.purge_revoked_p2p_peers($1) AS count")
                    .bind::<BigInt, _>(DEFAULT_BATCH_LIMIT as i64)
                    .get_result::<RemovedPeers>(conn)?;
                Ok(result.count as usize)
            })
            .await?;
        tracing::debug!(worker = ctx.name, removed, "revoked P2P peers cleaned");
        Ok(removed)
    }
}
