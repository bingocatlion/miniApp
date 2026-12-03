//! Periodic and event-driven validation of online platform Wire2 authorizations.

use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
    time::Duration,
};

use im_protocol::server::session_auth::{AuthenticatedIdentity, Wire2SessionAuth};
use tokio::{
    sync::{broadcast, mpsc, Mutex, Notify},
    task::JoinHandle,
    time::MissedTickBehavior,
};
use tokio_util::sync::CancellationToken;

use super::{actor::Wire2WebSocketLink, registry::Wire2Socket};
use crate::{protocol::platform_auth::PlatformSessionAuthenticator, runtime::join_worker};

const SWEEP_INTERVAL: Duration = Duration::from_secs(30);
const BATCH_SIZE: usize = 250;

/// Active WebSocket controls indexed by their unique connection ID.
pub type PlatformSockets = parking_lot::Mutex<BTreeMap<String, PlatformSocket>>;

/// Weak control handle for an online socket, owned by the gateway's revocation sweep.
#[derive(Clone)]
pub struct PlatformSocket {
    connection_id: String,
    link: Weak<Mutex<Wire2Socket>>,
    auth: Weak<Wire2SessionAuth>,
    outbound: mpsc::WeakUnboundedSender<Vec<u8>>,
}

impl PlatformSocket {
    /// Tracks the actor without extending the life of its state or outbound queue.
    pub fn new(
        link: &Wire2WebSocketLink,
        auth: &Arc<Wire2SessionAuth>,
        outbound: &mpsc::UnboundedSender<Vec<u8>>,
    ) -> Self {
        Self {
            connection_id: link.connection_id.clone(),
            link: Arc::downgrade(&link.state),
            auth: Arc::downgrade(auth),
            outbound: outbound.downgrade(),
        }
    }

    /// Snapshots the latest platform identity with a bounded wait for an in-flight record.
    async fn identity(&self) -> Option<AuthenticatedIdentity> {
        let link = self.link.upgrade()?;
        let link = tokio::time::timeout(Duration::from_secs(1), link.lock())
            .await
            .ok()?;
        link.channel
            .identity()
            .cloned()
            .filter(|identity| identity.platform_binding.is_some())
    }

    /// Queues the terminal SESSION and close in nonce order if the checked identity is still bound.
    async fn revoke(&self, expected: &AuthenticatedIdentity) -> bool {
        let (Some(link), Some(auth), Some(outbound)) = (
            self.link.upgrade(),
            self.auth.upgrade(),
            self.outbound.upgrade(),
        ) else {
            return false;
        };
        let Ok(mut link) = tokio::time::timeout(Duration::from_secs(1), link.lock()).await else {
            return false;
        };
        link.channel
            .revoke(&self.connection_id, expected, &auth, &outbound)
            .await
    }
}

/// Keeps each gateway's online authority checks running until shutdown or drop.
pub struct PlatformRevocations {
    stop: CancellationToken,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl PlatformRevocations {
    /// Starts the PostgreSQL sweep with a signature independent of the Redis feature.
    pub fn start_local(
        sockets: Arc<PlatformSockets>,
        authority: PlatformSessionAuthenticator,
        shutdown: Option<broadcast::Receiver<()>>,
    ) -> Self {
        Self::start(
            sockets,
            authority,
            shutdown,
            #[cfg(feature = "redis-cache")]
            None,
        )
    }

    /// Starts PostgreSQL authority checks and the optional Redis wake-up listener.
    pub fn start(
        sockets: Arc<PlatformSockets>,
        authority: PlatformSessionAuthenticator,
        shutdown: Option<broadcast::Receiver<()>>,
        #[cfg(feature = "redis-cache")] cache: Option<mp_infra::cache::CacheClient>,
    ) -> Self {
        let stop = CancellationToken::new();
        let worker = tokio::spawn(run_workers(
            sockets,
            authority,
            stop.clone(),
            shutdown,
            #[cfg(feature = "redis-cache")]
            cache,
        ));
        Self {
            stop,
            worker: Mutex::new(Some(worker)),
        }
    }

    /// Stops intake and waits for the current authority batch and Redis listener to exit.
    /// An interrupted waiter can call shutdown again to join the same worker.
    pub async fn shutdown(&self) {
        self.stop.cancel();
        join_worker("online IM authorization", &self.worker).await;
    }
}

impl Drop for PlatformRevocations {
    /// Aborts the worker if its owner is dropped without an explicit shutdown.
    fn drop(&mut self) {
        if let Some(worker) = self.worker.get_mut().as_ref() {
            worker.abort();
        }
    }
}

/// Keeps the gateway stop signal, authority sweep and Redis listener inside one owned task.
async fn run_workers(
    sockets: Arc<PlatformSockets>,
    authority: PlatformSessionAuthenticator,
    stop: CancellationToken,
    shutdown: Option<broadcast::Receiver<()>>,
    #[cfg(feature = "redis-cache")] cache: Option<mp_infra::cache::CacheClient>,
) {
    let signals = Arc::new(Notify::new());
    let relay_shutdown = async {
        if let Some(mut receiver) = shutdown {
            tokio::select! {
                biased;
                _ = stop.cancelled() => {},
                _ = receiver.recv() => stop.cancel(),
            }
        }
    };
    let sweep = sweep_loop(sockets, authority, signals.clone(), &stop);
    #[cfg(feature = "redis-cache")]
    {
        let listener = async {
            if let Some(cache) = cache {
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => {},
                    _ = listen(cache, signals) => {},
                }
            }
        };
        tokio::join!(biased; relay_shutdown, sweep, listener);
    }
    #[cfg(not(feature = "redis-cache"))]
    tokio::join!(biased; relay_shutdown, sweep);
}

/// Rechecks the authoritative session without using Redis payloads as revocation instructions.
async fn sweep_loop(
    sockets: Arc<PlatformSockets>,
    authority: PlatformSessionAuthenticator,
    signals: Arc<Notify>,
    stop: &CancellationToken,
) {
    let mut timer = tokio::time::interval(SWEEP_INTERVAL);
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            _ = timer.tick() => {},
            _ = signals.notified() => {
                // Coalesce bursts of committed receipts into one bounded sweep.
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_millis(250)) => {},
                }
            },
        }
        let sockets: Vec<_> = sockets.lock().values().cloned().collect();
        let current: Vec<_> =
            futures_util::future::join_all(sockets.into_iter().map(|socket| async {
                let identity = socket.identity().await?;
                Some((socket, identity))
            }))
            .await
            .into_iter()
            .flatten()
            .collect();
        for batch in current.chunks(BATCH_SIZE) {
            if stop.is_cancelled() {
                return;
            }
            let identities = batch.iter().map(|(_, identity)| identity.clone()).collect();
            let positions = match authority.inactive_online_positions(identities).await {
                Ok(positions) => positions,
                Err(error) => {
                    tracing::debug!(
                        count = batch.len(),
                        status = error.code,
                        "online IM revocation authority unavailable"
                    );
                    continue;
                }
            };
            let count = positions.len();
            let results = futures_util::future::join_all(positions.into_iter().map(|position| {
                let (socket, identity) = &batch[position];
                socket.revoke(identity)
            }))
            .await;
            if results.contains(&false) {
                // A concurrent reauthentication or in-flight frame changed the snapshot.
                signals.notify_one();
            }
            tracing::debug!(
                checked = batch.len(),
                inactive = count,
                "checked online IM authority"
            );
        }
    }
}

/// Reconnects to the namespaced channel without delaying the local PostgreSQL sweep.
#[cfg(feature = "redis-cache")]
async fn listen(cache: mp_infra::cache::CacheClient, signals: Arc<Notify>) {
    use mp_kernel::im_session::IM_REVOCATION_CHANNEL;

    loop {
        if let Ok(Ok(mut subscriber)) = tokio::time::timeout(
            Duration::from_secs(2),
            cache.subscribe(IM_REVOCATION_CHANNEL),
        )
        .await
        {
            // On reconnect the node may have missed an event while the cache was down.
            signals.notify_one();
            while let Ok(Some(_)) = subscriber.next_payload().await {
                signals.notify_one();
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
