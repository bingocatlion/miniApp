// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

use async_trait::async_trait;
use im_protocol::protocol::{P2pDiscoveryAdvertisement, P2pDiscoveryCapability, P2pEndpointInfo};
use mp_sdk_core::errors::Result as SdkResult;
use mp_sdk_core::p2p::discovery::{
    P2pDiscoveryBackend, P2pDiscoveryBackendEvent, DEFAULT_DISCOVERY_MULTICAST_ADDR,
};
use mp_sdk_core::p2p::{
    MemoryP2pStorage, MockP2pTransport, P2pConfig, P2pDeliveryAck, P2pLocalIdentity, P2pPeerId,
    P2pServerState, P2pService, P2pStorage, P2pTransport, P2pTransportCapability,
    P2pTransportEnvelope,
};

#[test]
fn p2p_config_discovery_defaults_match_lan_discovery_policy() {
    let config = P2pConfig::default();

    assert!(!config.enabled);
    assert!(!config.discovery.enabled);
    assert_eq!(config.discovery.advertise_interval_ms, 5_000);
    assert_eq!(config.discovery.peer_ttl_ms, 30_000);
    assert_eq!(
        config.discovery.multicast_addr,
        DEFAULT_DISCOVERY_MULTICAST_ADDR
    );
    assert_eq!(config.discovery.max_packet_bytes, 8 * 1024);
}

#[tokio::test]
async fn p2p_service_starts_and_stops_configured_discovery_backend() {
    let backend = MockDiscoveryBackend::new();
    let mut config = P2pConfig::enabled();
    config.discovery.enabled = true;
    let service = p2p_service(config, backend.clone());

    service.start().await.expect("start p2p service");
    assert_eq!(service.state(), P2pServerState::Running);
    assert_eq!(backend.advertise_starts.load(Ordering::SeqCst), 1);
    assert_eq!(backend.browse_starts.load(Ordering::SeqCst), 1);

    let local = backend
        .last_advertisement()
        .expect("local discovery advertisement");
    assert_eq!(local.app_id, 7);
    assert_eq!(local.account_id, 42);
    assert_eq!(local.device_id, 1001);
    assert_eq!(local.endpoint_id, "endpoint-a");
    assert!(local.capability.unwrap().lan_discovery_supported);

    service.stop().await.expect("stop p2p service");
    assert_eq!(backend.stops.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn p2p_service_drains_discovery_updates_and_lists_peers() {
    let backend = MockDiscoveryBackend::new();
    backend.push_event(P2pDiscoveryBackendEvent::AdvertisementReceived {
        advertisement: advertisement(7, 55, 2002, "ticket-remote"),
        observed_at: 1_000,
    });
    let mut config = P2pConfig::enabled();
    config.discovery.enabled = true;
    let service = p2p_service(config, backend);

    service.start().await.expect("start p2p service");
    let events = service
        .poll_discovery_events(1_780_200_000_000)
        .await
        .expect("poll discovery events");
    assert_eq!(events.len(), 1);
    assert_eq!(service.list_discovered_peers(7).len(), 1);

    let updates = service.drain_discovery_updates();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].kind, "p2p.peer_discovered");
    assert!(updates[0].payload_json.contains("\"origin\":\"sdk_local\""));

    service.stop().await.expect("stop p2p service");
}

#[tokio::test]
async fn p2p_service_syncs_discovered_peer_to_peer_store() {
    let backend = MockDiscoveryBackend::new();
    backend.push_event(P2pDiscoveryBackendEvent::AdvertisementReceived {
        advertisement: advertisement(7, 55, 2002, "ticket-route-cache"),
        observed_at: 1_000,
    });
    let storage = Arc::new(MemoryP2pStorage::new(7));
    let mut config = P2pConfig::enabled();
    config.discovery.enabled = true;
    let service = p2p_service_with_storage(config, backend, storage.clone());

    service.start().await.expect("start p2p service");
    service
        .poll_discovery_events(1_780_200_000_000)
        .await
        .expect("poll discovery events");

    let peers = storage.list_peers(55).await.expect("list stored peers");
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].app_id, 7);
    assert_eq!(peers[0].account_id, 55);
    assert_eq!(peers[0].device_id, 2002);
    assert_eq!(peers[0].endpoint.endpoint_ticket, "ticket-route-cache");

    service.stop().await.expect("stop p2p service");
}

#[tokio::test]
async fn p2p_service_discovery_advertisement_uses_running_transport_ticket() {
    let backend = MockDiscoveryBackend::new();
    let mut config = P2pConfig::enabled();
    config.discovery.enabled = true;
    let storage: Arc<dyn P2pStorage> = Arc::new(MemoryP2pStorage::new(7));
    let transport = Arc::new(TicketedTransport::new("ticket-after-start"));
    let transport_dyn: Arc<dyn P2pTransport> = transport.clone();
    let identity = P2pLocalIdentity::new(P2pPeerId::new(7, 42, 1001, "endpoint-a"));
    let service = P2pService::new(config, identity, storage, transport_dyn)
        .with_discovery_backend(Arc::new(backend.clone()));

    service.start().await.expect("start p2p service");
    let local = backend
        .last_advertisement()
        .expect("local discovery advertisement after start");
    assert_eq!(
        local
            .endpoint
            .as_ref()
            .expect("advertised endpoint")
            .endpoint_ticket,
        "ticket-after-start"
    );

    service.stop().await.expect("stop p2p service");
}

fn p2p_service(config: P2pConfig, backend: MockDiscoveryBackend) -> P2pService {
    p2p_service_with_storage(config, backend, Arc::new(MemoryP2pStorage::new(7)))
}

fn p2p_service_with_storage(
    config: P2pConfig,
    backend: MockDiscoveryBackend,
    storage: Arc<MemoryP2pStorage>,
) -> P2pService {
    let storage: Arc<dyn P2pStorage> = storage;
    let transport: Arc<dyn P2pTransport> = Arc::new(MockP2pTransport::default());
    let identity = P2pLocalIdentity::new(P2pPeerId::new(7, 42, 1001, "endpoint-a"));
    P2pService::new(config, identity, storage, transport).with_discovery_backend(Arc::new(backend))
}

#[derive(Clone)]
struct TicketedTransport {
    ticket: Arc<Mutex<Option<String>>>,
    ticket_value: String,
}

impl TicketedTransport {
    fn new(ticket_value: &str) -> Self {
        Self {
            ticket: Arc::new(Mutex::new(None)),
            ticket_value: ticket_value.to_string(),
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl P2pTransport for TicketedTransport {
    fn capability(&self) -> P2pTransportCapability {
        P2pTransportCapability::native_full()
    }

    fn endpoint_ticket(&self) -> Option<String> {
        self.ticket.lock().expect("ticket lock").clone()
    }

    async fn start(&self, _identity: &P2pLocalIdentity) -> SdkResult<()> {
        *self.ticket.lock().expect("ticket lock") = Some(self.ticket_value.clone());
        Ok(())
    }

    async fn stop(&self) -> SdkResult<()> {
        *self.ticket.lock().expect("ticket lock") = None;
        Ok(())
    }

    async fn send_envelope(
        &self,
        _peer: &mp_sdk_core::p2p::P2pDevicePeer,
        envelope: P2pTransportEnvelope,
    ) -> SdkResult<P2pDeliveryAck> {
        Ok(P2pDeliveryAck {
            trace_id: envelope.trace_id,
            success: true,
        })
    }

    async fn drain_inbound_envelopes(&self) -> SdkResult<Vec<P2pTransportEnvelope>> {
        Ok(Vec::new())
    }
}

#[derive(Clone, Default)]
struct MockDiscoveryBackend {
    advertise_starts: Arc<AtomicUsize>,
    browse_starts: Arc<AtomicUsize>,
    stops: Arc<AtomicUsize>,
    last_advertisement: Arc<Mutex<Option<P2pDiscoveryAdvertisement>>>,
    events: Arc<Mutex<Vec<P2pDiscoveryBackendEvent>>>,
}

impl MockDiscoveryBackend {
    fn new() -> Self {
        Self::default()
    }

    fn push_event(&self, event: P2pDiscoveryBackendEvent) {
        self.events.lock().expect("events lock").push(event);
    }

    fn last_advertisement(&self) -> Option<P2pDiscoveryAdvertisement> {
        self.last_advertisement
            .lock()
            .expect("advertisement lock")
            .clone()
    }
}

#[async_trait(?Send)]
impl P2pDiscoveryBackend for MockDiscoveryBackend {
    async fn start_advertise(&self, advertisement: P2pDiscoveryAdvertisement) -> SdkResult<()> {
        self.advertise_starts.fetch_add(1, Ordering::SeqCst);
        *self.last_advertisement.lock().expect("advertisement lock") = Some(advertisement);
        Ok(())
    }

    async fn start_browse(&self) -> SdkResult<()> {
        self.browse_starts.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn stop(&self) -> SdkResult<()> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn poll_events(&self) -> SdkResult<Vec<P2pDiscoveryBackendEvent>> {
        Ok(std::mem::take(
            &mut *self.events.lock().expect("events lock"),
        ))
    }
}

fn advertisement(
    app_id: i64,
    account_id: i64,
    device_id: i64,
    ticket: &str,
) -> P2pDiscoveryAdvertisement {
    P2pDiscoveryAdvertisement {
        app_id,
        account_id,
        device_id,
        endpoint_id: format!("endpoint-{device_id}"),
        endpoint: Some(P2pEndpointInfo {
            endpoint_id: format!("endpoint-{device_id}"),
            endpoint_ticket: ticket.to_string(),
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
