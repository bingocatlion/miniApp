// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use mp_sdk_core::p2p::{
    MockP2pE2eeBridge, P2pDeviceTarget, P2pInboundEnvelopeDispatcher, P2pPreKeyBundleSource,
    P2pPreKeyResolveMode, P2pPreKeyResolver, P2pTransportEnvelope,
};

#[tokio::test]
async fn mock_e2ee_bridge_encrypts_independently_per_device() {
    let bridge = MockP2pE2eeBridge::default();
    let first = P2pDeviceTarget::new(7, 42, 1001);
    let second = P2pDeviceTarget::new(7, 42, 1002);

    let first_ciphertext = bridge
        .encrypt_for_device(&first, b"hello")
        .await
        .expect("encrypt first device");
    let second_ciphertext = bridge
        .encrypt_for_device(&second, b"hello")
        .await
        .expect("encrypt second device");

    assert_ne!(first_ciphertext, second_ciphertext);
    assert_eq!(
        bridge
            .decrypt_from_device(&first, &first_ciphertext)
            .await
            .expect("decrypt first device"),
        b"hello"
    );
}

#[tokio::test]
async fn prekey_resolver_prefers_online_p2p_bundle() {
    let resolver = P2pPreKeyResolver::new(P2pPreKeyResolveMode {
        online_available: true,
        online_request_succeeds: true,
        backend_bundle_available: true,
    });

    let bundle = resolver
        .resolve_prekey_bundle(42, 1001)
        .await
        .expect("resolve prekey bundle");

    assert_eq!(bundle.source, P2pPreKeyBundleSource::OnlineP2p);
    assert_eq!(bundle.account_id, 42);
    assert_eq!(bundle.device_id, 1001);
}

#[tokio::test]
async fn prekey_resolver_falls_back_to_backend_when_online_request_fails() {
    let resolver = P2pPreKeyResolver::new(P2pPreKeyResolveMode {
        online_available: true,
        online_request_succeeds: false,
        backend_bundle_available: true,
    });

    let bundle = resolver
        .resolve_prekey_bundle(42, 1001)
        .await
        .expect("resolve fallback prekey bundle");

    assert_eq!(bundle.source, P2pPreKeyBundleSource::Backend);
}

#[tokio::test]
async fn prekey_resolver_reports_unavailable_when_no_source_has_bundle() {
    let resolver = P2pPreKeyResolver::new(P2pPreKeyResolveMode {
        online_available: false,
        online_request_succeeds: false,
        backend_bundle_available: false,
    });

    let err = resolver
        .resolve_prekey_bundle(42, 1001)
        .await
        .expect_err("missing bundle should fail");

    assert_eq!(err.error_type(), "Unknown");
}

#[tokio::test]
async fn inbound_dispatcher_validates_target_and_decrypts_local_envelope() {
    let bridge = MockP2pE2eeBridge::default();
    let local = P2pDeviceTarget::new(7, 42, 1001);
    let sender = P2pDeviceTarget::new(7, 9, 9001);
    let ciphertext = bridge
        .encrypt_for_device(&local, b"hello inbound")
        .await
        .expect("encrypt for local device");
    let dispatcher = P2pInboundEnvelopeDispatcher::new(std::sync::Arc::new(bridge), local.clone());

    let inbound = dispatcher
        .dispatch(transport_envelope(
            "dispatch-trace-1",
            &sender,
            &local,
            ciphertext,
        ))
        .await
        .expect("dispatch inbound envelope");

    assert_eq!(inbound.trace_id, "dispatch-trace-1");
    assert_eq!(inbound.sender_device, sender);
    assert_eq!(inbound.target_device, local);
    assert_eq!(inbound.plaintext_payload, b"hello inbound");
}

#[tokio::test]
async fn inbound_dispatcher_rejects_envelope_for_different_local_device() {
    let bridge = MockP2pE2eeBridge::default();
    let local = P2pDeviceTarget::new(7, 42, 1001);
    let other = P2pDeviceTarget::new(7, 42, 1002);
    let sender = P2pDeviceTarget::new(7, 9, 9001);
    let ciphertext = bridge
        .encrypt_for_device(&other, b"wrong target")
        .await
        .expect("encrypt for other device");
    let dispatcher = P2pInboundEnvelopeDispatcher::new(std::sync::Arc::new(bridge), local);

    let err = dispatcher
        .dispatch(transport_envelope(
            "dispatch-trace-2",
            &sender,
            &other,
            ciphertext,
        ))
        .await
        .expect_err("target mismatch should fail");

    assert_eq!(err.error_type(), "InvalidInput");
}

#[tokio::test]
async fn inbound_dispatcher_reports_crypto_error_for_unreadable_ciphertext() {
    let bridge = MockP2pE2eeBridge::default();
    let local = P2pDeviceTarget::new(7, 42, 1001);
    let sender = P2pDeviceTarget::new(7, 9, 9001);
    let dispatcher = P2pInboundEnvelopeDispatcher::new(std::sync::Arc::new(bridge), local.clone());

    let err = dispatcher
        .dispatch(transport_envelope(
            "dispatch-trace-3",
            &sender,
            &local,
            b"not encrypted for local".to_vec(),
        ))
        .await
        .expect_err("invalid ciphertext should fail");

    assert_eq!(err.error_type(), "Unknown");
}

fn transport_envelope(
    trace_id: &str,
    sender: &P2pDeviceTarget,
    target: &P2pDeviceTarget,
    encrypted_payload: Vec<u8>,
) -> P2pTransportEnvelope {
    P2pTransportEnvelope {
        version: 1,
        app_id: target.app_id,
        trace_id: trace_id.to_string(),
        sender_account_id: sender.account_id,
        sender_device_id: sender.device_id,
        target_account_id: target.account_id,
        target_device_id: target.device_id,
        payload_type: 1,
        route: 1,
        encrypted_payload,
        encrypted_file_refs: Vec::new(),
        created_at: 100,
        ttl_seconds: 60,
    }
}
