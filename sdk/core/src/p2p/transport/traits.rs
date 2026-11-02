use crate::errors::Result;
use crate::p2p::{P2pDevicePeer, P2pLocalIdentity};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// Encrypted P2P payload envelope transported between device peers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pTransportEnvelope {
    pub version: i32,
    pub app_id: i64,
    pub trace_id: String,
    pub sender_account_id: i64,
    pub sender_device_id: i64,
    pub target_account_id: i64,
    pub target_device_id: i64,
    pub payload_type: i32,
    pub route: i32,
    pub encrypted_payload: Vec<u8>,
    pub encrypted_file_refs: Vec<String>,
    pub created_at: i64,
    pub ttl_seconds: i64,
}

/// Transport-level delivery acknowledgement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pDeliveryAck {
    pub trace_id: String,
    pub success: bool,
}

/// Platform transport capability exposed to SDK bindings and demos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pTransportCapability {
    pub direct_p2p_supported: bool,
    pub relay_supported: bool,
    pub lan_discovery_supported: bool,
    pub background_listen_supported: bool,
    pub web_relay_only: bool,
}

impl P2pTransportCapability {
    /// Native transport target can support direct P2P, relay, LAN discovery,
    /// and background listening when backed by a native transport implementation.
    pub const fn native_full() -> Self {
        Self {
            direct_p2p_supported: true,
            relay_supported: true,
            lan_discovery_supported: true,
            background_listen_supported: true,
            web_relay_only: false,
        }
    }

    /// Browser/WASM transport is relay-only and cannot promise UDP direct,
    /// LAN discovery, or background listening.
    pub const fn wasm_relay_only() -> Self {
        Self {
            direct_p2p_supported: false,
            relay_supported: true,
            lan_discovery_supported: false,
            background_listen_supported: false,
            web_relay_only: true,
        }
    }
}

/// P2P transport boundary.
///
/// Transport implementations move encrypted envelopes only and must not parse
/// chat, group, file, sync, or call business semantics.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait P2pTransport: Send + Sync {
    fn capability(&self) -> P2pTransportCapability;
    /// Return current transport endpoint ticket after the transport is running.
    fn endpoint_ticket(&self) -> Option<String> {
        None
    }
    async fn start(&self, identity: &P2pLocalIdentity) -> Result<()>;
    async fn stop(&self) -> Result<()>;
    async fn send_envelope(
        &self,
        peer: &P2pDevicePeer,
        envelope: P2pTransportEnvelope,
    ) -> Result<P2pDeliveryAck>;
    async fn drain_inbound_envelopes(&self) -> Result<Vec<P2pTransportEnvelope>>;
}

/// P2P transport boundary for WASM.
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait P2pTransport {
    fn capability(&self) -> P2pTransportCapability;
    /// Return current transport endpoint ticket after the transport is running.
    fn endpoint_ticket(&self) -> Option<String> {
        None
    }
    async fn start(&self, identity: &P2pLocalIdentity) -> Result<()>;
    async fn stop(&self) -> Result<()>;
    async fn send_envelope(
        &self,
        peer: &P2pDevicePeer,
        envelope: P2pTransportEnvelope,
    ) -> Result<P2pDeliveryAck>;
    async fn drain_inbound_envelopes(&self) -> Result<Vec<P2pTransportEnvelope>>;
}
