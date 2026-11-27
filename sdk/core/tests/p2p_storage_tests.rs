// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use std::sync::Arc;

use im_protocol::protocol::{
    uk_update, uk_updates, P2pCallDeviceTarget as ProtocolP2pCallDeviceTarget,
    P2pCallSignal as ProtocolP2pCallSignal, P2pCallSignalTypeValue,
    P2pDevicePeer as ProtocolP2pDevicePeer, P2pPayloadTypeValue,
    P2pRouteValue as ProtocolP2pRouteValue, P2pTransportEnvelope as ProtocolP2pTransportEnvelope,
    UkUpdate, UkUpdates, UpdateP2pEncryptedMessageCtor, UpdatesCtor,
};
use mp_sdk_core::p2p::{
    MemoryP2pStorage, MockP2pE2eeBridge, MockP2pTransport, P2pCallSignalCodec, P2pCallSignalKind,
    P2pCallSignalPayload, P2pCallSignalType, P2pCallState, P2pConfig, P2pDevicePeer,
    P2pDeviceTarget, P2pEncryptedFileManifest, P2pEndpointInfo, P2pEvent, P2pFileSendRecord,
    P2pFileSendStatus, P2pFileTransferController, P2pInboundEnvelopeDispatcher,
    P2pInboundProtocolDispatcher, P2pInboundProtocolEvent, P2pInboundProtocolEventHandler,
    P2pInboundProtocolHandleStatus, P2pLocalIdentity, P2pPeerId, P2pPeerType, P2pRouteValue,
    P2pServerState, P2pService, P2pStorage, P2pSyncItemKind, P2pSyncItemStatus, P2pTransport,
    P2pTransportCapability, P2pTransportEnvelope,
};
use prost::Message;

#[test]
fn p2p_identity_distinguishes_devices_for_same_account() {
    let first = P2pPeerId::new(7, 42, 1001, "endpoint-a");
    let second = P2pPeerId::new(7, 42, 1002, "endpoint-a");

    assert_ne!(first, second);
    assert_eq!(first.app_id, 7);
    assert_eq!(first.account_id, 42);
}

#[test]
fn p2p_local_identity_updates_endpoint_without_changing_account_device_scope() {
    let mut identity = P2pLocalIdentity::new(P2pPeerId::new(7, 42, 1001, "endpoint-a"));

    identity.update_endpoint("endpoint-b");

    assert_eq!(identity.peer_id().app_id, 7);
    assert_eq!(identity.peer_id().account_id, 42);
    assert_eq!(identity.peer_id().device_id, 1001);
    assert_eq!(identity.peer_id().endpoint_id, "endpoint-b");
}

#[tokio::test]
async fn p2p_service_starts_and_stops_with_memory_storage_and_mock_transport() {
    let storage: Arc<dyn P2pStorage> = Arc::new(MemoryP2pStorage::new(7));
    let mock_transport = MockP2pTransport::default();
    let transport: Arc<dyn P2pTransport> = Arc::new(mock_transport.clone());
    let identity = P2pLocalIdentity::new(P2pPeerId::new(7, 42, 1001, "endpoint-a"));
    let service = P2pService::new(P2pConfig::enabled(), identity, storage, transport);

    assert_eq!(service.state(), P2pServerState::Stopped);

    service.start().await.expect("start p2p service");
    assert_eq!(service.state(), P2pServerState::Running);

    service.stop().await.expect("stop p2p service");
    assert_eq!(service.state(), P2pServerState::Stopped);

    let peer = P2pDevicePeer {
        app_id: 7,
        account_id: 42,
        device_id: 1001,
        endpoint: P2pEndpointInfo {
            endpoint_id: "endpoint-a".to_string(),
            endpoint_ticket: "ticket-a".to_string(),
            relay_url: "https://relay.example".to_string(),
            direct_addrs: Vec::new(),
            updated_at: 11,
            web_relay_only: false,
        },
        device_name: "iPhone".to_string(),
        platform: "ios".to_string(),
    };
    mock_transport
        .register_peer(peer.clone())
        .await
        .expect("register peer");
    mock_transport
        .send_envelope(&peer, transport_envelope("service-trace-1", 42, 1001))
        .await
        .expect("send mock envelope");

    let drained = service
        .drain_inbound_envelopes()
        .await
        .expect("service drains inbound p2p envelopes");
    assert_eq!(drained.len(), 1);
    assert_eq!(drained[0].trace_id, "service-trace-1");
}

#[tokio::test]
async fn p2p_service_drains_lifecycle_and_inbound_envelope_events() {
    let storage: Arc<dyn P2pStorage> = Arc::new(MemoryP2pStorage::new(7));
    let mock_transport = MockP2pTransport::default();
    let transport: Arc<dyn P2pTransport> = Arc::new(mock_transport.clone());
    let identity = P2pLocalIdentity::new(P2pPeerId::new(7, 42, 1001, "endpoint-a"));
    let service = P2pService::new(P2pConfig::enabled(), identity, storage, transport);
    let peer = P2pDevicePeer {
        app_id: 7,
        account_id: 42,
        device_id: 1001,
        endpoint: P2pEndpointInfo {
            endpoint_id: "endpoint-a".to_string(),
            endpoint_ticket: "ticket-a".to_string(),
            relay_url: "https://relay.example".to_string(),
            direct_addrs: Vec::new(),
            updated_at: 11,
            web_relay_only: false,
        },
        device_name: "iPhone".to_string(),
        platform: "ios".to_string(),
    };

    service.start().await.expect("start p2p service");
    mock_transport
        .register_peer(peer.clone())
        .await
        .expect("register peer");
    mock_transport
        .send_envelope(&peer, transport_envelope("event-trace-1", 42, 1001))
        .await
        .expect("send mock envelope");
    service.stop().await.expect("stop p2p service");

    let events = service.drain_events().await.expect("drain p2p events");
    assert!(events.contains(&P2pEvent::StateChanged(P2pServerState::Starting)));
    assert!(events.contains(&P2pEvent::StateChanged(P2pServerState::Running)));
    assert!(events.contains(&P2pEvent::StateChanged(P2pServerState::Stopping)));
    assert!(events.contains(&P2pEvent::StateChanged(P2pServerState::Stopped)));
    assert!(events.iter().any(|event| matches!(
        event,
        P2pEvent::InboundEnvelope(envelope) if envelope.trace_id == "event-trace-1"
    )));
    assert!(service
        .drain_events()
        .await
        .expect("drain after empty")
        .is_empty());
}

#[tokio::test]
async fn p2p_service_dispatches_inbound_events_through_e2ee_dispatcher() {
    let storage: Arc<dyn P2pStorage> = Arc::new(MemoryP2pStorage::new(7));
    let mock_transport = MockP2pTransport::default();
    let transport: Arc<dyn P2pTransport> = Arc::new(mock_transport.clone());
    let identity = P2pLocalIdentity::new(P2pPeerId::new(7, 42, 1001, "endpoint-a"));
    let service = P2pService::new(P2pConfig::enabled(), identity, storage, transport);
    let local = mp_sdk_core::p2p::P2pDeviceTarget::new(7, 42, 1001);
    let bridge = mp_sdk_core::p2p::MockP2pE2eeBridge::default();
    let encrypted_payload = bridge
        .encrypt_for_device(&local, b"service inbound plaintext")
        .await
        .expect("encrypt for local device");
    let peer = P2pDevicePeer {
        app_id: 7,
        account_id: 42,
        device_id: 1001,
        endpoint: P2pEndpointInfo {
            endpoint_id: "endpoint-a".to_string(),
            endpoint_ticket: "ticket-a".to_string(),
            relay_url: "https://relay.example".to_string(),
            direct_addrs: Vec::new(),
            updated_at: 11,
            web_relay_only: false,
        },
        device_name: "iPhone".to_string(),
        platform: "ios".to_string(),
    };

    mock_transport
        .register_peer(peer.clone())
        .await
        .expect("register peer");
    mock_transport
        .send_envelope(
            &peer,
            transport_envelope_with_payload("service-dispatch-1", 42, 1001, encrypted_payload),
        )
        .await
        .expect("send mock encrypted envelope");

    let dispatcher = P2pInboundEnvelopeDispatcher::new(Arc::new(bridge), local);
    let messages = service
        .drain_inbound_messages(&dispatcher)
        .await
        .expect("service dispatches inbound messages");

    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].trace_id, "service-dispatch-1");
    assert_eq!(messages[0].plaintext_payload, b"service inbound plaintext");
}

#[tokio::test]
async fn p2p_service_drains_decrypts_and_decodes_protocol_updates() {
    let storage: Arc<dyn P2pStorage> = Arc::new(MemoryP2pStorage::new(7));
    let mock_transport = MockP2pTransport::default();
    let transport: Arc<dyn P2pTransport> = Arc::new(mock_transport.clone());
    let identity = P2pLocalIdentity::new(P2pPeerId::new(7, 42, 1001, "endpoint-a"));
    let service = P2pService::new(P2pConfig::enabled(), identity, storage, transport);
    let local = mp_sdk_core::p2p::P2pDeviceTarget::new(7, 42, 1001);
    let bridge = mp_sdk_core::p2p::MockP2pE2eeBridge::default();
    let plaintext_updates = encoded_p2p_encrypted_updates("service-protocol-1");
    let encrypted_payload = bridge
        .encrypt_for_device(&local, &plaintext_updates)
        .await
        .expect("encrypt protocol updates for local device");
    let peer = P2pDevicePeer {
        app_id: 7,
        account_id: 42,
        device_id: 1001,
        endpoint: P2pEndpointInfo {
            endpoint_id: "endpoint-a".to_string(),
            endpoint_ticket: "ticket-a".to_string(),
            relay_url: "https://relay.example".to_string(),
            direct_addrs: Vec::new(),
            updated_at: 11,
            web_relay_only: false,
        },
        device_name: "iPhone".to_string(),
        platform: "ios".to_string(),
    };

    mock_transport
        .register_peer(peer.clone())
        .await
        .expect("register peer");
    mock_transport
        .send_envelope(
            &peer,
            transport_envelope_with_payload("service-protocol-1", 42, 1001, encrypted_payload),
        )
        .await
        .expect("send encrypted protocol envelope");

    let envelope_dispatcher = P2pInboundEnvelopeDispatcher::new(Arc::new(bridge), local);
    let protocol_dispatcher = P2pInboundProtocolDispatcher::default();
    let decoded = service
        .drain_inbound_protocol_messages(&envelope_dispatcher, &protocol_dispatcher)
        .await
        .expect("service decodes inbound protocol messages");

    assert_eq!(decoded.len(), 1);
    let updates = match decoded[0].updates.kind.clone().expect("updates kind") {
        uk_updates::Kind::Updates(updates) => updates,
        other => panic!("unexpected updates kind: {other:?}"),
    };
    let update = updates.updates.into_iter().next().expect("first update");
    let p2p = match update.kind.expect("update kind") {
        uk_update::Kind::UpdateP2pEncryptedMessage(p2p) => p2p,
        other => panic!("unexpected update kind: {other:?}"),
    };
    let envelope = p2p.envelope.expect("p2p envelope");
    assert_eq!(envelope.trace_id, "service-protocol-1");
    assert_eq!(envelope.target_device_id, 1001);
}

#[tokio::test]
async fn p2p_service_drains_decrypts_decodes_and_extracts_protocol_events() {
    let storage: Arc<dyn P2pStorage> = Arc::new(MemoryP2pStorage::new(7));
    let mock_transport = MockP2pTransport::default();
    let transport: Arc<dyn P2pTransport> = Arc::new(mock_transport.clone());
    let identity = P2pLocalIdentity::new(P2pPeerId::new(7, 42, 1001, "endpoint-a"));
    let service = P2pService::new(P2pConfig::enabled(), identity, storage, transport);
    let local = mp_sdk_core::p2p::P2pDeviceTarget::new(7, 42, 1001);
    let bridge = mp_sdk_core::p2p::MockP2pE2eeBridge::default();
    let plaintext_updates = encoded_p2p_encrypted_updates("service-event-1");
    let encrypted_payload = bridge
        .encrypt_for_device(&local, &plaintext_updates)
        .await
        .expect("encrypt protocol updates for local device");
    let peer = P2pDevicePeer {
        app_id: 7,
        account_id: 42,
        device_id: 1001,
        endpoint: P2pEndpointInfo {
            endpoint_id: "endpoint-a".to_string(),
            endpoint_ticket: "ticket-a".to_string(),
            relay_url: "https://relay.example".to_string(),
            direct_addrs: Vec::new(),
            updated_at: 11,
            web_relay_only: false,
        },
        device_name: "iPhone".to_string(),
        platform: "ios".to_string(),
    };

    mock_transport
        .register_peer(peer.clone())
        .await
        .expect("register peer");
    mock_transport
        .send_envelope(
            &peer,
            transport_envelope_with_payload("service-event-1", 42, 1001, encrypted_payload),
        )
        .await
        .expect("send encrypted protocol envelope");

    let envelope_dispatcher = P2pInboundEnvelopeDispatcher::new(Arc::new(bridge), local);
    let protocol_dispatcher = P2pInboundProtocolDispatcher::default();
    let events = service
        .drain_inbound_protocol_events(&envelope_dispatcher, &protocol_dispatcher)
        .await
        .expect("service extracts inbound protocol events");

    assert_eq!(events.len(), 1);
    assert!(matches!(
        events[0],
        P2pInboundProtocolEvent::EncryptedMessage { ref envelope }
            if envelope.trace_id == "service-event-1"
    ));
}

#[tokio::test]
async fn p2p_service_sends_encrypted_call_signal_and_updates_local_state() {
    let storage = Arc::new(MemoryP2pStorage::new(7));
    let storage_for_trait: Arc<dyn P2pStorage> = storage.clone();
    let mock_transport = MockP2pTransport::default();
    let transport: Arc<dyn P2pTransport> = Arc::new(mock_transport.clone());
    let identity = P2pLocalIdentity::new(P2pPeerId::new(7, 42, 1001, "endpoint-local"));
    let mut config = P2pConfig::enabled();
    config.call_signal_ttl_seconds = 30;
    let service = P2pService::new(config, identity, storage_for_trait, transport);
    let codec = P2pCallSignalCodec::new(Arc::new(MockP2pE2eeBridge::default()));
    let target_peer = device_peer(7, 9, 9001, "endpoint-remote");

    mock_transport
        .register_peer(target_peer.clone())
        .await
        .expect("register remote peer");

    let ack = service
        .send_call_signal(
            &codec,
            "call-service-1",
            &target_peer,
            P2pCallSignalType::Offer,
            P2pCallSignalPayload::sdp(P2pCallSignalKind::Offer, "v=0\r\n"),
            200,
        )
        .await
        .expect("send encrypted call signal");

    assert!(ack.success);
    let state = storage
        .get_call_state("call-service-1")
        .await
        .expect("get call state")
        .expect("local call state exists");
    assert_eq!(state.state, P2pCallState::Connecting);
    assert_eq!(state.targets.len(), 1);
    assert_eq!(state.targets[0].account_id, 9);
    assert_eq!(state.targets[0].device_id, 9001);

    let outbound = mock_transport.inbound_for(9, 9001).await;
    assert_eq!(outbound.len(), 1);
    assert_eq!(outbound[0].trace_id, "call:call-service-1:offer");
    assert_eq!(outbound[0].sender_account_id, 42);
    assert_eq!(outbound[0].target_device_id, 9001);
    assert_eq!(
        outbound[0].payload_type,
        P2pPayloadTypeValue::P2pPayloadCallSignal as i32
    );
    assert_eq!(
        outbound[0].route,
        ProtocolP2pRouteValue::P2pRouteDirect as i32
    );
    assert_eq!(outbound[0].ttl_seconds, 30);
    assert!(!outbound[0].encrypted_payload.is_empty());
    assert!(!String::from_utf8_lossy(&outbound[0].encrypted_payload).contains("v=0"));
}

#[tokio::test]
async fn p2p_service_drains_stored_call_signals_for_platform_dispatch() {
    let storage = Arc::new(MemoryP2pStorage::new(7));
    let storage_for_trait: Arc<dyn P2pStorage> = storage.clone();
    let transport: Arc<dyn P2pTransport> = Arc::new(MockP2pTransport::default());
    let identity = P2pLocalIdentity::new(P2pPeerId::new(7, 42, 1001, "endpoint-local"));
    let service = P2pService::new(P2pConfig::enabled(), identity, storage_for_trait, transport);
    let codec = P2pCallSignalCodec::new(Arc::new(MockP2pE2eeBridge::default()));
    let sender = P2pDeviceTarget::new(7, 9, 9001);
    let local = P2pDeviceTarget::new(7, 42, 1001);
    let record = codec
        .encrypt_signal(
            "call-service-2",
            &sender,
            &local,
            P2pCallSignalType::Ice,
            P2pCallSignalPayload::ice("audio", 0, "candidate:service"),
            201,
        )
        .await
        .expect("encrypt inbound call signal");
    storage
        .store_call_signal(record)
        .await
        .expect("store inbound call signal");

    let platform_signals = service
        .drain_platform_call_signals(&codec, "call-service-2", 10)
        .await
        .expect("drain platform call signals");

    assert_eq!(platform_signals.len(), 1);
    assert_eq!(platform_signals[0].call_id, "call-service-2");
    assert_eq!(platform_signals[0].sender_device, sender);
    assert_eq!(platform_signals[0].target_device, local);
    assert_eq!(platform_signals[0].payload.kind, P2pCallSignalKind::Ice);
    assert_eq!(
        platform_signals[0].payload.body,
        "candidate:service".to_string()
    );
}

#[tokio::test]
async fn p2p_protocol_event_handler_updates_file_progress_records() {
    let storage = MemoryP2pStorage::new(7);
    storage
        .upsert_file_send_record(file_send_record("transfer-event", 700, 42, 1001, 10))
        .await
        .expect("store transfer record");
    let handler = P2pInboundProtocolEventHandler::new(storage.clone()).with_handled_at(40);

    let results = handler
        .handle_events(&[P2pInboundProtocolEvent::FileProgress {
            transfer_id: "transfer-event".to_string(),
            trace_id: "trace-file-event".to_string(),
            completed_bytes: 1024,
            total_bytes: 1024,
            state: "completed".to_string(),
        }])
        .await
        .expect("handle file progress");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].status, P2pInboundProtocolHandleStatus::Handled);
    let record = storage
        .get_file_send_record("transfer-event")
        .await
        .expect("get transfer record")
        .expect("record exists");
    assert_eq!(record.status, P2pFileSendStatus::Completed);
    assert_eq!(record.transferred_bytes, 1024);
    assert_eq!(record.updated_at, 40);
}

#[tokio::test]
async fn p2p_protocol_event_handler_marks_unimplemented_events_as_ignored() {
    let storage = MemoryP2pStorage::new(7);
    let handler = P2pInboundProtocolEventHandler::new(storage);

    let results = handler
        .handle_events(&[P2pInboundProtocolEvent::PeerOnline {
            account_id: 42,
            device_id: 1001,
            date: 30,
        }])
        .await
        .expect("handle peer online event");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].status, P2pInboundProtocolHandleStatus::Ignored);
    assert_eq!(results[0].event_name, "peer_online");
}

#[tokio::test]
async fn p2p_protocol_event_handler_stores_call_state() {
    let storage = MemoryP2pStorage::new(7);
    let handler = P2pInboundProtocolEventHandler::new(storage.clone());

    let results = handler
        .handle_events(&[P2pInboundProtocolEvent::CallState {
            call_id: "call-1".to_string(),
            state: "ringing".to_string(),
            targets: vec![protocol_call_target("call-1", 42, 1001)],
            date: 30,
        }])
        .await
        .expect("handle call state event");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].status, P2pInboundProtocolHandleStatus::Handled);
    assert_eq!(results[0].event_name, "call_state");

    let state = storage
        .get_call_state("call-1")
        .await
        .expect("get call state")
        .expect("call state exists");
    assert_eq!(state.app_id, 7);
    assert_eq!(state.call_id, "call-1");
    assert_eq!(state.state, P2pCallState::Ringing);
    assert_eq!(state.updated_at, 30);
    assert_eq!(state.targets.len(), 1);
    assert_eq!(state.targets[0].account_id, 42);
    assert_eq!(state.targets[0].device_id, 1001);
}

#[tokio::test]
async fn p2p_protocol_event_handler_maps_outgoing_call_state() {
    let storage = MemoryP2pStorage::new(7);
    let handler = P2pInboundProtocolEventHandler::new(storage.clone());

    handler
        .handle_events(&[P2pInboundProtocolEvent::CallState {
            call_id: "call-outgoing".to_string(),
            state: "outgoing".to_string(),
            targets: vec![protocol_call_target("call-outgoing", 42, 1001)],
            date: 31,
        }])
        .await
        .expect("handle outgoing call state");

    let state = storage
        .get_call_state("call-outgoing")
        .await
        .expect("get outgoing call state")
        .expect("outgoing call state exists");
    assert_eq!(state.state, P2pCallState::Outgoing);
}

#[tokio::test]
async fn p2p_protocol_event_handler_stores_call_signal() {
    let storage = MemoryP2pStorage::new(7);
    let handler = P2pInboundProtocolEventHandler::new(storage.clone());

    let results = handler
        .handle_events(&[P2pInboundProtocolEvent::CallSignal {
            signal: ProtocolP2pCallSignal {
                call_id: "call-1".to_string(),
                app_id: 7,
                sender_account_id: 42,
                sender_device_id: 1001,
                target_account_id: 9,
                target_device_id: 9001,
                signal_type: P2pCallSignalTypeValue::P2pCallSignalOffer as i32,
                encrypted_signal: b"encrypted sdp offer".to_vec(),
                created_at: 40,
            },
        }])
        .await
        .expect("handle call signal event");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].status, P2pInboundProtocolHandleStatus::Handled);
    assert_eq!(results[0].event_name, "call_signal");

    let signals = storage
        .list_call_signals("call-1", 10)
        .await
        .expect("list call signals");
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].app_id, 7);
    assert_eq!(signals[0].call_id, "call-1");
    assert_eq!(signals[0].signal_type, P2pCallSignalType::Offer);
    assert_eq!(signals[0].encrypted_signal, b"encrypted sdp offer");
    assert_eq!(signals[0].created_at, 40);
}

#[tokio::test]
async fn p2p_protocol_event_handler_stores_mailbox_sync_cursor() {
    let storage = MemoryP2pStorage::new(7);
    let handler = P2pInboundProtocolEventHandler::new(storage.clone());

    let results = handler
        .handle_events(&[P2pInboundProtocolEvent::MailboxSynced {
            app_id: 7,
            account_id: 42,
            device_id: 1001,
            pulled_count: 2,
            acked_count: 1,
            date: 30,
        }])
        .await
        .expect("handle mailbox synced event");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].status, P2pInboundProtocolHandleStatus::Handled);
    assert_eq!(results[0].event_name, "mailbox_synced");

    let cursor = storage
        .get_mailbox_cursor(42, 1001)
        .await
        .expect("get mailbox cursor")
        .expect("mailbox cursor exists");
    assert_eq!(cursor.app_id, 7);
    assert_eq!(cursor.account_id, 42);
    assert_eq!(cursor.device_id, 1001);
    assert_eq!(cursor.pulled_count, 2);
    assert_eq!(cursor.acked_count, 1);
    assert_eq!(cursor.updated_at, 30);
}

#[tokio::test]
async fn p2p_protocol_event_handler_stores_sync_item_changes() {
    let storage = MemoryP2pStorage::new(7);
    let handler = P2pInboundProtocolEventHandler::new(storage.clone()).with_handled_at(60);

    let results = handler
        .handle_events(&[P2pInboundProtocolEvent::SyncItemChanged {
            item: im_protocol::protocol::P2pSyncItem {
                item_id: "clip-item-1".to_string(),
                space_id: "clipboard".to_string(),
                app_id: 7,
                account_id: 42,
                payload_type: im_protocol::protocol::P2pPayloadTypeValue::P2pPayloadClipboard
                    as i32,
                encrypted_payload: b"encrypted clipboard".to_vec(),
                encrypted_file_refs: vec!["file-ref-1".to_string()],
                state: im_protocol::protocol::P2pSyncItemStateValue::P2pSyncItemReceived as i32,
                version: 12,
                created_at: 50,
                updated_at: 55,
            },
        }])
        .await
        .expect("handle sync item changed");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].status, P2pInboundProtocolHandleStatus::Handled);
    assert_eq!(results[0].event_name, "sync_item_changed");

    let spaces = storage
        .list_sync_spaces(42)
        .await
        .expect("list sync spaces after event");
    assert_eq!(spaces.len(), 1);
    assert_eq!(spaces[0].space_id, "clipboard");

    let items = storage
        .pull_sync_items(42, "clipboard", 0, 10)
        .await
        .expect("pull sync items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].item_id, "clip-item-1");
    assert_eq!(items[0].kind, P2pSyncItemKind::CustomBytes);
    assert_eq!(items[0].status, P2pSyncItemStatus::Synced);
    assert_eq!(items[0].encrypted_payload, b"encrypted clipboard");
    assert_eq!(items[0].file_refs, vec!["file-ref-1"]);
    assert_eq!(items[0].source_device_id, 1);
}

#[tokio::test]
async fn p2p_protocol_event_handler_stores_encrypted_messages_and_updates_conversation() {
    let storage = MemoryP2pStorage::new(7);
    let handler = P2pInboundProtocolEventHandler::new(storage.clone()).with_handled_at(55);

    let results = handler
        .handle_events(&[P2pInboundProtocolEvent::EncryptedMessage {
            envelope: protocol_transport_envelope("msg-trace-1", 9, 9001, 42, 1001),
        }])
        .await
        .expect("handle encrypted message event");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].status, P2pInboundProtocolHandleStatus::Handled);
    assert_eq!(results[0].event_name, "encrypted_message");

    let messages = storage
        .list_p2p_messages_by_conversation(42, "p2p:private:9", 10)
        .await
        .expect("list p2p messages");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].trace_id, "msg-trace-1");
    assert_eq!(messages[0].peer_type, P2pPeerType::Private);
    assert_eq!(messages[0].sender_account_id, 9);
    assert_eq!(messages[0].target_device_id, 1001);
    assert_eq!(messages[0].encrypted_payload, b"nested ciphertext");

    let conversations = storage
        .list_p2p_conversations(42, None)
        .await
        .expect("list p2p conversations");
    assert_eq!(conversations.len(), 1);
    assert_eq!(conversations[0].conversation_id, "p2p:private:9");
    assert_eq!(conversations[0].peer_type, P2pPeerType::Private);
    assert_eq!(conversations[0].latest_trace_id, "msg-trace-1");
    assert_eq!(conversations[0].unread_count, 1);
    assert_eq!(conversations[0].updated_at, 55);
}

#[tokio::test]
async fn p2p_protocol_event_handler_refreshes_existing_conversation_summary() {
    let storage = MemoryP2pStorage::new(7);
    let handler = P2pInboundProtocolEventHandler::new(storage.clone())
        .with_local_account_id(42)
        .with_handled_at(60);

    handler
        .handle_events(&[
            P2pInboundProtocolEvent::EncryptedMessage {
                envelope: protocol_transport_envelope("msg-trace-1", 9, 9001, 42, 1001),
            },
            P2pInboundProtocolEvent::EncryptedMessage {
                envelope: protocol_transport_envelope("msg-trace-2", 9, 9002, 42, 1001),
            },
        ])
        .await
        .expect("handle encrypted message events");

    let messages = storage
        .list_p2p_messages_by_conversation(42, "p2p:private:9", 10)
        .await
        .expect("list p2p messages");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].trace_id, "msg-trace-2");
    assert_eq!(messages[1].trace_id, "msg-trace-1");

    let conversations = storage
        .list_p2p_conversations(42, Some(P2pPeerType::Private))
        .await
        .expect("list p2p conversations");
    assert_eq!(conversations.len(), 1);
    assert_eq!(conversations[0].latest_trace_id, "msg-trace-2");
    assert_eq!(conversations[0].unread_count, 2);
}

#[test]
fn mock_transport_reports_native_capability_boundary() {
    let transport = MockP2pTransport::default();

    assert_eq!(
        transport.capability(),
        P2pTransportCapability {
            direct_p2p_supported: true,
            relay_supported: true,
            lan_discovery_supported: true,
            background_listen_supported: true,
            web_relay_only: false,
        }
    );
}

#[tokio::test]
async fn memory_storage_round_trips_peers_and_trusted_devices() {
    let storage = MemoryP2pStorage::new(7);
    let peer = P2pDevicePeer {
        app_id: 7,
        account_id: 42,
        device_id: 1001,
        endpoint: P2pEndpointInfo {
            endpoint_id: "endpoint-a".to_string(),
            endpoint_ticket: "ticket-a".to_string(),
            relay_url: "https://relay.example".to_string(),
            direct_addrs: vec!["127.0.0.1:1234".to_string()],
            updated_at: 11,
            web_relay_only: false,
        },
        device_name: "iPhone".to_string(),
        platform: "ios".to_string(),
    };

    storage.upsert_peer(peer.clone()).await.expect("store peer");
    storage
        .upsert_trusted_device(peer.clone())
        .await
        .expect("store trusted peer");

    assert_eq!(
        storage.list_peers(42).await.expect("list peers"),
        vec![peer.clone()]
    );
    assert_eq!(
        storage
            .list_trusted_devices(42)
            .await
            .expect("list trusted peers"),
        vec![peer]
    );
}

#[tokio::test]
async fn memory_storage_tracks_p2p_file_send_records() {
    let storage = MemoryP2pStorage::new(7);
    let first = file_send_record("transfer-a", 100, 42, 1001, 10);
    let second = file_send_record("transfer-b", 200, 42, 1002, 20);

    storage
        .upsert_file_send_record(second.clone())
        .await
        .expect("store second file send");
    storage
        .upsert_file_send_record(first.clone())
        .await
        .expect("store first file send");

    assert_eq!(
        storage
            .get_file_send_record("transfer-a")
            .await
            .expect("get file send"),
        Some(first.clone())
    );
    assert_eq!(
        storage
            .list_file_send_records(42, None, Some(P2pFileSendStatus::Queued))
            .await
            .expect("list queued file sends"),
        vec![first.clone(), second]
    );

    let updated = storage
        .update_file_send_status("transfer-a", P2pFileSendStatus::Sending, 512, None, 30)
        .await
        .expect("update progress")
        .expect("updated record");

    assert_eq!(updated.status, P2pFileSendStatus::Sending);
    assert_eq!(updated.transferred_bytes, 512);
    assert_eq!(
        storage
            .list_file_send_records(42, Some(1001), Some(P2pFileSendStatus::Sending))
            .await
            .expect("list sending file sends"),
        vec![updated]
    );
}

#[tokio::test]
async fn p2p_file_transfer_controller_handles_pause_cancel_retry_and_progress() {
    let storage = MemoryP2pStorage::new(7);
    storage
        .upsert_file_send_record(file_send_record("transfer-control", 500, 42, 1001, 10))
        .await
        .expect("store file transfer");
    let controller = P2pFileTransferController::new(storage.clone());

    let sending = controller
        .update_progress("transfer-control", 256, 20)
        .await
        .expect("update progress");
    assert_eq!(sending.status, P2pFileSendStatus::Sending);
    assert_eq!(sending.transferred_bytes, 256);

    let paused = controller
        .pause("transfer-control", 30)
        .await
        .expect("pause transfer");
    assert_eq!(paused.status, P2pFileSendStatus::Paused);
    assert_eq!(paused.transferred_bytes, 256);

    let retried = controller
        .retry("transfer-control", 40)
        .await
        .expect("retry transfer");
    assert_eq!(retried.status, P2pFileSendStatus::Queued);
    assert_eq!(retried.transferred_bytes, 0);
    assert_eq!(retried.error_message, None);

    let completed = controller
        .update_progress("transfer-control", 1024, 50)
        .await
        .expect("complete transfer");
    assert_eq!(completed.status, P2pFileSendStatus::Completed);

    assert!(
        controller
            .cancel("transfer-control", None, 60)
            .await
            .is_err(),
        "completed transfer should not be cancellable"
    );
    assert!(
        controller.retry("transfer-control", 70).await.is_err(),
        "completed transfer should not be retryable"
    );
}

#[tokio::test]
async fn p2p_file_transfer_controller_rejects_invalid_progress_transitions() {
    let storage = MemoryP2pStorage::new(7);
    storage
        .upsert_file_send_record(file_send_record(
            "transfer-invalid-progress",
            600,
            42,
            1002,
            10,
        ))
        .await
        .expect("store file transfer");
    let controller = P2pFileTransferController::new(storage.clone());

    controller
        .update_progress("transfer-invalid-progress", 512, 20)
        .await
        .expect("update progress");

    assert!(
        controller
            .update_progress("transfer-invalid-progress", 128, 30)
            .await
            .is_err(),
        "progress must not move backwards"
    );
    assert!(
        controller
            .update_progress("transfer-invalid-progress", 2048, 40)
            .await
            .is_err(),
        "progress must not exceed manifest total bytes"
    );

    let cancelled = controller
        .cancel(
            "transfer-invalid-progress",
            Some("user cancelled".to_string()),
            50,
        )
        .await
        .expect("cancel transfer");
    assert_eq!(cancelled.status, P2pFileSendStatus::Cancelled);
    assert_eq!(cancelled.error_message.as_deref(), Some("user cancelled"));
    assert!(
        controller
            .update_progress("transfer-invalid-progress", 768, 60)
            .await
            .is_err(),
        "cancelled transfer should not accept progress"
    );
}

#[tokio::test]
async fn memory_storage_rejects_invalid_file_send_manifest_and_clears_old_records() {
    let storage = MemoryP2pStorage::new(7);
    let invalid = file_send_record("transfer-bad", 200, 42, 1002, 10);
    let mut mismatched = invalid.clone();
    mismatched.manifest.transfer_id = "other-transfer".to_string();

    assert!(storage.upsert_file_send_record(mismatched).await.is_err());

    storage
        .upsert_file_send_record(file_send_record("transfer-old", 300, 42, 1003, 10))
        .await
        .expect("store old record");
    storage
        .upsert_file_send_record(file_send_record("transfer-new", 400, 42, 1004, 50))
        .await
        .expect("store new record");

    assert_eq!(
        storage
            .clear_file_send_records_before(30)
            .await
            .expect("clear old file sends"),
        1
    );
    assert_eq!(
        storage
            .list_file_send_records(42, None, None)
            .await
            .expect("list remaining file sends")
            .into_iter()
            .map(|record| record.transfer_id)
            .collect::<Vec<_>>(),
        vec!["transfer-new".to_string()]
    );
}

#[tokio::test]
async fn mock_transport_delivers_envelope_to_registered_peer() {
    let transport = MockP2pTransport::default();
    let target = P2pDevicePeer {
        app_id: 7,
        account_id: 42,
        device_id: 1001,
        endpoint: P2pEndpointInfo {
            endpoint_id: "endpoint-a".to_string(),
            endpoint_ticket: "ticket-a".to_string(),
            relay_url: "https://relay.example".to_string(),
            direct_addrs: Vec::new(),
            updated_at: 11,
            web_relay_only: false,
        },
        device_name: "iPhone".to_string(),
        platform: "ios".to_string(),
    };
    let envelope = transport_envelope("trace-1", 42, 1001);

    transport
        .register_peer(target.clone())
        .await
        .expect("register peer");
    let ack = transport
        .send_envelope(&target, envelope.clone())
        .await
        .expect("send envelope");

    assert!(ack.success);
    assert_eq!(ack.trace_id, "trace-1");
    assert_eq!(
        transport.inbound_for(42, 1001).await,
        vec![envelope.clone()]
    );
    assert_eq!(
        transport
            .drain_inbound_envelopes()
            .await
            .expect("drain inbound envelopes"),
        vec![envelope]
    );
    assert!(transport
        .drain_inbound_envelopes()
        .await
        .expect("drain after empty")
        .is_empty());
}

fn transport_envelope(
    trace_id: &str,
    target_account_id: i64,
    target_device_id: i64,
) -> P2pTransportEnvelope {
    transport_envelope_with_payload(
        trace_id,
        target_account_id,
        target_device_id,
        b"ciphertext".to_vec(),
    )
}

fn transport_envelope_with_payload(
    trace_id: &str,
    target_account_id: i64,
    target_device_id: i64,
    encrypted_payload: Vec<u8>,
) -> P2pTransportEnvelope {
    P2pTransportEnvelope {
        version: 1,
        app_id: 7,
        trace_id: trace_id.to_string(),
        sender_account_id: 1,
        sender_device_id: 2,
        target_account_id,
        target_device_id,
        payload_type: 1,
        route: 1,
        encrypted_payload,
        encrypted_file_refs: Vec::new(),
        created_at: 100,
        ttl_seconds: 60,
    }
}

fn encoded_p2p_encrypted_updates(trace_id: &str) -> Vec<u8> {
    let envelope = protocol_transport_envelope(trace_id, 1, 2, 42, 1001);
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

fn protocol_call_target(
    call_id: &str,
    account_id: i64,
    device_id: i64,
) -> ProtocolP2pCallDeviceTarget {
    ProtocolP2pCallDeviceTarget {
        call_id: call_id.to_string(),
        peer: Some(ProtocolP2pDevicePeer {
            app_id: 7,
            account_id,
            device_id,
            endpoint: None,
            device_name: "iPhone".to_string(),
            platform: "ios".to_string(),
            same_user: false,
        }),
        route: ProtocolP2pRouteValue::P2pRouteDirect as i32,
    }
}

fn protocol_transport_envelope(
    trace_id: &str,
    sender_account_id: i64,
    sender_device_id: i64,
    target_account_id: i64,
    target_device_id: i64,
) -> ProtocolP2pTransportEnvelope {
    ProtocolP2pTransportEnvelope {
        version: 1,
        app_id: 7,
        trace_id: trace_id.to_string(),
        sender_account_id,
        sender_device_id,
        target_account_id,
        target_device_id,
        payload_type: 1,
        route: 1,
        encrypted_payload: b"nested ciphertext".to_vec(),
        encrypted_file_refs: Vec::new(),
        created_at: 100,
        ttl_seconds: 60,
    }
}

fn device_peer(app_id: i64, account_id: i64, device_id: i64, endpoint_id: &str) -> P2pDevicePeer {
    P2pDevicePeer {
        app_id,
        account_id,
        device_id,
        endpoint: P2pEndpointInfo {
            endpoint_id: endpoint_id.to_string(),
            endpoint_ticket: format!("ticket-{endpoint_id}"),
            relay_url: "https://relay.example".to_string(),
            direct_addrs: Vec::new(),
            updated_at: 11,
            web_relay_only: false,
        },
        device_name: "Peer Device".to_string(),
        platform: "ios".to_string(),
    }
}

fn file_send_record(
    transfer_id: &str,
    file_seed: i64,
    target_account_id: i64,
    target_device_id: i64,
    updated_at: u64,
) -> P2pFileSendRecord {
    P2pFileSendRecord {
        app_id: 7,
        transfer_id: transfer_id.to_string(),
        trace_id: format!("trace-{transfer_id}"),
        sender_account_id: 42,
        sender_device_id: 9001,
        target_account_id,
        target_device_id,
        route: P2pRouteValue::DirectP2p,
        manifest: P2pEncryptedFileManifest {
            app_id: 7,
            file_id: format!("file-{file_seed}"),
            transfer_id: transfer_id.to_string(),
            filename: format!("p2p-{file_seed}.bin"),
            mime_type: "application/octet-stream".to_string(),
            total_bytes: 1024,
            chunk_size: 256,
            chunk_count: 4,
            chunk_hashes: vec![
                "chunk-1".to_string(),
                "chunk-2".to_string(),
                "chunk-3".to_string(),
                "chunk-4".to_string(),
            ],
            encrypted_chunk_refs: vec![
                "enc-ref-1".to_string(),
                "enc-ref-2".to_string(),
                "enc-ref-3".to_string(),
                "enc-ref-4".to_string(),
            ],
            encryption_algorithm: "xchacha20poly1305".to_string(),
            key_id: format!("key-{file_seed}"),
            content_sha256: "content-sha256".to_string(),
            encrypted_sha256: "encrypted-sha256".to_string(),
            created_at: updated_at,
        },
        status: P2pFileSendStatus::Queued,
        transferred_bytes: 0,
        error_message: None,
        created_at: updated_at,
        updated_at,
    }
}
