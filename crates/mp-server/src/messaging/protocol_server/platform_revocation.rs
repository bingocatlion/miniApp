//! Platform adapter for the shared online Wire2 authorization checks.

use std::sync::Arc;

use mp_im::protocol::websocket::platform_revocation::PlatformSocket;
pub(super) use mp_im::protocol::websocket::platform_revocation::{
    PlatformRevocations, PlatformSockets,
};

use super::ProtocolServer;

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

    /// Starts online authority checks for this gateway's start cycle.
    pub(super) fn start_platform_revocations(&self) {
        let (Some(authority), Some(shutdown)) = (&self.wire2_gateway.platform, &self.shutdown_tx)
        else {
            return;
        };
        #[cfg(feature = "redis-cache")]
        let revocations = PlatformRevocations::start(
            Arc::clone(&self.platform_sockets),
            authority.shared(),
            Some(shutdown.subscribe()),
            self.platform_revocation_cache.read().clone(),
        );
        #[cfg(not(feature = "redis-cache"))]
        let revocations = PlatformRevocations::start_local(
            Arc::clone(&self.platform_sockets),
            authority.shared(),
            Some(shutdown.subscribe()),
        );
        *self.platform_revocation_tasks.lock() = Some(Arc::new(revocations));
    }

    /// Joins the online checks while retaining the original handle if shutdown is interrupted.
    pub(super) async fn stop_platform_revocations(&self) {
        let tasks = self.platform_revocation_tasks.lock().clone();
        if let Some(tasks) = tasks {
            tasks.shutdown().await;
            self.platform_revocation_tasks.lock().take();
        }
    }
}
