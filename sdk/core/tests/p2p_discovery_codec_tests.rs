// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use im_protocol::protocol::{P2pDiscoveryAdvertisement, P2pDiscoveryCapability, P2pEndpointInfo};
use mp_sdk_core::p2p::discovery::{
    decode_discovery_packet, encode_discovery_packet, DISCOVERY_PACKET_MAGIC,
};

#[test]
fn discovery_codec_roundtrips_packet_with_magic_header() {
    let packet = encode_discovery_packet(&advertisement(), 8 * 1024).expect("encode packet");

    assert!(packet.starts_with(DISCOVERY_PACKET_MAGIC));
    let decoded = decode_discovery_packet(&packet, 8 * 1024).expect("decode packet");

    assert_eq!(decoded.app_id, -42);
    assert_eq!(decoded.endpoint.unwrap().endpoint_ticket, "ticket-a");
}

#[test]
fn discovery_codec_rejects_oversized_and_invalid_packets() {
    let err = encode_discovery_packet(&advertisement(), DISCOVERY_PACKET_MAGIC.len())
        .expect_err("packet should exceed limit");
    assert_eq!(err.error_type(), "InvalidInput");

    let err = decode_discovery_packet(b"not-mp", 8 * 1024).expect_err("bad magic rejected");
    assert_eq!(err.error_type(), "InvalidInput");

    let mut damaged = DISCOVERY_PACKET_MAGIC.to_vec();
    damaged.extend_from_slice(&[0xff, 0xff, 0xff]);
    let err = decode_discovery_packet(&damaged, 8 * 1024).expect_err("bad prost rejected");
    assert_eq!(err.error_type(), "InvalidInput");
    assert!(err.to_string().contains("Parse error"));
}

fn advertisement() -> P2pDiscoveryAdvertisement {
    P2pDiscoveryAdvertisement {
        app_id: -42,
        account_id: 10,
        device_id: 20,
        endpoint_id: "endpoint-a".to_string(),
        endpoint: Some(P2pEndpointInfo {
            endpoint_id: "endpoint-a".to_string(),
            endpoint_ticket: "ticket-a".to_string(),
            relay_url: String::new(),
            direct_addrs: Vec::new(),
            updated_at: 1_000,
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
        issued_at: 1_000,
        expires_at: 31_000,
        nonce: "nonce-a".to_string(),
        signature: vec![1, 2, 3],
    }
}
