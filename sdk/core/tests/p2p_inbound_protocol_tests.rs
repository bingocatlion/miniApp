// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use im_protocol::protocol::{
    uk_update, uk_updates, P2pDevicePeer as ProtocolP2pDevicePeer, P2pDiscoveryAdvertisement,
    P2pDiscoveryCapability, P2pTransportEnvelope as ProtocolP2pTransportEnvelope, UkUpdate,
    UkUpdates, UpdateP2pEncryptedMessageCtor, UpdateP2pEndpointChangedCtor,
    UpdateP2pFileProgressCtor, UpdateP2pMailboxSyncedCtor, UpdateP2pPeerCapabilityChangedCtor,
    UpdateP2pPeerDiscoveredCtor, UpdateP2pPeerExpiredCtor, UpdateP2pPeerOfflineCtor,
    UpdateP2pPeerOnlineCtor, UpdatesCombinedCtor, UpdatesCtor,
};
use mp_sdk_core::p2p::{
    P2pDeviceTarget, P2pInboundMessage, P2pInboundProtocolDispatcher, P2pInboundProtocolEvent,
};
use prost::Message;

#[test]
fn inbound_protocol_dispatcher_decodes_uk_updates_payload() {
    let dispatcher = P2pInboundProtocolDispatcher::default();
    let inbound = inbound_message(encoded_p2p_encrypted_updates("trace-protocol-1"));

    let decoded = dispatcher
        .decode_updates(&inbound)
        .expect("decode im-protocol updates");

    let updates = match decoded.updates.kind.expect("updates kind") {
        uk_updates::Kind::Updates(updates) => updates,
        other => panic!("unexpected updates kind: {other:?}"),
    };
    assert_eq!(updates.updates.len(), 1);

    let update = updates.updates.into_iter().next().expect("first update");
    let p2p = match update.kind.expect("update kind") {
        uk_update::Kind::UpdateP2pEncryptedMessage(p2p) => p2p,
        other => panic!("unexpected update kind: {other:?}"),
    };
    let envelope = p2p.envelope.expect("p2p envelope");
    assert_eq!(envelope.trace_id, "trace-protocol-1");
    assert_eq!(envelope.sender_account_id, inbound.sender_device.account_id);
    assert_eq!(envelope.target_device_id, inbound.target_device.device_id);
}

#[test]
fn inbound_protocol_dispatcher_reports_parse_error_for_invalid_payload() {
    let dispatcher = P2pInboundProtocolDispatcher::default();
    let mut inbound = inbound_message(Vec::new());
    inbound.plaintext_payload = vec![0xff, 0xff, 0xff];

    let err = dispatcher
        .decode_updates(&inbound)
        .expect_err("invalid payload should fail");

    assert_eq!(err.error_type(), "InvalidInput");
}

#[test]
fn inbound_protocol_dispatcher_extracts_p2p_events_from_update_containers() {
    let dispatcher = P2pInboundProtocolDispatcher::default();
    let decoded = dispatcher
        .decode_updates(&inbound_message(encoded_mixed_p2p_updates()))
        .expect("decode mixed p2p updates");

    let events = dispatcher.extract_p2p_events(&decoded);

    assert_eq!(events.len(), 5);
    assert!(matches!(
        events[0],
        P2pInboundProtocolEvent::PeerOnline {
            account_id: 42,
            device_id: 1001,
            date: 10
        }
    ));
    assert!(matches!(
        events[1],
        P2pInboundProtocolEvent::EncryptedMessage { ref envelope }
            if envelope.trace_id == "trace-updates"
    ));
    assert!(matches!(
        events[2],
        P2pInboundProtocolEvent::FileProgress { ref transfer_id, completed_bytes: 64, total_bytes: 128, .. }
            if transfer_id == "transfer-1"
    ));
    assert!(matches!(
        events[3],
        P2pInboundProtocolEvent::MailboxSynced {
            pulled_count: 2,
            acked_count: 1,
            ..
        }
    ));
    assert!(matches!(
        events[4],
        P2pInboundProtocolEvent::PeerOffline { account_id: 42, device_id: 1001, ref reason, .. }
            if reason == "manual"
    ));
}

fn inbound_message(plaintext_payload: Vec<u8>) -> P2pInboundMessage {
    let sender = P2pDeviceTarget::new(7, 9, 9001);
    let target = P2pDeviceTarget::new(7, 42, 1001);
    P2pInboundMessage {
        trace_id: "trace-protocol-1".to_string(),
        sender_device: sender,
        target_device: target,
        payload_type: 1,
        route: 1,
        plaintext_payload,
        encrypted_file_refs: Vec::new(),
        created_at: 100,
        ttl_seconds: 60,
    }
}

fn encoded_mixed_p2p_updates() -> Vec<u8> {
    let updates = UkUpdates {
        kind: Some(uk_updates::Kind::UpdatesCombined(UpdatesCombinedCtor {
            updates: vec![
                UkUpdate {
                    kind: Some(uk_update::Kind::UpdateP2pPeerOnline(
                        UpdateP2pPeerOnlineCtor {
                            peer: Some(protocol_peer()),
                            date: 10,
                        },
                    )),
                },
                p2p_encrypted_update("trace-updates"),
                UkUpdate {
                    kind: Some(uk_update::Kind::UpdateP2pFileProgress(
                        UpdateP2pFileProgressCtor {
                            transfer_id: "transfer-1".to_string(),
                            trace_id: "trace-file".to_string(),
                            completed_bytes: 64,
                            total_bytes: 128,
                            state: "sending".to_string(),
                        },
                    )),
                },
                UkUpdate {
                    kind: Some(uk_update::Kind::UpdateP2pMailboxSynced(
                        UpdateP2pMailboxSyncedCtor {
                            app_id: 7,
                            account_id: 42,
                            device_id: 1001,
                            pulled_count: 2,
                            acked_count: 1,
                            date: 20,
                        },
                    )),
                },
                UkUpdate {
                    kind: Some(uk_update::Kind::UpdateP2pPeerOffline(
                        UpdateP2pPeerOfflineCtor {
                            peer: Some(protocol_peer()),
                            date: 30,
                            reason: "manual".to_string(),
                        },
                    )),
                },
            ],
            users: Vec::new(),
            chats: Vec::new(),
            date: 100,
            seq_start: 1,
            seq: 2,
        })),
    };

    updates.encode_to_vec()
}

fn encoded_p2p_short_offline_update() -> Vec<u8> {
    let updates = UkUpdates {
        kind: Some(uk_updates::Kind::UpdateShort(
            im_protocol::protocol::UpdateShortCtor {
                update: Some(UkUpdate {
                    kind: Some(uk_update::Kind::UpdateP2pPeerOffline(
                        UpdateP2pPeerOfflineCtor {
                            peer: Some(protocol_peer()),
                            date: 30,
                            reason: "manual".to_string(),
                        },
                    )),
                }),
                date: 30,
            },
        )),
    };

    updates.encode_to_vec()
}

fn protocol_peer() -> ProtocolP2pDevicePeer {
    ProtocolP2pDevicePeer {
        app_id: 7,
        account_id: 42,
        device_id: 1001,
        endpoint: None,
        device_name: "iPhone".to_string(),
        platform: "ios".to_string(),
        same_user: false,
    }
}

#[test]
fn inbound_protocol_dispatcher_extracts_p2p_event_from_update_short() {
    let dispatcher = P2pInboundProtocolDispatcher::default();
    let decoded = dispatcher
        .decode_updates(&inbound_message(encoded_p2p_short_offline_update()))
        .expect("decode short p2p update");

    let events = dispatcher.extract_p2p_events(&decoded);

    assert_eq!(events.len(), 1);
    assert!(matches!(
        events[0],
        P2pInboundProtocolEvent::PeerOffline {
            account_id: 42,
            device_id: 1001,
            date: 30,
            ref reason
        } if reason == "manual"
    ));
}

#[test]
fn inbound_protocol_dispatcher_extracts_discovery_events() {
    let dispatcher = P2pInboundProtocolDispatcher::default();
    let decoded = dispatcher
        .decode_updates(&inbound_message(encoded_p2p_discovery_updates()))
        .expect("decode p2p discovery updates");

    let events = dispatcher.extract_p2p_events(&decoded);

    assert_eq!(events.len(), 4);
    assert!(matches!(
        events[0],
        P2pInboundProtocolEvent::PeerDiscovered { ref advertisement, date: 40 }
            if advertisement.app_id == 7 && advertisement.endpoint_id == "endpoint-a"
    ));
    assert!(matches!(
        events[1],
        P2pInboundProtocolEvent::PeerExpired { ref peer, date: 50, ref reason }
            if peer.device_id == 1001 && reason == "ttl_expired"
    ));
    assert!(matches!(
        events[2],
        P2pInboundProtocolEvent::EndpointChanged { ref old_peer, ref new_peer, date: 60 }
            if old_peer.endpoint.as_ref().unwrap().endpoint_ticket == "ticket-a"
                && new_peer.endpoint.as_ref().unwrap().endpoint_ticket == "ticket-b"
    ));
    assert!(matches!(
        events[3],
        P2pInboundProtocolEvent::PeerCapabilityChanged { ref peer, ref capability, date: 70 }
            if peer.account_id == 42 && capability.lan_discovery_supported
    ));
}

fn encoded_p2p_discovery_updates() -> Vec<u8> {
    let updates = UkUpdates {
        kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
            updates: vec![
                UkUpdate {
                    kind: Some(uk_update::Kind::UpdateP2pPeerDiscovered(
                        UpdateP2pPeerDiscoveredCtor {
                            advertisement: Some(discovery_advertisement("ticket-a")),
                            date: 40,
                        },
                    )),
                },
                UkUpdate {
                    kind: Some(uk_update::Kind::UpdateP2pPeerExpired(
                        UpdateP2pPeerExpiredCtor {
                            peer: Some(protocol_peer()),
                            date: 50,
                            reason: "ttl_expired".to_string(),
                        },
                    )),
                },
                UkUpdate {
                    kind: Some(uk_update::Kind::UpdateP2pEndpointChanged(
                        UpdateP2pEndpointChangedCtor {
                            old_peer: Some(protocol_peer_with_ticket("ticket-a")),
                            new_peer: Some(protocol_peer_with_ticket("ticket-b")),
                            date: 60,
                        },
                    )),
                },
                UkUpdate {
                    kind: Some(uk_update::Kind::UpdateP2pPeerCapabilityChanged(
                        UpdateP2pPeerCapabilityChangedCtor {
                            peer: Some(protocol_peer()),
                            capability: Some(discovery_capability()),
                            date: 70,
                        },
                    )),
                },
            ],
            users: Vec::new(),
            chats: Vec::new(),
            date: 100,
            seq: 1,
        })),
    };

    updates.encode_to_vec()
}

fn discovery_advertisement(ticket: &str) -> P2pDiscoveryAdvertisement {
    P2pDiscoveryAdvertisement {
        app_id: 7,
        account_id: 42,
        device_id: 1001,
        endpoint_id: "endpoint-a".to_string(),
        endpoint: protocol_peer_with_ticket(ticket).endpoint,
        device_name: "iPhone".to_string(),
        platform: "ios".to_string(),
        capability: Some(discovery_capability()),
        issued_at: 40,
        expires_at: 70,
        nonce: "nonce-a".to_string(),
        signature: vec![1, 2, 3],
    }
}

fn discovery_capability() -> P2pDiscoveryCapability {
    P2pDiscoveryCapability {
        direct_p2p_supported: true,
        relay_supported: true,
        lan_discovery_supported: true,
        background_listen_supported: false,
        web_relay_only: false,
        protocols: vec!["mp-p2p-discovery-v1".to_string()],
    }
}

fn protocol_peer_with_ticket(ticket: &str) -> ProtocolP2pDevicePeer {
    let mut peer = protocol_peer();
    peer.endpoint = Some(im_protocol::protocol::P2pEndpointInfo {
        endpoint_id: "endpoint-a".to_string(),
        endpoint_ticket: ticket.to_string(),
        relay_url: String::new(),
        direct_addrs: Vec::new(),
        updated_at: 40,
        web_relay_only: false,
    });
    peer
}
fn encoded_p2p_encrypted_updates(trace_id: &str) -> Vec<u8> {
    let envelope = ProtocolP2pTransportEnvelope {
        version: 1,
        app_id: 7,
        trace_id: trace_id.to_string(),
        sender_account_id: 9,
        sender_device_id: 9001,
        target_account_id: 42,
        target_device_id: 1001,
        payload_type: 1,
        route: 1,
        encrypted_payload: b"nested ciphertext".to_vec(),
        encrypted_file_refs: Vec::new(),
        created_at: 100,
        ttl_seconds: 60,
    };
    let updates = UkUpdates {
        kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
            updates: vec![UkUpdate {
                kind: Some(uk_update::Kind::UpdateP2pEncryptedMessage(
                    UpdateP2pEncryptedMessageCtor {
                        envelope: Some(envelope),
                    },
                )),
            }],
            users: Vec::new(),
            chats: Vec::new(),
            date: 100,
            seq: 1,
        })),
    };

    updates.encode_to_vec()
}

fn p2p_encrypted_update(trace_id: &str) -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateP2pEncryptedMessage(
            UpdateP2pEncryptedMessageCtor {
                envelope: Some(ProtocolP2pTransportEnvelope {
                    version: 1,
                    app_id: 7,
                    trace_id: trace_id.to_string(),
                    sender_account_id: 9,
                    sender_device_id: 9001,
                    target_account_id: 42,
                    target_device_id: 1001,
                    payload_type: 1,
                    route: 1,
                    encrypted_payload: b"nested ciphertext".to_vec(),
                    encrypted_file_refs: Vec::new(),
                    created_at: 100,
                    ttl_seconds: 60,
                }),
            },
        )),
    }
}
