use super::{
    P2pCallMachine, P2pCallSignalCodec, P2pCallSignalPayload, P2pCallSignalType, P2pCallState,
    P2pCallStateRecord, P2pCallTarget, P2pConfig, P2pDeliveryAck, P2pDevicePeer, P2pDeviceTarget,
    P2pDiscoveryBackend, P2pDiscoveryCacheEvent, P2pDiscoveryPeer, P2pDiscoveryService,
    P2pEndpointInfo, P2pEvent, P2pInboundEnvelopeDispatcher, P2pInboundMessage,
    P2pInboundProtocolDispatcher, P2pInboundProtocolEvent, P2pInboundProtocolMessage,
    P2pLocalIdentity, P2pPlatformCallSignal, P2pSdkLocalUpdate, P2pStorage, P2pTransport,
    P2pTransportEnvelope,
};
use crate::errors::{Result, SdkError};
use crate::lock::Mutex;
use im_protocol::protocol::{
    P2pDiscoveryAdvertisement, P2pDiscoveryCapability, P2pEndpointInfo as ProtocolP2pEndpointInfo,
    P2pPayloadTypeValue, P2pRouteValue as ProtocolP2pRouteValue,
};
use std::sync::Arc;

/// P2P service lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum P2pServerState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Failed,
}

/// SDK P2P service facade.
///
/// The service owns lifecycle coordination only. Transport, storage, E2EE, and
/// message semantics remain behind dedicated component traits.
pub struct P2pService {
    config: P2pConfig,
    identity: P2pLocalIdentity,
    storage: Arc<dyn P2pStorage>,
    transport: Arc<dyn P2pTransport>,
    state: Mutex<P2pServerState>,
    events: Mutex<Vec<P2pEvent>>,
    discovery: Mutex<Option<P2pDiscoveryService<Arc<dyn P2pDiscoveryBackend>>>>,
    discovery_updates: Mutex<Vec<P2pSdkLocalUpdate>>,
}

impl P2pService {
    /// Create a P2P service with explicit storage and transport components.
    pub fn new(
        config: P2pConfig,
        identity: P2pLocalIdentity,
        storage: Arc<dyn P2pStorage>,
        transport: Arc<dyn P2pTransport>,
    ) -> Self {
        Self {
            config,
            identity,
            storage,
            transport,
            state: Mutex::new(P2pServerState::Stopped),
            events: Mutex::new(Vec::new()),
            discovery: Mutex::new(None),
            discovery_updates: Mutex::new(Vec::new()),
        }
    }

    /// Attach a discovery backend without changing the base service constructor.
    pub fn with_discovery_backend(self, backend: Arc<dyn P2pDiscoveryBackend>) -> Self {
        let local_advertisement = self.local_discovery_advertisement();
        *self.discovery.lock() = Some(P2pDiscoveryService::new(
            self.identity.peer_id().app_id,
            local_advertisement,
            backend,
        ));
        self
    }

    /// Return the current lifecycle state.
    pub fn state(&self) -> P2pServerState {
        *self.state.lock()
    }

    /// Return this service's local peer identity.
    pub fn local_peer(&self) -> &P2pLocalIdentity {
        &self.identity
    }

    /// Start the P2P service.
    pub async fn start(&self) -> Result<()> {
        if !self.config.enabled {
            *self.state.lock() = P2pServerState::Failed;
            return Err(SdkError::Config(
                "p2p service is disabled in P2pConfig".to_string(),
            ));
        }

        {
            let mut state = self.state.lock();
            if *state == P2pServerState::Running {
                return Ok(());
            }
            *state = P2pServerState::Starting;
        }
        self.push_event(P2pEvent::StateChanged(P2pServerState::Starting));

        self.transport.start(&self.identity).await?;
        let discovery_backend = self.discovery.lock().clone();
        if self.config.discovery.enabled {
            if let Some(discovery) = discovery_backend {
                discovery
                    .start_with_advertisement(self.local_discovery_advertisement())
                    .await?;
            }
        }
        *self.state.lock() = P2pServerState::Running;
        self.push_event(P2pEvent::StateChanged(P2pServerState::Running));
        Ok(())
    }

    /// Stop the P2P service.
    pub async fn stop(&self) -> Result<()> {
        {
            let mut state = self.state.lock();
            if *state == P2pServerState::Stopped {
                return Ok(());
            }
            *state = P2pServerState::Stopping;
        }
        self.push_event(P2pEvent::StateChanged(P2pServerState::Stopping));

        let discovery = self.discovery.lock().clone();
        if let Some(discovery) = discovery {
            discovery.stop().await?;
        }
        self.transport.stop().await?;
        *self.state.lock() = P2pServerState::Stopped;
        self.push_event(P2pEvent::StateChanged(P2pServerState::Stopped));
        Ok(())
    }

    /// Return the configured storage app scope.
    pub fn storage_app_id(&self) -> i64 {
        self.storage.app_id()
    }

    /// Drain encrypted inbound P2P envelopes from the configured transport.
    pub async fn drain_inbound_envelopes(&self) -> Result<Vec<P2pTransportEnvelope>> {
        self.transport.drain_inbound_envelopes().await
    }

    /// Drain inbound encrypted envelopes and decrypt them through a dispatcher.
    pub async fn drain_inbound_messages(
        &self,
        dispatcher: &P2pInboundEnvelopeDispatcher,
    ) -> Result<Vec<P2pInboundMessage>> {
        let envelopes = self.drain_inbound_envelopes().await?;
        let mut messages = Vec::with_capacity(envelopes.len());
        for envelope in envelopes {
            messages.push(dispatcher.dispatch(envelope).await?);
        }
        Ok(messages)
    }

    /// Drain, decrypt, and decode inbound P2P payloads as im-protocol updates.
    pub async fn drain_inbound_protocol_messages(
        &self,
        envelope_dispatcher: &P2pInboundEnvelopeDispatcher,
        protocol_dispatcher: &P2pInboundProtocolDispatcher,
    ) -> Result<Vec<P2pInboundProtocolMessage>> {
        let messages = self.drain_inbound_messages(envelope_dispatcher).await?;
        messages
            .iter()
            .map(|message| protocol_dispatcher.decode_updates(message))
            .collect()
    }

    /// Drain, decrypt, decode, and extract P2P protocol events.
    pub async fn drain_inbound_protocol_events(
        &self,
        envelope_dispatcher: &P2pInboundEnvelopeDispatcher,
        protocol_dispatcher: &P2pInboundProtocolDispatcher,
    ) -> Result<Vec<P2pInboundProtocolEvent>> {
        let messages = self
            .drain_inbound_protocol_messages(envelope_dispatcher, protocol_dispatcher)
            .await?;
        Ok(messages
            .iter()
            .flat_map(|message| protocol_dispatcher.extract_p2p_events(message))
            .collect())
    }

    /// Encrypt, persist, and send one P2P WebRTC call signal to a target peer.
    pub async fn send_call_signal(
        &self,
        codec: &P2pCallSignalCodec,
        call_id: &str,
        target_peer: &P2pDevicePeer,
        signal_type: P2pCallSignalType,
        payload: P2pCallSignalPayload,
        created_at: u64,
    ) -> Result<P2pDeliveryAck> {
        let sender_device = self.local_device_target();
        let target_device = P2pDeviceTarget::new(
            target_peer.app_id,
            target_peer.account_id,
            target_peer.device_id,
        );
        if sender_device.app_id != target_device.app_id {
            return Err(SdkError::invalid_input(
                "p2p call signal target peer must use the same app scope",
            ));
        }

        let state = self
            .storage
            .get_call_state(call_id)
            .await?
            .map(|record| record.state)
            .unwrap_or(P2pCallState::Unknown);
        let transition =
            if state == P2pCallState::Unknown && signal_type == P2pCallSignalType::Offer {
                P2pCallMachine::new(state)
                    .apply(super::P2pCallAction::StartOutgoing)?
                    .machine()
                    .apply(call_action_for_send(signal_type))?
            } else {
                P2pCallMachine::new(state).apply(call_action_for_send(signal_type))?
            };

        let signal_record = codec
            .encrypt_signal(
                call_id,
                &sender_device,
                &target_device,
                signal_type,
                payload,
                created_at,
            )
            .await?;
        self.storage
            .store_call_signal(signal_record.clone())
            .await?;
        self.storage
            .upsert_call_state(P2pCallStateRecord {
                app_id: sender_device.app_id,
                call_id: call_id.to_string(),
                state: transition.state,
                targets: vec![P2pCallTarget {
                    call_id: call_id.to_string(),
                    app_id: target_peer.app_id,
                    account_id: target_peer.account_id,
                    device_id: target_peer.device_id,
                    route: p2p_route_direct_value(),
                }],
                updated_at: created_at,
            })
            .await?;

        self.transport
            .send_envelope(
                target_peer,
                P2pTransportEnvelope {
                    version: 1,
                    app_id: sender_device.app_id,
                    trace_id: call_signal_trace_id(call_id, signal_type),
                    sender_account_id: sender_device.account_id,
                    sender_device_id: sender_device.device_id,
                    target_account_id: target_device.account_id,
                    target_device_id: target_device.device_id,
                    payload_type: p2p_payload_call_signal_value(),
                    route: p2p_route_direct_value(),
                    encrypted_payload: signal_record.encrypted_signal,
                    encrypted_file_refs: Vec::new(),
                    created_at: created_at.min(i64::MAX as u64) as i64,
                    ttl_seconds: self.config.call_signal_ttl_seconds,
                },
            )
            .await
    }

    /// Decrypt stored call signals for a call into platform WebRTC dispatch models.
    pub async fn drain_platform_call_signals(
        &self,
        codec: &P2pCallSignalCodec,
        call_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pPlatformCallSignal>> {
        let local_device = self.local_device_target();
        let records = self.storage.list_call_signals(call_id, limit).await?;
        let mut signals = Vec::with_capacity(records.len());
        for record in records {
            signals.push(codec.decrypt_for_platform(&record, &local_device).await?);
        }
        Ok(signals)
    }

    /// Drain lifecycle and encrypted inbound transport events for App dispatch.
    pub async fn drain_events(&self) -> Result<Vec<P2pEvent>> {
        let mut events = std::mem::take(&mut *self.events.lock());
        events.extend(
            self.transport
                .drain_inbound_envelopes()
                .await?
                .into_iter()
                .map(P2pEvent::InboundEnvelope),
        );
        Ok(events)
    }

    /// Poll discovery backend events and enqueue SDK-local discovery updates.
    pub async fn poll_discovery_events(&self, date: i64) -> Result<Vec<P2pDiscoveryCacheEvent>> {
        let discovery = self.discovery.lock().clone();
        let Some(discovery) = discovery else {
            return Ok(Vec::new());
        };
        let events = discovery.poll_events().await?;
        for event in &events {
            self.sync_discovery_event_to_peer_store(event).await?;
            if let Ok(update) = super::discovery_event_to_sdk_update_json(event, date) {
                self.discovery_updates.lock().push(update);
            }
        }
        Ok(events)
    }

    /// List peers currently discovered in the SDK-local discovery cache.
    pub fn list_discovered_peers(&self, app_id: i64) -> Vec<super::P2pDiscoveryPeer> {
        self.discovery
            .lock()
            .as_ref()
            .map(|discovery| discovery.list_peers(app_id))
            .unwrap_or_default()
    }

    /// Drain SDK-local discovery updates for FFI or app dispatch integration.
    pub fn drain_discovery_updates(&self) -> Vec<P2pSdkLocalUpdate> {
        std::mem::take(&mut *self.discovery_updates.lock())
    }

    fn push_event(&self, event: P2pEvent) {
        self.events.lock().push(event);
    }

    fn local_device_target(&self) -> P2pDeviceTarget {
        let peer = self.identity.peer_id();
        P2pDeviceTarget::new(peer.app_id, peer.account_id, peer.device_id)
    }

    fn local_discovery_advertisement(&self) -> P2pDiscoveryAdvertisement {
        let peer = self.identity.peer_id();
        let capability = self.transport.capability();
        let endpoint_ticket = self
            .transport
            .endpoint_ticket()
            .unwrap_or_else(|| peer.endpoint_id.clone());
        P2pDiscoveryAdvertisement {
            app_id: peer.app_id,
            account_id: peer.account_id,
            device_id: peer.device_id,
            endpoint_id: peer.endpoint_id.clone(),
            endpoint: Some(ProtocolP2pEndpointInfo {
                endpoint_id: peer.endpoint_id.clone(),
                endpoint_ticket,
                relay_url: String::new(),
                direct_addrs: Vec::new(),
                updated_at: 0,
                web_relay_only: capability.web_relay_only,
            }),
            device_name: format!("device-{}", peer.device_id),
            platform: if capability.web_relay_only {
                "wasm".to_string()
            } else {
                "native".to_string()
            },
            capability: Some(P2pDiscoveryCapability {
                direct_p2p_supported: capability.direct_p2p_supported,
                relay_supported: capability.relay_supported,
                lan_discovery_supported: capability.lan_discovery_supported,
                background_listen_supported: capability.background_listen_supported,
                web_relay_only: capability.web_relay_only,
                protocols: vec!["mp-p2p-discovery-v1".to_string()],
            }),
            issued_at: 0,
            expires_at: 0,
            nonce: String::new(),
            signature: Vec::new(),
        }
    }

    async fn sync_discovery_event_to_peer_store(
        &self,
        event: &P2pDiscoveryCacheEvent,
    ) -> Result<()> {
        match event {
            P2pDiscoveryCacheEvent::Discovered { peer }
            | P2pDiscoveryCacheEvent::EndpointChanged { new_peer: peer, .. }
            | P2pDiscoveryCacheEvent::CapabilityChanged { peer, .. } => {
                self.storage
                    .upsert_peer(discovery_peer_to_device_peer(peer)?)
                    .await?;
            }
            P2pDiscoveryCacheEvent::Expired { .. }
            | P2pDiscoveryCacheEvent::IgnoredDifferentApp { .. }
            | P2pDiscoveryCacheEvent::Noop => {}
        }
        Ok(())
    }
}

fn discovery_peer_to_device_peer(peer: &P2pDiscoveryPeer) -> Result<P2pDevicePeer> {
    let Some(endpoint) = peer.advertisement.endpoint.as_ref() else {
        return Err(SdkError::invalid_input(
            "p2p discovery peer is missing endpoint info",
        ));
    };
    Ok(P2pDevicePeer {
        app_id: peer.key.app_id,
        account_id: peer.key.account_id,
        device_id: peer.key.device_id,
        endpoint: P2pEndpointInfo {
            endpoint_id: endpoint.endpoint_id.clone(),
            endpoint_ticket: endpoint.endpoint_ticket.clone(),
            relay_url: endpoint.relay_url.clone(),
            direct_addrs: endpoint.direct_addrs.clone(),
            updated_at: endpoint.updated_at,
            web_relay_only: endpoint.web_relay_only,
        },
        device_name: peer.advertisement.device_name.clone(),
        platform: peer.advertisement.platform.clone(),
    })
}

fn call_action_for_send(signal_type: P2pCallSignalType) -> super::P2pCallAction {
    super::P2pCallAction::SendSignal(signal_type)
}

fn call_signal_trace_id(call_id: &str, signal_type: P2pCallSignalType) -> String {
    let suffix = match signal_type {
        P2pCallSignalType::Offer => "offer",
        P2pCallSignalType::Answer => "answer",
        P2pCallSignalType::Ice => "ice",
        P2pCallSignalType::Renegotiate => "renegotiate",
        P2pCallSignalType::Control => "control",
        P2pCallSignalType::Hangup => "hangup",
        P2pCallSignalType::Unknown => "unknown",
    };
    format!("call:{call_id}:{suffix}")
}

fn p2p_payload_call_signal_value() -> i32 {
    P2pPayloadTypeValue::P2pPayloadCallSignal as i32
}

fn p2p_route_direct_value() -> i32 {
    ProtocolP2pRouteValue::P2pRouteDirect as i32
}
