use super::{P2pDeliveryAck, P2pTransport, P2pTransportCapability, P2pTransportEnvelope};
use crate::errors::{Result, SdkError};
use crate::lock::Mutex;
use crate::p2p::{P2pDevicePeer, P2pLocalIdentity};
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Arc;

type PeerKey = (i64, i64);

#[derive(Debug, Default)]
struct MockP2pTransportState {
    running: bool,
    peers: HashMap<PeerKey, P2pDevicePeer>,
    inbound: HashMap<PeerKey, Vec<P2pTransportEnvelope>>,
}

/// Mock transport used to validate SDK P2P APIs without real iroh networking.
#[derive(Clone)]
pub struct MockP2pTransport {
    state: Arc<Mutex<MockP2pTransportState>>,
}

impl Default for MockP2pTransport {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(MockP2pTransportState::default())),
        }
    }
}

impl MockP2pTransport {
    /// Register a peer that can receive mock envelopes.
    pub async fn register_peer(&self, peer: P2pDevicePeer) -> Result<()> {
        self.state
            .lock()
            .peers
            .insert((peer.account_id, peer.device_id), peer);
        Ok(())
    }

    /// Return all inbound envelopes delivered to an account-device pair.
    pub async fn inbound_for(&self, account_id: i64, device_id: i64) -> Vec<P2pTransportEnvelope> {
        self.state
            .lock()
            .inbound
            .get(&(account_id, device_id))
            .cloned()
            .unwrap_or_default()
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl P2pTransport for MockP2pTransport {
    fn capability(&self) -> P2pTransportCapability {
        #[cfg(not(target_arch = "wasm32"))]
        {
            P2pTransportCapability::native_full()
        }
        #[cfg(target_arch = "wasm32")]
        {
            P2pTransportCapability::wasm_relay_only()
        }
    }

    async fn start(&self, _identity: &P2pLocalIdentity) -> Result<()> {
        self.state.lock().running = true;
        Ok(())
    }

    async fn stop(&self) -> Result<()> {
        self.state.lock().running = false;
        Ok(())
    }

    async fn send_envelope(
        &self,
        peer: &P2pDevicePeer,
        envelope: P2pTransportEnvelope,
    ) -> Result<P2pDeliveryAck> {
        let mut state = self.state.lock();
        let key = (peer.account_id, peer.device_id);
        if !state.peers.contains_key(&key) {
            return Err(SdkError::NotConnected(format!(
                "p2p peer is not registered: account_id={}, device_id={}",
                peer.account_id, peer.device_id
            )));
        }

        let trace_id = envelope.trace_id.clone();
        state.inbound.entry(key).or_default().push(envelope);
        Ok(P2pDeliveryAck {
            trace_id,
            success: true,
        })
    }

    async fn drain_inbound_envelopes(&self) -> Result<Vec<P2pTransportEnvelope>> {
        let mut state = self.state.lock();
        let total = state.inbound.values().map(Vec::len).sum();
        let mut drained = Vec::with_capacity(total);
        for envelopes in state.inbound.values_mut() {
            drained.append(envelopes);
        }
        state.inbound.retain(|_, envelopes| !envelopes.is_empty());
        Ok(drained)
    }
}
