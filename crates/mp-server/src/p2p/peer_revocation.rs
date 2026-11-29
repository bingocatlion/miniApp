//! Bounded cleanup of P2P peers with revoked platform device keys or certificates.

use crate::{
    db::DbPool,
    repository::{diesel_impl::TenantTx, RepositoryError},
    worker::{Clock, SystemClock, Worker, WorkerCtx, WorkerError, DEFAULT_BATCH_LIMIT},
};
use async_trait::async_trait;
use diesel::{sql_query, sql_types::BigInt, QueryableByName, RunQueryDsl};
use mp_im::p2p::peer_revocation::{read_recent_events, scan_peer_proofs, PeerCursor};
use std::{sync::Arc, time::Duration};

pub use mp_im::p2p::peer_revocation::P2pPeerRevocationEvent;
pub(crate) use mp_im::p2p::peer_revocation::DELIVERY_BATCH_LIMIT;

#[derive(QueryableByName)]
struct RemovedPeers {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

/// Reads a bounded, sequenced batch for one app using that app's current tenant mapping.
pub async fn recent_revocations_for_app(
    pool: &DbPool,
    app_id: i64,
    after_id: i64,
) -> Result<Vec<P2pPeerRevocationEvent>, RepositoryError> {
    let pool = pool.clone();
    tokio::task::spawn_blocking(move || {
        let mut conn = pool.get()?;
        TenantTx::run_for_app(&mut conn, app_id, |conn, tenant_id| {
            Ok(read_recent_events(conn, tenant_id, app_id, after_id)?)
        })
    })
    .await
    .map_err(|_| RepositoryError::Internal("peer revocation reader failed".into()))?
}

/// Removes revoked device peers and their outdated certificates under a fenced IM lease.
pub struct P2pPeerRevocationWorker {
    clock: Arc<dyn Clock>,
    after: parking_lot::Mutex<Option<PeerCursor>>,
}

impl Default for P2pPeerRevocationWorker {
    /// Uses the platform clock for live certificate validity.
    fn default() -> Self {
        Self::with_clock(Arc::new(SystemClock))
    }
}

impl P2pPeerRevocationWorker {
    /// Checks committed certificates against the supplied clock.
    pub fn with_clock(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            after: parking_lot::Mutex::new(None),
        }
    }
}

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

    /// Drains bounded pages without sleeping between full pages of current proofs.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let after = *self.after.lock();
        let now = self.clock.now();
        let (handled, removed, next) = ctx
            .tx_blocking(move |conn| {
                let result = sql_query("SELECT mp_im.purge_revoked_p2p_peers($1) AS count")
                    .bind::<BigInt, _>(DEFAULT_BATCH_LIMIT as i64)
                    .get_result::<RemovedPeers>(conn)?;
                let removed_devices = result.count as usize;
                let remaining = DEFAULT_BATCH_LIMIT - removed_devices;
                if remaining == 0 {
                    return Ok((removed_devices, removed_devices, after));
                }
                let page =
                    scan_peer_proofs(conn, None, after, remaining, now).map_err(|error| {
                        RepositoryError::Internal(format!("peer certificate scan: {error}"))
                    })?;
                Ok((
                    removed_devices + page.checked,
                    removed_devices + page.removed,
                    page.next,
                ))
            })
            .await?;
        *self.after.lock() = next;
        tracing::debug!(worker = ctx.name, removed, "revoked P2P peers cleaned");
        Ok(handled)
    }
}
