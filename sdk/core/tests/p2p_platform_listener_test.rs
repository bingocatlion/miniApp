//! Runs an independent native SDK listener against the PostgreSQL/WSS fixture.

#![cfg(all(feature = "p2p-iroh", feature = "updates", not(target_arch = "wasm32")))]

use std::{io, sync::Arc, time::Duration};

use ed25519_dalek::{Signer, SigningKey};
use mp_sdk_core::{
    app_session::BindOptions,
    device_session::DeviceSigner,
    p2p::{P2pDelivery, P2pPeerEvent, P2pPeerId},
    MpConfig, MpSdkBuilder,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    app_id: String,
    wire_app_ref: String,
    origin: String,
    host_key: String,
    host_secret: String,
    host_user_token: String,
    signer_seed: [u8; 32],
    noise_key: [u8; 32],
}

struct FixtureSigner(SigningKey);

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Command {
    Send { peer: P2pPeerId },
    Receive { peer: P2pPeerId },
    PeerEvent { peer: P2pPeerId, found: bool },
    SendOffline,
    CheckMailboxEmpty,
    SyncMailbox { trace_id: String },
    Unbind,
}

#[async_trait::async_trait]
impl DeviceSigner for FixtureSigner {
    /// Supplies the enrolled fixture device's public verification key.
    fn public_key(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    /// Signs with the enrolled fixture device key.
    async fn sign(&self, input: &[u8]) -> mp_sdk_core::SdkResult<[u8; 64]> {
        Ok(self.0.sign(input).to_bytes())
    }
}

/// Publishes one certified listener while the gateway verifies its registered address.
#[tokio::test]
#[ignore = "launched by the PostgreSQL/WSS acceptance fixture"]
async fn should_start_and_reuse_an_application_p2p_listener() {
    let mut line = zeroize::Zeroizing::new(String::new());
    io::stdin().read_line(&mut line).unwrap();
    let fixture: Fixture = serde_json::from_str(&line).expect("read listener fixture");
    let storage = tempfile::tempdir().unwrap();
    let sdk = MpSdkBuilder::new(MpConfig {
        host_key: fixture.host_key,
        host_secret: fixture.host_secret.into(),
        base_url: fixture.origin,
        storage_root: storage.path().into(),
    })
    .device(
        "fixture-p2p-listener",
        "ios",
        Arc::new(FixtureSigner(SigningKey::from_bytes(&fixture.signer_seed))),
    )
    .im_wire2(&fixture.wire_app_ref, fixture.noise_key)
    .build()
    .await
    .unwrap();
    let plan = sdk.prepare_launch(&fixture.app_id).await.unwrap();
    let app = sdk
        .bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: plan.ticket.as_deref().unwrap(),
                host_user_token: Some(&fixture.host_user_token),
            },
        )
        .await
        .unwrap();
    let p2p = app.p2p().unwrap();
    let second = app.p2p().unwrap();
    let (first, second) = tokio::join!(p2p.listen(), second.listen());
    let first = first.unwrap();
    assert_eq!(first, second.unwrap());
    assert!(!first.endpoint_id.is_empty());
    println!(
        "BOUND_P2P_LISTENER {}",
        serde_json::to_string(&first).unwrap()
    );

    let mut connection = None;
    let mut subscription = None;
    loop {
        match read_command().await {
            Command::Send { peer } => {
                let peers = p2p.discover().await.unwrap();
                assert!(peers
                    .iter()
                    .any(|entry| entry.id == peer && !entry.same_user));
                let mut foreign = peer.clone();
                foreign.app_id += 1;
                assert!(p2p.connect(&foreign).await.is_err());
                let link = p2p
                    .connect(&peer)
                    .await
                    .expect("certified application link");
                assert_eq!(
                    link.send(vec![0; 64 * 1024 + 1])
                        .await
                        .unwrap_err()
                        .error_code(),
                    4000
                );
                let ack = link.send(vec![0x6e; 1024]).await.unwrap();
                assert_eq!(ack.delivery, P2pDelivery::Sent);
                println!("BOUND_P2P_SENT {}", ack.trace_id);
                connection = Some(link);
            }
            Command::Receive { peer } => {
                let received = tokio::time::timeout(Duration::from_secs(15), async {
                    loop {
                        let mut messages = p2p.receive().await.unwrap();
                        if !messages.is_empty() {
                            assert_eq!(messages.len(), 1);
                            return messages.pop().unwrap();
                        }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
                .await
                .expect("receive the authenticated direct payload");
                assert_eq!(received.endpoint_id, peer.endpoint_id);
                assert_eq!(received.encrypted_payload, vec![0x6e; 1024]);
                println!("BOUND_P2P_RECEIVED {}", received.trace_id);
            }
            Command::PeerEvent { peer, found } => {
                let watch = subscription.get_or_insert_with(|| p2p.on_peer().unwrap());
                let event = tokio::time::timeout(Duration::from_secs(8), watch.next())
                    .await
                    .expect("directory peer transition deadline")
                    .unwrap();
                let observed = match event {
                    P2pPeerEvent::Found(observed) if found => observed,
                    P2pPeerEvent::Lost(observed) if !found => observed,
                    other => panic!("unexpected peer event {other:?}"),
                };
                assert_eq!(observed.id, peer);
                println!("BOUND_P2P_PEER_EVENT {found}");
            }
            Command::SendOffline => {
                let link = connection.as_ref().expect("retain the old peer connection");
                let ack = link.send(vec![0x71; 1024]).await.unwrap();
                assert_eq!(ack.delivery, P2pDelivery::Queued);
                println!("BOUND_P2P_QUEUED {}", ack.trace_id);
            }
            Command::CheckMailboxEmpty => {
                assert_eq!(p2p.mailbox_sync(Some(10)).await.unwrap().received(), 0);
                println!("BOUND_P2P_MAILBOX_EMPTY");
            }
            Command::SyncMailbox { trace_id } => {
                let batch = p2p.mailbox_sync(Some(10)).await.unwrap();
                assert_eq!(batch.received(), 1);
                let item = &batch.items()[0];
                assert_eq!(item.trace_id, trace_id);
                assert_eq!(item.target_device_id, first.device_id);
                assert_eq!(item.encrypted_payload, vec![0x71; 1024]);

                let repeated = p2p.mailbox_sync(Some(10)).await.unwrap();
                assert_eq!(repeated.received(), 1);
                assert_eq!(&repeated.items()[0].item_id, &item.item_id);
                assert_eq!(
                    repeated.items()[0].encrypted_payload,
                    item.encrypted_payload
                );
                let ack = repeated.acknowledge().await.unwrap();
                assert_eq!(
                    ack.deleted_item_ids.as_slice(),
                    std::slice::from_ref(&item.item_id)
                );
                let again = batch.acknowledge().await.unwrap();
                assert_eq!(
                    again.missing_item_ids.as_slice(),
                    std::slice::from_ref(&item.item_id)
                );
                assert_eq!(p2p.mailbox_sync(Some(10)).await.unwrap().received(), 0);
                println!("BOUND_P2P_MAILBOX_SYNC {trace_id}");
            }
            Command::Unbind => break,
        }
    }
    if let Some(watch) = subscription.as_mut() {
        let (event, unbound) = tokio::join!(watch.next(), sdk.unbind_app(&fixture.app_id, true));
        unbound.unwrap();
        assert_eq!(event.unwrap_err().error_code(), 9010);
    } else {
        sdk.unbind_app(&fixture.app_id, true).await.unwrap();
    }
    assert_eq!(p2p.listen().await.unwrap_err().error_code(), 9010);
    if let Some(link) = connection {
        assert_eq!(link.send(vec![0x6e]).await.unwrap_err().error_code(), 9010);
    }
    sdk.shutdown().await.unwrap();
}

/// Receives the gateway fixture's next command without blocking the SDK executor.
async fn read_command() -> Command {
    tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        io::stdin().read_line(&mut line).unwrap();
        serde_json::from_str(&line).expect("read P2P fixture command")
    })
    .await
    .unwrap()
}
