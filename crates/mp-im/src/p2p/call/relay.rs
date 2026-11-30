//! P2P call relay for local sockets and an optional cluster bridge.

use std::sync::Arc;

use im_protocol::{
    protocol::uk_update,
    server::{MessageServer, ServerStorage},
};
use tokio::sync::RwLock;

use super::{
    socket::{deliver_local_call, is_call_device_online},
    P2pCallRelay,
};

/// Routes P2P signaling through the active Wire2 connections of this gateway.
struct LocalCallRelay<S: ServerStorage>(Arc<RwLock<MessageServer<S>>>);

#[async_trait::async_trait]
impl<S: ServerStorage + 'static> P2pCallRelay for LocalCallRelay<S> {
    /// Checks the exact device using the runtime's authenticated connection registry.
    async fn is_online(&self, app_id: i64, account_id: i64, device_id: i64) -> bool {
        let server = self.0.read().await;
        is_call_device_online(&server, app_id, account_id, device_id)
    }

    /// Delivers through the shared local call socket path.
    async fn send(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        expires_at: i64,
        update: uk_update::Kind,
    ) -> bool {
        let server = self.0.read().await;
        deliver_local_call(&server, app_id, account_id, device_id, expires_at, update).await
    }
}

/// Keeps handlers linked to the active relay through gateway startup and shutdown.
pub struct GatewayCallRelay {
    local: Arc<dyn P2pCallRelay>,
    #[cfg(feature = "redis-cache")]
    cluster: parking_lot::RwLock<Option<Arc<dyn P2pCallRelay>>>,
}

impl GatewayCallRelay {
    /// Builds the local relay before RPC registration or cluster startup.
    pub fn new<S: ServerStorage + 'static>(server: Arc<RwLock<MessageServer<S>>>) -> Self {
        Self {
            local: Arc::new(LocalCallRelay(server)),
            #[cfg(feature = "redis-cache")]
            cluster: parking_lot::RwLock::new(None),
        }
    }

    /// Provides the local-only destination for cluster subscribers.
    #[cfg(feature = "redis-cache")]
    pub fn local(&self) -> Arc<dyn P2pCallRelay> {
        self.local.clone()
    }

    /// Changes the active transport with the existing Redis push lifecycle.
    #[cfg(feature = "redis-cache")]
    pub fn set_cluster(&self, cluster: Option<Arc<dyn P2pCallRelay>>) {
        *self.cluster.write() = cluster;
    }

    /// Clones the active relay before touching any async dependencies.
    fn active(&self) -> Arc<dyn P2pCallRelay> {
        #[cfg(feature = "redis-cache")]
        if let Some(cluster) = self.cluster.read().clone() {
            return cluster;
        }
        self.local.clone()
    }
}

#[async_trait::async_trait]
impl P2pCallRelay for GatewayCallRelay {
    /// Checks the scoped recipient through the active relay.
    async fn is_online(&self, app_id: i64, account_id: i64, device_id: i64) -> bool {
        self.active().is_online(app_id, account_id, device_id).await
    }

    /// Delivers the original recipient, expiry and payload through the active relay.
    async fn send(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        expires_at: i64,
        update: uk_update::Kind,
    ) -> bool {
        self.active()
            .send(app_id, account_id, device_id, expires_at, update)
            .await
    }
}
