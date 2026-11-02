use std::sync::Arc;

use async_trait::async_trait;
use im_protocol::protocol::P2pDiscoveryAdvertisement;
use tokio::sync::Mutex;

use crate::errors::Result as SdkResult;

use super::{P2pDiscoveryCache, P2pDiscoveryCacheEvent, P2pDiscoveryPeer};

/// Event emitted by a concrete LAN discovery backend.
#[derive(Debug, Clone, PartialEq)]
pub enum P2pDiscoveryBackendEvent {
    AdvertisementReceived {
        advertisement: P2pDiscoveryAdvertisement,
        observed_at: i64,
    },
}

/// Platform-specific LAN discovery backend contract.
#[async_trait(?Send)]
pub trait P2pDiscoveryBackend: Send + Sync {
    async fn start_advertise(&self, advertisement: P2pDiscoveryAdvertisement) -> SdkResult<()>;
    async fn start_browse(&self) -> SdkResult<()>;
    async fn stop(&self) -> SdkResult<()>;
    async fn poll_events(&self) -> SdkResult<Vec<P2pDiscoveryBackendEvent>>;
}

#[async_trait(?Send)]
impl<B> P2pDiscoveryBackend for Arc<B>
where
    B: P2pDiscoveryBackend + ?Sized,
{
    async fn start_advertise(&self, advertisement: P2pDiscoveryAdvertisement) -> SdkResult<()> {
        (**self).start_advertise(advertisement).await
    }

    async fn start_browse(&self) -> SdkResult<()> {
        (**self).start_browse().await
    }

    async fn stop(&self) -> SdkResult<()> {
        (**self).stop().await
    }

    async fn poll_events(&self) -> SdkResult<Vec<P2pDiscoveryBackendEvent>> {
        (**self).poll_events().await
    }
}

/// SDK discovery service that validates backend events and owns the peer cache.
#[derive(Clone)]
pub struct P2pDiscoveryService<B> {
    app_id: i64,
    local_advertisement: P2pDiscoveryAdvertisement,
    backend: B,
    cache: Arc<Mutex<P2pDiscoveryCache>>,
}

impl<B> P2pDiscoveryService<B>
where
    B: P2pDiscoveryBackend + Clone,
{
    /// Create a discovery service for one app scope.
    pub fn new(app_id: i64, local_advertisement: P2pDiscoveryAdvertisement, backend: B) -> Self {
        Self {
            app_id,
            local_advertisement,
            backend,
            cache: Arc::new(Mutex::new(P2pDiscoveryCache::new(app_id))),
        }
    }

    /// Start advertising and browsing LAN peers.
    pub async fn start(&self) -> SdkResult<()> {
        self.start_with_advertisement(self.local_advertisement.clone())
            .await
    }

    /// Start using an updated local advertisement snapshot.
    pub async fn start_with_advertisement(
        &self,
        advertisement: P2pDiscoveryAdvertisement,
    ) -> SdkResult<()> {
        self.backend.start_advertise(advertisement).await?;
        self.backend.start_browse().await
    }

    /// Stop the platform backend. Backends must make repeated stop calls safe.
    pub async fn stop(&self) -> SdkResult<()> {
        self.backend.stop().await
    }

    /// Drain backend events and apply them to the app-scoped cache.
    pub async fn poll_events(&self) -> SdkResult<Vec<P2pDiscoveryCacheEvent>> {
        let backend_events = self.backend.poll_events().await?;
        let mut cache = self.cache.lock().await;
        let mut events = Vec::with_capacity(backend_events.len());
        for event in backend_events {
            match event {
                P2pDiscoveryBackendEvent::AdvertisementReceived {
                    advertisement,
                    observed_at,
                } => {
                    events.push(cache.upsert_advertisement(advertisement, observed_at));
                }
            }
        }
        Ok(events)
    }

    /// List current discovered peers for the requested app scope.
    pub async fn list_peers_async(&self, app_id: i64) -> Vec<P2pDiscoveryPeer> {
        self.cache.lock().await.list_peers(app_id)
    }

    /// Synchronous helper for tests and FFI wrappers that already run outside async locks.
    pub fn list_peers(&self, app_id: i64) -> Vec<P2pDiscoveryPeer> {
        if let Ok(cache) = self.cache.try_lock() {
            cache.list_peers(app_id)
        } else if app_id == self.app_id {
            Vec::new()
        } else {
            Vec::new()
        }
    }
}
