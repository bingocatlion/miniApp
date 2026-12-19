//! Loopback acceptance probe for TURN configuration and offline P2P delivery over Wire2.
//! Secret input stays on stdin. The receipt records only test outcomes.

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use anyhow::{anyhow, ensure, Context, Result};
    use ed25519_dalek::{Signer, SigningKey};
    use im_protocol::protocol::{
        ApiMethodId, P2pCallGetDeviceKeyRequest, P2pCallGetDeviceKeyResponse,
        P2pCallPublishDeviceKeyRequest, P2pDevicePeer, P2pEndpointInfo, P2pPayloadTypeValue,
        P2pPeerRegisterRequest, P2pPeerRegisterResponse, P2pRouteValue,
    };
    use mp_kernel::{
        device_certificate::SignedDeviceCertificate,
        im_call_device_key_proof::{CallDeviceKeyOwner, CallDeviceKeyStatement},
    };
    use mp_sdk_core::group_channel_session::{
        AccountSession, ProtocolClientRpcTransport, SessionRpcTransport,
    };
    use mp_sdk_core::im::{
        adapter::ProtocolClientRuntime,
        credentials::{ImCredentialProvider, ImDeviceSigner},
    };
    use mp_sdk_core::p2p::{
        P2pCallSignalType, P2pCallState, P2pDeviceTarget, Wire2CallKeyPublication,
        Wire2P2pCallEvent, Wire2P2pCallEvents,
    };
    use prost::Message;
    use serde::Deserialize;
    use std::io::{self, Read};
    use std::time::Duration;
    use url::Url;
    use zeroize::Zeroizing;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        auth_proxy: Url,
        gateway: Url,
        app_ref: String,
        device_session: String,
        signing_seed: String,
        noise_key: String,
        turn_url: Option<String>,
        turn_username: Option<String>,
        turn_credential: Option<String>,
        mailbox_receiver: Option<FixtureDevice>,
        mailbox_other_device: Option<FixtureDevice>,
        #[serde(default)]
        verify_online_calls: bool,
        #[serde(default)]
        verify_relay_registry: bool,
        #[serde(default)]
        verify_call_keys: bool,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct FixtureDevice {
        device_session: String,
        signing_seed: String,
        noise_key: String,
    }

    struct DeviceProof(SigningKey);

    #[async_trait::async_trait]
    impl ImDeviceSigner for DeviceProof {
        /// Proves possession of the fixture's enrolled Ed25519 device key.
        async fn sign(&self, input: &[u8]) -> mp_sdk_core::errors::Result<[u8; 64]> {
            Ok(self.0.sign(input).to_bytes())
        }
    }

    /// Decodes fixture keys without including the input in errors.
    fn key(value: &str) -> Result<Zeroizing<[u8; 32]>> {
        let mut result = Zeroizing::new([0; 32]);
        hex::decode_to_slice(value, &mut *result).map_err(|_| anyhow!("invalid fixture key"))?;
        Ok(result)
    }

    /// Opens the actual gateway connection using the device credential proof.
    async fn connect(
        input: &Input,
        device_session: &str,
        signing_seed: &str,
        noise_key: &str,
    ) -> Result<ProtocolClientRuntime> {
        let signer = DeviceProof(SigningKey::from_bytes(&*key(signing_seed)?));
        let provider = ImCredentialProvider::new(input.auth_proxy.as_str())?
            .with_expected_gateway(input.gateway.clone())?;
        let (runtime, _renewals) = provider
            .connect(
                &input.app_ref,
                device_session.to_owned(),
                None,
                *key(noise_key)?,
                signer,
            )
            .await
            .map_err(|error| anyhow!("Wire2 authentication failed (SDK {})", error.error_code()))?;
        Ok(runtime)
    }

    /// Connects one of the independently enrolled receiver devices.
    async fn connect_fixture(
        input: &Input,
        device: &FixtureDevice,
    ) -> Result<ProtocolClientRuntime> {
        connect(
            input,
            &device.device_session,
            &device.signing_seed,
            &device.noise_key,
        )
        .await
    }

    /// Gets app, account and device from the authenticated Wire2 runtime.
    fn identity(runtime: &ProtocolClientRuntime) -> Result<(i64, i64, i64)> {
        let scope = ProtocolClientRpcTransport::from_runtime(runtime)
            .envelope_sync_scope()
            .context("missing confirmed Wire2 scope")?;
        Ok((
            scope.app_id,
            scope.account_user_id().context("missing account")?,
            scope
                .device_ref
                .strip_prefix("dev_")
                .context("missing device")?
                .parse()?,
        ))
    }

    /// Registers a call-capable fixture endpoint with the Auth-issued certificate and key proof.
    async fn register_call_device(
        input: &Input,
        runtime: &ProtocolClientRuntime,
        device_session: &str,
        signing_seed: &str,
        noise_key: &str,
    ) -> Result<()> {
        let signer = SigningKey::from_bytes(&*key(signing_seed)?);
        let provider = ImCredentialProvider::new(input.auth_proxy.as_str())?
            .with_expected_gateway(input.gateway.clone())?;
        let material = provider
            .exchange(device_session, None, &*key(noise_key)?, |proof| {
                let signature = signer.sign(&proof).to_bytes();
                async move { Ok(signature) }
            })
            .await?;
        let (app_id, account_id, device_id) = identity(runtime)?;
        let endpoint_id = uuid::Uuid::now_v7().to_string();
        let request = P2pPeerRegisterRequest {
            peer: Some(P2pDevicePeer {
                app_id,
                account_id,
                device_id,
                endpoint: Some(P2pEndpointInfo {
                    endpoint_id: endpoint_id.clone(),
                    endpoint_ticket: "offline-mailbox-loopback-fixture".into(),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ttl_seconds: 60,
            device_cert: material
                .device_certificate
                .context("Auth did not issue a test device certificate")?,
            endpoint_sig: signer.sign(endpoint_id.as_bytes()).to_bytes().to_vec(),
        };
        let response = ProtocolClientRpcTransport::from_runtime(runtime)
            .call_with_response(
                ApiMethodId::ApiP2pPeerregister as i32,
                request.encode_to_vec(),
            )
            .await?;
        ensure!(
            P2pPeerRegisterResponse::decode(response.as_slice())?.success,
            "failed to register call device"
        );
        Ok(())
    }

    /// Verifies a real offline offer, redelivery, same-account isolation and idempotent confirmation.
    async fn verify_mailbox(
        input: &Input,
        sender: &ProtocolClientRuntime,
        receiver: &FixtureDevice,
        other: &FixtureDevice,
    ) -> Result<()> {
        let (app, caller, caller_device) = identity(sender)?;
        register_call_device(
            input,
            sender,
            &input.device_session,
            &input.signing_seed,
            &input.noise_key,
        )
        .await?;
        let receiving = connect_fixture(input, receiver).await?;
        let (target_app, target, target_device) = identity(&receiving)?;
        ensure!(
            target_app == app && target != caller,
            "invalid receiver scope"
        );
        register_call_device(
            input,
            &receiving,
            &receiver.device_session,
            &receiver.signing_seed,
            &receiver.noise_key,
        )
        .await?;
        receiving.disconnect().await?;
        let other_runtime = connect_fixture(input, other).await?;
        let (other_app, other_account, other_device) = identity(&other_runtime)?;
        ensure!(
            other_app == app && other_account == target && other_device != target_device,
            "the other receiver device must be independently enrolled"
        );
        register_call_device(
            input,
            &other_runtime,
            &other.device_session,
            &other.signing_seed,
            &other.noise_key,
        )
        .await?;
        let other_account = AccountSession::from_runtime(other_account, &other_runtime);
        let ciphertext_fixture = vec![0xb1, 0x0d, 0xf0, 0x17];
        let call_id = uuid::Uuid::now_v7().to_string();
        let caller_target = P2pDeviceTarget::new(app, caller, caller_device);
        let recipient_target = P2pDeviceTarget::new(app, target, target_device);
        let sender_account = AccountSession::from_runtime(caller, sender);
        ensure!(sender_account
            .wire2_p2p_call(
                &call_id,
                P2pDeviceTarget::new(app + 1, target, target_device)
            )
            .is_err());
        let offer = sender_account.wire2_p2p_call(&call_id, recipient_target.clone())?;
        let response = offer.invite(&ciphertext_fixture).await?;
        ensure!(
            response.success && response.route == P2pRouteValue::P2pRouteMailbox as i32,
            "call offer did not enter the target's offline mailbox"
        );
        ensure!(
            other_account
                .pull_wire2_p2p_mailbox(4)
                .await?
                .items()
                .is_empty(),
            "offline offer reached a different device"
        );
        let sibling_call = other_account.wire2_p2p_call(&call_id, caller_target.clone())?;
        ensure!(
            matches!(
                sibling_call.answer(&[0x55]).await,
                Err(mp_sdk_core::SdkError {
                    diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 403, .. },
                    ..
                })
            ),
            "another registered device of the same account answered the call"
        );
        let receiving = connect_fixture(input, receiver).await?;
        let account = AccountSession::from_runtime(target, &receiving);
        let first = account.pull_wire2_p2p_mailbox(4).await?;
        let [item] = first.items() else {
            anyhow::bail!("expected one offline offer");
        };
        ensure!(
            item.payload_type == P2pPayloadTypeValue::P2pPayloadCallSignal as i32
                && item.sender_device_id == caller_device
                && item.target_device_id == target_device,
            "unexpected offline offer scope"
        );
        let Some(Wire2P2pCallEvent::Signal(offer_event)) = first.call_event(&item.item_id)? else {
            anyhow::bail!("the authenticated batch could not open the unknown call");
        };
        ensure!(
            offer_event.call_id == call_id
                && offer_event.sender_account_id == caller
                && offer_event.sender_device_id == caller_device
                && offer_event.target_device_id == target_device
                && offer_event.signal_type == P2pCallSignalType::Offer
                && offer_event.encrypted_signal == ciphertext_fixture
        );
        ensure!(matches!(
            first.call_event("missing-entry"),
            Err(mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
                ..
            })
        ));
        let receiver_call = account.wire2_p2p_call(&call_id, caller_target.clone())?;
        let signal = receiver_call.mailbox_signal(item)?;
        ensure!(
            signal.call_id == call_id
                && signal.signal_type == P2pCallSignalType::Offer
                && signal.encrypted_signal == ciphertext_fixture,
            "offline offer payload changed"
        );
        let repeated = account.pull_wire2_p2p_mailbox(4).await?;
        ensure!(
            repeated.items() == first.items(),
            "pending offer was not redelivered"
        );
        let ids = [item.item_id.clone()];
        ensure!(
            first.acknowledge(&ids).await?.deleted_item_ids == ids,
            "offer not confirmed"
        );
        ensure!(
            repeated.acknowledge(&ids).await?.missing_item_ids == ids,
            "confirmation retry diverged"
        );
        ensure!(
            account.pull_wire2_p2p_mailbox(4).await?.items().is_empty(),
            "confirmed offer remained pending"
        );
        let mut wrong_device = item.clone();
        wrong_device.target_device_id = other_device;
        ensure!(receiver_call.mailbox_signal(&wrong_device).is_err());

        sender.disconnect().await?;
        let answer = [0xab, 0x28, 0x99];
        let first_ice = [0xfe, 0x0c, 0x13];
        let second_ice = [0xfe, 0x0c, 0x14];
        receiver_call.answer(&answer).await?;
        for candidate in [&first_ice, &second_ice, &first_ice] {
            ensure!(
                receiver_call.send_ice(candidate).await?.route
                    == P2pRouteValue::P2pRouteMailbox as i32
            );
        }
        let reconnected = connect(
            input,
            &input.device_session,
            &input.signing_seed,
            &input.noise_key,
        )
        .await?;
        let caller_account = AccountSession::from_runtime(caller, &reconnected);
        let current_call = caller_account.wire2_p2p_call(&call_id, recipient_target.clone())?;
        ensure!(
            matches!(
                offer.hangup().await,
                Err(mp_sdk_core::SdkError {
                    diagnostic: mp_sdk_core::SdkErrorKind::Auth(_),
                    ..
                })
            ),
            "a retired handle remained writable"
        );
        let pending = caller_account.pull_wire2_p2p_mailbox(4).await?;
        let signals = pending
            .items()
            .iter()
            .map(|item| current_call.mailbox_signal(item))
            .collect::<mp_sdk_core::errors::Result<Vec<_>>>()?;
        ensure!(
            signals.len() == 3
                && signals
                    .iter()
                    .any(|signal| signal.signal_type == P2pCallSignalType::Answer
                        && signal.encrypted_signal == answer)
                && signals
                    .iter()
                    .filter(|signal| signal.signal_type == P2pCallSignalType::Ice)
                    .count()
                    == 2
                && [&first_ice, &second_ice].into_iter().all(|candidate| {
                    signals.iter().any(|signal| {
                        signal.signal_type == P2pCallSignalType::Ice
                            && signal.encrypted_signal == *candidate
                    })
                }),
            "the caller did not recover the answer and both distinct ICE candidates: {} items",
            signals.len()
        );
        for (item, expected) in pending.items().iter().zip(&signals) {
            let Some(Wire2P2pCallEvent::Signal(event)) = pending.call_event(&item.item_id)? else {
                anyhow::bail!("the authenticated batch dropped an answer or ICE");
            };
            ensure!(&event == expected);
        }
        let first_ice_id = pending
            .items()
            .iter()
            .zip(&signals)
            .find(|(_, signal)| signal.encrypted_signal == first_ice)
            .map(|(item, _)| item.item_id.clone())
            .context("first ICE item is missing")?;
        let first_id = std::slice::from_ref(&first_ice_id);
        ensure!(pending.acknowledge(first_id).await?.deleted_item_ids == first_id);
        let remaining = caller_account.pull_wire2_p2p_mailbox(4).await?;
        let ids: Vec<_> = remaining
            .items()
            .iter()
            .map(|item| item.item_id.clone())
            .collect();
        ensure!(ids.len() == 2 && !ids.contains(&first_ice_id));
        ensure!(remaining.items().iter().any(|item| {
            current_call
                .mailbox_signal(item)
                .is_ok_and(|signal| signal.encrypted_signal == second_ice)
        }));
        ensure!(remaining.acknowledge(&ids).await?.deleted_item_ids == ids);

        receiving.disconnect().await?;
        ensure!(matches!(
            first.call_event(&item.item_id),
            Err(mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::Auth(_),
                ..
            })
        ));
        current_call.hangup().await?;
        let receiving = connect_fixture(input, receiver).await?;
        let account = AccountSession::from_runtime(target, &receiving);
        let terminal = account.pull_wire2_p2p_mailbox(4).await?;
        let [end] = terminal.items() else {
            anyhow::bail!("expected one terminal call notice");
        };
        ensure!(matches!(terminal.call_event(&end.item_id)?,
            Some(Wire2P2pCallEvent::Terminal { call_id: id, state: P2pCallState::Ended }) if id == call_id));
        ensure!(
            account
                .wire2_p2p_call(&call_id, caller_target.clone())?
                .mailbox_terminal(end)?
                == P2pCallState::Ended
        );
        ensure!(
            terminal
                .acknowledge(&[end.item_id.clone()])
                .await?
                .deleted_item_ids
                .len()
                == 1
        );
        ensure!(other_account
            .pull_wire2_p2p_mailbox(4)
            .await?
            .items()
            .is_empty());
        receiving.disconnect().await?;
        verify_rejection(
            input,
            receiver,
            &reconnected,
            caller_target,
            recipient_target,
        )
        .await?;
        other_runtime.disconnect().await?;
        serde_json::to_writer(
            io::stdout(),
            &serde_json::json!({
                "probe": "wire2-p2p-mailbox", "offlineOffer": true, "redelivery": true,
                "deviceIsolated": true, "confirmationIdempotent": true,
                "answerAndIceRecovered": true, "retiredHandleRejected": true,
                "distinctIceRecovered": 2, "iceRetryDeduplicated": true,
                "iceAcknowledgedIndependently": true,
                "terminalStateRecovered": true, "wrongMailboxDeviceRejected": true,
                "rejectedStateRecovered": true,
                "siblingDeviceAnswerDenied": true, "crossApplicationDenied": true,
                "mailboxCallEventsDecoded": true, "retiredBatchDecodingDenied": true,
            }),
        )?;
        Ok(())
    }

    /// Verifies browser-style registration and exact peer selection through real Auth and WSS.
    async fn verify_relay_registry(
        input: &Input,
        sender: &ProtocolClientRuntime,
        receiver: &FixtureDevice,
        sibling: &FixtureDevice,
    ) -> Result<()> {
        let receiving = connect_fixture(input, receiver).await?;
        let (app, caller, caller_device) = identity(sender)?;
        let (target_app, recipient, recipient_device) = identity(&receiving)?;
        ensure!(app == target_app && caller != recipient);
        let provider = ImCredentialProvider::new(input.auth_proxy.as_str())?
            .with_expected_gateway(input.gateway.clone())?;
        let sender_signer = DeviceProof(SigningKey::from_bytes(&*key(&input.signing_seed)?));
        let receiver_signer = DeviceProof(SigningKey::from_bytes(&*key(&receiver.signing_seed)?));
        let bad_signer = DeviceProof(SigningKey::from_bytes(&*key(&sibling.signing_seed)?));
        let sender_registration = provider
            .register_wire2_relay_call_endpoint(
                &input.device_session,
                None,
                &*key(&input.noise_key)?,
                &sender_signer,
                sender,
            )
            .await?;
        let first = provider
            .register_wire2_relay_call_endpoint(
                &receiver.device_session,
                None,
                &*key(&receiver.noise_key)?,
                &receiver_signer,
                &receiving,
            )
            .await?;
        let wrong = provider
            .register_wire2_relay_call_endpoint(
                &sibling.device_session,
                None,
                &*key(&sibling.noise_key)?,
                &bad_signer,
                &receiving,
            )
            .await;
        ensure!(
            matches!(
                wrong,
                Err(mp_sdk_core::SdkError {
                    diagnostic: mp_sdk_core::SdkErrorKind::Auth(_),
                    ..
                })
            ),
            "a sibling's Auth certificate registered the current device"
        );
        let sender_account = AccountSession::from_runtime(caller, sender);
        let recipient_account = AccountSession::from_runtime(recipient, &receiving);
        let directory = sender_account.wire2_call_directory()?;
        let target = P2pDeviceTarget::new(app, recipient, recipient_device);
        let devices = directory.devices_for_account(recipient).await?;
        let [peer] = devices.as_slice() else {
            anyhow::bail!("expected one registered call device");
        };
        ensure!(peer.target == target && peer.relay_only);
        ensure!(
            directory.devices_for_account(caller).await?.is_empty(),
            "directory returned the local device"
        );
        ensure!(
            directory.devices_for_account(0).await.is_err(),
            "directory accepted an unfiltered lookup"
        );
        let second = provider
            .register_wire2_relay_call_endpoint(
                &receiver.device_session,
                None,
                &*key(&receiver.noise_key)?,
                &receiver_signer,
                &receiving,
            )
            .await?;
        ensure!(
            second.endpoint_id() != first.endpoint_id()
                && second.expires_at() >= first.expires_at()
                && second.expires_at() > chrono::Utc::now().timestamp_millis()
        );
        ensure!(
            !first.unregister().await?
                && directory.devices_for_account(recipient).await?.len() == 1,
            "withdrawing an old endpoint removed the replacement"
        );

        let mut events = receiving.subscribe_wire2_p2p_calls()?;
        ensure!(sender_account
            .updates_get_state()
            .await?
            .sync_state
            .is_some());
        ensure!(recipient_account
            .updates_get_state()
            .await?
            .sync_state
            .is_some());
        let call_id = uuid::Uuid::now_v7().to_string();
        let call = sender_account.wire2_p2p_call(&call_id, peer.target.clone())?;
        let offer = [0x23, 0x45, 0x61];
        ensure!(call.invite(&offer).await?.route == P2pRouteValue::P2pRouteRelay as i32);
        expect_online_signal(
            &mut events,
            &call_id,
            &P2pDeviceTarget::new(app, caller, caller_device),
            &target,
            P2pCallSignalType::Offer,
            &offer,
        )
        .await?;
        call.hangup().await?;
        ensure!(
            second.unregister().await?
                && directory.devices_for_account(recipient).await?.is_empty()
        );
        ensure!(sender_registration.unregister().await?);
        receiving.disconnect().await?;
        serde_json::to_writer(
            io::stdout(),
            &serde_json::json!({
                "probe": "wire2-p2p-call-registry", "relayRegistration": true, "deviceChoice": true,
                "wrongDeviceProofDenied": true, "obsoleteWithdrawalSafe": true,
                "chosenPeerReceivedOffer": true, "withdrawalVisible": true,
            }),
        )?;
        Ok(())
    }

    /// Verifies the online event stream from the real Wire2 reader on three connected devices.
    async fn verify_online(
        input: &Input,
        sender: &ProtocolClientRuntime,
        receiver: &FixtureDevice,
        other: &FixtureDevice,
    ) -> Result<()> {
        let receiving = connect_fixture(input, receiver).await?;
        let sibling = connect_fixture(input, other).await?;
        for (runtime, session, signing, noise) in [
            (
                sender,
                &input.device_session,
                &input.signing_seed,
                &input.noise_key,
            ),
            (
                &receiving,
                &receiver.device_session,
                &receiver.signing_seed,
                &receiver.noise_key,
            ),
            (
                &sibling,
                &other.device_session,
                &other.signing_seed,
                &other.noise_key,
            ),
        ] {
            register_call_device(input, runtime, session, signing, noise).await?;
        }
        let (app, caller, caller_device) = identity(sender)?;
        let (other_app, recipient, recipient_device) = identity(&receiving)?;
        let (sibling_app, sibling_account, sibling_device) = identity(&sibling)?;
        ensure!(
            app == other_app
                && app == sibling_app
                && recipient == sibling_account
                && recipient_device != sibling_device
        );
        // As on the signed-in Web workspace, establish the v2 baseline before relying on live delivery.
        for (account, runtime) in [
            (caller, sender),
            (recipient, &receiving),
            (sibling_account, &sibling),
        ] {
            ensure!(AccountSession::from_runtime(account, runtime)
                .updates_get_state()
                .await?
                .sync_state
                .is_some());
        }
        let caller_target = P2pDeviceTarget::new(app, caller, caller_device);
        let recipient_target = P2pDeviceTarget::new(app, recipient, recipient_device);
        let mut caller_events = sender.subscribe_wire2_p2p_calls()?;
        let mut recipient_events = receiving.subscribe_wire2_p2p_calls()?;
        let mut sibling_events = sibling.subscribe_wire2_p2p_calls()?;
        let call_id = uuid::Uuid::now_v7().to_string();
        let caller_account = AccountSession::from_runtime(caller, sender);
        let recipient_account = AccountSession::from_runtime(recipient, &receiving);
        let call = caller_account.wire2_p2p_call(&call_id, recipient_target.clone())?;
        let incoming = recipient_account.wire2_p2p_call(&call_id, caller_target.clone())?;
        let offer = [0x39, 0x44];
        let answer = [0x45, 0x59];
        let ice = [0x77, 0x13];
        ensure!(call.invite(&offer).await?.route == P2pRouteValue::P2pRouteRelay as i32);
        expect_online_signal(
            &mut recipient_events,
            &call_id,
            &caller_target,
            &recipient_target,
            P2pCallSignalType::Offer,
            &offer,
        )
        .await?;
        incoming.answer(&answer).await?;
        expect_online_signal(
            &mut caller_events,
            &call_id,
            &recipient_target,
            &caller_target,
            P2pCallSignalType::Answer,
            &answer,
        )
        .await?;
        ensure!(incoming.send_ice(&ice).await?.route == P2pRouteValue::P2pRouteRelay as i32);
        expect_online_signal(
            &mut caller_events,
            &call_id,
            &recipient_target,
            &caller_target,
            P2pCallSignalType::Ice,
            &ice,
        )
        .await?;
        ensure!(
            caller_account
                .pull_wire2_p2p_mailbox(4)
                .await?
                .items()
                .is_empty()
                && recipient_account
                    .pull_wire2_p2p_mailbox(4)
                    .await?
                    .items()
                    .is_empty(),
            "online signals fell back to the mailbox"
        );
        call.hangup().await?;
        let terminal =
            tokio::time::timeout(Duration::from_secs(5), recipient_events.recv()).await??;
        ensure!(
            matches!(terminal, Wire2P2pCallEvent::Terminal { call_id: id, state: P2pCallState::Ended } if id == call_id)
        );
        let pending = recipient_account.pull_wire2_p2p_mailbox(4).await?;
        let [end] = pending.items() else {
            anyhow::bail!("expected the durable terminal notice");
        };
        ensure!(incoming.mailbox_terminal(end)? == P2pCallState::Ended);
        ensure!(
            tokio::time::timeout(Duration::from_millis(250), sibling_events.recv())
                .await
                .is_err(),
            "another device of the same account got a call event"
        );
        let (closed, retired) = tokio::join!(
            receiving.disconnect(),
            tokio::time::timeout(Duration::from_secs(2), recipient_events.recv())
        );
        closed?;
        ensure!(
            matches!(
                retired,
                Ok(Err(mp_sdk_core::SdkError {
                    diagnostic: mp_sdk_core::SdkErrorKind::Auth(_),
                    ..
                }))
            ),
            "retirement did not close the event wait"
        );
        sibling.disconnect().await?;
        serde_json::to_writer(
            io::stdout(),
            &serde_json::json!({
                "probe": "wire2-p2p-call-online", "onlineOffer": true, "onlineAnswer": true,
                "onlineIce": true, "terminalMirrored": true, "siblingIsolated": true,
                "retiredStreamRejected": true, "signalsDidNotFallback": true,
            }),
        )?;
        Ok(())
    }

    /// Confirms exact original signal coordinates and bytes from the SDK event stream.
    async fn expect_online_signal(
        events: &mut Wire2P2pCallEvents,
        call_id: &str,
        from: &P2pDeviceTarget,
        to: &P2pDeviceTarget,
        kind: P2pCallSignalType,
        bytes: &[u8],
    ) -> Result<()> {
        let event = tokio::time::timeout(Duration::from_secs(5), events.recv()).await??;
        let Wire2P2pCallEvent::Signal(signal) = event else {
            anyhow::bail!("expected an online call signal");
        };
        ensure!(
            signal.call_id == call_id
                && signal.app_id == from.app_id
                && (signal.sender_account_id, signal.sender_device_id)
                    == (from.account_id, from.device_id)
                && (signal.target_account_id, signal.target_device_id)
                    == (to.account_id, to.device_id)
                && signal.signal_type == kind
                && signal.encrypted_signal == bytes
        );
        Ok(())
    }

    /// Verifies that refusing a new invitation produces a recoverable terminal notice for the caller.
    async fn verify_rejection(
        input: &Input,
        receiver: &FixtureDevice,
        sender: &ProtocolClientRuntime,
        caller: P2pDeviceTarget,
        recipient: P2pDeviceTarget,
    ) -> Result<()> {
        let call_id = uuid::Uuid::now_v7().to_string();
        let account = AccountSession::from_runtime(caller.account_id, sender);
        let call = account.wire2_p2p_call(&call_id, recipient.clone())?;
        ensure!(call.invite(&[37, 68]).await?.route == P2pRouteValue::P2pRouteMailbox as i32);
        let receiving = connect_fixture(input, receiver).await?;
        let account = AccountSession::from_runtime(recipient.account_id, &receiving);
        let call = account.wire2_p2p_call(&call_id, caller.clone())?;
        let pending = account.pull_wire2_p2p_mailbox(4).await?;
        let [invite] = pending.items() else {
            anyhow::bail!("expected an invitation to decline");
        };
        ensure!(call.mailbox_signal(invite)?.signal_type == P2pCallSignalType::Offer);
        ensure!(
            pending
                .acknowledge(&[invite.item_id.clone()])
                .await?
                .deleted_item_ids
                .len()
                == 1
        );
        sender.disconnect().await?;
        call.reject().await?;
        let reconnected = connect(
            input,
            &input.device_session,
            &input.signing_seed,
            &input.noise_key,
        )
        .await?;
        let account = AccountSession::from_runtime(caller.account_id, &reconnected);
        let pending = account.pull_wire2_p2p_mailbox(4).await?;
        let [declined] = pending.items() else {
            anyhow::bail!("expected one rejection notice");
        };
        let current = account.wire2_p2p_call(&call_id, recipient)?;
        ensure!(current.mailbox_terminal(declined)? == P2pCallState::Rejected);
        ensure!(
            pending
                .acknowledge(&[declined.item_id.clone()])
                .await?
                .deleted_item_ids
                .len()
                == 1
        );
        receiving.disconnect().await?;
        reconnected.disconnect().await?;
        Ok(())
    }

    /// Signs an actual X25519 public key using the same identity as the Wire2 session.
    async fn call_key_publication(
        input: &Input,
        device: &FixtureDevice,
        runtime: &ProtocolClientRuntime,
        revision: i64,
        expires_at: i64,
        seed: u8,
    ) -> Result<Wire2CallKeyPublication> {
        let (app_id, account_id, device_id) = identity(runtime)?;
        let signing_key = SigningKey::from_bytes(&*key(&device.signing_seed)?);
        let provider = ImCredentialProvider::new(input.auth_proxy.as_str())?
            .with_expected_gateway(input.gateway.clone())?;
        let material = provider
            .exchange(
                &device.device_session,
                None,
                &*key(&device.noise_key)?,
                |proof| {
                    let signature = signing_key.sign(&proof).to_bytes();
                    async move { Ok(signature) }
                },
            )
            .await?;
        let certificate = SignedDeviceCertificate::decode(
            &material
                .device_certificate
                .context("missing real Auth certificate")?,
        )
        .map_err(|_| anyhow!("invalid Auth certificate"))?;
        let device_key_ref = certificate.payload.claims().device_key_ref.clone();
        let public_key =
            x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([seed; 32])).to_bytes();
        let statement = CallDeviceKeyStatement {
            owner: CallDeviceKeyOwner {
                app_id,
                account_id,
                device_id,
                device_key_ref: &device_key_ref,
            },
            revision,
            expires_at,
            public_key,
        };
        let bytes = statement
            .signing_input()
            .map_err(|_| anyhow!("invalid fixture key statement"))?;
        Ok(Wire2CallKeyPublication {
            device_key_ref,
            revision,
            expires_at,
            public_key,
            signature: signing_key.sign(&bytes).to_bytes(),
        })
    }

    /// Publishes using the actual platform certificate exchange and the typed SDK directory.
    async fn publish_call_key(
        input: &Input,
        device: &FixtureDevice,
        runtime: &ProtocolClientRuntime,
        publication: Wire2CallKeyPublication,
    ) -> Result<bool> {
        let signer = DeviceProof(SigningKey::from_bytes(&*key(&device.signing_seed)?));
        Ok(ImCredentialProvider::new(input.auth_proxy.as_str())?
            .with_expected_gateway(input.gateway.clone())?
            .publish_wire2_call_device_key(
                &device.device_session,
                None,
                &*key(&device.noise_key)?,
                &signer,
                runtime,
                publication,
            )
            .await?)
    }

    /// Queries the raw response so optional owner metadata can be tested separately from the proof.
    async fn read_call_key_response(
        runtime: &ProtocolClientRuntime,
        target: &P2pDeviceTarget,
        revision: Option<i64>,
    ) -> Result<P2pCallGetDeviceKeyResponse> {
        let response = ProtocolClientRpcTransport::from_runtime(runtime)
            .call_with_response(
                ApiMethodId::ApiP2pCallgetdevicekey as i32,
                P2pCallGetDeviceKeyRequest {
                    app_id: target.app_id,
                    account_id: target.account_id,
                    device_id: target.device_id,
                    revision,
                }
                .encode_to_vec(),
            )
            .await?;
        Ok(P2pCallGetDeviceKeyResponse::decode(response.as_slice())?)
    }

    /// Verifies native directory and mailbox behavior through actual Auth and the standalone gateway.
    async fn verify_call_keys(
        input: &Input,
        sender: &ProtocolClientRuntime,
        receiver: &FixtureDevice,
        sibling: &FixtureDevice,
    ) -> Result<()> {
        let (app, caller, caller_device) = identity(sender)?;
        let receiving = connect_fixture(input, receiver).await?;
        let (target_app, target_account, target_device) = identity(&receiving)?;
        let other = connect_fixture(input, sibling).await?;
        let (sibling_app, sibling_account, sibling_device) = identity(&other)?;
        ensure!(
            app == target_app
                && app == sibling_app
                && target_account == sibling_account
                && target_device != sibling_device
                && caller != target_account,
            "invalid test device scopes"
        );
        let caller_target = P2pDeviceTarget::new(app, caller, caller_device);
        let target = P2pDeviceTarget::new(app, target_account, target_device);
        let sibling_target = P2pDeviceTarget::new(app, sibling_account, sibling_device);
        let sender_account = AccountSession::from_runtime(caller, sender);
        let sender_directory = sender_account.wire2_call_directory()?;
        let receiver_directory =
            AccountSession::from_runtime(target_account, &receiving).wire2_call_directory()?;
        let sibling_session = AccountSession::from_runtime(sibling_account, &other);
        let sibling_directory = sibling_session.wire2_call_directory()?;
        ensure!(
            receiver_directory
                .own_key_revision()
                .await
                .context("first owner sequence RPC")?
                == 0
        );
        ensure!(sibling_directory.own_key_revision().await? == 0);

        register_call_device(
            input,
            sender,
            &input.device_session,
            &input.signing_seed,
            &input.noise_key,
        )
        .await?;
        register_call_device(
            input,
            &receiving,
            &receiver.device_session,
            &receiver.signing_seed,
            &receiver.noise_key,
        )
        .await?;
        let expires = chrono::Utc::now().timestamp() + 300;
        let sending = FixtureDevice {
            device_session: input.device_session.clone(),
            signing_seed: input.signing_seed.clone(),
            noise_key: input.noise_key.clone(),
        };
        let sender_proof = call_key_publication(input, &sending, sender, 1, expires, 10).await?;
        let sender_key = sender_proof.public_key;
        ensure!(!publish_call_key(input, &sending, sender, sender_proof).await?);
        ensure!(
            receiver_directory
                .device_key(caller, caller_device, Some(1))
                .await?
                .is_some_and(|key| key.publication.public_key == sender_key),
            "receiver could not verify the sender's key"
        );
        let initial = call_key_publication(input, receiver, &receiving, 1, expires, 11).await?;
        let first_key = initial.public_key;
        ensure!(
            !publish_call_key(input, receiver, &receiving, initial).await?,
            "first publication was marked replayed"
        );
        let retry = call_key_publication(input, receiver, &receiving, 1, expires, 11).await?;
        ensure!(
            publish_call_key(input, receiver, &receiving, retry).await?,
            "identical publication was not replayable"
        );
        let forged = call_key_publication(input, receiver, &receiving, 2, expires, 12).await?;
        ensure!(
            publish_call_key(input, sibling, &other, forged)
                .await
                .is_err(),
            "sibling could publish another device's proof"
        );
        let visible = read_call_key_response(&other, &target, None).await?;
        ensure!(
            visible.key.is_some() && visible.owner_last_revision.is_none(),
            "another device received the owner sequence"
        );
        let raw_forgery = ProtocolClientRpcTransport::from_runtime(&other)
            .call_with_response(
                ApiMethodId::ApiP2pCallpublishdevicekey as i32,
                P2pCallPublishDeviceKeyRequest { key: visible.key }.encode_to_vec(),
            )
            .await;
        ensure!(
            raw_forgery.is_err(),
            "gateway allowed another device to replay the original proof"
        );
        ensure!(
            read_call_key_response(&receiving, &target, Some(1))
                .await?
                .owner_last_revision
                .is_none(),
            "historical read included owner metadata"
        );
        let foreign_target = P2pDeviceTarget::new(app + 1, target_account, target_device);
        ensure!(
            read_call_key_response(sender, &foreign_target, None)
                .await
                .is_err(),
            "another application could read the directory"
        );
        let short_expiry = chrono::Utc::now().timestamp() + 6;
        let ephemeral = call_key_publication(input, sibling, &other, 1, short_expiry, 15).await?;
        ensure!(!publish_call_key(input, sibling, &other, ephemeral).await?);

        receiving.disconnect().await?;
        ensure!(
            receiver_directory.own_key_revision().await.is_err(),
            "retired connection retained its directory handle"
        );
        let queued_id = uuid::Uuid::now_v7().to_string();
        let queued_call = sender_account.wire2_p2p_call(&queued_id, target.clone())?;
        // Exercise gateway preservation of an opaque signal with explicit old-version fields.
        let mut original = vec![1];
        original.extend(1_i64.to_be_bytes());
        original.extend(1_i64.to_be_bytes());
        original.extend([0x59; 48]);
        ensure!(
            queued_call.invite(&original).await?.route == P2pRouteValue::P2pRouteMailbox as i32
        );
        ensure!(
            sibling_session
                .pull_wire2_p2p_mailbox(4)
                .await?
                .items()
                .is_empty(),
            "sibling received the original offer"
        );

        let receiving = connect_fixture(input, receiver).await?;
        let receiver_session = AccountSession::from_runtime(target_account, &receiving);
        let receiver_directory = receiver_session.wire2_call_directory()?;
        ensure!(receiver_directory.own_key_revision().await? == 1);
        let replacement = call_key_publication(input, receiver, &receiving, 2, expires, 12).await?;
        let replacement_key = replacement.public_key;
        ensure!(
            replacement_key != first_key
                && !publish_call_key(input, receiver, &receiving, replacement).await?
        );
        for (selector, expected) in [(None, replacement_key), (Some(1), first_key)] {
            let key = sender_directory
                .device_key(target_account, target_device, selector)
                .await?
                .context("peer key missing")?;
            ensure!(
                key.target == target && key.publication.public_key == expected,
                "current or historical key mismatch"
            );
        }
        let batch = receiver_session.pull_wire2_p2p_mailbox(4).await?;
        let [item] = batch.items() else {
            anyhow::bail!("expected one rotation-spanning offline offer");
        };
        let Some(Wire2P2pCallEvent::Signal(event)) = batch.call_event(&item.item_id)? else {
            anyhow::bail!("missing decoded offline offer");
        };
        ensure!(
            event.call_id == queued_id
                && event.target_device_id == target_device
                && event.encrypted_signal == original
        );
        let ids = [item.item_id.clone()];
        ensure!(batch.acknowledge(&ids).await?.deleted_item_ids == ids);
        ensure!(receiver_session
            .pull_wire2_p2p_mailbox(4)
            .await?
            .items()
            .is_empty());

        receiver_session.updates_get_state().await?;
        let mut events = receiving.subscribe_wire2_p2p_calls()?;
        let online_id = uuid::Uuid::now_v7().to_string();
        let online_call = sender_account.wire2_p2p_call(&online_id, target.clone())?;
        let mut fresh = original.clone();
        fresh[16] = 2;
        ensure!(online_call.invite(&fresh).await?.route == P2pRouteValue::P2pRouteRelay as i32);
        expect_online_signal(
            &mut events,
            &online_id,
            &caller_target,
            &target,
            P2pCallSignalType::Offer,
            &fresh,
        )
        .await?;

        while chrono::Utc::now().timestamp() < short_expiry {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        ensure!(
            sibling_directory.own_key_revision().await? == 1
                && sibling_directory
                    .device_key(sibling_account, sibling_device, None)
                    .await?
                    .is_none(),
            "expiration lost the last revision or left the proof visible"
        );
        let reissued = call_key_publication(input, sibling, &other, 2, expires, 16).await?;
        ensure!(!publish_call_key(input, sibling, &other, reissued).await?);
        ensure!(sender_directory
            .device_key(sibling_account, sibling_device, None)
            .await?
            .is_some());
        let logout = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()?
            .post(input.auth_proxy.join("/oauth2/session:logout")?)
            .header(
                "authorization",
                format!("Device {}", sibling.device_session),
            )
            .json(&serde_json::json!({}))
            .send()
            .await?
            .error_for_status()?;
        let result: serde_json::Value = logout.json().await?;
        ensure!(result["code"] == 0, "real Auth device logout failed");
        ensure!(
            read_call_key_response(sender, &sibling_target, Some(2))
                .await?
                .key
                .is_none(),
            "revoked key can still be read"
        );
        ensure!(
            sibling_directory.own_key_revision().await.is_err(),
            "revoked device read its sequence"
        );
        ensure!(
            receiver_directory.own_key_revision().await? == 2,
            "sibling revocation affected the receiver"
        );
        receiving.disconnect().await?;
        other.disconnect().await?;
        serde_json::to_writer(
            io::stdout(),
            &serde_json::json!({
                "probe": "wire2-p2p-call-keys", "firstRevision": 1, "rotatedRevision": 2, "idempotentPublication": true,
                "bothSignalKeysVerified": true,
                "ownerSequenceIsolated": true, "otherApplicationDenied": true, "wrongDeviceProofDenied": true,
                "historicalKeyRead": true, "offlineSignalPreservedAndAcknowledged": true, "siblingMailboxIsolated": true,
                "onlineSignalPreserved": true, "expiryRetainsSequence": true, "retiredDirectoryDenied": true,
                "realAuthLogoutDeniedKeyAndSequence": true, "otherEnrollmentUnaffected": true,
            }),
        )?;
        Ok(())
    }

    /// Checks that a real Auth device obtains the configured relay on its Wire2 connection.
    #[tokio::main(flavor = "current_thread")]
    pub async fn run() -> Result<()> {
        let mut bytes = Zeroizing::new(Vec::new());
        io::stdin().take(8193).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 8192, "fixture input exceeds limit");
        let input: Input = serde_json::from_slice(&bytes).context("invalid TURN fixture input")?;
        ensure!(
            input.auth_proxy.host_str() == Some("127.0.0.1")
                && input.gateway.host_str() == Some("127.0.0.1")
                && input.gateway.scheme() == "wss"
                && input.auth_proxy.scheme() == "http",
            "fixture endpoints must be loopback"
        );
        let runtime = connect(
            &input,
            &input.device_session,
            &input.signing_seed,
            &input.noise_key,
        )
        .await?;
        if let Some(receiver) = &input.mailbox_receiver {
            let other = input
                .mailbox_other_device
                .as_ref()
                .context("missing other receiver device")?;
            if input.verify_call_keys {
                verify_call_keys(&input, &runtime, receiver, other).await?;
            } else if input.verify_relay_registry {
                verify_relay_registry(&input, &runtime, receiver, other).await?;
            } else if input.verify_online_calls {
                verify_online(&input, &runtime, receiver, other).await?;
            } else {
                verify_mailbox(&input, &runtime, receiver, other).await?;
            }
            runtime.disconnect().await?;
            return Ok(());
        }
        let scope = ProtocolClientRpcTransport::from_runtime(&runtime)
            .envelope_sync_scope()
            .context("missing confirmed Wire2 scope")?;
        let account = AccountSession::from_runtime(
            scope
                .account_user_id()
                .context("missing confirmed account")?,
            &runtime,
        );
        let grant = account
            .get_wire2_turn_grant()
            .await
            .map_err(|error| anyhow!("TURN grant failed (SDK {})", error.error_code()))?;
        ensure!(
            grant.turn_urls.as_slice() == [input.turn_url.context("missing expected TURN URL")?]
                && Some(grant.turn_username.as_str()) == input.turn_username.as_deref()
                && Some(grant.turn_credential.as_str()) == input.turn_credential.as_deref(),
            "TURN grant must match the disposable relay configuration"
        );
        runtime.disconnect().await?;
        serde_json::to_writer(
            io::stdout(),
            &serde_json::json!({
                "probe": "wire2-turn-grant", "expiresAt": grant.expires_at, "configurationMatched": true
            }),
        )?;
        Ok(())
    }
}

/// Runs the probe on a native transport.
#[cfg(not(target_arch = "wasm32"))]
fn main() -> anyhow::Result<()> {
    native::run()
}

/// The probe is native only and does not build a WebAssembly package.
#[cfg(target_arch = "wasm32")]
fn main() {}
