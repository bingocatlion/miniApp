use im_protocol::protocol::{
    uk_update, P2pDevicePeer, P2pDiscoveryAdvertisement, P2pDiscoveryCapability, P2pEndpointInfo,
    UkUpdate, UpdateP2pEndpointChangedCtor, UpdateP2pPeerCapabilityChangedCtor,
    UpdateP2pPeerDiscoveredCtor, UpdateP2pPeerExpiredCtor,
};
use prost::Message;

fn discovery_capability() -> P2pDiscoveryCapability {
    P2pDiscoveryCapability {
        direct_p2p_supported: true,
        relay_supported: true,
        lan_discovery_supported: true,
        background_listen_supported: false,
        web_relay_only: false,
        protocols: vec![
            "uakweb-p2p-discovery-v1".to_string(),
            "iroh-envelope-v1".to_string(),
        ],
    }
}

fn endpoint(ticket: &str) -> P2pEndpointInfo {
    P2pEndpointInfo {
        endpoint_id: "endpoint-a".to_string(),
        endpoint_ticket: ticket.to_string(),
        relay_url: "https://relay.example.test".to_string(),
        direct_addrs: vec!["192.168.1.10:45455".to_string()],
        updated_at: 1_780_200_000_000,
        web_relay_only: false,
    }
}

fn advertisement(ticket: &str) -> P2pDiscoveryAdvertisement {
    P2pDiscoveryAdvertisement {
        app_id: -42,
        account_id: 10_001,
        device_id: 20_001,
        endpoint_id: "endpoint-a".to_string(),
        endpoint: Some(endpoint(ticket)),
        device_name: "alice-phone".to_string(),
        platform: "ios".to_string(),
        capability: Some(discovery_capability()),
        issued_at: 1_780_200_000_000,
        expires_at: 1_780_200_030_000,
        nonce: "nonce-1".to_string(),
        signature: vec![1, 2, 3, 4],
    }
}

fn peer(ticket: &str) -> P2pDevicePeer {
    P2pDevicePeer {
        app_id: -42,
        account_id: 10_001,
        device_id: 20_001,
        endpoint: Some(endpoint(ticket)),
        device_name: "alice-phone".to_string(),
        platform: "ios".to_string(),
    }
}

#[test]
fn p2p_discovery_advertisement_roundtrips() {
    let original = advertisement("uakweb-iroh-v1:ticket-a");

    let mut encoded = Vec::new();
    original.encode(&mut encoded).expect("encode advertisement");
    let decoded =
        P2pDiscoveryAdvertisement::decode(encoded.as_slice()).expect("decode advertisement");

    assert_eq!(decoded, original);
    assert_eq!(decoded.app_id, -42);
    assert_eq!(
        decoded.endpoint.unwrap().endpoint_ticket,
        "uakweb-iroh-v1:ticket-a"
    );
}

#[test]
fn p2p_discovery_updates_roundtrip_through_uk_update() {
    let cases = vec![
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateP2pPeerDiscovered(
                UpdateP2pPeerDiscoveredCtor {
                    advertisement: Some(advertisement("uakweb-iroh-v1:ticket-a")),
                    date: 1_780_200_000_001,
                },
            )),
        },
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateP2pPeerExpired(
                UpdateP2pPeerExpiredCtor {
                    peer: Some(peer("uakweb-iroh-v1:ticket-a")),
                    date: 1_780_200_031_000,
                    reason: "ttl_expired".to_string(),
                },
            )),
        },
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateP2pEndpointChanged(
                UpdateP2pEndpointChangedCtor {
                    old_peer: Some(peer("uakweb-iroh-v1:ticket-a")),
                    new_peer: Some(peer("uakweb-iroh-v1:ticket-b")),
                    date: 1_780_200_010_000,
                },
            )),
        },
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateP2pPeerCapabilityChanged(
                UpdateP2pPeerCapabilityChangedCtor {
                    peer: Some(peer("uakweb-iroh-v1:ticket-a")),
                    capability: Some(discovery_capability()),
                    date: 1_780_200_020_000,
                },
            )),
        },
    ];

    for original in cases {
        let mut encoded = Vec::new();
        original.encode(&mut encoded).expect("encode update");
        let decoded = UkUpdate::decode(encoded.as_slice()).expect("decode update");
        assert_eq!(decoded, original);
    }
}
