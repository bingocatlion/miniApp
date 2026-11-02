// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
#![cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]

use std::time::Duration;

use mp_sdk_core::p2p::{
    IrohNativeP2pTransport, P2pDevicePeer, P2pEndpointInfo, P2pLocalIdentity, P2pPeerId,
    P2pTransport, P2pTransportEnvelope,
};
use tokio::time::sleep;

#[tokio::test]
async fn iroh_native_transport_starts_and_exports_json_endpoint_ticket() {
    let transport = IrohNativeP2pTransport::new();
    let identity = P2pLocalIdentity::new(P2pPeerId::new(7, 42, 1001, "iroh-native-test"));

    if let Err(err) = transport.start(&identity).await {
        let message = err.to_string();
        assert!(
            message.contains("bind") || message.contains("socket"),
            "iroh start should either succeed or fail with a clear bind/socket error, got: {message}"
        );
        return;
    }
    let ticket = transport
        .endpoint_addr()
        .expect("running iroh transport exposes endpoint ticket");

    assert!(
        ticket.starts_with("mp-iroh-v1:"),
        "ticket should use the SDK opaque iroh ticket prefix"
    );

    transport.stop().await.expect("stop iroh");
}

#[tokio::test]
async fn iroh_native_transport_delivers_envelope_between_two_endpoints() {
    let sender = IrohNativeP2pTransport::new();
    let receiver = IrohNativeP2pTransport::new();
    let sender_identity = P2pLocalIdentity::new(P2pPeerId::new(7, 42, 1001, "sender"));
    let receiver_identity = P2pLocalIdentity::new(P2pPeerId::new(7, 43, 1002, "receiver"));

    if !start_or_skip(&sender, &sender_identity).await
        || !start_or_skip(&receiver, &receiver_identity).await
    {
        let _ = sender.stop().await;
        let _ = receiver.stop().await;
        return;
    }

    let receiver_ticket = receiver
        .endpoint_addr()
        .expect("running receiver exposes endpoint ticket");
    let receiver_peer = P2pDevicePeer {
        app_id: 7,
        account_id: 43,
        device_id: 1002,
        endpoint: P2pEndpointInfo {
            endpoint_id: "receiver".to_string(),
            endpoint_ticket: receiver_ticket,
            relay_url: String::new(),
            direct_addrs: Vec::new(),
            updated_at: 100,
            web_relay_only: false,
        },
        device_name: "Receiver".to_string(),
        platform: "native".to_string(),
    };
    let envelope = P2pTransportEnvelope {
        version: 1,
        app_id: 7,
        trace_id: "iroh-trace-1".to_string(),
        sender_account_id: 42,
        sender_device_id: 1001,
        target_account_id: 43,
        target_device_id: 1002,
        payload_type: 1,
        route: 1,
        encrypted_payload: b"ciphertext".to_vec(),
        encrypted_file_refs: Vec::new(),
        created_at: 100,
        ttl_seconds: 60,
    };

    let ack = sender
        .send_envelope(&receiver_peer, envelope.clone())
        .await
        .expect("send iroh envelope");
    assert!(ack.success);
    assert_eq!(ack.trace_id, "iroh-trace-1");

    let received = wait_for_inbound(&receiver, 60).await;
    assert_eq!(received, vec![envelope]);

    sender.stop().await.expect("stop sender");
    receiver.stop().await.expect("stop receiver");
}

async fn start_or_skip(transport: &IrohNativeP2pTransport, identity: &P2pLocalIdentity) -> bool {
    if let Err(err) = transport.start(identity).await {
        let message = err.to_string();
        assert!(
            message.contains("bind") || message.contains("socket"),
            "iroh start should either succeed or fail with a clear bind/socket error, got: {message}"
        );
        return false;
    }
    true
}

async fn wait_for_inbound(
    transport: &IrohNativeP2pTransport,
    attempts: usize,
) -> Vec<P2pTransportEnvelope> {
    for _ in 0..attempts {
        let received = transport.inbound_envelopes();
        if !received.is_empty() {
            return received;
        }
        sleep(Duration::from_millis(50)).await;
    }
    transport.inbound_envelopes()
}
