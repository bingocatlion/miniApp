//! Runs an independent native SDK listener against the PostgreSQL/WSS fixture.

#![cfg(all(feature = "p2p-iroh", feature = "updates", not(target_arch = "wasm32")))]

use std::{io, sync::Arc};

use ed25519_dalek::{Signer, SigningKey};
use mp_sdk_core::{app_session::BindOptions, device_session::DeviceSigner, MpConfig, MpSdkBuilder};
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

    let command = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        io::stdin().read_line(&mut line).unwrap();
        line
    })
    .await
    .unwrap();
    assert_eq!(command.trim(), "unbind");
    sdk.unbind_app(&fixture.app_id, true).await.unwrap();
    assert_eq!(p2p.listen().await.unwrap_err().error_code(), 9010);
    sdk.shutdown().await.unwrap();
}
