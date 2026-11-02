use crate::errors::{Result, SdkError};
use crate::p2p::{P2pDeviceTarget, P2pE2eeBridge, P2pTransportEnvelope};
use std::sync::Arc;

/// Decrypted inbound P2P envelope ready for higher-level protocol dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pInboundMessage {
    pub trace_id: String,
    pub sender_device: P2pDeviceTarget,
    pub target_device: P2pDeviceTarget,
    pub payload_type: i32,
    pub route: i32,
    pub plaintext_payload: Vec<u8>,
    pub encrypted_file_refs: Vec<String>,
    pub created_at: i64,
    pub ttl_seconds: i64,
}

/// Validates and decrypts inbound encrypted P2P transport envelopes.
///
/// This component intentionally stops at decrypted payload bytes. Mapping those
/// bytes to im-protocol Updates, chat messages, files, sync-space items, or call
/// signals belongs to higher-level dispatch modules.
pub struct P2pInboundEnvelopeDispatcher {
    e2ee: Arc<dyn P2pE2eeBridge>,
    local_device: P2pDeviceTarget,
}

impl P2pInboundEnvelopeDispatcher {
    /// Create an inbound dispatcher for one local account-device peer.
    pub fn new(e2ee: Arc<dyn P2pE2eeBridge>, local_device: P2pDeviceTarget) -> Self {
        Self { e2ee, local_device }
    }

    /// Validate envelope target and decrypt its encrypted payload.
    pub async fn dispatch(&self, envelope: P2pTransportEnvelope) -> Result<P2pInboundMessage> {
        let target_device = P2pDeviceTarget::new(
            envelope.app_id,
            envelope.target_account_id,
            envelope.target_device_id,
        );
        if target_device != self.local_device {
            return Err(SdkError::InvalidInput(format!(
                "p2p inbound envelope target mismatch: expected account_id={}, device_id={}, got account_id={}, device_id={}",
                self.local_device.account_id,
                self.local_device.device_id,
                target_device.account_id,
                target_device.device_id
            )));
        }

        let sender_device = P2pDeviceTarget::new(
            envelope.app_id,
            envelope.sender_account_id,
            envelope.sender_device_id,
        );
        let plaintext_payload = self
            .e2ee
            .decrypt_from_device(&target_device, &envelope.encrypted_payload)
            .await?;

        Ok(P2pInboundMessage {
            trace_id: envelope.trace_id,
            sender_device,
            target_device,
            payload_type: envelope.payload_type,
            route: envelope.route,
            plaintext_payload,
            encrypted_file_refs: envelope.encrypted_file_refs,
            created_at: envelope.created_at,
            ttl_seconds: envelope.ttl_seconds,
        })
    }
}
