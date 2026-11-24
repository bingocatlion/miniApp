//! Process drain and graceful shutdown sequencing.

use actix_web::dev::ServerHandle;
use std::{future::Future, time::Duration};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Maximum total worker shutdown time, including lease release.
const WORKER_STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// A process-scoped signal shared by shutdown and readiness.
#[derive(Clone, Default)]
pub struct ShutdownState(CancellationToken);

impl ShutdownState {
    /// Resolves as soon as the process leaves readiness.
    pub async fn draining(&self) {
        self.0.cancelled().await;
    }
}

/// Removes readiness, gives the load balancer time to drain, stops workers, and awaits HTTP.
/// The HTTP server enforces its configured grace period for outstanding connections.
pub async fn graceful_shutdown(
    state: ShutdownState,
    drain: Duration,
    worker_cancel: CancellationToken,
    mut workers: Vec<JoinHandle<()>>,
    before_http: impl Future<Output = ()>,
    http: ServerHandle,
) {
    state.0.cancel();
    tokio::time::sleep(drain).await;
    worker_cancel.cancel();

    let completed = tokio::time::timeout(
        WORKER_STOP_TIMEOUT,
        futures_util::future::join_all(workers.iter_mut()),
    )
    .await;
    match completed {
        Ok(results) => {
            for error in results.into_iter().filter_map(Result::err) {
                tracing::error!(%error, "worker shutdown task failed");
            }
        }
        Err(_) => {
            for worker in workers {
                worker.abort();
            }
            tracing::warn!("worker shutdown exceeded the lease release deadline");
        }
    }

    before_http.await;
    http.stop(true).await;
}
