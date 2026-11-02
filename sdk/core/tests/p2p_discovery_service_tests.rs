// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Mutex,
};

use async_trait::async_trait;
use im_protocol::protocol::{P2pDiscoveryAdvertisement, P2pDiscoveryCapability, P2pEndpointInfo};
use mp_sdk_core::errors::Result as SdkResult;
use mp_sdk_core::p2p::discovery::{
    P2pDiscoveryBackend, P2pDiscoveryBackendEvent, P2pDiscoveryCacheEvent, P2pDiscoveryService,
};

#[tokio::test]
async fn discovery_service_starts_advertise_and_browse_then_stops() {
    let backend = MockDiscoveryBackend::new();
    let service = P2pDiscoveryService::new(-42, advertisement(-42, 10, 20), backend.clone());

    service.start().await.expect("start discovery");
    assert_eq!(backend.advertise_starts.load(Ordering::SeqCst), 1);
    assert_eq!(backend.browse_starts.load(Ordering::SeqCst), 1);
    assert!(backend.is_running.load(Ordering::SeqCst));

    service.stop().await.expect("stop discovery");
    service.stop().await.expect("stop is idempotent");
    assert_eq!(backend.stops.load(Ordering::SeqCst), 2);
    assert!(!backend.is_running.load(Ordering::SeqCst));
}

#[tokio::test]
async fn discovery_service_filters_backend_events_by_app_scope() {
    let backend = MockDiscoveryBackend::new();
    backend.push_event(P2pDiscoveryBackendEvent::AdvertisementReceived {
        advertisement: advertisement(-7, 10, 20),
        observed_at: 1_000,
    });
    backend.push_event(P2pDiscoveryBackendEvent::AdvertisementReceived {
        advertisement: advertisement(-42, 11, 21),
        observed_at: 2_000,
    });

    let service = P2pDiscoveryService::new(-42, advertisement(-42, 10, 20), backend);
    let events = service.poll_events().await.expect("poll events");

    assert_eq!(events.len(), 2);
    assert!(matches!(
        events[0],
        P2pDiscoveryCacheEvent::IgnoredDifferentApp { app_id: -7 }
    ));
    assert!(matches!(
        events[1],
        P2pDiscoveryCacheEvent::Discovered { ref peer }
            if peer.key.app_id == -42 && peer.key.account_id == 11 && peer.key.device_id == 21
    ));
    assert_eq!(service.list_peers(-42).len(), 1);
}

#[derive(Clone, Default)]
struct MockDiscoveryBackend {
    advertise_starts: Arc<AtomicUsize>,
    browse_starts: Arc<AtomicUsize>,
    stops: Arc<AtomicUsize>,
    is_running: Arc<AtomicBool>,
    events: Arc<Mutex<Vec<P2pDiscoveryBackendEvent>>>,
}

impl MockDiscoveryBackend {
    fn new() -> Self {
        Self::default()
    }

    fn push_event(&self, event: P2pDiscoveryBackendEvent) {
        self.events.lock().expect("events lock").push(event);
    }
}

#[async_trait(?Send)]
impl P2pDiscoveryBackend for MockDiscoveryBackend {
    async fn start_advertise(&self, _advertisement: P2pDiscoveryAdvertisement) -> SdkResult<()> {
        self.advertise_starts.fetch_add(1, Ordering::SeqCst);
        self.is_running.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn start_browse(&self) -> SdkResult<()> {
        self.browse_starts.fetch_add(1, Ordering::SeqCst);
        self.is_running.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn stop(&self) -> SdkResult<()> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        self.is_running.store(false, Ordering::SeqCst);
        Ok(())
    }

    async fn poll_events(&self) -> SdkResult<Vec<P2pDiscoveryBackendEvent>> {
        Ok(std::mem::take(
            &mut *self.events.lock().expect("events lock"),
        ))
    }
}

fn advertisement(app_id: i64, account_id: i64, device_id: i64) -> P2pDiscoveryAdvertisement {
    P2pDiscoveryAdvertisement {
        app_id,
        account_id,
        device_id,
        endpoint_id: format!("endpoint-{device_id}"),
        endpoint: Some(P2pEndpointInfo {
            endpoint_id: format!("endpoint-{device_id}"),
            endpoint_ticket: format!("ticket-{device_id}"),
            relay_url: String::new(),
            direct_addrs: Vec::new(),
            updated_at: 1_000,
            web_relay_only: false,
        }),
        device_name: format!("device-{device_id}"),
        platform: "native".to_string(),
        capability: Some(P2pDiscoveryCapability {
            direct_p2p_supported: true,
            relay_supported: true,
            lan_discovery_supported: true,
            background_listen_supported: false,
            web_relay_only: false,
            protocols: vec!["mp-p2p-discovery-v1".to_string()],
        }),
        issued_at: 1_000,
        expires_at: 31_000,
        nonce: format!("nonce-{device_id}"),
        signature: vec![1, 2, 3],
    }
}
