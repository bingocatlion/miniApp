//! P2P LAN discovery FFI facade.
//!
//! The facade exposes JSON-only discovery APIs so Swift/Kotlin/Dart callers can
//! consume the same SDK-local Update stream without binding internal cache
//! structures.

use crate::error::{FfiResult, SdkError};
use crate::runtime::InstanceRuntime;
use im_protocol::protocol::{P2pDiscoveryAdvertisement, P2pDiscoveryCapability, P2pEndpointInfo};
#[cfg(target_arch = "wasm32")]
use mp_sdk_core::p2p::discovery::WasmNoopP2pDiscoveryBackend;
#[cfg(not(target_arch = "wasm32"))]
use mp_sdk_core::p2p::discovery::{NativeUdpP2pDiscoveryBackend, NativeUdpP2pDiscoveryConfig};
use mp_sdk_core::p2p::discovery::{
    P2pDiscoveryBackend, P2pDiscoveryConfig, P2pDiscoveryPeer, P2pSdkLocalUpdate,
};
use mp_sdk_core::p2p::{
    MemoryP2pStorage, MockP2pTransport, P2pConfig, P2pLocalIdentity, P2pPeerId, P2pService,
    P2pTransport,
};
use serde::Serialize;
use std::sync::Arc;
use tokio::sync::{Mutex, OwnedMutexGuard};

/// SDK-local LAN discovery service exposed through UniFFI.
pub struct P2pDiscoveryService {
    runtime: InstanceRuntime,
    app_id: i64,
    account_id: i64,
    device_id: i64,
    endpoint_id: String,
    service: Arc<P2pService>,
    operation: Arc<Mutex<()>>,
    #[cfg(test)]
    test_backend: Option<TestDiscoveryBackend>,
}

impl P2pDiscoveryService {
    /// Returns the executor used by this peer service.
    #[cfg(test)]
    pub(crate) fn executor(&self) -> &tokio::runtime::Handle {
        self.runtime.executor()
    }

    /// Create a LAN discovery service for one local device.
    pub fn new(app_id: i64, account_id: i64, device_id: i64, endpoint_id: Option<String>) -> Self {
        Self::with_backend(
            app_id,
            account_id,
            device_id,
            endpoint_id,
            default_discovery_backend(),
        )
    }

    /// Start LAN discovery advertise and browse.
    pub async fn start(&self) -> FfiResult<()> {
        let operation = self.operation.clone().lock_owned().await;
        let service = self.service.clone();
        tracing::debug!("starting SDK LAN discovery");
        self.runtime
            .run_local_to_completion(move || async move {
                let _operation = operation;
                service.start().await
            })
            .await?
            .map_err(map_core_error)
    }

    /// Stop LAN discovery. Repeated calls are safe.
    pub async fn stop(&self) -> FfiResult<()> {
        let operation = self.operation.clone().lock_owned().await;
        let service = self.service.clone();
        tracing::debug!("stopping SDK LAN discovery");
        self.runtime
            .run_local_to_completion(move || async move {
                let _operation = operation;
                service.stop().await
            })
            .await?
            .map_err(map_core_error)
    }

    /// Return the local discovery advertisement as JSON.
    pub fn local_advertisement_json(&self) -> FfiResult<String> {
        serde_json::to_string(&advertisement_snapshot(&self.local_advertisement()))
            .map_err(|_| SdkError::serialization_error())
    }

    /// Return currently discovered peers as a JSON array.
    pub async fn discovered_peers_json(&self) -> FfiResult<String> {
        let _operation = self.poll_discovery_events_now().await?;
        let peers = self
            .service
            .list_discovered_peers(self.app_id)
            .iter()
            .map(peer_snapshot)
            .collect::<Vec<_>>();
        serde_json::to_string(&peers).map_err(|_| SdkError::serialization_error())
    }

    /// Drain SDK-local discovery Updates as a JSON array.
    pub async fn drain_updates_json(&self) -> FfiResult<String> {
        let _operation = self.poll_discovery_events_now().await?;
        let updates = self
            .service
            .drain_discovery_updates()
            .iter()
            .map(update_snapshot)
            .collect::<Vec<_>>();
        serde_json::to_string(&updates).map_err(|_| SdkError::serialization_error())
    }

    /// Poll and retain the operation guard through the resulting snapshot or drain.
    async fn poll_discovery_events_now(&self) -> FfiResult<OwnedMutexGuard<()>> {
        let operation = self.operation.clone().lock_owned().await;
        let service = self.service.clone();
        let (result, operation) = self
            .runtime
            .run_local_to_completion(move || async move {
                let result = service.poll_discovery_events(now_ms_i64()).await;
                (result, operation)
            })
            .await?;
        let events = result.map_err(map_core_error)?;
        tracing::debug!(events = events.len(), "polled SDK LAN discovery");
        Ok(operation)
    }

    fn with_backend(
        app_id: i64,
        account_id: i64,
        device_id: i64,
        endpoint_id: Option<String>,
        backend: Arc<dyn P2pDiscoveryBackend>,
    ) -> Self {
        let endpoint_id = normalized_endpoint_id(app_id, account_id, device_id, endpoint_id);
        let identity = P2pLocalIdentity::new(P2pPeerId::new(
            app_id,
            account_id,
            device_id,
            endpoint_id.clone(),
        ));
        let mut config = P2pConfig::enabled();
        config.discovery.enabled = true;
        let storage = Arc::new(MemoryP2pStorage::new(app_id));
        let transport: Arc<dyn P2pTransport> = Arc::new(MockP2pTransport::default());
        let service = Arc::new(
            P2pService::new(config, identity, storage, transport).with_discovery_backend(backend),
        );
        Self {
            runtime: InstanceRuntime::default(),
            app_id,
            account_id,
            device_id,
            endpoint_id,
            service,
            operation: Arc::new(Mutex::new(())),
            #[cfg(test)]
            test_backend: None,
        }
    }

    fn local_advertisement(&self) -> P2pDiscoveryAdvertisement {
        P2pDiscoveryAdvertisement {
            app_id: self.app_id,
            account_id: self.account_id,
            device_id: self.device_id,
            endpoint_id: self.endpoint_id.clone(),
            endpoint: Some(P2pEndpointInfo {
                endpoint_id: self.endpoint_id.clone(),
                endpoint_ticket: self.endpoint_id.clone(),
                relay_url: String::new(),
                direct_addrs: Vec::new(),
                updated_at: now_ms_i64(),
                web_relay_only: cfg!(target_arch = "wasm32"),
            }),
            device_name: self.endpoint_id.clone(),
            platform: if cfg!(target_arch = "wasm32") {
                "wasm".to_string()
            } else {
                "native".to_string()
            },
            capability: Some(P2pDiscoveryCapability {
                direct_p2p_supported: !cfg!(target_arch = "wasm32"),
                relay_supported: true,
                lan_discovery_supported: !cfg!(target_arch = "wasm32"),
                background_listen_supported: !cfg!(target_arch = "wasm32"),
                web_relay_only: cfg!(target_arch = "wasm32"),
                protocols: vec!["mp-p2p-discovery-v1".to_string()],
            }),
            issued_at: now_ms_i64(),
            expires_at: now_ms_i64().saturating_add(30_000),
            nonce: String::new(),
            signature: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn new_for_test(
        app_id: i64,
        account_id: i64,
        device_id: i64,
        endpoint_id: Option<String>,
    ) -> Self {
        let backend = TestDiscoveryBackend::default();
        let mut service = Self::with_backend(
            app_id,
            account_id,
            device_id,
            endpoint_id,
            Arc::new(backend.clone()),
        );
        service.test_backend = Some(backend);
        service
    }

    #[cfg(test)]
    pub(crate) fn inject_test_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        ticket: &str,
    ) {
        let advertisement = test_advertisement(app_id, account_id, device_id, ticket);
        if let Some(backend) = &self.test_backend {
            backend.push(advertisement);
        }
    }
}

fn default_discovery_backend() -> Arc<dyn P2pDiscoveryBackend> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let config =
            NativeUdpP2pDiscoveryConfig::from_discovery_config(&P2pDiscoveryConfig::default())
                .unwrap_or_else(|_| {
                    NativeUdpP2pDiscoveryConfig::from_discovery_config(&P2pDiscoveryConfig {
                        multicast_addr: "239.255.42.99:45455".to_string(),
                        ..P2pDiscoveryConfig::default()
                    })
                    .expect("default p2p discovery multicast config is valid")
                });
        Arc::new(NativeUdpP2pDiscoveryBackend::new(config))
    }
    #[cfg(target_arch = "wasm32")]
    {
        Arc::new(WasmNoopP2pDiscoveryBackend)
    }
}

fn normalized_endpoint_id(
    app_id: i64,
    account_id: i64,
    device_id: i64,
    endpoint_id: Option<String>,
) -> String {
    endpoint_id
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("p2p-discovery-{app_id}-{account_id}-{device_id}"))
}

#[derive(Debug, Clone, Serialize)]
struct DiscoveryPeerSnapshot {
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
    first_seen_at: i64,
    last_seen_at: i64,
}

#[derive(Debug, Clone, Serialize)]
struct DiscoveryUpdateSnapshot {
    kind: String,
    payload_json: String,
}

fn peer_snapshot(peer: &P2pDiscoveryPeer) -> DiscoveryPeerSnapshot {
    let endpoint = peer.endpoint();
    DiscoveryPeerSnapshot {
        app_id: peer.key.app_id,
        account_id: peer.key.account_id,
        device_id: peer.key.device_id,
        endpoint_id: endpoint.endpoint_id.clone(),
        endpoint_ticket: endpoint.endpoint_ticket.clone(),
        relay_url: endpoint.relay_url.clone(),
        direct_addrs: endpoint.direct_addrs.clone(),
        web_relay_only: endpoint.web_relay_only,
        device_name: peer.advertisement.device_name.clone(),
        platform: peer.advertisement.platform.clone(),
        first_seen_at: peer.first_seen_at,
        last_seen_at: peer.last_seen_at,
    }
}

fn update_snapshot(update: &P2pSdkLocalUpdate) -> DiscoveryUpdateSnapshot {
    DiscoveryUpdateSnapshot {
        kind: update.kind.clone(),
        payload_json: update.payload_json.clone(),
    }
}

#[derive(Debug, Clone, Serialize)]
struct AdvertisementSnapshot {
    app_id: i64,
    account_id: i64,
    device_id: i64,
    endpoint_id: String,
    endpoint_ticket: String,
    device_name: String,
    platform: String,
    capability: Option<CapabilitySnapshot>,
}

#[derive(Debug, Clone, Serialize)]
struct CapabilitySnapshot {
    direct_p2p_supported: bool,
    relay_supported: bool,
    lan_discovery_supported: bool,
    background_listen_supported: bool,
    web_relay_only: bool,
    protocols: Vec<String>,
}

fn advertisement_snapshot(advertisement: &P2pDiscoveryAdvertisement) -> AdvertisementSnapshot {
    AdvertisementSnapshot {
        app_id: advertisement.app_id,
        account_id: advertisement.account_id,
        device_id: advertisement.device_id,
        endpoint_id: advertisement.endpoint_id.clone(),
        endpoint_ticket: advertisement
            .endpoint
            .as_ref()
            .map(|endpoint| endpoint.endpoint_ticket.clone())
            .unwrap_or_default(),
        device_name: advertisement.device_name.clone(),
        platform: advertisement.platform.clone(),
        capability: advertisement.capability.as_ref().map(capability_snapshot),
    }
}

fn capability_snapshot(capability: &P2pDiscoveryCapability) -> CapabilitySnapshot {
    CapabilitySnapshot {
        direct_p2p_supported: capability.direct_p2p_supported,
        relay_supported: capability.relay_supported,
        lan_discovery_supported: capability.lan_discovery_supported,
        background_listen_supported: capability.background_listen_supported,
        web_relay_only: capability.web_relay_only,
        protocols: capability.protocols.clone(),
    }
}

fn now_ms_i64() -> i64 {
    chrono::Utc::now().timestamp_millis().max(0)
}

fn map_core_error(error: mp_sdk_core::errors::SdkError) -> SdkError {
    let kind = match &error {
        mp_sdk_core::errors::SdkError::Network(_)
        | mp_sdk_core::errors::SdkError::ConnectionError(_)
        | mp_sdk_core::errors::SdkError::NotConnected(_)
        | mp_sdk_core::errors::SdkError::RpcTimeout => crate::error::SdkErrorKind::NetworkError,
        mp_sdk_core::errors::SdkError::Auth(_)
        | mp_sdk_core::errors::SdkError::TenantIsolationViolation
        | mp_sdk_core::errors::SdkError::FeatureNotAvailable(_) => {
            crate::error::SdkErrorKind::AuthenticationError
        }
        mp_sdk_core::errors::SdkError::InvalidInput(_)
        | mp_sdk_core::errors::SdkError::Config(_)
        | mp_sdk_core::errors::SdkError::Validation(_)
        | mp_sdk_core::errors::SdkError::Parse(_) => crate::error::SdkErrorKind::InvalidInput,
        mp_sdk_core::errors::SdkError::Serialization(_)
        | mp_sdk_core::errors::SdkError::SerializationError(_) => {
            crate::error::SdkErrorKind::SerializationError
        }
        mp_sdk_core::errors::SdkError::OperationCancelled => {
            crate::error::SdkErrorKind::OperationCancelled
        }
        mp_sdk_core::errors::SdkError::DatabaseError(_)
        | mp_sdk_core::errors::SdkError::MigrationError { .. } => {
            crate::error::SdkErrorKind::DatabaseError
        }
        mp_sdk_core::errors::SdkError::StorageError(_) => crate::error::SdkErrorKind::StorageError,
        mp_sdk_core::errors::SdkError::FileOperationError(_)
        | mp_sdk_core::errors::SdkError::Io(_) => crate::error::SdkErrorKind::FileOperationError,
        mp_sdk_core::errors::SdkError::QuotaExceeded { .. } => {
            crate::error::SdkErrorKind::QuotaExceeded
        }
        mp_sdk_core::errors::SdkError::Crypto(_) => crate::error::SdkErrorKind::CryptographicError,
        mp_sdk_core::errors::SdkError::InternalError(_)
        | mp_sdk_core::errors::SdkError::MessageError(_)
        | mp_sdk_core::errors::SdkError::Api { .. }
        | mp_sdk_core::errors::SdkError::Platform(_)
        | mp_sdk_core::errors::SdkError::Unknown(_) => crate::error::SdkErrorKind::Internal,
        _ => return error.into(),
    };
    kind.with_core_error(error)
}

#[cfg(test)]
#[derive(Debug, Clone, Default)]
struct TestDiscoveryBackend {
    events: Arc<std::sync::Mutex<Vec<P2pDiscoveryAdvertisement>>>,
}

#[cfg(test)]
impl TestDiscoveryBackend {
    fn push(&self, advertisement: P2pDiscoveryAdvertisement) {
        self.events
            .lock()
            .expect("test discovery events lock")
            .push(advertisement);
    }
}

#[cfg(test)]
#[async_trait::async_trait(?Send)]
impl P2pDiscoveryBackend for TestDiscoveryBackend {
    async fn start_advertise(
        &self,
        _advertisement: P2pDiscoveryAdvertisement,
    ) -> mp_sdk_core::errors::Result<()> {
        Ok(())
    }

    async fn start_browse(&self) -> mp_sdk_core::errors::Result<()> {
        Ok(())
    }

    async fn stop(&self) -> mp_sdk_core::errors::Result<()> {
        Ok(())
    }

    async fn poll_events(
        &self,
    ) -> mp_sdk_core::errors::Result<Vec<mp_sdk_core::p2p::discovery::P2pDiscoveryBackendEvent>>
    {
        let advertisements =
            std::mem::take(&mut *self.events.lock().expect("test discovery events lock"));
        Ok(advertisements
            .into_iter()
            .map(|advertisement| {
                mp_sdk_core::p2p::discovery::P2pDiscoveryBackendEvent::AdvertisementReceived {
                    advertisement,
                    observed_at: now_ms_i64(),
                }
            })
            .collect())
    }
}

#[cfg(test)]
fn test_advertisement(
    app_id: i64,
    account_id: i64,
    device_id: i64,
    ticket: &str,
) -> P2pDiscoveryAdvertisement {
    P2pDiscoveryAdvertisement {
        app_id,
        account_id,
        device_id,
        endpoint_id: format!("endpoint-{device_id}"),
        endpoint: Some(P2pEndpointInfo {
            endpoint_id: format!("endpoint-{device_id}"),
            endpoint_ticket: ticket.to_string(),
            relay_url: String::new(),
            direct_addrs: Vec::new(),
            updated_at: now_ms_i64(),
            web_relay_only: false,
        }),
        device_name: format!("device-{device_id}"),
        platform: "native".to_string(),
        capability: Some(P2pDiscoveryCapability {
            direct_p2p_supported: true,
            relay_supported: true,
            lan_discovery_supported: true,
            background_listen_supported: false,
            web_relay_only: false,
            protocols: vec!["mp-p2p-discovery-v1".to_string()],
        }),
        issued_at: now_ms_i64(),
        expires_at: now_ms_i64().saturating_add(30_000),
        nonce: format!("nonce-{device_id}"),
        signature: Vec::new(),
    }
}
