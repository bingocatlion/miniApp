//! Local Auth/WSS acceptance of the shared durable private reply path.

/// Runs the reply probe on the local native runtime.
#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    native::run()
}

/// Keeps this command off the browser build path.
#[cfg(target_arch = "wasm32")]
fn main() {
    panic!("private_reply_native requires a native target");
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use anyhow::{anyhow, ensure, Context, Result};
    use ed25519_dalek::{Signer, SigningKey};
    use mp_sdk_core::{
        errors::Result as RpcResult,
        group_channel_session::{ProtocolClientRpcTransport, SessionRpcTransport},
        im::{
            credentials::{ImCredentialProvider, ImDeviceSigner},
            outbox::{AppOutboxStatus, NativeImOutbox},
        },
        sdk_api::SdkApi,
        updates::{native_storage::RusqliteUpdatesStorage, UpdatesConfig},
        SdkError,
    };
    use serde::Deserialize;
    use std::{
        io::{self, Read},
        path::PathBuf,
        process::ExitCode,
        sync::Arc,
        time::Duration,
    };
    use url::Url;
    use uuid::Uuid;
    use zeroize::Zeroizing;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Fixture {
        auth_proxy: String,
        gateway: Url,
        app_ref: String,
        storage_root: PathBuf,
        device_session: String,
        signing_seed: String,
        noise_key: String,
        conversation: String,
        operation: Uuid,
        target_sequence: String,
        text: String,
    }

    struct Proof(SigningKey);

    #[async_trait::async_trait]
    impl ImDeviceSigner for Proof {
        /// Signs with the actual enrolled test device key.
        async fn sign(&self, input: &[u8]) -> RpcResult<[u8; 64]> {
            Ok(self.0.sign(input).to_bytes())
        }
    }

    /// Decodes bounded fixture key material without including it in an error.
    fn key(value: &str) -> Result<Zeroizing<[u8; 32]>> {
        let mut result = Zeroizing::new([0; 32]);
        hex::decode_to_slice(value, &mut *result).map_err(|_| anyhow!("invalid device key"))?;
        Ok(result)
    }

    /// Queues one reply, verifies its durable receipt, and replays the original application ID.
    async fn verify(input: Fixture) -> Result<serde_json::Value> {
        let origin = Url::parse(&input.auth_proxy)?;
        ensure!(
            origin.host_str() == Some("127.0.0.1") && input.gateway.host_str() == Some("127.0.0.1"),
            "expected a loopback fixture"
        );
        let signer = Proof(SigningKey::from_bytes(&*key(&input.signing_seed)?));
        let provider =
            ImCredentialProvider::new(origin.as_str())?.with_expected_gateway(input.gateway)?;
        let (runtime, _renewals) = provider
            .connect(
                &input.app_ref,
                input.device_session,
                None,
                *key(&input.noise_key)?,
                signer,
            )
            .await?;
        let transport = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
        let scope = transport.envelope_sync_scope().context("missing scope")?;
        let owner = scope.account_user_id().context("missing user")?;
        let store = Arc::new(RusqliteUpdatesStorage::open_with_app_id(
            ":memory:",
            scope.app_id,
        )?);
        let updates = SdkApi::with_updates_runtime(
            store,
            transport,
            &UpdatesConfig {
                current_user_id: Some(owner),
                ..Default::default()
            },
        )
        .with_app_id(scope.app_id);
        updates.trigger_updates_sync_once().await?;
        let outbox = NativeImOutbox::attach(
            &runtime,
            tokio::runtime::Handle::current(),
            input.storage_root.clone(),
            &["local-private-reply"],
        )
        .await?;
        outbox
            .queue_text_reply(
                &input.conversation,
                input.operation,
                &input.target_sequence,
                input.text.clone(),
            )
            .await?;
        let receipt = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                match outbox.status(input.operation).await? {
                    Some(AppOutboxStatus::Sent(receipt)) => return Ok::<_, anyhow::Error>(receipt),
                    Some(AppOutboxStatus::Rejected { code }) => {
                        return Err(anyhow!("reply rejected ({code})"))
                    }
                    _ => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        })
        .await??;
        drop(outbox);
        let outbox = NativeImOutbox::attach(
            &runtime,
            tokio::runtime::Handle::current(),
            input.storage_root,
            &["local-private-reply"],
        )
        .await?;
        outbox
            .queue_text_reply(
                &input.conversation,
                input.operation,
                &input.target_sequence,
                input.text.clone(),
            )
            .await?;
        let different_target = input
            .target_sequence
            .parse::<i64>()?
            .checked_add(1)
            .context("fixture target must leave space for the reply")?
            .to_string();
        ensure!(
            matches!(
                outbox
                    .queue_text_reply(
                        &input.conversation,
                        input.operation,
                        &different_target,
                        input.text
                    )
                    .await,
                Err(SdkError::Api { code: 409, .. })
            ),
            "a stable reply ID accepted a different target"
        );
        let duplicate = outbox.status(input.operation).await?;
        ensure!(
            matches!(duplicate, Some(AppOutboxStatus::Sent(ref original)) if *original == receipt),
            "retry replaced the receipt"
        );
        let key = receipt.key.context("missing reply message key")?;
        runtime.disconnect().await?;
        Ok(
            serde_json::json!({ "probe": "native-private-reply", "target_sequence": input.target_sequence,
            "reply_sequence": key.conv_seq.to_string(), "retry_retained_receipt": true, "outbox_reopened": true,
            "changed_target_rejected": true }),
        )
    }

    /// Produces a non-secret receipt from a bounded stdin fixture.
    #[tokio::main(flavor = "current_thread")]
    pub(super) async fn run() -> ExitCode {
        let result: Result<serde_json::Value> = async {
            let mut buffer = Zeroizing::new(Vec::new());
            io::stdin().lock().take(8193).read_to_end(&mut buffer)?;
            ensure!(buffer.len() <= 8192, "fixture payload too large");
            let input =
                serde_json::from_slice(&buffer).map_err(|_| anyhow!("invalid fixture data"))?;
            tokio::time::timeout(Duration::from_secs(40), verify(input)).await?
        }
        .await;
        match result {
            Ok(value) => {
                println!("{value}");
                ExitCode::SUCCESS
            }
            Err(_) => {
                eprintln!("Local durable reply probe failed");
                ExitCode::FAILURE
            }
        }
    }
}
