//! Device-scoped call signaling through the authenticated Wire2 account.

use std::sync::Arc;

use im_protocol::{
    protocol::{
        ApiMethodId, P2pCallAcceptRequest, P2pCallAcceptResponse, P2pCallDeviceTarget,
        P2pCallHangupRequest, P2pCallHangupResponse, P2pCallRejectRequest, P2pCallRejectResponse,
        P2pCallRequestRequest, P2pCallRequestResponse, P2pCallSendSignalRequest,
        P2pCallSendSignalResponse, P2pCallSignal, P2pCallSignalTypeValue, P2pDeliveryAck,
        P2pDevicePeer, P2pMailboxItem, P2pPayloadTypeValue, P2pRouteValue, UpdateP2pCallStateCtor,
    },
    wire2::{auth::device_ref, SessionHandle},
};
use prost::Message;

use crate::{
    errors::{Result, SdkError},
    im::session_rpc::SessionRpcTransport,
    wire2_config::EnvelopeSyncScope,
};

use super::{
    protocol::map_protocol_call_signal, P2pCallSignalRecord, P2pCallSignalType, P2pCallState,
    P2pDeviceTarget,
};

/// A Wire2 call between the original authenticated device and one remote device.
pub struct Wire2P2pCall {
    rpc: Arc<dyn SessionRpcTransport>,
    link: SessionHandle,
    scope: EnvelopeSyncScope,
    call_id: String,
    local: P2pDeviceTarget,
    remote: P2pDeviceTarget,
}

impl Wire2P2pCall {
    /// Captures the original authenticated device link and validates the remote coordinates.
    pub(crate) fn new(
        rpc: Arc<dyn SessionRpcTransport>,
        account: i64,
        call_id: &str,
        remote: P2pDeviceTarget,
    ) -> Result<Self> {
        let scope = rpc.envelope_sync_scope().ok_or_else(invalid_link)?;
        let local = call_device(&scope)
            .filter(|local| local.account_id == account)
            .ok_or_else(invalid_link)?;
        if !valid_call_id(call_id)
            || remote.app_id != local.app_id
            || remote.account_id <= 0
            || remote.device_id <= 0
            || remote == local
        {
            return Err(SdkError::InvalidInput(
                "invalid Wire2 call or remote device".into(),
            ));
        }
        let link = rpc.wire2_sync_session().ok_or_else(invalid_link)?;
        let call = Self {
            rpc,
            link,
            scope,
            call_id: call_id.into(),
            local,
            remote,
        };
        call.require_link()?;
        Ok(call)
    }

    /// Invites the selected device with an offer encrypted for that device by the caller.
    pub async fn invite(&self, offer: &[u8]) -> Result<P2pDeliveryAck> {
        check_ciphertext(offer)?;
        let response: P2pCallRequestResponse = self
            .call(
                ApiMethodId::ApiP2pCallrequest,
                P2pCallRequestRequest {
                    call_id: self.call_id.clone(),
                    app_id: self.local.app_id,
                    caller_account_id: self.local.account_id,
                    caller_device_id: self.local.device_id,
                    targets: vec![P2pCallDeviceTarget {
                        peer: Some(P2pDevicePeer {
                            app_id: self.remote.app_id,
                            account_id: self.remote.account_id,
                            device_id: self.remote.device_id,
                            ..Default::default()
                        }),
                        ..Default::default()
                    }],
                    encrypted_offer: offer.to_vec(),
                },
            )
            .await?;
        if !response.success
            || response.call_id != self.call_id
            || response.delivery_acks.len() != 1
        {
            return Err(invalid_response());
        }
        self.validate_delivery(
            response
                .delivery_acks
                .into_iter()
                .next()
                .ok_or_else(invalid_response)?,
        )
    }

    /// Acknowledges a pending invitation with an independently encrypted answer.
    pub async fn answer(&self, answer: &[u8]) -> Result<()> {
        let signal = self.outgoing_signal(P2pCallSignalTypeValue::P2pCallSignalAnswer, answer)?;
        let response: P2pCallAcceptResponse = self
            .call(
                ApiMethodId::ApiP2pCallaccept,
                P2pCallAcceptRequest {
                    call_id: self.call_id.clone(),
                    answer_signal: Some(signal),
                },
            )
            .await?;
        response.success.then_some(()).ok_or_else(invalid_response)
    }

    /// Sends an encrypted candidate to the exact remote device.
    pub async fn send_ice(&self, candidate: &[u8]) -> Result<P2pDeliveryAck> {
        let signal = self.outgoing_signal(P2pCallSignalTypeValue::P2pCallSignalIce, candidate)?;
        let response: P2pCallSendSignalResponse = self
            .call(
                ApiMethodId::ApiP2pCallsendsignal,
                P2pCallSendSignalRequest {
                    signal: Some(signal),
                },
            )
            .await?;
        let ack = response
            .ack
            .filter(|_| response.success)
            .ok_or_else(invalid_response)?;
        self.validate_delivery(ack)
    }

    /// Ends the call from the current participant device.
    pub async fn hangup(&self) -> Result<()> {
        let response: P2pCallHangupResponse = self
            .call(
                ApiMethodId::ApiP2pCallhangup,
                P2pCallHangupRequest {
                    call_id: self.call_id.clone(),
                    app_id: self.local.app_id,
                    account_id: self.local.account_id,
                    device_id: self.local.device_id,
                    reason: String::new(),
                },
            )
            .await?;
        response.success.then_some(()).ok_or_else(invalid_response)
    }

    /// Declines an incoming invitation from the original participant device.
    pub async fn reject(&self) -> Result<()> {
        let response: P2pCallRejectResponse = self
            .call(
                ApiMethodId::ApiP2pCallreject,
                P2pCallRejectRequest {
                    call_id: self.call_id.clone(),
                    app_id: self.local.app_id,
                    account_id: self.local.account_id,
                    device_id: self.local.device_id,
                    reason: String::new(),
                },
            )
            .await?;
        response.success.then_some(()).ok_or_else(invalid_response)
    }

    /// Reads a terminal server notice from the current device's mailbox.
    pub fn mailbox_terminal(&self, item: &P2pMailboxItem) -> Result<P2pCallState> {
        self.require_mailbox_item(item, P2pPayloadTypeValue::P2pPayloadCallState)?;
        let state = UpdateP2pCallStateCtor::decode(item.encrypted_payload.as_slice())
            .map_err(|_| invalid_response())?;
        if state.call_id != self.call_id || state.date <= 0 || state.date != item.created_at {
            return Err(invalid_response());
        }
        terminal_call_state(&state.state).ok_or_else(invalid_response)
    }

    /// Validates the mailbox envelope and embedded signal before the host decrypts it.
    pub fn mailbox_signal(&self, item: &P2pMailboxItem) -> Result<P2pCallSignalRecord> {
        self.require_mailbox_item(item, P2pPayloadTypeValue::P2pPayloadCallSignal)?;
        let signal = P2pCallSignal::decode(item.encrypted_payload.as_slice())
            .map_err(|_| invalid_response())?;
        if signal.call_id != self.call_id
            || signal.app_id != self.local.app_id
            || (signal.sender_account_id, signal.sender_device_id)
                != (self.remote.account_id, self.remote.device_id)
            || (signal.target_account_id, signal.target_device_id)
                != (self.local.account_id, self.local.device_id)
        {
            return Err(invalid_response());
        }
        let signal = map_protocol_call_signal(&signal)?;
        if signal.signal_type == P2pCallSignalType::Unknown {
            return Err(invalid_response());
        }
        Ok(signal)
    }

    /// Accepts only the expected payload from the selected remote device to this device.
    fn require_mailbox_item(&self, item: &P2pMailboxItem, kind: P2pPayloadTypeValue) -> Result<()> {
        self.require_link()?;
        if item.payload_type != kind as i32
            || item.app_id != self.local.app_id
            || (item.sender_account_id, item.sender_device_id)
                != (self.remote.account_id, self.remote.device_id)
            || (item.target_account_id, item.target_device_id)
                != (self.local.account_id, self.local.device_id)
        {
            return Err(invalid_response());
        }
        Ok(())
    }

    /// Builds an opaque signal carrying the original call and device coordinates.
    fn outgoing_signal(&self, kind: P2pCallSignalTypeValue, bytes: &[u8]) -> Result<P2pCallSignal> {
        check_ciphertext(bytes)?;
        Ok(P2pCallSignal {
            call_id: self.call_id.clone(),
            app_id: self.local.app_id,
            sender_account_id: self.local.account_id,
            sender_device_id: self.local.device_id,
            target_account_id: self.remote.account_id,
            target_device_id: self.remote.device_id,
            signal_type: kind as i32,
            encrypted_signal: bytes.to_vec(),
            created_at: crate::time::utc_now().timestamp_millis(),
        })
    }

    /// Checks that a successful acknowledgement belongs to exactly this pair of devices.
    fn validate_delivery(&self, ack: P2pDeliveryAck) -> Result<P2pDeliveryAck> {
        if !ack.success
            || ack.app_id != self.local.app_id
            || (ack.sender_account_id, ack.sender_device_id)
                != (self.local.account_id, self.local.device_id)
            || (ack.target_account_id, ack.target_device_id)
                != (self.remote.account_id, self.remote.device_id)
            || !matches!(
                P2pRouteValue::try_from(ack.route),
                Ok(P2pRouteValue::P2pRouteRelay | P2pRouteValue::P2pRouteMailbox)
            )
        {
            return Err(invalid_response());
        }
        Ok(ack)
    }

    /// Discards responses from a retired link and preserves gateway errors on the current link.
    async fn call<R: Message + Default>(
        &self,
        method: ApiMethodId,
        request: impl Message,
    ) -> Result<R> {
        self.require_link()?;
        let response = self
            .rpc
            .call_with_response(method as i32, request.encode_to_vec())
            .await;
        self.require_link()?;
        let response = R::decode(response?.as_slice()).map_err(|_| invalid_response())?;
        tracing::debug!(
            ?method,
            app_id = self.local.app_id,
            "received Wire2 call response"
        );
        Ok(response)
    }

    /// Confirms the exact original session, including after same-device reauthentication.
    fn require_link(&self) -> Result<()> {
        if matches_call_link(self.rpc.as_ref(), &self.scope, &self.link) {
            Ok(())
        } else {
            Err(invalid_link())
        }
    }
}

/// Checks the exact original link and verified identity even after same-device reauthentication.
pub(super) fn matches_call_link(
    rpc: &dyn SessionRpcTransport,
    scope: &EnvelopeSyncScope,
    link: &SessionHandle,
) -> bool {
    rpc.envelope_sync_scope().as_ref() == Some(scope)
        && rpc
            .wire2_sync_session()
            .is_some_and(|active| Arc::ptr_eq(&active.session, &link.session))
}

/// Reads lossless, canonical account and device coordinates from the verified scope.
pub(super) fn call_device(scope: &EnvelopeSyncScope) -> Option<P2pDeviceTarget> {
    let account = scope.account_user_id().filter(|account| *account > 0)?;
    let device = scope
        .device_ref
        .strip_prefix("dev_")?
        .parse::<i64>()
        .ok()
        .filter(|device| *device > 0 && device_ref(*device) == scope.device_ref)?;
    (scope.app_id > 0).then_some(P2pDeviceTarget::new(scope.app_id, account, device))
}

/// Keeps opaque call identifiers bounded and canonical on send and receive.
pub(super) fn valid_call_id(call_id: &str) -> bool {
    !call_id.is_empty()
        && call_id.len() <= 128
        && call_id.trim() == call_id
        && !call_id.chars().any(char::is_control)
}

/// Accepts the terminal states emitted by the Wire2 call service.
pub(super) fn terminal_call_state(state: &str) -> Option<P2pCallState> {
    match state {
        "rejected" => Some(P2pCallState::Rejected),
        "ended" => Some(P2pCallState::Ended),
        _ => None,
    }
}

/// Rejects missing ciphertext before using the transport.
fn check_ciphertext(bytes: &[u8]) -> Result<()> {
    if bytes.is_empty() {
        Err(SdkError::InvalidInput("empty Wire2 call ciphertext".into()))
    } else {
        Ok(())
    }
}

/// Reports link loss without disclosing the original device identity.
fn invalid_link() -> SdkError {
    SdkError::Auth("P2P call requires the original authenticated Wire2 link".into())
}

/// Keeps malformed gateway state separate from confirmed delivery outcomes.
fn invalid_response() -> SdkError {
    SdkError::SerializationError("invalid Wire2 call response or mailbox signal".into())
}
