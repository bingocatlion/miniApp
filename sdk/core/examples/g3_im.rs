//! Runs the F5 G3 Wire2 acceptance probe using platform device sessions on stdin.

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    native::run_main()
}

#[cfg(target_arch = "wasm32")]
fn main() {
    panic!("the G3 IM probe requires a native Cargo target");
}

#[cfg(not(target_arch = "wasm32"))]
#[path = "support/im_load.rs"]
mod im_load;

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::{
        io::{self, Read},
        process::ExitCode,
        sync::Arc,
        time::{Duration, Instant},
    };

    use anyhow::{anyhow, ensure, Context, Result};
    use ed25519_dalek::{Signer, SigningKey};
    use im_protocol::{
        client::ClientConfig,
        protocol::{
            message_content, message_envelope, ConversationKind, ConversationRef, MessageContent,
            MessageEnvelope, MessagesGetHistoryRequest, MessagesSendRequest, TextContent,
        },
    };
    use mp_kernel::ids::{OpaqueToken, TokenPrefix};
    use mp_sdk_core::{
        errors::SdkError,
        im::{
            adapter::ProtocolClientRuntime,
            credentials::{ImCredentialProvider, ImDeviceSigner},
            group::{AccountSession, ProtocolClientRpcTransport, SessionRpcTransport},
            sync::updates::{
                native_storage::RusqliteUpdatesStorage, LocalMessage, SdkUpdate, UpdateListener,
                UpdatesConfig,
            },
            transport::manager::TransportConfig,
        },
        sdk_api::SdkApi,
        TransportType,
    };
    use serde::{de::DeserializeOwned, Deserialize, Serialize};
    use tokio::sync::mpsc;
    use url::Url;
    use uuid::Uuid;
    use zeroize::Zeroizing;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct GateInput {
        auth_origin: String,
        wire_app_ref: String,
        expected_endpoint: Option<Url>,
        sender: DeviceInput,
        recipient: DeviceInput,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub(super) struct DeviceInput {
        pub(super) device_session: String,
        ed25519_seed_hex: String,
        noise_private_key_hex: String,
    }

    pub(super) struct SeedDevice {
        session: Zeroizing<String>,
        signer: SeedSigner,
        noise_private_key: Zeroizing<[u8; 32]>,
    }

    struct SeedSigner(SigningKey);

    #[async_trait::async_trait]
    impl ImDeviceSigner for SeedSigner {
        /// Signs the core SDK's challenge with the enrolled seed device key.
        async fn sign(&self, input: &[u8]) -> mp_sdk_core::errors::Result<[u8; 64]> {
            Ok(self.0.sign(input).to_bytes())
        }
    }

    impl GateInput {
        /// Requires two independent seed authorizations for the send and receipt check.
        fn validate(&self) -> Result<()> {
            ensure!(
                self.sender.device_session != self.recipient.device_session,
                "sender and recipient must use distinct device sessions"
            );
            ensure!(
                !self.wire_app_ref.trim().is_empty(),
                "wireAppRef is required"
            );
            Ok(())
        }
    }

    impl SeedDevice {
        /// Validates a fixture device before the gate contacts Auth.
        pub(super) fn parse(input: DeviceInput) -> Result<Self> {
            let session = Zeroizing::new(input.device_session);
            let signing_seed = Zeroizing::new(input.ed25519_seed_hex);
            let noise_key = Zeroizing::new(input.noise_private_key_hex);
            ensure!(
                OpaqueToken::presented_hash(TokenPrefix::DeviceSession, &session).is_some(),
                "deviceSession must be a valid mpdv_ credential"
            );
            let mut seed = Zeroizing::new([0; 32]);
            hex::decode_to_slice(signing_seed.as_bytes(), &mut *seed)
                .map_err(|_| anyhow!("ed25519SeedHex must encode 32 bytes"))?;
            let mut noise_private_key = Zeroizing::new([0; 32]);
            hex::decode_to_slice(noise_key.as_bytes(), &mut *noise_private_key)
                .map_err(|_| anyhow!("noisePrivateKeyHex must encode 32 bytes"))?;
            Ok(Self {
                session,
                signer: SeedSigner(SigningKey::from_bytes(&seed)),
                noise_private_key,
            })
        }

        /// Exchanges the device session and authenticates against Auth's pinned WSS endpoint.
        pub(super) async fn connect(
            self,
            provider: &ImCredentialProvider,
            app_ref: &str,
        ) -> Result<ProtocolClientRuntime, SdkError> {
            let (runtime, _) = provider
                .connect(
                    app_ref,
                    self.session.to_string(),
                    None,
                    *self.noise_private_key,
                    self.signer,
                )
                .await?;
            Ok(runtime)
        }

        /// Opens an idle benchmark transport whose reader is driven by the shared load executor.
        pub(super) async fn connect_background(
            self,
            provider: &ImCredentialProvider,
            app_ref: &str,
        ) -> Result<ProtocolClientRuntime, SdkError> {
            let credentials = provider
                .exchange(
                    &self.session,
                    None,
                    &self.noise_private_key,
                    |challenge| async move { self.signer.sign(&challenge).await },
                )
                .await?;
            let runtime = ProtocolClientRuntime::connect_with_client_config(
                TransportConfig {
                    server_url: credentials.endpoint.to_string(),
                    preferred_transport: Some(TransportType::WebSocket),
                    enable_fallback: false,
                    ..Default::default()
                },
                ClientConfig {
                    wire: Some(credentials.wire_client_config(app_ref)),
                    ..Default::default()
                },
            )
            .await?;
            runtime.set_app_id(credentials.app_id)?;
            runtime
                .client()
                .start()
                .await
                .map_err(|error| SdkError::ConnectionError(error.to_string()))?;
            Ok(runtime)
        }
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub(super) struct GateReceipt {
        gate: &'static str,
        wire_major: u8,
        app_id: i64,
        message_ref: Uuid,
        conv_seq: i64,
        checked_at: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        verified_endpoint: Option<Url>,
    }

    /// Forwards the matching committed private message from the recipient's updates manager.
    struct ReceivedProbe {
        sender_id: i64,
        text: String,
        delivery: mpsc::UnboundedSender<(LocalMessage, Instant)>,
    }

    impl UpdateListener for ReceivedProbe {
        /// Ignores unrelated updates arriving on a shared test environment.
        fn on_update(&self, update: SdkUpdate) {
            if let SdkUpdate::NewMessage { message } = update {
                if !message.is_outgoing
                    && message.from_id == self.sender_id
                    && message.message_text.as_deref() == Some(self.text.as_str())
                {
                    let _ = self.delivery.send((message, Instant::now()));
                }
            }
        }
    }

    /// Redacts failure details while retaining the SDK's error category and code.
    pub(super) fn stage_error(stage: &str, error: SdkError) -> anyhow::Error {
        anyhow!(
            "{stage} failed ({} {})",
            error.error_type(),
            error.error_code()
        )
    }

    /// Reads a small private input document without adding credentials to the command line.
    pub(super) fn read_input<T: DeserializeOwned>(max_bytes: u64) -> Result<T> {
        let mut bytes = Zeroizing::new(Vec::new());
        io::stdin()
            .lock()
            .take(max_bytes + 1)
            .read_to_end(&mut bytes)
            .context("could not read the IM gate configuration from stdin")?;
        ensure!(
            bytes.len() as u64 <= max_bytes,
            "IM gate input exceeds {max_bytes} bytes"
        );
        serde_json::from_slice(&bytes).map_err(|error| {
            anyhow!(
                "invalid IM gate JSON at line {}, column {}",
                error.line(),
                error.column()
            )
        })
    }

    /// Two authenticated SDK accounts sharing one verified private delivery path.
    pub(super) struct DeliveryProbe {
        sender: AccountSession,
        _sender_updates: SdkApi,
        recipient_updates: SdkApi,
        conversation: ConversationRef,
        app_id: i64,
        sender_id: i64,
    }

    impl DeliveryProbe {
        /// Verifies both scopes and prepares persistent sync managers for all samples.
        pub(super) async fn new(
            sender: &ProtocolClientRuntime,
            recipient: &ProtocolClientRuntime,
        ) -> Result<Self> {
            let sender_rpc = Arc::new(ProtocolClientRpcTransport::from_runtime(sender));
            let recipient_rpc = Arc::new(ProtocolClientRpcTransport::from_runtime(recipient));
            let sender_scope = sender_rpc
                .envelope_sync_scope()
                .context("sender has no authenticated scope")?;
            let recipient_scope = recipient_rpc
                .envelope_sync_scope()
                .context("recipient has no authenticated scope")?;
            let sender_id = sender_scope
                .account_user_id()
                .context("invalid sender account reference")?;
            let recipient_id = recipient_scope
                .account_user_id()
                .context("invalid recipient account reference")?;
            let app_id = sender_scope.app_id;
            ensure!(
                app_id == recipient_scope.app_id,
                "seed accounts belong to different IM applications"
            );
            ensure!(
                sender_id != recipient_id,
                "seed sessions resolved to the same IM account"
            );

            let configure = |rpc: Arc<ProtocolClientRpcTransport>, user_id| {
                let store = RusqliteUpdatesStorage::open_with_app_id(":memory:", app_id)
                    .map_err(|error| stage_error("updates storage", error))?;
                Ok::<_, anyhow::Error>(
                    SdkApi::with_updates_runtime(
                        Arc::new(store),
                        rpc,
                        &UpdatesConfig {
                            current_user_id: Some(user_id),
                            ..Default::default()
                        },
                    )
                    .with_app_id(app_id),
                )
            };
            let sender_updates = configure(sender_rpc.clone(), sender_id)?;
            let recipient_updates = configure(recipient_rpc, recipient_id)?;
            tokio::try_join!(
                async {
                    sender_updates
                        .trigger_updates_sync_once()
                        .await
                        .map_err(|error| stage_error("sender baseline", error))
                },
                async {
                    recipient_updates
                        .trigger_updates_sync_once()
                        .await
                        .map_err(|error| stage_error("recipient baseline", error))
                },
            )?;
            let conversation = ConversationRef {
                kind: ConversationKind::Dm as i32,
                user_lo: sender_id.min(recipient_id),
                user_hi: sender_id.max(recipient_id),
                ..Default::default()
            };

            Ok(Self {
                sender: AccountSession::with_transport(sender_id, sender_rpc),
                _sender_updates: sender_updates,
                recipient_updates,
                conversation,
                app_id,
                sender_id,
            })
        }

        /// Times a unique DM from submission until the recipient's committed callback.
        pub(super) async fn send(&self) -> Result<(GateReceipt, Duration)> {
            let message_ref = Uuid::now_v7();
            let random_id =
                (i64::from_be_bytes(message_ref.as_bytes()[8..].try_into()?) & i64::MAX).max(1);
            let text = format!("g3-im:{message_ref}");
            let (delivery, mut incoming) = mpsc::unbounded_channel();
            let listener: Arc<dyn UpdateListener> = Arc::new(ReceivedProbe {
                sender_id: self.sender_id,
                text: text.clone(),
                delivery,
            });
            self.recipient_updates
                .register_update_listener(listener.clone())
                .map_err(|error| stage_error("recipient listener", error))?;
            let start = Instant::now();
            let response = self
                .sender
                .messages_send(MessagesSendRequest {
                    envelopes: vec![MessageEnvelope {
                        version: 1,
                        conversation: Some(self.conversation.clone()),
                        random_id,
                        payload: Some(message_envelope::Payload::Plain(MessageContent {
                            kind: Some(message_content::Kind::Text(TextContent {
                                text,
                                ..Default::default()
                            })),
                            ..Default::default()
                        })),
                        ..Default::default()
                    }],
                    ..Default::default()
                })
                .await
                .map_err(|error| stage_error("message send", error))?;
            let [receipt] = response.results.as_slice() else {
                return Err(anyhow!("gateway did not return one send receipt"));
            };
            let key = receipt
                .key
                .as_ref()
                .context("send receipt lacks its message key")?;
            ensure!(
                !receipt.duplicate
                    && key.author_user_id == self.sender_id
                    && key.random_id == random_id
                    && key.conv_seq > 0,
                "gateway returned an unexpected send receipt"
            );
            let (received, delivered_at) =
                tokio::time::timeout(Duration::from_secs(25), incoming.recv())
                    .await
                    .context("recipient did not observe the committed message")?
                    .context("recipient update subscription closed")?;
            ensure!(
                (received.app_id, received.peer_id, received.message_id)
                    == (self.app_id, self.sender_id, key.conv_seq),
                "recipient update does not match the sender receipt"
            );
            self.recipient_updates
                .unregister_update_listener(&listener)
                .map_err(|error| stage_error("remove recipient listener", error))?;
            let history = self
                .recipient_updates
                .get_envelope_history(MessagesGetHistoryRequest {
                    conversation: Some(self.conversation.clone()),
                    before_conv_seq: key
                        .conv_seq
                        .checked_add(1)
                        .context("message exceeds the history position range")?,
                    limit: 1,
                    ..Default::default()
                })
                .await
                .map_err(|error| stage_error("recipient history", error))?;
            ensure!(
                history
                    .messages
                    .first()
                    .and_then(|message| message.key.as_ref())
                    == Some(key),
                "recipient history does not contain the committed message"
            );

            Ok((
                GateReceipt {
                    gate: "g3-im",
                    wire_major: 2,
                    app_id: self.app_id,
                    message_ref,
                    conv_seq: key.conv_seq,
                    checked_at: chrono::Utc::now().to_rfc3339(),
                    verified_endpoint: None,
                },
                delivered_at.duration_since(start),
            ))
        }
    }

    /// Runs the gate under the established SDK connection and teardown lifecycle.
    async fn run(input: GateInput) -> Result<GateReceipt> {
        input.validate()?;
        let mut provider = ImCredentialProvider::new(&input.auth_origin)
            .map_err(|error| stage_error("Auth origin", error))?;
        if let Some(endpoint) = &input.expected_endpoint {
            provider = provider
                .with_expected_gateway(endpoint.clone())
                .map_err(|error| stage_error("expected WSS endpoint", error))?;
        }
        let sender_device = SeedDevice::parse(input.sender).context("sender configuration")?;
        let recipient_device =
            SeedDevice::parse(input.recipient).context("recipient configuration")?;
        let sender = sender_device
            .connect(&provider, &input.wire_app_ref)
            .await
            .map_err(|error| stage_error("sender credentials or handshake", error))?;
        let result: Result<GateReceipt> = async {
            let recipient = recipient_device
                .connect(&provider, &input.wire_app_ref)
                .await
                .map_err(|error| stage_error("recipient credentials or handshake", error))?;
            let outcome = async {
                let probe = DeliveryProbe::new(&sender, &recipient).await?;
                probe.send().await.map(|(receipt, _)| receipt)
            }
            .await;
            let closed = recipient.disconnect().await;
            let report = outcome?;
            closed.map_err(|error| stage_error("recipient disconnect", error))?;
            Ok(report)
        }
        .await;
        let closed = sender.disconnect().await;
        let mut report = result?;
        closed.map_err(|error| stage_error("sender disconnect", error))?;
        report.verified_endpoint = input.expected_endpoint;
        Ok(report)
    }

    /// Reports one JSON receipt on success and a nonzero exit on any failed contract.
    #[tokio::main(flavor = "current_thread")]
    pub(super) async fn run_main() -> ExitCode {
        // Reserve stdout for the receipt before the protocol initializes its subscriber.
        let _ = mp_sdk_core::tracing_subscriber::fmt()
            .with_writer(io::stderr)
            .try_init();
        let result = async {
            if std::env::args().nth(1).as_deref() == Some("--load") {
                return super::im_load::run().await;
            }
            let input = read_input(16_384)?;
            let receipt = tokio::time::timeout(Duration::from_secs(90), run(input))
                .await
                .context("G3 IM handshake and delivery timed out")??;
            Ok::<_, anyhow::Error>(serde_json::to_string(&receipt)?)
        }
        .await;
        match result {
            Ok(receipt) => {
                println!("{receipt}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("[g3-im] {error:#}");
                ExitCode::FAILURE
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Rejects a fixture that would exercise only one device-session authorization.
        #[test]
        fn should_reject_a_reused_device_session_before_requesting_credentials() {
            let device = || DeviceInput {
                device_session: format!("mpdv_{}", "A".repeat(43)),
                ed25519_seed_hex: "42".repeat(32),
                noise_private_key_hex: "52".repeat(32),
            };
            let input = GateInput {
                auth_origin: "https://auth.example.test".into(),
                wire_app_ref: "example".into(),
                expected_endpoint: None,
                sender: device(),
                recipient: device(),
            };
            assert_eq!(
                input.validate().unwrap_err().to_string(),
                "sender and recipient must use distinct device sessions"
            );
        }
    }
}
