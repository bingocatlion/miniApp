// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use im_protocol::protocol::{
    uk_update, uk_updates, P2pDiscoveryAdvertisement, P2pDiscoveryCapability, P2pEndpointInfo,
};
use mp_sdk_core::p2p::discovery::{
    discovery_event_to_sdk_update_json, discovery_event_to_uk_updates, P2pDiscoveryCacheEvent,
    P2pDiscoveryPeer, P2pDiscoveryPeerKey,
};

#[test]
fn discovery_events_convert_to_local_uk_updates_without_sync_cursors() {
    let event = P2pDiscoveryCacheEvent::Discovered {
        peer: peer("ticket-a"),
    };

    let updates =
        discovery_event_to_uk_updates(&event, 1_780_200_000_000).expect("discovered converts");
    let update_short = match updates.kind.expect("updates kind") {
        uk_updates::Kind::UpdateShort(update_short) => update_short,
        other => panic!("unexpected updates kind: {other:?}"),
    };
    assert_eq!(update_short.date, 1_780_200_000);

    match update_short
        .update
        .expect("short update")
        .kind
        .expect("update kind")
    {
        uk_update::Kind::UpdateP2pPeerDiscovered(update) => {
            assert_eq!(update.date, 1_780_200_000_000);
            assert_eq!(update.advertisement.unwrap().app_id, -42);
        }
        other => panic!("unexpected update kind: {other:?}"),
    }
}

#[test]
fn discovery_events_convert_to_sdk_local_update_json() {
    let event = P2pDiscoveryCacheEvent::EndpointChanged {
        old_peer: peer("ticket-a"),
        new_peer: peer("ticket-b"),
    };

    let sdk_update = discovery_event_to_sdk_update_json(&event, 1_780_200_000_000)
        .expect("endpoint changed converts");
    let payload: serde_json::Value =
        serde_json::from_str(&sdk_update.payload_json).expect("payload json");

    assert_eq!(sdk_update.kind, "p2p.endpoint_changed");
    assert_eq!(payload["kind"], "p2p.endpoint_changed");
    assert_eq!(payload["origin"], "sdk_local");
    assert_eq!(payload["authority"], "local_observation");
    assert_eq!(payload["app_id"], -42);
    assert_eq!(payload["date"], 1_780_200_000_000i64);
    assert_eq!(
        payload["new_peer"]["endpoint"]["endpoint_ticket"],
        "ticket-b"
    );
}

fn peer(ticket: &str) -> P2pDiscoveryPeer {
    let advertisement = P2pDiscoveryAdvertisement {
        app_id: -42,
        account_id: 10,
        device_id: 20,
        endpoint_id: "endpoint-a".to_string(),
        endpoint: Some(endpoint(ticket)),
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
        issued_at: 1_000,
        expires_at: 31_000,
        nonce: "nonce-a".to_string(),
        signature: vec![1, 2, 3],
    };
    P2pDiscoveryPeer {
        key: P2pDiscoveryPeerKey::new(-42, 10, 20),
        advertisement,
        first_seen_at: 1_000,
        last_seen_at: 1_000,
    }
}

fn endpoint(ticket: &str) -> P2pEndpointInfo {
    P2pEndpointInfo {
        endpoint_id: "endpoint-a".to_string(),
        endpoint_ticket: ticket.to_string(),
        relay_url: String::new(),
        direct_addrs: Vec::new(),
        updated_at: 1_000,
        web_relay_only: false,
    }
}
