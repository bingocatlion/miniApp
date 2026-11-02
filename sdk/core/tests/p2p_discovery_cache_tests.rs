// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use im_protocol::protocol::{P2pDiscoveryAdvertisement, P2pDiscoveryCapability, P2pEndpointInfo};
use mp_sdk_core::p2p::discovery::{P2pDiscoveryCache, P2pDiscoveryCacheEvent, P2pDiscoveryPeerKey};

#[test]
fn discovery_cache_tracks_peer_lifecycle_by_app_account_device() {
    let mut cache = P2pDiscoveryCache::new(-42);

    let first = advertisement(-42, 10, 20, "endpoint-a", "ticket-a", 1_000, 31_000);
    assert!(matches!(
        cache.upsert_advertisement(first.clone(), 1_000),
        P2pDiscoveryCacheEvent::Discovered { ref peer }
            if peer.key == P2pDiscoveryPeerKey::new(-42, 10, 20)
    ));

    assert!(matches!(
        cache.upsert_advertisement(first.clone(), 5_000),
        P2pDiscoveryCacheEvent::Noop
    ));
    assert_eq!(cache.list_peers(-42).len(), 1);

    let endpoint_changed = advertisement(-42, 10, 20, "endpoint-a", "ticket-b", 6_000, 36_000);
    assert!(matches!(
        cache.upsert_advertisement(endpoint_changed.clone(), 6_000),
        P2pDiscoveryCacheEvent::EndpointChanged { ref old_peer, ref new_peer }
            if old_peer.endpoint().endpoint_ticket == "ticket-a"
                && new_peer.endpoint().endpoint_ticket == "ticket-b"
    ));

    let mut capability_changed = endpoint_changed;
    capability_changed
        .capability
        .as_mut()
        .expect("capability")
        .background_listen_supported = true;
    assert!(matches!(
        cache.upsert_advertisement(capability_changed, 7_000),
        P2pDiscoveryCacheEvent::CapabilityChanged { ref peer, ref capability }
            if peer.key == P2pDiscoveryPeerKey::new(-42, 10, 20)
                && capability.background_listen_supported
    ));

    assert!(cache.get_peer(-42, 10, 20).is_some());
    let expired = cache.expire(40_000);
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].key, P2pDiscoveryPeerKey::new(-42, 10, 20));
    assert!(cache.get_peer(-42, 10, 20).is_none());
}

#[test]
fn discovery_cache_ignores_different_app_scope() {
    let mut cache = P2pDiscoveryCache::new(-42);

    assert!(matches!(
        cache.upsert_advertisement(
            advertisement(-7, 10, 20, "endpoint-a", "ticket-a", 1_000, 31_000),
            1_000
        ),
        P2pDiscoveryCacheEvent::IgnoredDifferentApp { app_id: -7 }
    ));

    assert!(cache.list_peers(-42).is_empty());
    assert!(cache.list_peers(-7).is_empty());
}

fn advertisement(
    app_id: i64,
    account_id: i64,
    device_id: i64,
    endpoint_id: &str,
    ticket: &str,
    issued_at: i64,
    expires_at: i64,
) -> P2pDiscoveryAdvertisement {
    P2pDiscoveryAdvertisement {
        app_id,
        account_id,
        device_id,
        endpoint_id: endpoint_id.to_string(),
        endpoint: Some(P2pEndpointInfo {
            endpoint_id: endpoint_id.to_string(),
            endpoint_ticket: ticket.to_string(),
            relay_url: String::new(),
            direct_addrs: vec!["192.168.1.10:45455".to_string()],
            updated_at: issued_at,
            web_relay_only: false,
        }),
        device_name: "device-a".to_string(),
        platform: "native".to_string(),
        capability: Some(P2pDiscoveryCapability {
            direct_p2p_supported: true,
            relay_supported: true,
            lan_discovery_supported: true,
            background_listen_supported: false,
            web_relay_only: false,
            protocols: vec!["mp-p2p-discovery-v1".to_string()],
        }),
        issued_at,
        expires_at,
        nonce: "nonce-a".to_string(),
        signature: vec![1, 2, 3],
    }
}
