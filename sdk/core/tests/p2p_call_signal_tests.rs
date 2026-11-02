// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use mp_sdk_core::p2p::{
    MockP2pE2eeBridge, P2pCallAction, P2pCallMachine, P2pCallMediaCommand, P2pCallSignalCodec,
    P2pCallSignalKind, P2pCallSignalPayload, P2pCallSignalRecord, P2pCallSignalType,
    P2pCallSignalingMode, P2pCallState, P2pDeviceTarget, P2pMediaEngineAdapter, P2pMediaEngineKind,
    P2pMediaEngineProfile, P2pPlatformCallSignal, P2pRecordingMediaEngineAdapter,
};
use std::sync::Arc;

#[test]
fn p2p_call_machine_transitions_outgoing_offer_to_connected_answer() {
    let machine = P2pCallMachine::new(P2pCallState::Unknown);

    let outgoing = machine
        .apply(P2pCallAction::StartOutgoing)
        .expect("start outgoing call");
    assert_eq!(outgoing.state, P2pCallState::Outgoing);
    assert_eq!(outgoing.platform_signal, Some(P2pCallSignalType::Offer));

    let connecting = outgoing
        .machine()
        .apply(P2pCallAction::SendSignal(P2pCallSignalType::Offer))
        .expect("send offer");
    assert_eq!(connecting.state, P2pCallState::Connecting);

    let connected = connecting
        .machine()
        .apply(P2pCallAction::ReceiveSignal(P2pCallSignalType::Answer))
        .expect("receive answer");
    assert_eq!(connected.state, P2pCallState::Connected);
}

#[test]
fn p2p_call_machine_accepts_inbound_offer_and_reaches_connected() {
    let ringing = P2pCallMachine::new(P2pCallState::Unknown)
        .apply(P2pCallAction::ReceiveSignal(P2pCallSignalType::Offer))
        .expect("receive offer");
    assert_eq!(ringing.state, P2pCallState::Ringing);

    let connecting = ringing
        .machine()
        .apply(P2pCallAction::Accept)
        .expect("accept call");
    assert_eq!(connecting.state, P2pCallState::Connecting);
    assert_eq!(connecting.platform_signal, Some(P2pCallSignalType::Answer));

    let connected = connecting
        .machine()
        .apply(P2pCallAction::PlatformConnected)
        .expect("platform connected");
    assert_eq!(connected.state, P2pCallState::Connected);
}

#[test]
fn p2p_call_machine_rejects_invalid_transitions() {
    let machine = P2pCallMachine::new(P2pCallState::Unknown);

    assert!(machine.apply(P2pCallAction::Accept).is_err());
    assert!(P2pCallMachine::new(P2pCallState::Ended)
        .apply(P2pCallAction::SendSignal(P2pCallSignalType::Ice))
        .is_err());
}

#[test]
fn p2p_call_machine_handles_terminal_actions() {
    let rejected = P2pCallMachine::new(P2pCallState::Ringing)
        .apply(P2pCallAction::Reject)
        .expect("reject ringing call");
    assert_eq!(rejected.state, P2pCallState::Rejected);

    let ended = P2pCallMachine::new(P2pCallState::Connected)
        .apply(P2pCallAction::Hangup)
        .expect("hangup connected call");
    assert_eq!(ended.state, P2pCallState::Ended);

    let failed = P2pCallMachine::new(P2pCallState::Connecting)
        .apply(P2pCallAction::Timeout)
        .expect("timeout connecting call");
    assert_eq!(failed.state, P2pCallState::Failed);
}

#[tokio::test]
async fn p2p_call_signal_codec_encrypts_offer_for_target_device() {
    let bridge = Arc::new(MockP2pE2eeBridge::default());
    let codec = P2pCallSignalCodec::new(bridge);
    let sender = P2pDeviceTarget::new(7, 42, 1001);
    let target = P2pDeviceTarget::new(7, 9, 9001);
    let payload = P2pCallSignalPayload::sdp(
        P2pCallSignalKind::Offer,
        "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\n",
    );

    let record = codec
        .encrypt_signal(
            "call-1",
            &sender,
            &target,
            P2pCallSignalType::Offer,
            payload,
            100,
        )
        .await
        .expect("encrypt call signal");

    assert_eq!(record.app_id, 7);
    assert_eq!(record.call_id, "call-1");
    assert_eq!(record.sender_account_id, 42);
    assert_eq!(record.target_device_id, 9001);
    assert_eq!(record.signal_type, P2pCallSignalType::Offer);
    assert!(!record.encrypted_signal.is_empty());
    assert!(!String::from_utf8_lossy(&record.encrypted_signal).contains("127.0.0.1"));
}

#[tokio::test]
async fn p2p_call_signal_codec_decrypts_for_platform_dispatch() {
    let bridge = Arc::new(MockP2pE2eeBridge::default());
    let codec = P2pCallSignalCodec::new(bridge);
    let sender = P2pDeviceTarget::new(7, 42, 1001);
    let local = P2pDeviceTarget::new(7, 9, 9001);
    let payload = P2pCallSignalPayload::ice(
        "audio",
        0,
        "candidate:0 1 udp 2122260223 192.0.2.1 54400 typ host",
    );
    let record = codec
        .encrypt_signal(
            "call-ice-1",
            &sender,
            &local,
            P2pCallSignalType::Ice,
            payload,
            101,
        )
        .await
        .expect("encrypt ice signal");

    let dispatch = codec
        .decrypt_for_platform(&record, &local)
        .await
        .expect("decrypt call signal");

    assert_eq!(dispatch.call_id, "call-ice-1");
    assert_eq!(dispatch.sender_device, sender);
    assert_eq!(dispatch.target_device, local);
    assert_eq!(dispatch.signal_type, P2pCallSignalType::Ice);
    assert_eq!(dispatch.payload.kind, P2pCallSignalKind::Ice);
    assert_eq!(dispatch.payload.sdp_mid.as_deref(), Some("audio"));
    assert_eq!(dispatch.payload.sdp_m_line_index, Some(0));
    assert!(dispatch.payload.body.contains("candidate:0"));
}

#[tokio::test]
async fn p2p_call_signal_codec_rejects_wrong_local_device() {
    let bridge = Arc::new(MockP2pE2eeBridge::default());
    let codec = P2pCallSignalCodec::new(bridge);
    let sender = P2pDeviceTarget::new(7, 42, 1001);
    let target = P2pDeviceTarget::new(7, 9, 9001);
    let wrong_local = P2pDeviceTarget::new(7, 9, 9002);
    let record = P2pCallSignalRecord {
        app_id: 7,
        call_id: "call-wrong-local".to_string(),
        sender_account_id: sender.account_id,
        sender_device_id: sender.device_id,
        target_account_id: target.account_id,
        target_device_id: target.device_id,
        signal_type: P2pCallSignalType::Answer,
        encrypted_signal: vec![1, 2, 3],
        created_at: 102,
    };

    let err = codec
        .decrypt_for_platform(&record, &wrong_local)
        .await
        .expect_err("wrong local device must fail before decrypt");

    assert_eq!(err.error_type(), "InvalidInput");
}

#[tokio::test]
async fn p2p_call_signal_codec_rejects_unreadable_ciphertext() {
    let bridge = Arc::new(MockP2pE2eeBridge::default());
    let codec = P2pCallSignalCodec::new(bridge);
    let sender = P2pDeviceTarget::new(7, 42, 1001);
    let local = P2pDeviceTarget::new(7, 9, 9001);
    let record = P2pCallSignalRecord {
        app_id: 7,
        call_id: "call-bad-cipher".to_string(),
        sender_account_id: sender.account_id,
        sender_device_id: sender.device_id,
        target_account_id: local.account_id,
        target_device_id: local.device_id,
        signal_type: P2pCallSignalType::Answer,
        encrypted_signal: b"not encrypted json".to_vec(),
        created_at: 103,
    };

    let err = codec
        .decrypt_for_platform(&record, &local)
        .await
        .expect_err("unreadable ciphertext must fail");

    assert_eq!(err.error_type(), "Unknown");
}

#[tokio::test]
async fn p2p_call_signal_codec_rejects_signal_type_payload_kind_mismatch() {
    let bridge = Arc::new(MockP2pE2eeBridge::default());
    let codec = P2pCallSignalCodec::new(bridge);
    let sender = P2pDeviceTarget::new(7, 42, 1001);
    let target = P2pDeviceTarget::new(7, 9, 9001);

    let err = codec
        .encrypt_signal(
            "call-mismatch",
            &sender,
            &target,
            P2pCallSignalType::Answer,
            P2pCallSignalPayload::sdp(P2pCallSignalKind::Offer, "v=0\r\n"),
            104,
        )
        .await
        .expect_err("mismatched signal type and payload kind must fail");

    assert_eq!(err.error_type(), "InvalidInput");
}

#[test]
fn p2p_media_engine_profiles_keep_p2p_and_livekit_signaling_separate() {
    let webrtc_rs = P2pMediaEngineProfile::for_engine(P2pMediaEngineKind::WebRtcRs);
    assert_eq!(
        webrtc_rs.signaling_mode,
        P2pCallSignalingMode::SdkP2pE2eeSignals
    );
    assert!(webrtc_rs.uses_sdk_call_signal_codec);
    assert!(!webrtc_rs.requires_external_sfu);
    assert!(webrtc_rs.supports_audio);
    assert!(webrtc_rs.supports_video);
    assert!(webrtc_rs.supports_data_channel);

    let ringrtc = P2pMediaEngineProfile::for_engine(P2pMediaEngineKind::RingRtc);
    assert_eq!(
        ringrtc.signaling_mode,
        P2pCallSignalingMode::SdkP2pE2eeSignals
    );
    assert!(ringrtc.uses_sdk_call_signal_codec);
    assert!(!ringrtc.requires_external_sfu);

    let livekit = P2pMediaEngineProfile::for_engine(P2pMediaEngineKind::LiveKitRustSdk);
    assert_eq!(
        livekit.signaling_mode,
        P2pCallSignalingMode::LiveKitRoomProtocol
    );
    assert!(!livekit.uses_sdk_call_signal_codec);
    assert!(livekit.requires_external_sfu);
    assert!(livekit.supports_group_calls);

    let gosuto = P2pMediaEngineProfile::for_engine(P2pMediaEngineKind::GosutoLiveKitFork);
    assert_eq!(
        gosuto.signaling_mode,
        P2pCallSignalingMode::LiveKitRoomProtocol
    );
    assert!(gosuto.requires_external_sfu);
    assert!(gosuto.requires_native_libwebrtc);
}

#[test]
fn p2p_platform_call_signal_maps_to_media_engine_commands() {
    let sender = P2pDeviceTarget::new(7, 42, 1001);
    let target = P2pDeviceTarget::new(7, 9, 9001);

    let offer = platform_signal(
        "call-media-1",
        sender.clone(),
        target.clone(),
        P2pCallSignalType::Offer,
        P2pCallSignalPayload::sdp(P2pCallSignalKind::Offer, "v=0\r\n"),
    );
    assert_eq!(
        P2pCallMediaCommand::try_from_platform_signal(&offer).expect("offer command"),
        P2pCallMediaCommand::SetRemoteOffer {
            call_id: "call-media-1".to_string(),
            remote_device: sender.clone(),
            sdp: "v=0\r\n".to_string(),
        }
    );

    let answer = platform_signal(
        "call-media-1",
        sender.clone(),
        target.clone(),
        P2pCallSignalType::Answer,
        P2pCallSignalPayload::sdp(P2pCallSignalKind::Answer, "v=0\r\nanswer"),
    );
    assert_eq!(
        P2pCallMediaCommand::try_from_platform_signal(&answer).expect("answer command"),
        P2pCallMediaCommand::SetRemoteAnswer {
            call_id: "call-media-1".to_string(),
            remote_device: sender.clone(),
            sdp: "v=0\r\nanswer".to_string(),
        }
    );

    let ice = platform_signal(
        "call-media-1",
        sender.clone(),
        target,
        P2pCallSignalType::Ice,
        P2pCallSignalPayload::ice("audio", 0, "candidate:media"),
    );
    assert_eq!(
        P2pCallMediaCommand::try_from_platform_signal(&ice).expect("ice command"),
        P2pCallMediaCommand::AddRemoteIceCandidate {
            call_id: "call-media-1".to_string(),
            remote_device: sender,
            sdp_mid: "audio".to_string(),
            sdp_m_line_index: 0,
            candidate: "candidate:media".to_string(),
        }
    );
}

#[test]
fn p2p_media_engine_adapter_rejects_livekit_profiles_for_sdk_p2p_signals() {
    let sender = P2pDeviceTarget::new(7, 42, 1001);
    let target = P2pDeviceTarget::new(7, 9, 9001);
    let offer = platform_signal(
        "call-media-livekit",
        sender,
        target,
        P2pCallSignalType::Offer,
        P2pCallSignalPayload::sdp(P2pCallSignalKind::Offer, "v=0\r\n"),
    );
    let mut adapter = P2pRecordingMediaEngineAdapter::new(P2pMediaEngineKind::LiveKitRustSdk);

    let err = adapter
        .consume_platform_call_signal(&offer)
        .expect_err("LiveKit room protocol must not consume SDK P2P call signals");

    assert_eq!(err.error_type(), "InvalidInput");
    assert!(adapter.commands().is_empty());
}

#[test]
fn p2p_media_engine_adapter_consumes_webrtc_and_ringrtc_sdk_signals() {
    for engine in [P2pMediaEngineKind::WebRtcRs, P2pMediaEngineKind::RingRtc] {
        let sender = P2pDeviceTarget::new(7, 42, 1001);
        let target = P2pDeviceTarget::new(7, 9, 9001);
        let ice = platform_signal(
            "call-media-consume",
            sender.clone(),
            target,
            P2pCallSignalType::Ice,
            P2pCallSignalPayload::ice("video", 1, "candidate:consume"),
        );
        let mut adapter = P2pRecordingMediaEngineAdapter::new(engine);

        adapter
            .consume_platform_call_signal(&ice)
            .expect("WebRTC/RingRTC profiles consume SDK P2P call signals");

        assert_eq!(
            adapter.commands(),
            &vec![P2pCallMediaCommand::AddRemoteIceCandidate {
                call_id: "call-media-consume".to_string(),
                remote_device: sender,
                sdp_mid: "video".to_string(),
                sdp_m_line_index: 1,
                candidate: "candidate:consume".to_string(),
            }]
        );
    }
}

#[test]
fn p2p_recording_media_engine_adapter_records_commands_in_order_and_can_clear() {
    let sender = P2pDeviceTarget::new(7, 42, 1001);
    let target = P2pDeviceTarget::new(7, 9, 9001);
    let mut adapter = P2pRecordingMediaEngineAdapter::new(P2pMediaEngineKind::WebRtcRs);

    for signal in [
        platform_signal(
            "call-media-sequence",
            sender.clone(),
            target.clone(),
            P2pCallSignalType::Offer,
            P2pCallSignalPayload::sdp(P2pCallSignalKind::Offer, "v=0\r\noffer"),
        ),
        platform_signal(
            "call-media-sequence",
            sender.clone(),
            target.clone(),
            P2pCallSignalType::Answer,
            P2pCallSignalPayload::sdp(P2pCallSignalKind::Answer, "v=0\r\nanswer"),
        ),
        platform_signal(
            "call-media-sequence",
            sender.clone(),
            target,
            P2pCallSignalType::Ice,
            P2pCallSignalPayload::ice("audio", 0, "candidate:sequence"),
        ),
    ] {
        adapter
            .consume_platform_call_signal(&signal)
            .expect("record SDK P2P call signal command");
    }

    assert_eq!(
        adapter.commands(),
        &vec![
            P2pCallMediaCommand::SetRemoteOffer {
                call_id: "call-media-sequence".to_string(),
                remote_device: sender.clone(),
                sdp: "v=0\r\noffer".to_string(),
            },
            P2pCallMediaCommand::SetRemoteAnswer {
                call_id: "call-media-sequence".to_string(),
                remote_device: sender.clone(),
                sdp: "v=0\r\nanswer".to_string(),
            },
            P2pCallMediaCommand::AddRemoteIceCandidate {
                call_id: "call-media-sequence".to_string(),
                remote_device: sender,
                sdp_mid: "audio".to_string(),
                sdp_m_line_index: 0,
                candidate: "candidate:sequence".to_string(),
            },
        ]
    );

    adapter.clear();
    assert!(adapter.commands().is_empty());
}

#[test]
fn p2p_recording_media_engine_adapter_can_return_owned_commands() {
    let sender = P2pDeviceTarget::new(7, 42, 1001);
    let target = P2pDeviceTarget::new(7, 9, 9001);
    let hangup = platform_signal(
        "call-media-owned",
        sender.clone(),
        target,
        P2pCallSignalType::Hangup,
        P2pCallSignalPayload::sdp(P2pCallSignalKind::Hangup, "user ended call"),
    );
    let mut adapter = P2pRecordingMediaEngineAdapter::new(P2pMediaEngineKind::RingRtc);

    adapter
        .consume_platform_call_signal(&hangup)
        .expect("record hangup command");

    assert_eq!(
        adapter.into_commands(),
        vec![P2pCallMediaCommand::RemoteHangup {
            call_id: "call-media-owned".to_string(),
            remote_device: sender,
            reason: "user ended call".to_string(),
        }]
    );
}

fn platform_signal(
    call_id: &str,
    sender_device: P2pDeviceTarget,
    target_device: P2pDeviceTarget,
    signal_type: P2pCallSignalType,
    payload: P2pCallSignalPayload,
) -> P2pPlatformCallSignal {
    P2pPlatformCallSignal {
        call_id: call_id.to_string(),
        sender_device,
        target_device,
        signal_type,
        payload,
        created_at: 300,
    }
}
