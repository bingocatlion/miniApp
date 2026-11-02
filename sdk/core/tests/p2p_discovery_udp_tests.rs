// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
#![cfg(not(target_arch = "wasm32"))]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use im_protocol::protocol::{P2pDiscoveryAdvertisement, P2pDiscoveryCapability, P2pEndpointInfo};
use mp_sdk_core::p2p::discovery::{
    NativeUdpP2pDiscoveryBackend, NativeUdpP2pDiscoveryConfig, P2pDiscoveryBackend,
    P2pDiscoveryCacheEvent, P2pDiscoveryService,
};
use tokio::time::{sleep, Duration, Instant};

#[tokio::test]
async fn native_udp_discovery_loopback_discovers_same_app_peer_and_filters_other_app() {
    let addr_a = unused_loopback_addr().await;
    let addr_b = unused_loopback_addr().await;

    let backend_a =
        NativeUdpP2pDiscoveryBackend::new(NativeUdpP2pDiscoveryConfig::loopback(addr_a, addr_b));
    let backend_b =
        NativeUdpP2pDiscoveryBackend::new(NativeUdpP2pDiscoveryConfig::loopback(addr_b, addr_a));
    let service_a = P2pDiscoveryService::new(-42, advertisement(-42, 10, 20), backend_a);
    let service_b = P2pDiscoveryService::new(-42, advertisement(-42, 11, 21), backend_b);

    service_a.start().await.expect("start service a");
    service_b.start().await.expect("start service b");

    let events_a = wait_for_events(&service_a, |events| {
        events.iter().any(|event| {
            matches!(event, P2pDiscoveryCacheEvent::Discovered { peer } if peer.key.account_id == 11)
        })
    })
    .await;
    assert!(events_a.iter().any(|event| {
        matches!(event, P2pDiscoveryCacheEvent::Discovered { peer } if peer.key.account_id == 11)
    }));
    assert_eq!(service_a.list_peers_async(-42).await.len(), 1);

    service_a.stop().await.expect("stop service a");
    service_b.stop().await.expect("stop service b");

    let addr_c = unused_loopback_addr().await;
    let addr_d = unused_loopback_addr().await;
    let backend_c =
        NativeUdpP2pDiscoveryBackend::new(NativeUdpP2pDiscoveryConfig::loopback(addr_c, addr_d));
    let backend_d =
        NativeUdpP2pDiscoveryBackend::new(NativeUdpP2pDiscoveryConfig::loopback(addr_d, addr_c));
    let service_c = P2pDiscoveryService::new(-42, advertisement(-42, 10, 20), backend_c);
    let service_d = P2pDiscoveryService::new(-7, advertisement(-7, 11, 21), backend_d);
    service_c.start().await.expect("start service c");
    service_d.start().await.expect("start service d");

    let events_c = wait_for_events(&service_c, |events| {
        events.iter().any(|event| {
            matches!(
                event,
                P2pDiscoveryCacheEvent::IgnoredDifferentApp { app_id: -7 }
            )
        })
    })
    .await;
    assert!(events_c.iter().any(|event| {
        matches!(
            event,
            P2pDiscoveryCacheEvent::IgnoredDifferentApp { app_id: -7 }
        )
    }));
    assert!(service_c.list_peers_async(-42).await.is_empty());

    service_c.stop().await.expect("stop service c");
    service_d.stop().await.expect("stop service d");
}

#[tokio::test]
async fn native_udp_discovery_stop_is_idempotent() {
    let addr_a = unused_loopback_addr().await;
    let addr_b = unused_loopback_addr().await;
    let backend =
        NativeUdpP2pDiscoveryBackend::new(NativeUdpP2pDiscoveryConfig::loopback(addr_a, addr_b));
    backend
        .start_advertise(advertisement(-42, 10, 20))
        .await
        .expect("start advertise");
    backend.start_browse().await.expect("start browse");

    backend.stop().await.expect("first stop");
    backend.stop().await.expect("second stop");
}

async fn wait_for_events<F>(
    service: &P2pDiscoveryService<NativeUdpP2pDiscoveryBackend>,
    predicate: F,
) -> Vec<P2pDiscoveryCacheEvent>
where
    F: Fn(&[P2pDiscoveryCacheEvent]) -> bool,
{
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut collected = Vec::new();
    while Instant::now() < deadline {
        let events = service.poll_events().await.expect("poll events");
        if !events.is_empty() {
            collected.extend(events);
            if predicate(&collected) {
                return collected;
            }
        }
        sleep(Duration::from_millis(25)).await;
    }
    collected
}

async fn unused_loopback_addr() -> SocketAddr {
    let socket = tokio::net::UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .await
        .expect("bind ephemeral UDP");
    socket.local_addr().expect("local addr")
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
