//! Checks two bound hosts through the deployed IM service.

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    native::run_main()
}

#[cfg(target_arch = "wasm32")]
fn main() {
    panic!("the G4 IM probe requires a native Cargo target");
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::{
        io::{self, Read},
        path::Path,
        process::ExitCode,
        sync::Arc,
        time::Duration,
    };

    use anyhow::{anyhow, ensure, Context, Result};
    use ed25519_dalek::{Signer, SigningKey};
    use im_protocol::protocol::{
        message_content, message_envelope, ConversationKind, ConversationRef, MessageContent,
        MessageEnvelope, MessagesSendRequest, TextContent,
    };
    use mp_sdk_core::{
        app_session::{AppSession, BindOptions},
        device_session::DeviceSigner,
        im::{
            app_runtime::{AppImMessageEvent, AppImMessages, AppImSession},
            group::{ProtocolClientRpcTransport, SessionRpcTransport},
            sync::updates::{native_storage::RusqliteUpdatesStorage, UpdatesStorage},
        },
        readiness::{ConnectionState, ImState, ReadinessSubscription},
        wire2_config::EnvelopeSyncScope,
        MpConfig, MpSdk, MpSdkBuilder, SdkError, SdkResult,
    };
    use serde::{Deserialize, Serialize};
    use url::Url;
    use uuid::Uuid;
    use zeroize::Zeroizing;

    const OFFLINE_MESSAGES: usize = 5;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct GateInput {
        platform_origin: String,
        auth_origin: Option<String>,
        app_id: String,
        wire_app_ref: String,
        expected_endpoint: Option<Url>,
        sender: HostInput,
        recipient: HostInput,
    }

    struct PlatformInput {
        platform_origin: String,
        auth_origin: Option<String>,
        app_id: String,
        wire_app_ref: String,
        expected_endpoint: Option<Url>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct HostInput {
        host_key: String,
        host_secret: String,
        host_user_token: String,
        ed25519_seed_hex: String,
        noise_private_key_hex: String,
    }

    struct ProbeSigner(SigningKey);

    #[async_trait::async_trait]
    impl DeviceSigner for ProbeSigner {
        /// Provides the public key for host enrollment.
        fn public_key(&self) -> [u8; 32] {
            self.0.verifying_key().to_bytes()
        }

        /// Signs SDK requests with the fixture device key.
        async fn sign(&self, input: &[u8]) -> SdkResult<[u8; 64]> {
            Ok(self.0.sign(input).to_bytes())
        }
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct GateReceipt {
        gate: &'static str,
        wire_app_id: i64,
        run_ref: Uuid,
        online_messages: usize,
        online_positions: [i64; 2],
        offline_messages: usize,
        offline_positions: Vec<i64>,
        pts_delta: i64,
        checked_at: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        verified_endpoint: Option<Url>,
    }

    /// Retains the public SDK error code without exposing platform credentials.
    fn stage_error<E: Into<SdkError>>(stage: &str) -> impl FnOnce(E) -> anyhow::Error + '_ {
        move |error| anyhow!("{stage} failed (SDK error {})", error.into().error_code())
    }

    /// Parses bounded private input without exposing it in the process arguments.
    fn read_input() -> Result<GateInput> {
        const MAX_INPUT_BYTES: u64 = 16 * 1024;
        let mut bytes = Zeroizing::new(Vec::new());
        io::stdin()
            .lock()
            .take(MAX_INPUT_BYTES + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_INPUT_BYTES,
            "G4 input exceeds 16 KiB"
        );
        serde_json::from_slice(&bytes).map_err(|error| {
            anyhow!(
                "invalid G4 JSON at line {}, column {}",
                error.line(),
                error.column()
            )
        })
    }

    /// Decodes a fixture key without attaching its input to the error.
    fn parse_key(input: String, field: &str) -> Result<Zeroizing<[u8; 32]>> {
        let input = Zeroizing::new(input);
        let mut decoded = Zeroizing::new([0; 32]);
        hex::decode_to_slice(input.as_bytes(), &mut *decoded)
            .map_err(|_| anyhow!("{field} must encode 32 bytes"))?;
        Ok(decoded)
    }

    /// Binds one host account through the same launch and consent flow used by an application.
    async fn bind(
        input: &PlatformInput,
        host: HostInput,
        storage_root: &Path,
    ) -> Result<(Arc<MpSdk>, AppSession)> {
        let token = Zeroizing::new(host.host_user_token);
        let secret = Zeroizing::new(host.host_secret);
        let seed = parse_key(host.ed25519_seed_hex, "ed25519SeedHex")?;
        let noise = parse_key(host.noise_private_key_hex, "noisePrivateKeyHex")?;
        let signer = ProbeSigner(SigningKey::from_bytes(&seed));
        let device_id = format!("g4-im-{}", hex::encode(&signer.public_key()[..12]));
        let mut builder = MpSdkBuilder::new(MpConfig {
            host_key: host.host_key,
            host_secret: secret,
            base_url: input.platform_origin.clone(),
            storage_root: storage_root.to_owned(),
        })
        .device(&device_id, "ios", Arc::new(signer));
        if let Some(origin) = &input.auth_origin {
            builder = builder.auth_issuer(origin);
        }
        builder = match &input.expected_endpoint {
            Some(endpoint) => builder
                .im_wire2_with_expected_gateway(&input.wire_app_ref, *noise, endpoint.clone())
                .map_err(stage_error("expected WSS endpoint"))?,
            None => builder.im_wire2(&input.wire_app_ref, *noise),
        };
        let sdk = builder
            .build()
            .await
            .map_err(stage_error("SDK initialization"))?;
        let plan = sdk
            .prepare_launch(&input.app_id)
            .await
            .map_err(stage_error("prepare launch"))?;
        let ticket = plan
            .ticket
            .as_deref()
            .context("demo application has no launch ticket")?;
        let session = sdk
            .bind_app(
                &input.app_id,
                BindOptions {
                    launch_ticket: ticket,
                    host_user_token: Some(token.as_str()),
                },
            )
            .await
            .map_err(stage_error("bind application"))?;
        Ok((sdk, session))
    }

    /// Waits for a specific link and sync state in the application API.
    async fn wait_state(
        watch: &mut ReadinessSubscription,
        connection: ConnectionState,
        im: ImState,
    ) -> Result<()> {
        loop {
            let state = watch.current().map_err(stage_error("query readiness"))?;
            if state.connection == connection && state.im == im {
                return Ok(());
            }
            watch.next().await.map_err(stage_error("await readiness"))?;
        }
    }

    /// Reads the scope confirmed by Wire2 instead of trusting any input account labels.
    fn scope(im: &AppImSession) -> Result<EnvelopeSyncScope> {
        ProtocolClientRpcTransport::from_runtime(
            im.runtime().map_err(stage_error("Wire2 runtime"))?,
        )
        .envelope_sync_scope()
        .context("Wire2 authentication did not confirm an account")
    }

    /// Sends one probe envelope and returns its canonical position.
    async fn send(
        im: &AppImSession,
        conversation: &ConversationRef,
        author: i64,
        text: &str,
    ) -> Result<i64> {
        let id = Uuid::now_v7();
        let random_id = (i64::from_be_bytes(id.as_bytes()[8..].try_into()?) & i64::MAX).max(1);
        let response = im
            .send(MessagesSendRequest {
                envelopes: vec![MessageEnvelope {
                    version: 1,
                    random_id,
                    conversation: Some(conversation.clone()),
                    payload: Some(message_envelope::Payload::Plain(MessageContent {
                        kind: Some(message_content::Kind::Text(TextContent {
                            text: text.into(),
                            ..Default::default()
                        })),
                        ..Default::default()
                    })),
                    ..Default::default()
                }],
                ..Default::default()
            })
            .await
            .map_err(stage_error("send IM probe"))?;
        let [receipt] = response.results.as_slice() else {
            return Err(anyhow!("expected one send receipt"));
        };
        let key = receipt
            .key
            .as_ref()
            .context("missing message key in send receipt")?;
        ensure!(
            !receipt.duplicate
                && key.author_user_id == author
                && key.random_id == random_id
                && key.conv_seq > 0,
            "send receipt did not confirm the submitted message"
        );
        Ok(key.conv_seq)
    }

    /// Verifies each online delivery through the application's committed-message stream.
    async fn receive(
        messages: &mut AppImMessages,
        author: i64,
        conversation: &str,
        text: &str,
        seq: i64,
    ) -> Result<()> {
        loop {
            match messages
                .next()
                .await
                .context("message subscription closed")?
            {
                AppImMessageEvent::Message(message)
                    if !message.outgoing && message.text.as_deref() == Some(text) =>
                {
                    ensure!(
                        message.author_user_id == author
                            && message.conversation == conversation
                            && message.conv_seq == seq,
                        "online delivery did not match the send receipt"
                    );
                    return Ok(());
                }
                AppImMessageEvent::Message(_) => {}
                AppImMessageEvent::HistoryRequired { .. } => {
                    return Err(anyhow!("message subscription exceeded its replay window"))
                }
            }
        }
    }

    /// Locates the single account database created under this gate's fresh SDK root.
    fn open_cache(
        sdk: &MpSdk,
        session: &AppSession,
        scope: &EnvelopeSyncScope,
    ) -> Result<RusqliteUpdatesStorage> {
        let mut databases = Vec::new();
        for entry in session
            .namespace()
            .file_dir(sdk.storage_root())
            .read_dir()?
        {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "sqlite3") {
                databases.push(path);
            }
        }
        let [path] = databases.as_slice() else {
            return Err(anyhow!(
                "expected one recipient account database in the probe"
            ));
        };
        let path = path.to_str().context("invalid recipient database path")?;
        RusqliteUpdatesStorage::open_with_app_id(path, scope.app_id)
            .map_err(stage_error("open recipient cache"))
    }

    /// Checks online delivery and recovery using actual SDK sends and the local persisted cursor.
    async fn exercise(
        sender: &AppSession,
        recipient: &AppSession,
        recipient_sdk: &MpSdk,
    ) -> Result<GateReceipt> {
        let (sender_im, recipient_im) = tokio::try_join!(sender.im(), recipient.im())
            .map_err(stage_error("open application IM"))?;
        let mut sender_state = sender
            .subscribe_readiness()
            .map_err(stage_error("sender readiness"))?;
        let mut recipient_state = recipient
            .subscribe_readiness()
            .map_err(stage_error("recipient readiness"))?;
        tokio::try_join!(
            wait_state(
                &mut sender_state,
                ConnectionState::Online,
                ImState::CaughtUp
            ),
            wait_state(
                &mut recipient_state,
                ConnectionState::Online,
                ImState::CaughtUp
            ),
        )?;
        let sender_scope = scope(&sender_im)?;
        let recipient_scope = scope(&recipient_im)?;
        let sender_id = sender_scope
            .account_user_id()
            .context("invalid sender identity")?;
        let recipient_id = recipient_scope
            .account_user_id()
            .context("invalid recipient identity")?;
        ensure!(
            sender_scope.app_id == recipient_scope.app_id,
            "host accounts belong to different Wire2 apps"
        );
        ensure!(
            sender_id != recipient_id && sender_scope.device_ref != recipient_scope.device_ref,
            "two distinct host accounts and devices are required"
        );

        let conversation = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: sender_id.min(recipient_id),
            user_hi: sender_id.max(recipient_id),
            ..Default::default()
        };
        let conversation_id = format!("dm:{}:{}", conversation.user_lo, conversation.user_hi);
        let mut sender_messages = sender
            .subscribe_im_messages()
            .map_err(stage_error("sender message stream"))?;
        let mut recipient_messages = recipient
            .subscribe_im_messages()
            .map_err(stage_error("recipient message stream"))?;
        let run_ref = Uuid::now_v7();

        let first = format!("g4-im:{run_ref}:online-1");
        let first_seq = send(&sender_im, &conversation, sender_id, &first).await?;
        receive(
            &mut recipient_messages,
            sender_id,
            &conversation_id,
            &first,
            first_seq,
        )
        .await?;
        let second = format!("g4-im:{run_ref}:online-2");
        let second_seq = send(&recipient_im, &conversation, recipient_id, &second).await?;
        ensure!(
            second_seq.checked_sub(first_seq) == Some(1),
            "online conversation positions are not consecutive"
        );
        receive(
            &mut sender_messages,
            recipient_id,
            &conversation_id,
            &second,
            second_seq,
        )
        .await?;

        let cache = open_cache(recipient_sdk, recipient, &recipient_scope)?;
        let baseline = loop {
            let rows = cache
                .read_envelope_history_records(
                    &recipient_scope,
                    sender_id,
                    first_seq..=second_seq,
                    2,
                    true,
                )
                .await
                .map_err(stage_error("read online cache"))?;
            if rows.len() == 2 {
                break cache
                    .get_envelope_sync_state(&recipient_scope)
                    .await
                    .map_err(stage_error("read online cursor"))?
                    .context("recipient has no synchronized cursor")?;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };

        recipient_im
            .disconnect()
            .await
            .map_err(stage_error("suspend recipient IM"))?;
        wait_state(
            &mut recipient_state,
            ConnectionState::Offline,
            ImState::Recovering,
        )
        .await?;
        let mut offline_positions = Vec::with_capacity(OFFLINE_MESSAGES);
        let mut previous = second_seq;
        for index in 1..=OFFLINE_MESSAGES {
            let text = format!("g4-im:{run_ref}:offline-{index}");
            let seq = send(&sender_im, &conversation, sender_id, &text).await?;
            ensure!(
                seq.checked_sub(previous) == Some(1),
                "offline conversation positions are not consecutive"
            );
            offline_positions.push(seq);
            previous = seq;
        }
        let before_reconnect = cache
            .get_envelope_sync_state(&recipient_scope)
            .await
            .map_err(stage_error("read disconnected cursor"))?;
        ensure!(
            before_reconnect.as_ref() == Some(&baseline),
            "recipient cursor advanced while disconnected"
        );

        let recovered = recipient
            .im()
            .await
            .map_err(stage_error("reopen recipient IM"))?;
        ensure!(
            !Arc::ptr_eq(&recovered, &recipient_im) && scope(&recovered)? == recipient_scope,
            "recipient did not reopen the same account on a new link"
        );
        wait_state(
            &mut recipient_state,
            ConnectionState::Online,
            ImState::CaughtUp,
        )
        .await?;
        let first_offline = offline_positions[0];
        let rows = cache
            .read_envelope_history_records(
                &recipient_scope,
                sender_id,
                first_offline..=previous,
                OFFLINE_MESSAGES,
                true,
            )
            .await
            .map_err(stage_error("read recovered cache"))?;
        ensure!(
            rows.len() == OFFLINE_MESSAGES,
            "recipient did not persist every offline position before reporting CaughtUp"
        );
        let cursor = cache
            .get_envelope_sync_state(&recipient_scope)
            .await
            .map_err(stage_error("read recovered cursor"))?
            .context("recipient lost its synchronized cursor")?;
        let pts_delta = cursor
            .pts
            .checked_sub(baseline.pts)
            .context("recipient PTS overflow")?;
        ensure!(
            pts_delta == OFFLINE_MESSAGES as i64 && cursor.seq >= baseline.seq,
            "catch-up cursor does not cover exactly the offline messages"
        );
        for (index, seq) in offline_positions.iter().enumerate() {
            let text = format!("g4-im:{run_ref}:offline-{}", index + 1);
            receive(
                &mut recipient_messages,
                sender_id,
                &conversation_id,
                &text,
                *seq,
            )
            .await?;
        }

        Ok(GateReceipt {
            gate: "g4-im",
            wire_app_id: sender_scope.app_id,
            run_ref,
            online_messages: 2,
            online_positions: [first_seq, second_seq],
            offline_messages: OFFLINE_MESSAGES,
            offline_positions,
            pts_delta,
            checked_at: chrono::Utc::now().to_rfc3339(),
            verified_endpoint: None,
        })
    }

    /// Uses isolated SDK roots and closes both hosts after the run.
    async fn run(input: GateInput) -> Result<GateReceipt> {
        let GateInput {
            platform_origin,
            auth_origin,
            app_id,
            wire_app_ref,
            expected_endpoint,
            sender: sender_input,
            recipient: recipient_input,
        } = input;
        let platform = PlatformInput {
            platform_origin,
            auth_origin,
            app_id,
            wire_app_ref,
            expected_endpoint,
        };
        ensure!(
            sender_input.host_user_token != recipient_input.host_user_token,
            "sender and recipient must use distinct host user sessions"
        );
        let storage = tempfile::tempdir().context("create isolated SDK root")?;
        let (sender_sdk, sender) = bind(&platform, sender_input, &storage.path().join("sender"))
            .await
            .context("sender host")?;
        let result = async {
            let (recipient_sdk, recipient) = bind(
                &platform,
                recipient_input,
                &storage.path().join("recipient"),
            )
            .await
            .context("recipient host")?;
            let result = exercise(&sender, &recipient, &recipient_sdk).await;
            let closed = recipient_sdk.shutdown().await;
            let receipt = result?;
            closed.map_err(stage_error("close recipient SDK"))?;
            Ok::<_, anyhow::Error>(receipt)
        }
        .await;
        let closed = sender_sdk.shutdown().await;
        let mut receipt = result?;
        closed.map_err(stage_error("close sender SDK"))?;
        receipt.verified_endpoint = platform.expected_endpoint;
        Ok(receipt)
    }

    /// Emits a single receipt only after the full gate passes.
    #[tokio::main(flavor = "current_thread")]
    pub(super) async fn run_main() -> ExitCode {
        // Reserve stdout for the receipt before the protocol initializes its subscriber.
        let _ = mp_sdk_core::tracing_subscriber::fmt()
            .with_writer(io::stderr)
            .try_init();
        let result = async {
            let input = read_input()?;
            let receipt = tokio::time::timeout(Duration::from_secs(90), run(input))
                .await
                .context("G4 IM verification timed out")??;
            Ok::<_, anyhow::Error>(serde_json::to_string(&receipt)?)
        }
        .await;
        match result {
            Ok(receipt) => {
                println!("{receipt}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("g4-im: {error:#}");
                ExitCode::FAILURE
            }
        }
    }
}
