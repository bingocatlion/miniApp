use crate::errors::{Result, SdkError};
use crate::p2p::{
    P2pCallSignalRecord, P2pCallSignalType, P2pCallState, P2pDeviceTarget, P2pE2eeBridge,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Selectable media engine family for P2P call platform integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum P2pMediaEngineKind {
    WebRtcRs,
    RingRtc,
    LiveKitRustSdk,
    GosutoLiveKitFork,
}

/// Signaling mode required by a media engine family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum P2pCallSignalingMode {
    SdkP2pE2eeSignals,
    LiveKitRoomProtocol,
}

/// Capability and integration constraints for a P2P call media engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pMediaEngineProfile {
    pub engine: P2pMediaEngineKind,
    pub signaling_mode: P2pCallSignalingMode,
    pub uses_sdk_call_signal_codec: bool,
    pub requires_external_sfu: bool,
    pub requires_native_libwebrtc: bool,
    pub supports_audio: bool,
    pub supports_video: bool,
    pub supports_data_channel: bool,
    pub supports_group_calls: bool,
}

impl P2pMediaEngineProfile {
    /// Return the SDK integration profile for a candidate media engine.
    pub fn for_engine(engine: P2pMediaEngineKind) -> Self {
        match engine {
            P2pMediaEngineKind::WebRtcRs => Self {
                engine,
                signaling_mode: P2pCallSignalingMode::SdkP2pE2eeSignals,
                uses_sdk_call_signal_codec: true,
                requires_external_sfu: false,
                requires_native_libwebrtc: false,
                supports_audio: true,
                supports_video: true,
                supports_data_channel: true,
                supports_group_calls: false,
            },
            P2pMediaEngineKind::RingRtc => Self {
                engine,
                signaling_mode: P2pCallSignalingMode::SdkP2pE2eeSignals,
                uses_sdk_call_signal_codec: true,
                requires_external_sfu: false,
                requires_native_libwebrtc: true,
                supports_audio: true,
                supports_video: true,
                supports_data_channel: false,
                supports_group_calls: false,
            },
            P2pMediaEngineKind::LiveKitRustSdk => Self {
                engine,
                signaling_mode: P2pCallSignalingMode::LiveKitRoomProtocol,
                uses_sdk_call_signal_codec: false,
                requires_external_sfu: true,
                requires_native_libwebrtc: true,
                supports_audio: true,
                supports_video: true,
                supports_data_channel: true,
                supports_group_calls: true,
            },
            P2pMediaEngineKind::GosutoLiveKitFork => Self {
                engine,
                signaling_mode: P2pCallSignalingMode::LiveKitRoomProtocol,
                uses_sdk_call_signal_codec: false,
                requires_external_sfu: true,
                requires_native_libwebrtc: true,
                supports_audio: true,
                supports_video: true,
                supports_data_channel: true,
                supports_group_calls: true,
            },
        }
    }
}

/// Plaintext WebRTC signal kind before device-level E2EE wrapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum P2pCallSignalKind {
    Offer,
    Answer,
    Ice,
    Renegotiate,
    Control,
    Hangup,
}

/// Plaintext WebRTC signal payload owned by SDK Core before platform dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pCallSignalPayload {
    pub kind: P2pCallSignalKind,
    pub body: String,
    pub sdp_mid: Option<String>,
    pub sdp_m_line_index: Option<u32>,
}

impl P2pCallSignalPayload {
    /// Create an SDP offer/answer style call signal payload.
    pub fn sdp(kind: P2pCallSignalKind, sdp: impl Into<String>) -> Self {
        Self {
            kind,
            body: sdp.into(),
            sdp_mid: None,
            sdp_m_line_index: None,
        }
    }

    /// Create an ICE candidate signal payload.
    pub fn ice(
        sdp_mid: impl Into<String>,
        sdp_m_line_index: u32,
        candidate: impl Into<String>,
    ) -> Self {
        Self {
            kind: P2pCallSignalKind::Ice,
            body: candidate.into(),
            sdp_mid: Some(sdp_mid.into()),
            sdp_m_line_index: Some(sdp_m_line_index),
        }
    }
}

/// Decrypted call signal ready for platform WebRTC handling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pPlatformCallSignal {
    pub call_id: String,
    pub sender_device: P2pDeviceTarget,
    pub target_device: P2pDeviceTarget,
    pub signal_type: P2pCallSignalType,
    pub payload: P2pCallSignalPayload,
    pub created_at: u64,
}

/// JSON request used by FFI/WASM smoke bindings to validate media-engine wiring.
#[derive(Debug, Clone, Deserialize)]
pub struct P2pCallMediaRecorderJsonRequest {
    pub engine: P2pMediaEngineKind,
    pub signals: Vec<P2pPlatformCallSignalJson>,
}

/// JSON-friendly representation of a decrypted platform call signal.
#[derive(Debug, Clone, Deserialize)]
pub struct P2pPlatformCallSignalJson {
    pub call_id: String,
    pub sender_device: P2pDeviceTarget,
    pub target_device: P2pDeviceTarget,
    pub signal_type: P2pCallSignalType,
    pub payload: P2pCallSignalPayload,
    pub created_at: u64,
}

impl From<P2pPlatformCallSignalJson> for P2pPlatformCallSignal {
    fn from(value: P2pPlatformCallSignalJson) -> Self {
        Self {
            call_id: value.call_id,
            sender_device: value.sender_device,
            target_device: value.target_device,
            signal_type: value.signal_type,
            payload: value.payload,
            created_at: value.created_at,
        }
    }
}

/// JSON response returned by media recorder smoke bindings.
#[derive(Debug, Clone, Serialize)]
pub struct P2pCallMediaRecorderJsonResponse {
    pub engine: P2pMediaEngineKind,
    pub commands: Vec<P2pCallMediaCommandJson>,
}

/// Media-engine command derived from a decrypted SDK P2P call signal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum P2pCallMediaCommand {
    SetRemoteOffer {
        call_id: String,
        remote_device: P2pDeviceTarget,
        sdp: String,
    },
    SetRemoteAnswer {
        call_id: String,
        remote_device: P2pDeviceTarget,
        sdp: String,
    },
    AddRemoteIceCandidate {
        call_id: String,
        remote_device: P2pDeviceTarget,
        sdp_mid: String,
        sdp_m_line_index: u32,
        candidate: String,
    },
    ApplyRenegotiation {
        call_id: String,
        remote_device: P2pDeviceTarget,
        sdp: String,
    },
    ApplyControl {
        call_id: String,
        remote_device: P2pDeviceTarget,
        body: String,
    },
    RemoteHangup {
        call_id: String,
        remote_device: P2pDeviceTarget,
        reason: String,
    },
}

/// JSON-friendly media command shape shared by FFI and WASM bindings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum P2pCallMediaCommandJson {
    SetRemoteOffer {
        call_id: String,
        remote_device: P2pDeviceTarget,
        sdp: String,
    },
    SetRemoteAnswer {
        call_id: String,
        remote_device: P2pDeviceTarget,
        sdp: String,
    },
    AddRemoteIceCandidate {
        call_id: String,
        remote_device: P2pDeviceTarget,
        sdp_mid: String,
        sdp_m_line_index: u32,
        candidate: String,
    },
    ApplyRenegotiation {
        call_id: String,
        remote_device: P2pDeviceTarget,
        sdp: String,
    },
    ApplyControl {
        call_id: String,
        remote_device: P2pDeviceTarget,
        body: String,
    },
    RemoteHangup {
        call_id: String,
        remote_device: P2pDeviceTarget,
        reason: String,
    },
}

impl From<P2pCallMediaCommand> for P2pCallMediaCommandJson {
    fn from(value: P2pCallMediaCommand) -> Self {
        match value {
            P2pCallMediaCommand::SetRemoteOffer {
                call_id,
                remote_device,
                sdp,
            } => Self::SetRemoteOffer {
                call_id,
                remote_device,
                sdp,
            },
            P2pCallMediaCommand::SetRemoteAnswer {
                call_id,
                remote_device,
                sdp,
            } => Self::SetRemoteAnswer {
                call_id,
                remote_device,
                sdp,
            },
            P2pCallMediaCommand::AddRemoteIceCandidate {
                call_id,
                remote_device,
                sdp_mid,
                sdp_m_line_index,
                candidate,
            } => Self::AddRemoteIceCandidate {
                call_id,
                remote_device,
                sdp_mid,
                sdp_m_line_index,
                candidate,
            },
            P2pCallMediaCommand::ApplyRenegotiation {
                call_id,
                remote_device,
                sdp,
            } => Self::ApplyRenegotiation {
                call_id,
                remote_device,
                sdp,
            },
            P2pCallMediaCommand::ApplyControl {
                call_id,
                remote_device,
                body,
            } => Self::ApplyControl {
                call_id,
                remote_device,
                body,
            },
            P2pCallMediaCommand::RemoteHangup {
                call_id,
                remote_device,
                reason,
            } => Self::RemoteHangup {
                call_id,
                remote_device,
                reason,
            },
        }
    }
}

/// Convert a JSON signal batch into normalized media-engine commands.
pub fn record_p2p_call_media_commands_json(input_json: &str) -> Result<String> {
    let request: P2pCallMediaRecorderJsonRequest =
        serde_json::from_str(input_json).map_err(|err| {
            SdkError::Serialization(format!("invalid p2p call media recorder json: {err}"))
        })?;
    let mut adapter = P2pRecordingMediaEngineAdapter::new(request.engine);

    for signal in request.signals {
        adapter.consume_platform_call_signal(&signal.into())?;
    }

    serde_json::to_string(&P2pCallMediaRecorderJsonResponse {
        engine: request.engine,
        commands: adapter
            .into_commands()
            .into_iter()
            .map(P2pCallMediaCommandJson::from)
            .collect(),
    })
    .map_err(|err| SdkError::Serialization(format!("failed to encode recorder response: {err}")))
}

impl P2pCallMediaCommand {
    /// Convert a decrypted platform call signal into a media-engine command.
    pub fn try_from_platform_signal(signal: &P2pPlatformCallSignal) -> Result<Self> {
        if signal.call_id.is_empty() || signal.payload.body.is_empty() {
            return Err(SdkError::invalid_input(
                "p2p platform call signal requires a call id and non-empty payload",
            ));
        }
        validate_signal_pair(signal.signal_type, signal.payload.kind)?;

        let command =
            match signal.signal_type {
                P2pCallSignalType::Offer => Self::SetRemoteOffer {
                    call_id: signal.call_id.clone(),
                    remote_device: signal.sender_device.clone(),
                    sdp: signal.payload.body.clone(),
                },
                P2pCallSignalType::Answer => Self::SetRemoteAnswer {
                    call_id: signal.call_id.clone(),
                    remote_device: signal.sender_device.clone(),
                    sdp: signal.payload.body.clone(),
                },
                P2pCallSignalType::Ice => Self::AddRemoteIceCandidate {
                    call_id: signal.call_id.clone(),
                    remote_device: signal.sender_device.clone(),
                    sdp_mid: signal.payload.sdp_mid.clone().ok_or_else(|| {
                        SdkError::invalid_input("p2p ICE signal requires sdp_mid")
                    })?,
                    sdp_m_line_index: signal.payload.sdp_m_line_index.ok_or_else(|| {
                        SdkError::invalid_input("p2p ICE signal requires sdp_m_line_index")
                    })?,
                    candidate: signal.payload.body.clone(),
                },
                P2pCallSignalType::Renegotiate => Self::ApplyRenegotiation {
                    call_id: signal.call_id.clone(),
                    remote_device: signal.sender_device.clone(),
                    sdp: signal.payload.body.clone(),
                },
                P2pCallSignalType::Control => Self::ApplyControl {
                    call_id: signal.call_id.clone(),
                    remote_device: signal.sender_device.clone(),
                    body: signal.payload.body.clone(),
                },
                P2pCallSignalType::Hangup => Self::RemoteHangup {
                    call_id: signal.call_id.clone(),
                    remote_device: signal.sender_device.clone(),
                    reason: signal.payload.body.clone(),
                },
                P2pCallSignalType::Unknown => {
                    return Err(SdkError::invalid_input(
                        "p2p platform call signal type is unknown",
                    ));
                }
            };
        Ok(command)
    }
}

/// Adapter boundary implemented by concrete WebRTC/RingRTC platform engines.
pub trait P2pMediaEngineAdapter {
    /// Return the media engine profile used by this adapter.
    fn profile(&self) -> P2pMediaEngineProfile;

    /// Apply a normalized media command to the platform media engine.
    fn apply_media_command(&mut self, command: P2pCallMediaCommand) -> Result<()>;

    /// Consume one decrypted SDK P2P call signal.
    fn consume_platform_call_signal(&mut self, signal: &P2pPlatformCallSignal) -> Result<()> {
        let profile = self.profile();
        if profile.signaling_mode != P2pCallSignalingMode::SdkP2pE2eeSignals
            || !profile.uses_sdk_call_signal_codec
        {
            return Err(SdkError::invalid_input(format!(
                "media engine {:?} does not consume SDK P2P call signals",
                profile.engine
            )));
        }

        let command = P2pCallMediaCommand::try_from_platform_signal(signal)?;
        self.apply_media_command(command)
    }
}

/// Deterministic media-engine adapter used by platform binding smoke tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pRecordingMediaEngineAdapter {
    profile: P2pMediaEngineProfile,
    commands: Vec<P2pCallMediaCommand>,
}

impl P2pRecordingMediaEngineAdapter {
    /// Create a recorder for the selected media engine profile.
    pub fn new(engine: P2pMediaEngineKind) -> Self {
        Self {
            profile: P2pMediaEngineProfile::for_engine(engine),
            commands: Vec::new(),
        }
    }

    /// Return recorded normalized media commands in arrival order.
    pub fn commands(&self) -> &[P2pCallMediaCommand] {
        &self.commands
    }

    /// Consume the recorder and return all recorded commands.
    pub fn into_commands(self) -> Vec<P2pCallMediaCommand> {
        self.commands
    }

    /// Remove all recorded commands while keeping the same engine profile.
    pub fn clear(&mut self) {
        self.commands.clear();
    }
}

impl P2pMediaEngineAdapter for P2pRecordingMediaEngineAdapter {
    fn profile(&self) -> P2pMediaEngineProfile {
        self.profile
    }

    fn apply_media_command(&mut self, command: P2pCallMediaCommand) -> Result<()> {
        self.commands.push(command);
        Ok(())
    }
}

/// Encrypts and decrypts SDK Core P2P WebRTC signaling payloads.
pub struct P2pCallSignalCodec {
    e2ee: Arc<dyn P2pE2eeBridge>,
}

impl P2pCallSignalCodec {
    /// Create a call signal codec backed by the configured device E2EE bridge.
    pub fn new(e2ee: Arc<dyn P2pE2eeBridge>) -> Self {
        Self { e2ee }
    }

    /// Encrypt a plaintext WebRTC signal for exactly one target device.
    pub async fn encrypt_signal(
        &self,
        call_id: &str,
        sender_device: &P2pDeviceTarget,
        target_device: &P2pDeviceTarget,
        signal_type: P2pCallSignalType,
        payload: P2pCallSignalPayload,
        created_at: u64,
    ) -> Result<P2pCallSignalRecord> {
        validate_call_signal_scope(call_id, sender_device, target_device)?;
        validate_signal_pair(signal_type, payload.kind)?;
        let plaintext = serde_json::to_vec(&payload).map_err(|err| {
            SdkError::Serialization(format!("failed to encode p2p call signal payload: {err}"))
        })?;
        let encrypted_signal = self
            .e2ee
            .encrypt_for_device(target_device, plaintext.as_slice())
            .await?;

        Ok(P2pCallSignalRecord {
            app_id: sender_device.app_id,
            call_id: call_id.to_string(),
            sender_account_id: sender_device.account_id,
            sender_device_id: sender_device.device_id,
            target_account_id: target_device.account_id,
            target_device_id: target_device.device_id,
            signal_type,
            encrypted_signal,
            created_at,
        })
    }

    /// Validate target device and decrypt a stored signal for platform dispatch.
    pub async fn decrypt_for_platform(
        &self,
        record: &P2pCallSignalRecord,
        local_device: &P2pDeviceTarget,
    ) -> Result<P2pPlatformCallSignal> {
        if record.call_id.is_empty()
            || record.app_id < 0
            || record.sender_account_id <= 0
            || record.sender_device_id <= 0
            || record.target_account_id <= 0
            || record.target_device_id <= 0
            || record.encrypted_signal.is_empty()
        {
            return Err(SdkError::invalid_input(
                "p2p call signal record contains invalid scope or payload",
            ));
        }

        let target_device = P2pDeviceTarget::new(
            record.app_id,
            record.target_account_id,
            record.target_device_id,
        );
        if &target_device != local_device {
            return Err(SdkError::invalid_input(format!(
                "p2p call signal target mismatch: expected account_id={}, device_id={}, got account_id={}, device_id={}",
                local_device.account_id,
                local_device.device_id,
                target_device.account_id,
                target_device.device_id
            )));
        }

        let plaintext = self
            .e2ee
            .decrypt_from_device(&target_device, record.encrypted_signal.as_slice())
            .await?;
        let payload: P2pCallSignalPayload =
            serde_json::from_slice(plaintext.as_slice()).map_err(|err| {
                SdkError::Parse(format!("failed to decode p2p call signal payload: {err}"))
            })?;
        validate_signal_pair(record.signal_type, payload.kind)?;

        Ok(P2pPlatformCallSignal {
            call_id: record.call_id.clone(),
            sender_device: P2pDeviceTarget::new(
                record.app_id,
                record.sender_account_id,
                record.sender_device_id,
            ),
            target_device,
            signal_type: record.signal_type,
            payload,
            created_at: record.created_at,
        })
    }
}

fn validate_call_signal_scope(
    call_id: &str,
    sender_device: &P2pDeviceTarget,
    target_device: &P2pDeviceTarget,
) -> Result<()> {
    if call_id.is_empty()
        || sender_device.app_id < 0
        || sender_device.account_id <= 0
        || sender_device.device_id <= 0
        || target_device.app_id < 0
        || target_device.account_id <= 0
        || target_device.device_id <= 0
        || sender_device.app_id != target_device.app_id
    {
        return Err(SdkError::invalid_input(
            "p2p call signal scope requires a call id and same-app positive device ids",
        ));
    }
    Ok(())
}

fn validate_signal_pair(signal_type: P2pCallSignalType, kind: P2pCallSignalKind) -> Result<()> {
    let matches = matches!(
        (signal_type, kind),
        (P2pCallSignalType::Offer, P2pCallSignalKind::Offer)
            | (P2pCallSignalType::Answer, P2pCallSignalKind::Answer)
            | (P2pCallSignalType::Ice, P2pCallSignalKind::Ice)
            | (
                P2pCallSignalType::Renegotiate,
                P2pCallSignalKind::Renegotiate
            )
            | (P2pCallSignalType::Control, P2pCallSignalKind::Control)
            | (P2pCallSignalType::Hangup, P2pCallSignalKind::Hangup)
    );
    if !matches {
        return Err(SdkError::invalid_input(format!(
            "p2p call signal type does not match payload kind: signal_type={signal_type:?}, kind={kind:?}"
        )));
    }
    Ok(())
}

/// Explicit action applied to one P2P WebRTC call state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum P2pCallAction {
    StartOutgoing,
    ReceiveSignal(P2pCallSignalType),
    SendSignal(P2pCallSignalType),
    Accept,
    Reject,
    Hangup,
    Timeout,
    PlatformConnected,
    PlatformFailed,
}

/// Result of applying one call action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct P2pCallTransition {
    pub state: P2pCallState,
    pub platform_signal: Option<P2pCallSignalType>,
}

impl P2pCallTransition {
    /// Create a state machine positioned at the transition's resulting state.
    pub fn machine(self) -> P2pCallMachine {
        P2pCallMachine::new(self.state)
    }
}

/// Small deterministic state machine for SDK-side P2P WebRTC call flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct P2pCallMachine {
    state: P2pCallState,
}

impl P2pCallMachine {
    /// Create a call state machine from the latest stored call state.
    pub fn new(state: P2pCallState) -> Self {
        Self { state }
    }

    /// Return the current call state.
    pub fn state(&self) -> P2pCallState {
        self.state
    }

    /// Apply one call action and return the next state plus required platform signal.
    pub fn apply(&self, action: P2pCallAction) -> Result<P2pCallTransition> {
        use P2pCallAction::*;

        let transition = match (self.state, action) {
            (P2pCallState::Unknown, StartOutgoing) => P2pCallTransition {
                state: P2pCallState::Outgoing,
                platform_signal: Some(P2pCallSignalType::Offer),
            },
            (P2pCallState::Unknown, ReceiveSignal(P2pCallSignalType::Offer)) => P2pCallTransition {
                state: P2pCallState::Ringing,
                platform_signal: None,
            },
            (P2pCallState::Outgoing, SendSignal(P2pCallSignalType::Offer)) => P2pCallTransition {
                state: P2pCallState::Connecting,
                platform_signal: None,
            },
            (
                P2pCallState::Outgoing | P2pCallState::Connecting,
                ReceiveSignal(P2pCallSignalType::Answer),
            ) => P2pCallTransition {
                state: P2pCallState::Connected,
                platform_signal: None,
            },
            (P2pCallState::Ringing, Accept) => P2pCallTransition {
                state: P2pCallState::Connecting,
                platform_signal: Some(P2pCallSignalType::Answer),
            },
            (P2pCallState::Connecting, PlatformConnected) => P2pCallTransition {
                state: P2pCallState::Connected,
                platform_signal: None,
            },
            (
                P2pCallState::Connected,
                ReceiveSignal(
                    P2pCallSignalType::Ice
                    | P2pCallSignalType::Renegotiate
                    | P2pCallSignalType::Control,
                ),
            ) => P2pCallTransition {
                state: P2pCallState::Connected,
                platform_signal: None,
            },
            (
                P2pCallState::Connecting,
                SendSignal(
                    P2pCallSignalType::Ice
                    | P2pCallSignalType::Renegotiate
                    | P2pCallSignalType::Control,
                ),
            ) => P2pCallTransition {
                state: P2pCallState::Connecting,
                platform_signal: None,
            },
            (
                P2pCallState::Connected,
                SendSignal(
                    P2pCallSignalType::Ice
                    | P2pCallSignalType::Renegotiate
                    | P2pCallSignalType::Control,
                ),
            ) => P2pCallTransition {
                state: P2pCallState::Connected,
                platform_signal: None,
            },
            (P2pCallState::Ringing | P2pCallState::Outgoing | P2pCallState::Connecting, Reject) => {
                P2pCallTransition {
                    state: P2pCallState::Rejected,
                    platform_signal: None,
                }
            }
            (
                P2pCallState::Ringing
                | P2pCallState::Outgoing
                | P2pCallState::Connecting
                | P2pCallState::Connected,
                Hangup,
            ) => P2pCallTransition {
                state: P2pCallState::Ended,
                platform_signal: Some(P2pCallSignalType::Hangup),
            },
            (
                P2pCallState::Ringing | P2pCallState::Outgoing | P2pCallState::Connecting,
                Timeout,
            ) => P2pCallTransition {
                state: P2pCallState::Failed,
                platform_signal: None,
            },
            (
                P2pCallState::Ringing
                | P2pCallState::Outgoing
                | P2pCallState::Connecting
                | P2pCallState::Connected,
                PlatformFailed,
            ) => P2pCallTransition {
                state: P2pCallState::Failed,
                platform_signal: None,
            },
            (
                P2pCallState::Ringing
                | P2pCallState::Outgoing
                | P2pCallState::Connecting
                | P2pCallState::Connected,
                ReceiveSignal(P2pCallSignalType::Hangup),
            ) => P2pCallTransition {
                state: P2pCallState::Ended,
                platform_signal: None,
            },
            _ => {
                return Err(SdkError::invalid_input(format!(
                    "invalid p2p call transition: state={:?}, action={:?}",
                    self.state, action
                )));
            }
        };

        Ok(transition)
    }
}
