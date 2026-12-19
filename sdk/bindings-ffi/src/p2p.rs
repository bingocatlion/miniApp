//! P2P chat service FFI facade.
//!
//! This module exposes the SDK P2P service independently from Backend
//! WebSocket messaging so mobile demos can start local discovery/chat flows
//! with an empty Backend URL.

use crate::error::FfiResult;
use crate::runtime::InstanceRuntime;
#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
use mp_sdk_core::p2p::IrohNativeP2pTransport;
use mp_sdk_core::p2p::{
    MemoryP2pStorage, MockP2pTransport, P2pConfig, P2pDevicePeer, P2pEndpointInfo,
    P2pLocalIdentity, P2pPeerId, P2pServerState as CoreP2pServerState, P2pService, P2pTransport,
    P2pTransportCapability as CoreP2pTransportCapability, P2pTransportEnvelope,
};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const TEXT_PAYLOAD_TYPE: i32 = 1;
const DIRECT_ROUTE: i32 = 1;
const DEFAULT_TTL_SECONDS: i64 = 60;

static DISCOVERY_REGISTRY: Lazy<Mutex<HashMap<String, Vec<P2pDevicePeer>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

/// P2P service lifecycle state exposed through UniFFI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum P2pServerState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Failed,
}

/// Platform transport capability exposed to mobile SDK consumers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pDeliveryAck {
    pub trace_id: String,
    pub success: bool,
}

impl From<mp_sdk_core::p2p::P2pDeliveryAck> for P2pDeliveryAck {
    fn from(value: mp_sdk_core::p2p::P2pDeliveryAck) -> Self {
        Self {
            trace_id: value.trace_id,
            success: value.success,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct P2pTransportCapability {
    pub direct_p2p_supported: bool,
    pub relay_supported: bool,
    pub lan_discovery_supported: bool,
    pub background_listen_supported: bool,
    pub web_relay_only: bool,
}

impl From<CoreP2pTransportCapability> for P2pTransportCapability {
    fn from(value: CoreP2pTransportCapability) -> Self {
        Self {
            direct_p2p_supported: value.direct_p2p_supported,
            relay_supported: value.relay_supported,
            lan_discovery_supported: value.lan_discovery_supported,
            background_listen_supported: value.background_listen_supported,
            web_relay_only: value.web_relay_only,
        }
    }
}

impl From<CoreP2pServerState> for P2pServerState {
    fn from(value: CoreP2pServerState) -> Self {
        match value {
            CoreP2pServerState::Stopped => Self::Stopped,
            CoreP2pServerState::Starting => Self::Starting,
            CoreP2pServerState::Running => Self::Running,
            CoreP2pServerState::Stopping => Self::Stopping,
            CoreP2pServerState::Failed => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct PeerSnapshot {
    app_id: i64,
    account_id: i64,
    device_id: i64,
    endpoint_id: String,
    endpoint_ticket: String,
    relay_url: String,
    direct_addrs: Vec<String>,
    web_relay_only: bool,
    device_name: String,
    platform: String,
}

#[derive(Debug, Clone, Deserialize)]
struct DiscoveryPeerInput {
    app_id: i64,
    account_id: i64,
    device_id: i64,
    endpoint_id: String,
    endpoint_ticket: String,
    #[serde(default)]
    relay_url: String,
    #[serde(default)]
    direct_addrs: Vec<String>,
    #[serde(default)]
    web_relay_only: bool,
    #[serde(default)]
    device_name: String,
    #[serde(default)]
    platform: String,
}

impl From<&P2pDevicePeer> for PeerSnapshot {
    fn from(value: &P2pDevicePeer) -> Self {
        Self {
            app_id: value.app_id,
            account_id: value.account_id,
            device_id: value.device_id,
            endpoint_id: value.endpoint.endpoint_id.clone(),
            endpoint_ticket: value.endpoint.endpoint_ticket.clone(),
            relay_url: value.endpoint.relay_url.clone(),
            direct_addrs: value.endpoint.direct_addrs.clone(),
            web_relay_only: value.endpoint.web_relay_only,
            device_name: value.device_name.clone(),
            platform: value.platform.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct InboundTextMessage {
    trace_id: String,
    sender_account_id: i64,
    sender_device_id: i64,
    target_account_id: i64,
    target_device_id: i64,
    content: String,
    created_at: i64,
}

#[derive(Clone)]
enum P2pTransportHandle {
    Mock(MockP2pTransport),
    #[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
    Iroh(Arc<IrohNativeP2pTransport>),
}

impl P2pTransportHandle {
    fn new() -> (Self, Arc<dyn P2pTransport>) {
        #[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
        {
            let transport = Arc::new(IrohNativeP2pTransport::new());
            return (Self::Iroh(Arc::clone(&transport)), transport);
        }

        #[allow(unreachable_code)]
        {
            let transport = MockP2pTransport::default();
            (Self::Mock(transport.clone()), Arc::new(transport))
        }
    }

    fn capability(&self) -> CoreP2pTransportCapability {
        match self {
            Self::Mock(transport) => transport.capability(),
            #[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
            Self::Iroh(transport) => transport.capability(),
        }
    }

    fn endpoint_ticket(&self) -> Option<String> {
        match self {
            Self::Mock(_) => None,
            #[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
            Self::Iroh(transport) => transport.endpoint_addr(),
        }
    }

    async fn register_peer(&self, peer: P2pDevicePeer) -> mp_sdk_core::errors::Result<()> {
        match self {
            Self::Mock(transport) => transport.register_peer(peer).await,
            #[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
            Self::Iroh(_) => Ok(()),
        }
    }

    async fn send_envelope(
        &self,
        peer: &P2pDevicePeer,
        envelope: P2pTransportEnvelope,
    ) -> mp_sdk_core::errors::Result<mp_sdk_core::p2p::P2pDeliveryAck> {
        match self {
            Self::Mock(transport) => transport.send_envelope(peer, envelope).await,
            #[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
            Self::Iroh(transport) => transport.send_envelope(peer, envelope).await,
        }
    }

    async fn drain_inbound_envelopes(
        &self,
    ) -> mp_sdk_core::errors::Result<Vec<P2pTransportEnvelope>> {
        match self {
            Self::Mock(transport) => transport.drain_inbound_envelopes().await,
            #[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
            Self::Iroh(transport) => P2pTransport::drain_inbound_envelopes(&**transport).await,
        }
    }
}

/// Backend-independent P2P chat service for mobile demos and SDK consumers.
pub struct P2pChatService {
    runtime: InstanceRuntime,
    app_id: i64,
    account_id: i64,
    device_id: i64,
    endpoint_id: String,
    transport: P2pTransportHandle,
    service: Arc<P2pService>,
    lifecycle: Arc<tokio::sync::Mutex<()>>,
    inbound: Arc<tokio::sync::Mutex<Vec<P2pTransportEnvelope>>>,
}

impl P2pChatService {
    /// Returns the executor used by this peer service.
    #[cfg(test)]
    pub(crate) fn executor(&self) -> &tokio::runtime::Handle {
        self.runtime.executor()
    }

    /// Create a local P2P chat service without any Backend endpoint.
    pub fn new(app_id: i64, account_id: i64, device_id: i64, endpoint_id: Option<String>) -> Self {
        let endpoint_id = endpoint_id
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| format!("p2p-{app_id}-{account_id}-{device_id}"));
        let identity = P2pLocalIdentity::new(P2pPeerId::new(
            app_id,
            account_id,
            device_id,
            endpoint_id.clone(),
        ));
        let storage = Arc::new(MemoryP2pStorage::new(app_id));
        let (transport, service_transport) = P2pTransportHandle::new();
        let service = Arc::new(P2pService::new(
            P2pConfig::enabled(),
            identity,
            storage,
            service_transport,
        ));

        Self {
            runtime: InstanceRuntime::default(),
            app_id,
            account_id,
            device_id,
            endpoint_id,
            transport,
            service,
            lifecycle: Arc::default(),
            inbound: Arc::default(),
        }
    }

    /// Return a capability snapshot for the configured transport.
    pub fn capability(&self) -> P2pTransportCapability {
        self.transport.capability().into()
    }

    /// Return the current local P2P service lifecycle state.
    pub fn state(&self) -> P2pServerState {
        self.service.state().into()
    }

    /// Start the local P2P service.
    pub async fn start(&self) -> FfiResult<()> {
        let lifecycle = self.lifecycle.clone().lock_owned().await;
        let service = self.service.clone();
        tracing::debug!("starting SDK P2P chat");
        self.runtime
            .run_local_to_completion(move || async move {
                let _lifecycle = lifecycle;
                service.start().await
            })
            .await?
            .map_err(map_core_error)
    }

    /// Stop the local P2P service.
    pub async fn stop(&self) -> FfiResult<()> {
        let lifecycle = self.lifecycle.clone().lock_owned().await;
        let service = self.service.clone();
        tracing::debug!("stopping SDK P2P chat");
        self.runtime
            .run_local_to_completion(move || async move {
                let _lifecycle = lifecycle;
                service.stop().await
            })
            .await?
            .map_err(map_core_error)
    }

    /// Return this device's shareable endpoint ticket.
    pub fn local_endpoint_ticket(&self) -> String {
        self.transport
            .endpoint_ticket()
            .unwrap_or_else(|| self.local_peer().endpoint.endpoint_ticket)
    }

    /// Return this device's peer record as JSON.
    pub fn local_peer_json(&self) -> String {
        serde_json::to_string(&PeerSnapshot::from(&self.local_peer()))
            .unwrap_or_else(|_| "{}".to_string())
    }

    /// Advertise the local peer into an in-process discovery scope.
    pub fn advertise_local_peer(&self, discovery_scope: String) -> FfiResult<()> {
        let scope = normalize_scope(&discovery_scope)?;
        let local = self.local_peer();
        let mut registry = DISCOVERY_REGISTRY
            .lock()
            .map_err(|_| crate::error::SdkError::internal())?;
        let peers = registry.entry(scope).or_default();
        peers.retain(|peer| {
            !(peer.app_id == local.app_id
                && peer.account_id == local.account_id
                && peer.device_id == local.device_id)
        });
        peers.push(local);
        Ok(())
    }

    /// Register an explicit peer endpoint ticket for direct P2P sends.
    pub async fn register_peer_ticket(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        endpoint_id: String,
        endpoint_ticket: String,
    ) -> FfiResult<()> {
        if app_id != self.app_id || account_id == self.account_id || device_id <= 0 {
            return Err(crate::error::SdkError::invalid_input());
        }
        let peer = P2pDevicePeer {
            app_id,
            account_id,
            device_id,
            endpoint: P2pEndpointInfo {
                endpoint_id,
                endpoint_ticket,
                relay_url: String::new(),
                direct_addrs: Vec::new(),
                updated_at: now_ms_i64(),
                web_relay_only: self.capability().web_relay_only,
            },
            device_name: self.endpoint_id.clone(),
            platform: "native".to_string(),
        };
        self.register_transport_peer(peer).await
    }

    /// Register one peer snapshot emitted by P2pDiscoveryService.discovered_peers_json().
    pub async fn register_discovery_peer_json(&self, peer_json: String) -> FfiResult<()> {
        let peer: DiscoveryPeerInput = serde_json::from_str(&peer_json)
            .map_err(|_| crate::error::SdkError::invalid_input())?;
        if peer.app_id != self.app_id
            || peer.account_id == self.account_id
            || peer.device_id <= 0
            || peer.endpoint_ticket.trim().is_empty()
        {
            return Err(crate::error::SdkError::invalid_input());
        }
        let device_peer = P2pDevicePeer {
            app_id: peer.app_id,
            account_id: peer.account_id,
            device_id: peer.device_id,
            endpoint: P2pEndpointInfo {
                endpoint_id: peer.endpoint_id,
                endpoint_ticket: peer.endpoint_ticket,
                relay_url: peer.relay_url,
                direct_addrs: peer.direct_addrs,
                updated_at: now_ms_i64(),
                web_relay_only: peer.web_relay_only,
            },
            device_name: if peer.device_name.is_empty() {
                format!("device-{}", peer.device_id)
            } else {
                peer.device_name
            },
            platform: if peer.platform.is_empty() {
                "native".to_string()
            } else {
                peer.platform
            },
        };
        self.register_transport_peer(device_peer).await
    }

    /// Applies an accepted peer registration on this chat instance.
    async fn register_transport_peer(&self, peer: P2pDevicePeer) -> FfiResult<()> {
        let transport = self.transport.clone();
        tracing::debug!("registering SDK P2P peer");
        self.runtime
            .run_local_to_completion(move || async move { transport.register_peer(peer).await })
            .await?
            .map_err(map_core_error)
    }

    /// Discover peers by scope and account id, excluding this local device.
    pub fn discover_peers_json(
        &self,
        discovery_scope: String,
        account_id: i64,
    ) -> FfiResult<String> {
        let scope = normalize_scope(&discovery_scope)?;
        let registry = DISCOVERY_REGISTRY
            .lock()
            .map_err(|_| crate::error::SdkError::internal())?;
        let peers = registry
            .get(&scope)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|peer| {
                peer.app_id == self.app_id
                    && peer.account_id == account_id
                    && !(peer.account_id == self.account_id && peer.device_id == self.device_id)
            })
            .collect::<Vec<_>>();
        let snapshots = peers.iter().map(PeerSnapshot::from).collect::<Vec<_>>();
        serde_json::to_string(&snapshots).map_err(|_| crate::error::SdkError::serialization_error())
    }

    /// Send one text message to a registered or explicitly described peer.
    pub async fn send_text_to_peer(
        &self,
        account_id: i64,
        device_id: i64,
        content: String,
        endpoint_ticket: Option<String>,
    ) -> FfiResult<P2pDeliveryAck> {
        if account_id <= 0 || device_id <= 0 || content.trim().is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        let peer = P2pDevicePeer {
            app_id: self.app_id,
            account_id,
            device_id,
            endpoint: P2pEndpointInfo {
                endpoint_id: format!("p2p-{account_id}-{device_id}"),
                endpoint_ticket: endpoint_ticket.unwrap_or_default(),
                relay_url: String::new(),
                direct_addrs: Vec::new(),
                updated_at: now_ms_i64(),
                web_relay_only: self.capability().web_relay_only,
            },
            device_name: self.endpoint_id.clone(),
            platform: "native".to_string(),
        };
        let envelope = P2pTransportEnvelope {
            version: 1,
            app_id: self.app_id,
            trace_id: format!("chat:{}:{}:{}", self.account_id, account_id, now_ms()),
            sender_account_id: self.account_id,
            sender_device_id: self.device_id,
            target_account_id: account_id,
            target_device_id: device_id,
            payload_type: TEXT_PAYLOAD_TYPE,
            route: DIRECT_ROUTE,
            encrypted_payload: content.into_bytes(),
            encrypted_file_refs: Vec::new(),
            created_at: now_ms() as i64,
            ttl_seconds: DEFAULT_TTL_SECONDS,
        };
        let transport = self.transport.clone();
        tracing::debug!("sending SDK P2P text");
        self.runtime
            .run_local_to_completion(move || async move {
                transport.send_envelope(&peer, envelope).await
            })
            .await?
            .map(P2pDeliveryAck::from)
            .map_err(map_core_error)
    }

    /// Drain inbound text messages accepted by this local P2P endpoint as JSON.
    pub async fn drain_inbound_text_messages_json(&self) -> FfiResult<String> {
        let mut inbound = self.inbound.clone().lock_owned().await;
        let transport = self.transport.clone();
        let mut inbound = self
            .runtime
            .run_local_to_completion(move || async move {
                inbound.extend(transport.drain_inbound_envelopes().await?);
                Ok::<_, mp_sdk_core::errors::SdkError>(inbound)
            })
            .await?
            .map_err(map_core_error)?;
        let envelopes = std::mem::take(&mut *inbound);
        tracing::debug!(envelopes = envelopes.len(), "drained SDK P2P text inbox");
        let mut messages = Vec::new();
        for envelope in envelopes {
            if envelope.payload_type != TEXT_PAYLOAD_TYPE {
                continue;
            }
            let content = String::from_utf8(envelope.encrypted_payload)
                .map_err(|_| crate::error::SdkError::serialization_error())?;
            messages.push(InboundTextMessage {
                trace_id: envelope.trace_id,
                sender_account_id: envelope.sender_account_id,
                sender_device_id: envelope.sender_device_id,
                target_account_id: envelope.target_account_id,
                target_device_id: envelope.target_device_id,
                content,
                created_at: envelope.created_at,
            });
        }
        serde_json::to_string(&messages).map_err(|_| crate::error::SdkError::serialization_error())
    }

    fn local_peer(&self) -> P2pDevicePeer {
        P2pDevicePeer {
            app_id: self.app_id,
            account_id: self.account_id,
            device_id: self.device_id,
            endpoint: P2pEndpointInfo {
                endpoint_id: self.endpoint_id.clone(),
                endpoint_ticket: self.transport.endpoint_ticket().unwrap_or_else(|| {
                    format!(
                        "uak-p2p-local-v1:{}:{}:{}:{}",
                        self.app_id, self.account_id, self.device_id, self.endpoint_id
                    )
                }),
                relay_url: String::new(),
                direct_addrs: Vec::new(),
                updated_at: now_ms_i64(),
                web_relay_only: self.capability().web_relay_only,
            },
            device_name: self.endpoint_id.clone(),
            platform: "native".to_string(),
        }
    }
}

fn normalize_scope(value: &str) -> FfiResult<String> {
    let scope = value.trim();
    if scope.is_empty() {
        return Err(crate::error::SdkError::invalid_input());
    }
    Ok(scope.to_string())
}

fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

fn now_ms_i64() -> i64 {
    chrono::Utc::now().timestamp_millis().max(0)
}

fn map_core_error(_error: mp_sdk_core::errors::SdkError) -> crate::error::SdkError {
    crate::error::SdkError::internal()
}
