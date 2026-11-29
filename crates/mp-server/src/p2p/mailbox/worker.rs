use super::diesel::expire_mailbox_batch;
use crate::worker::{Clock, Worker, WorkerCtx, WorkerError, DEFAULT_BATCH_LIMIT};
use async_trait::async_trait;
use std::sync::Arc;
use std::time::Duration;

/// Removes expired IM mailbox entries in bounded, fenced batches.
pub struct P2pMailboxCleaner {
    clock: Arc<dyn Clock>,
}

impl P2pMailboxCleaner {
    /// Builds the cleaner with an injectable UTC clock.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self { clock }
    }
}

#[async_trait]
impl Worker for P2pMailboxCleaner {
    /// Lease name selected by the worker role.
    fn name(&self) -> &'static str {
        "p2p_mailbox_cleanup"
    }

    /// Runs deletions under the IM worker's existing RLS policy.
    fn domain(&self) -> &'static str {
        "ab_im"
    }

    /// Sweeps every minute when the previous batch was below its limit.
    fn interval(&self) -> Duration {
        Duration::from_secs(60)
    }

    /// Deletes the oldest expired rows visible to the worker inside its lease fence.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let cutoff = self.clock.now().timestamp_millis();
        tracing::debug!(worker = ctx.name, cutoff, "starting mailbox expiry batch");
        ctx.tx_blocking(move |conn| {
            Ok(expire_mailbox_batch(
                conn,
                cutoff,
                DEFAULT_BATCH_LIMIT,
                None,
            )?)
        })
        .await
    }
}
