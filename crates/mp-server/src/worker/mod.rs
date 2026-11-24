//! Worker framework: PostgreSQL lease mutual exclusion, heartbeat, fencing, bounded batches
//! (`services/mp-server.md` §8, `reliable-processing` spec「worker 租约互斥」, f2 group 10).
//!
//! [`run_with_lease`] keeps one instance of a [`Worker`] running across the fleet:
//!
//! 1. take the lease `worker_lease(name)` (an expired lease changes holder and bumps `fencing`), else sleep
//!    `interval` and retry;
//! 2. heartbeat every `lease_ttl / 3`; zero rows updated → the lease is lost → cancel the worker;
//! 3. every write transaction goes through [`WorkerCtx::tx`], which first locks our live lease row `FOR SHARE`
//!    (the fence) — a stale holder's write rolls back;
//! 4. `tick` returns the number of items handled: 0 → sleep `interval`, ≥ `batch_limit` → run again at once,
//!    error → back off 1 s, 2 s … 30 s and count `mp_worker_tick_errors_total`;
//! 5. on cancel (lost lease or shutdown) wait for the running tick (≤ 30 s), then delete our lease row.
//!
//! The lease is the only single-instance mechanism (no Redis locks). [`start_for_roles`] starts the workers the
//! process role allows (`MP_ROLE`, `roles::RoleSet::workers`).
//!
//! Database roles: lease statements run as the service login role (member of `mp_platform_app`). Worker
//! transactions then switch to `mp_<domain>_worker` with no tenant set (`TenantTx::enter_worker_role`, RLS
//! `p_worker_all`), so the login role must also be a member of each `mp_<d>_worker` it runs. This is not the
//! system-tenant mode of `TenantTx::run_system` and its write whitelist does not apply.

pub mod lease;
pub mod metrics;

use crate::db::DbPool;
use crate::repository::diesel_impl::TenantTx;
use crate::repository::RepositoryError;
use crate::roles::RoleSet;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::connection::Connection;
use diesel::pg::PgConnection;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Default lease lifetime (§8: 30 s).
pub const DEFAULT_LEASE_TTL: Duration = Duration::from_secs(30);
/// Default bounded batch.
pub const DEFAULT_BATCH_LIMIT: usize = 1000;
/// Tick drain budget, leaving up to five seconds to end the heartbeat and release the lease.
pub const DRAIN_TIMEOUT: Duration = Duration::from_secs(25);
/// First and largest error back-off.
pub const BACKOFF_START: Duration = Duration::from_secs(1);
pub const BACKOFF_MAX: Duration = Duration::from_secs(30);

/// Injectable UTC time for background maintenance.
pub trait Clock: Send + Sync {
    /// Returns the current instant.
    fn now(&self) -> DateTime<Utc>;
}

/// Uses the host's system clock.
pub struct SystemClock;

impl Clock for SystemClock {
    /// Reads the current UTC time.
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// Failure of one tick.
#[derive(Debug, thiserror::Error)]
pub enum WorkerError {
    #[error(transparent)]
    Repository(#[from] RepositoryError),
    /// The fence found the lease gone: stop working, do not retry under this fencing.
    #[error("worker lease lost")]
    LeaseLost,
    #[error("{0}")]
    Other(String),
}

impl From<diesel::result::Error> for WorkerError {
    fn from(e: diesel::result::Error) -> Self {
        WorkerError::Repository(e.into())
    }
}

/// A background job run by exactly one instance at a time.
#[async_trait]
pub trait Worker: Send + Sync {
    /// Lease name, e.g. `ttl_cleaner` (one of `roles::BACKGROUND_WORKERS`).
    fn name(&self) -> &'static str;
    /// Domain of the `mp_<domain>_worker` role its transactions run as.
    fn domain(&self) -> &'static str {
        "platform"
    }
    /// Idle polling interval.
    fn interval(&self) -> Duration;
    /// Bounded batch size.
    fn batch_limit(&self) -> usize {
        DEFAULT_BATCH_LIMIT
    }
    /// Handles up to `batch_limit` items; returns how many (0 = nothing to do).
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError>;
}

/// What a tick may use: the pool, its lease identity and the cancel signal.
#[derive(Clone)]
pub struct WorkerCtx {
    pub pool: DbPool,
    pub name: &'static str,
    pub domain: &'static str,
    pub holder: String,
    pub fencing: i64,
    pub cancel: CancellationToken,
}

impl WorkerCtx {
    /// Runs `f` in a fenced worker transaction: the lease row is checked and locked `FOR SHARE` first (as the login
    /// role), then the transaction switches to `mp_<domain>_worker`; a lost lease rolls back, cancels the worker
    /// and returns [`WorkerError::LeaseLost`].
    /// Blocking: call it from `spawn_blocking` (see [`WorkerCtx::tx_blocking`]).
    pub fn tx<T, F>(&self, conn: &mut PgConnection, f: F) -> Result<T, WorkerError>
    where
        F: FnOnce(&mut PgConnection) -> Result<T, RepositoryError>,
    {
        let out = conn.transaction::<T, WorkerError, _>(|c| {
            if !lease::fence(c, self.name, &self.holder, self.fencing)? {
                return Err(WorkerError::LeaseLost);
            }
            TenantTx::enter_worker_role(c, self.domain)?;
            Ok(f(c)?)
        });
        if matches!(out, Err(WorkerError::LeaseLost)) {
            tracing::warn!(name = self.name, holder = %self.holder, epoch = self.fencing, "fence failed, write rolled back");
            self.cancel.cancel();
        }
        out
    }

    /// [`WorkerCtx::tx`] on a pooled connection in a blocking task.
    pub async fn tx_blocking<T, F>(&self, f: F) -> Result<T, WorkerError>
    where
        T: Send + 'static,
        F: FnOnce(&mut PgConnection) -> Result<T, RepositoryError> + Send + 'static,
    {
        let ctx = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = ctx.pool.get().map_err(RepositoryError::from)?;
            ctx.tx(&mut conn, f)
        })
        .await
        .map_err(|e| WorkerError::Other(format!("worker task failed: {e}")))?
    }
}

/// Exponential error back-off: 1 s, 2 s, 4 s … capped at 30 s; reset after a successful tick.
#[derive(Debug, Clone)]
pub struct Backoff {
    next: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self {
            next: BACKOFF_START,
        }
    }
}

impl Backoff {
    /// Delay before the next attempt; doubles the following one.
    pub fn next_delay(&mut self) -> Duration {
        let delay = self.next;
        self.next = (self.next * 2).min(BACKOFF_MAX);
        delay
    }

    pub fn reset(&mut self) {
        self.next = BACKOFF_START;
    }
}

/// Sleeps `d` unless `cancel` fires first; returns false when cancelled.
async fn sleep_or_cancel(d: Duration, cancel: &CancellationToken) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(d) => true,
        _ = cancel.cancelled() => false,
    }
}

/// Main loop of a held lease (§8 steps 4–5): ticks until `ctx.cancel` fires.
pub async fn tick_loop(worker: &dyn Worker, ctx: &WorkerCtx) {
    let name = worker.name();
    let mut backoff = Backoff::default();
    while !ctx.cancel.is_cancelled() {
        let tick = worker.tick(ctx);
        tokio::pin!(tick);
        let drained = async {
            ctx.cancel.cancelled().await;
            tokio::time::sleep(DRAIN_TIMEOUT).await;
        };
        let result = tokio::select! {
            r = &mut tick => r,
            _ = drained => {
                tracing::warn!(name, "tick still running {DRAIN_TIMEOUT:?} after cancel, abandoned");
                return;
            }
        };
        let pause = match result {
            Ok(n) => {
                backoff.reset();
                tracing::debug!(name, handled = n, "worker tick");
                if n >= worker.batch_limit() {
                    continue;
                }
                worker.interval()
            }
            Err(WorkerError::LeaseLost) => {
                ctx.cancel.cancel();
                return;
            }
            Err(e) => {
                metrics::inc_tick_errors(name);
                let delay = backoff.next_delay();
                tracing::warn!(name, error = %e, ?delay, "worker tick failed");
                delay
            }
        };
        if !sleep_or_cancel(pause, &ctx.cancel).await {
            return;
        }
    }
}

/// Lease settings of one process.
#[derive(Debug, Clone)]
pub struct LeaseConfig {
    pub ttl: Duration,
    /// `{hostname}:{pid}:{random}`.
    pub holder: String,
}

impl LeaseConfig {
    /// Default TTL and a fresh holder id for this process.
    pub fn for_process() -> Self {
        let host = std::env::var("HOSTNAME").unwrap_or_else(|_| "host".to_string());
        let holder = format!(
            "{host}:{}:{:08x}",
            std::process::id(),
            rand::random::<u32>()
        );
        Self {
            ttl: DEFAULT_LEASE_TTL,
            holder,
        }
    }
}

async fn blocking<T, F>(pool: &DbPool, f: F) -> Result<T, RepositoryError>
where
    T: Send + 'static,
    F: FnOnce(&mut PgConnection) -> Result<T, RepositoryError> + Send + 'static,
{
    let pool = pool.clone();
    tokio::task::spawn_blocking(move || {
        let mut conn = pool.get()?;
        f(&mut conn)
    })
    .await
    .map_err(|e| RepositoryError::Internal(format!("lease task failed: {e}")))?
}

/// Heartbeat task: extends the lease every `ttl / 3`; cancels `lost` when the lease is no longer ours.
fn spawn_heartbeat(
    pool: DbPool,
    name: &'static str,
    holder: String,
    fencing: i64,
    ttl: Duration,
    lost: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            if !sleep_or_cancel(ttl / 3, &lost).await {
                return;
            }
            let h = holder.clone();
            match blocking(&pool, move |c| lease::heartbeat(c, name, &h, fencing, ttl)).await {
                Ok(true) => {}
                Ok(false) => {
                    tracing::warn!(name, %holder, epoch = fencing, "worker lease lost");
                    lost.cancel();
                    return;
                }
                // A failed heartbeat is retried; if the lease expires meanwhile the next one updates 0 rows.
                Err(e) => tracing::warn!(name, error = %e, "worker heartbeat failed"),
            }
        }
    })
}

/// Runs `worker` whenever this process holds its lease, until `shutdown` fires (§8 steps 1–5).
pub async fn run_with_lease(
    worker: Arc<dyn Worker>,
    pool: DbPool,
    config: LeaseConfig,
    shutdown: CancellationToken,
) {
    let name = worker.name();
    while !shutdown.is_cancelled() {
        let holder = config.holder.clone();
        let ttl = config.ttl;
        let fencing = match blocking(&pool, move |c| lease::acquire(c, name, &holder, ttl)).await {
            Ok(Some(f)) => f,
            Ok(None) => {
                if !sleep_or_cancel(worker.interval(), &shutdown).await {
                    break;
                }
                continue;
            }
            Err(e) => {
                tracing::warn!(name, error = %e, "worker lease acquire failed");
                if !sleep_or_cancel(worker.interval(), &shutdown).await {
                    break;
                }
                continue;
            }
        };
        tracing::info!(name, holder = %config.holder, epoch = fencing, "worker lease acquired");
        metrics::set_lease_held(name, true);
        let cancel = shutdown.child_token();
        let heartbeat = spawn_heartbeat(
            pool.clone(),
            name,
            config.holder.clone(),
            fencing,
            config.ttl,
            cancel.clone(),
        );
        let ctx = WorkerCtx {
            pool: pool.clone(),
            name,
            domain: worker.domain(),
            holder: config.holder.clone(),
            fencing,
            cancel: cancel.clone(),
        };
        tick_loop(worker.as_ref(), &ctx).await;
        cancel.cancel();
        let _ = heartbeat.await;
        metrics::set_lease_held(name, false);
        let holder = config.holder.clone();
        if let Err(e) = blocking(&pool, move |c| lease::release(c, name, &holder, fencing)).await {
            tracing::warn!(name, error = %e, "worker lease release failed");
        }
        tracing::info!(
            name,
            epoch = fencing,
            shutdown = shutdown.is_cancelled(),
            "worker lease given up"
        );
    }
}

/// Workers among `available` that `roles` may run (`MP_ROLE`: `worker` / `all` run every platform worker, `auth`
/// also runs `signing_key_rotation`, `api` runs none).
pub fn select_for_roles(roles: &RoleSet, available: &[Arc<dyn Worker>]) -> Vec<Arc<dyn Worker>> {
    let allowed = roles.workers();
    available
        .iter()
        .filter(|w| allowed.contains(w.name()))
        .cloned()
        .collect()
}

/// Starts [`run_with_lease`] for every worker `roles` allows; the handles finish after `shutdown`.
pub fn start_for_roles(
    roles: &RoleSet,
    available: &[Arc<dyn Worker>],
    pool: DbPool,
    shutdown: CancellationToken,
) -> Vec<JoinHandle<()>> {
    let selected = select_for_roles(roles, available);
    tracing::info!(
        workers = ?selected.iter().map(|w| w.name()).collect::<Vec<_>>(),
        "starting workers"
    );
    let config = LeaseConfig::for_process();
    selected
        .into_iter()
        .map(|w| {
            tokio::spawn(run_with_lease(
                w,
                pool.clone(),
                config.clone(),
                shutdown.clone(),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_to_thirty_seconds_and_resets() {
        let mut b = Backoff::default();
        let seq: Vec<u64> = (0..7).map(|_| b.next_delay().as_secs()).collect();
        assert_eq!(seq, vec![1, 2, 4, 8, 16, 30, 30]);
        b.reset();
        assert_eq!(b.next_delay(), BACKOFF_START);
    }

    #[test]
    fn holder_names_host_and_pid() {
        let c = LeaseConfig::for_process();
        assert!(c.holder.contains(&format!(":{}:", std::process::id())));
        assert_eq!(c.ttl, DEFAULT_LEASE_TTL);
        assert_ne!(c.holder, LeaseConfig::for_process().holder, "random suffix");
    }
}
