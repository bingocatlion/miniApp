//! Periodic and event-driven validation of online platform Wire2 authorizations.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use tokio::{sync::broadcast, time::MissedTickBehavior};

use super::ProtocolServer;
use crate::messaging::{
    connection_adapter::PlatformSocket, wire2_auth::PlatformSessionAuthenticator,
};

const SWEEP_INTERVAL: Duration = Duration::from_secs(30);
const BATCH_SIZE: usize = 250;

pub(super) type PlatformSockets = parking_lot::Mutex<BTreeMap<String, PlatformSocket>>;

impl ProtocolServer {
    /// Tracks the actor independently of its initial handshake or later reauthentication.
    pub(in crate::messaging) fn track_platform_socket(&self, id: String, socket: PlatformSocket) {
        self.platform_sockets.lock().insert(id, socket);
    }

    /// Removes the weak control handle when the WebSocket actor stops.
    pub(in crate::messaging) fn untrack_platform_socket(&self, id: &str) {
        self.platform_sockets.lock().remove(id);
    }

    /// Configures event-driven revocation using the same Redis namespace as the OAuth worker.
    #[cfg(feature = "redis-cache")]
    pub fn set_platform_revocation_cache(&self, cache: mp_infra::cache::CacheClient) {
        *self.platform_revocation_cache.write() = Some(cache);
    }

    /// Starts the 30-second authority sweep and an optional Redis listener, bound to this start cycle.
    pub(super) fn start_platform_revocations(&self) {
        let (Some(authority), Some(shutdown)) = (&self.wire2_gateway.platform, &self.shutdown_tx)
        else {
            return;
        };
        let signals = Arc::new(tokio::sync::Notify::new());
        let task = tokio::spawn(sweep_loop(
            Arc::clone(&self.platform_sockets),
            Arc::clone(authority),
            Arc::clone(&signals),
            shutdown.subscribe(),
        ));
        let mut tasks = self.platform_revocation_tasks.lock();
        tasks.push(task);
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = self.platform_revocation_cache.read().clone() {
            tasks.push(tokio::spawn(listen(cache, signals)));
        }
    }

    /// Stops the active tasks before allowing another start cycle.
    pub(super) fn stop_platform_revocations(&self) {
        for task in self.platform_revocation_tasks.lock().drain(..) {
            task.abort();
        }
    }
}

/// Rechecks the authoritative session without using Redis payloads as revocation instructions.
async fn sweep_loop(
    sockets: Arc<PlatformSockets>,
    authority: Arc<PlatformSessionAuthenticator>,
    signals: Arc<tokio::sync::Notify>,
    mut shutdown: broadcast::Receiver<()>,
) {
    let mut timer = tokio::time::interval(SWEEP_INTERVAL);
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = shutdown.recv() => break,
            _ = timer.tick() => {},
            _ = signals.notified() => {
                // Coalesce bursts of committed receipts into one bounded sweep.
                tokio::time::sleep(Duration::from_millis(250)).await;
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
async fn listen(cache: mp_infra::cache::CacheClient, signals: Arc<tokio::sync::Notify>) {
    use crate::oauth_revocation::IM_REVOCATION_CHANNEL;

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
