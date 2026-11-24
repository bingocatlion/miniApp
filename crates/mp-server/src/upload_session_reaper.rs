//! Reclaims expired multipart uploads through the file worker.

use crate::{
    repository::{
        diesel_impl::upload_session::{UploadSessionRepository, UploadSessionState},
        RepositoryError,
    },
    services::upload_session::{clear_completion_intent, discard_open_upload},
    storage::StorageBackend,
    worker::{
        Clock, SystemClock, Worker, WorkerCtx, WorkerError, DEFAULT_BATCH_LIMIT, DRAIN_TIMEOUT,
    },
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use std::{sync::Arc, time::Duration};
use tokio::runtime::Handle;
use uuid::Uuid;

/// Bounded cleanup for abandoned upload sessions.
pub struct UploadSessionReaper {
    storage: Arc<dyn StorageBackend>,
    clock: Arc<dyn Clock>,
}

impl UploadSessionReaper {
    /// Uses the configured storage backend and the system clock.
    pub fn new(storage: Arc<dyn StorageBackend>) -> Self {
        Self::with_clock(storage, Arc::new(SystemClock))
    }

    /// Substitutes an explicit clock for tests and expedited maintenance.
    pub fn with_clock(storage: Arc<dyn StorageBackend>, clock: Arc<dyn Clock>) -> Self {
        Self { storage, clock }
    }

    /// Reclaims one eligible upload while its state is protected by the worker and row locks.
    async fn reap_one(
        &self,
        ctx: &WorkerCtx,
        tenant_id: Uuid,
        id: Uuid,
        cutoff: DateTime<Utc>,
    ) -> Result<bool, WorkerError> {
        let storage = self.storage.clone();
        let runtime = Handle::current();
        ctx.tx_blocking(move |connection| {
            let Some(mut session) =
                UploadSessionRepository::find_expired_locked(connection, tenant_id, id, cutoff)?
            else {
                return Ok(false);
            };
            runtime
                .block_on(async {
                    tokio::time::timeout(
                        DRAIN_TIMEOUT / 2,
                        discard_open_upload(storage.as_ref(), &session),
                    )
                    .await
                })
                .map_err(|_| RepositoryError::Internal("upload session cleanup timed out".into()))?
                .map_err(|_| RepositoryError::Internal("upload session cleanup failed".into()))?;
            clear_completion_intent(&mut session);
            session.state = UploadSessionState::Expired;
            UploadSessionRepository::save_locked(connection, &session)?;
            Ok(true)
        })
        .await
    }
}

#[async_trait]
impl Worker for UploadSessionReaper {
    /// Identifies the lease for the upload cleaner.
    fn name(&self) -> &'static str {
        "upload_session_reaper"
    }

    /// Selects the RLS role that manages file sessions.
    fn domain(&self) -> &'static str {
        "file"
    }

    /// Polls once per minute after a short batch.
    fn interval(&self) -> Duration {
        Duration::from_secs(60)
    }

    /// Reclaims one bounded batch.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let cutoff = self.clock.now();
        let candidates = ctx
            .tx_blocking(move |connection| {
                UploadSessionRepository::expired_candidates(
                    connection,
                    cutoff,
                    DEFAULT_BATCH_LIMIT as i64,
                )
            })
            .await?;
        tracing::debug!(
            worker = ctx.name,
            candidates = candidates.len(),
            "starting expired upload cleanup"
        );
        let mut first_error = None;
        let mut expired = 0;
        for (tenant_id, id) in candidates {
            if ctx.cancel.is_cancelled() {
                break;
            }
            match self.reap_one(ctx, tenant_id, id, cutoff).await {
                Ok(reaped) => expired += usize::from(reaped),
                Err(error @ WorkerError::LeaseLost) => return Err(error),
                Err(error) => {
                    tracing::warn!(worker = ctx.name, session_id = %id, "expired upload remains eligible for retry");
                    first_error.get_or_insert(error);
                }
            }
        }
        tracing::debug!(
            worker = ctx.name,
            expired,
            "finished expired upload cleanup"
        );
        first_error.map_or(Ok(expired), Err)
    }
}
