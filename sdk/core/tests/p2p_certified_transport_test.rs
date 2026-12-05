//! Actual iroh transport contracts for platform device authentication.

#![cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use ed25519_dalek::{Signer, SigningKey};
use mp_kernel::{
    device_certificate::{
        signing_key_id, DeviceCertificateClaims, DeviceCertificatePayload, SignedDeviceCertificate,
        DEVICE_CERTIFICATE_VERSION,
    },
    ids::PublicIdKind,
};
use mp_sdk_core::{
    device_session::DeviceSigner,
    p2p::{
        IrohNativeP2pTransport, P2pCertificateIdentity, P2pDevicePeer, P2pEndpointInfo,
        P2pLocalIdentity, P2pPeerId, P2pTransport, P2pTransportEnvelope,
    },
    SdkResult,
};

struct FixtureSigner {
    key: SigningKey,
    replay: AtomicBool,
    last_proof: Mutex<Option<[u8; 64]>>,
}

#[async_trait::async_trait]
impl DeviceSigner for FixtureSigner {
    /// Returns the fixture public key certified by the platform.
    fn public_key(&self) -> [u8; 32] {
        self.key.verifying_key().to_bytes()
    }

    /// Signs the actual channel challenge with the fixture's device key.
    async fn sign(&self, message: &[u8]) -> SdkResult<[u8; 64]> {
        let mut last = self.last_proof.lock().unwrap();
        if self.replay.load(Ordering::Relaxed) {
            return Ok(last.expect("the first handshake supplied a proof"));
        }
        let proof = self.key.sign(message).to_bytes();
        *last = Some(proof);
        Ok(proof)
    }
}

/// Issues a fixture certificate and starts a native endpoint for that device.
async fn start(
    issuer: &SigningKey,
    host: u128,
    device: u8,
) -> (IrohNativeP2pTransport, Arc<FixtureSigner>) {
    let signer = Arc::new(FixtureSigner {
        key: SigningKey::from_bytes(&[device; 32]),
        replay: AtomicBool::new(false),
        last_proof: Mutex::new(None),
    });
    let issuer_key = issuer.verifying_key().to_bytes();
    let number = u128::from(device);
    let now = mp_sdk_core::time::utc_now().timestamp();
    let payload = DeviceCertificatePayload::from_claims(DeviceCertificateClaims {
        version: DEVICE_CERTIFICATE_VERSION,
        serial: [device; 16],
        tenant_ref: PublicIdKind::Tenant.encode(1),
        host_ref: PublicIdKind::Host.encode(host),
        device_key_ref: PublicIdKind::DeviceKey.encode(number),
        user_ref: PublicIdKind::EndUser.encode(number),
        public_key: signer.public_key(),
        not_before: now - 1,
        not_after: now + 300,
        kid: signing_key_id(&issuer_key),
    })
    .unwrap();
    let signature = issuer.sign(&payload.signing_input()).to_bytes();
    let certificate = SignedDeviceCertificate { payload, signature }
        .encode()
        .unwrap();
    let identity =
        P2pCertificateIdentity::new(certificate, signer.clone(), vec![issuer_key]).unwrap();
    let transport = IrohNativeP2pTransport::with_certificate_identity(identity);
    transport
        .start(&P2pLocalIdentity::new(P2pPeerId::new(
            7,
            i64::from(device),
            i64::from(device),
            "assigned-on-start",
        )))
        .await
        .unwrap();
    (transport, signer)
}

/// Creates the target record from the endpoint identity returned by iroh.
fn receiver(transport: &IrohNativeP2pTransport) -> P2pDevicePeer {
    P2pDevicePeer {
        app_id: 7,
        account_id: 2,
        device_id: 2,
        endpoint: P2pEndpointInfo {
            endpoint_id: transport.endpoint_id().unwrap(),
            endpoint_ticket: transport.endpoint_addr().unwrap(),
            relay_url: String::new(),
            direct_addrs: Vec::new(),
            updated_at: 0,
            web_relay_only: false,
        },
        device_name: "fixture-receiver".into(),
        platform: "native".into(),
    }
}

/// Provides an encrypted-envelope fixture with independent sender and receiver IDs.
fn envelope() -> P2pTransportEnvelope {
    P2pTransportEnvelope {
        version: 1,
        app_id: 7,
        trace_id: "certificate-contract".into(),
        sender_account_id: 1,
        sender_device_id: 1,
        target_account_id: 2,
        target_device_id: 2,
        payload_type: 1,
        route: 1,
        encrypted_payload: vec![7; 1024],
        encrypted_file_refs: Vec::new(),
        created_at: 0,
        ttl_seconds: 60,
    }
}

/// Matching certificates establish a real link and deliver its envelope.
#[tokio::test]
async fn should_exchange_device_proofs_before_delivering_an_iroh_envelope() {
    let issuer = SigningKey::from_bytes(&[81; 32]);
    let (sender, signer) = start(&issuer, 7, 1).await;
    let (target, _) = start(&issuer, 7, 2).await;
    let envelope = envelope();

    let mut wrong_endpoint = receiver(&target);
    wrong_endpoint.endpoint.endpoint_id = sender.endpoint_id().unwrap();
    assert!(matches!(
        sender
            .send_envelope(&wrong_endpoint, envelope.clone())
            .await,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Auth(_),
            ..
        })
    ));

    let ack = tokio::time::timeout(
        Duration::from_secs(12),
        sender.send_envelope(&receiver(&target), envelope.clone()),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(ack.success);
    assert_eq!(ack.trace_id, envelope.trace_id);
    tokio::time::timeout(Duration::from_secs(3), async {
        while target.inbound_envelopes().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(target.inbound_envelopes(), vec![envelope.clone()]);

    signer.replay.store(true, Ordering::Relaxed);
    let mut retry = envelope.clone();
    retry.trace_id = "replayed-proof".into();
    let rejected = tokio::time::timeout(
        Duration::from_secs(12),
        sender.send_envelope(&receiver(&target), retry),
    )
    .await
    .unwrap();
    assert!(matches!(
        rejected,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Auth(_),
            ..
        })
    ));
    assert_eq!(target.inbound_envelopes(), vec![envelope]);
    sender.stop().await.unwrap();
    target.stop().await.unwrap();
}

/// A valid certificate for another host cannot enqueue an envelope.
#[tokio::test]
async fn should_reject_a_different_host_before_accepting_iroh_payload() {
    let issuer = SigningKey::from_bytes(&[81; 32]);
    let (sender, _) = start(&issuer, 8, 1).await;
    let (target, _) = start(&issuer, 7, 2).await;
    let result = tokio::time::timeout(
        Duration::from_secs(12),
        sender.send_envelope(&receiver(&target), envelope()),
    )
    .await
    .expect("authentication failure should settle");
    assert!(result.is_err());
    assert!(target.inbound_envelopes().is_empty());
    sender.stop().await.unwrap();
    target.stop().await.unwrap();
}
