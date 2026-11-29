//! P2P peer registry policies and store contracts.

use async_trait::async_trait;
use im_protocol::{wire2::control::error_code, ProtocolError};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

#[cfg(feature = "postgres")]
pub mod postgres;

type PeerKey = (i64, i64, i64);
/// Backend record for a registered P2P device peer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pPeerRecord {
    pub app_id: i64,
    pub account_id: i64,
    pub device_id: i64,
    pub endpoint_id: String,
    pub endpoint_ticket: String,
    pub relay_url: String,
    pub direct_addrs: Vec<String>,
    pub device_name: String,
    pub platform: String,
    pub updated_at: i64,
    pub expires_at: i64,
    pub web_relay_only: bool,
}

/// Backend P2P peer result.
pub type P2pPeerResult<T> = Result<T, P2pPeerError>;

/// Backend P2P peer registry error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum P2pPeerError {
    #[error("invalid peer record: {0}")]
    InvalidPeer(String),
    #[error("peer storage error: {0}")]
    Storage(String),
}

impl From<P2pPeerError> for ProtocolError {
    /// Preserves the peer registry's client errors and storage diagnostics.
    fn from(error: P2pPeerError) -> Self {
        match error {
            P2pPeerError::InvalidPeer(message) => Self::RpcError {
                code: error_code::VALIDATION_FAILED,
                message,
            },
            P2pPeerError::Storage(message) => Self::InternalError(message),
        }
    }
}

/// Validates a peer before it is written to a registry.
pub fn validate_peer_record(peer: &P2pPeerRecord) -> P2pPeerResult<()> {
    if peer.app_id < 0 {
        return Err(P2pPeerError::InvalidPeer(
            "app_id must not be negative".to_string(),
        ));
    }
    if peer.account_id <= 0 {
        return Err(P2pPeerError::InvalidPeer(
            "account_id must be positive".to_string(),
        ));
    }
    if peer.device_id <= 0 {
        return Err(P2pPeerError::InvalidPeer(
            "device_id must be positive".to_string(),
        ));
    }
    if peer.endpoint_id.trim().is_empty() || peer.endpoint_ticket.trim().is_empty() {
        return Err(P2pPeerError::InvalidPeer(
            "endpoint id and ticket must not be empty".to_string(),
        ));
    }
    if peer.expires_at <= peer.updated_at {
        return Err(P2pPeerError::InvalidPeer(
            "expires_at must be greater than updated_at".to_string(),
        ));
    }
    Ok(())
}

/// Store boundary for Backend P2P peer registration and lookup.
#[async_trait]
pub trait P2pPeerStore: Clone + Send + Sync + 'static {
    async fn upsert_peer(&self, peer: P2pPeerRecord) -> P2pPeerResult<()>;

    /// Persists a peer and its verified platform certificate together in a durable store.
    async fn upsert_certified_peer(
        &self,
        peer: P2pPeerRecord,
        _certificate: String,
    ) -> P2pPeerResult<()> {
        self.upsert_peer(peer).await
    }

    async fn unregister_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        endpoint_id: &str,
    ) -> P2pPeerResult<bool>;

    async fn get_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        now_ms: i64,
    ) -> P2pPeerResult<Option<P2pPeerRecord>>;

    async fn list_peers(
        &self,
        app_id: i64,
        account_id: i64,
        now_ms: i64,
    ) -> P2pPeerResult<Vec<P2pPeerRecord>>;
}

/// Peer registry facade that keeps handlers independent of store choice.
#[derive(Clone)]
pub struct P2pPeerService<S>
where
    S: P2pPeerStore,
{
    store: S,
}

impl<S> P2pPeerService<S>
where
    S: P2pPeerStore,
{
    /// Create a peer registry service backed by a concrete store.
    pub fn new(store: S) -> Self {
        Self { store }
    }

    /// Register an online peer and normalize its expiration from ttl seconds.
    pub async fn register_peer(
        &self,
        peer: P2pPeerRecord,
        ttl_seconds: i64,
    ) -> P2pPeerResult<P2pPeerRecord> {
        self.register(peer, ttl_seconds, None).await
    }

    /// Registers a peer after the gateway authenticates its certificate and endpoint proof.
    pub async fn register_certified_peer(
        &self,
        peer: P2pPeerRecord,
        ttl_seconds: i64,
        certificate: String,
    ) -> P2pPeerResult<P2pPeerRecord> {
        self.register(peer, ttl_seconds, Some(certificate)).await
    }

    /// Normalizes discovery expiry and saves the required registration data.
    async fn register(
        &self,
        mut peer: P2pPeerRecord,
        ttl_seconds: i64,
        certificate: Option<String>,
    ) -> P2pPeerResult<P2pPeerRecord> {
        if ttl_seconds <= 0 {
            return Err(P2pPeerError::InvalidPeer(
                "ttl_seconds must be positive".to_string(),
            ));
        }
        let ttl_ms = ttl_seconds.checked_mul(1_000).ok_or_else(|| {
            P2pPeerError::InvalidPeer("ttl_seconds overflowed milliseconds".to_string())
        })?;
        peer.expires_at = peer.updated_at.checked_add(ttl_ms).ok_or_else(|| {
            P2pPeerError::InvalidPeer("peer expiration timestamp overflowed".to_string())
        })?;
        match certificate {
            Some(certificate) => {
                self.store
                    .upsert_certified_peer(peer.clone(), certificate)
                    .await?;
            }
            None => self.store.upsert_peer(peer.clone()).await?,
        }
        Ok(peer)
    }

    /// Unregister the peer only when the endpoint id matches the current record.
    pub async fn unregister_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        endpoint_id: &str,
    ) -> P2pPeerResult<bool> {
        self.store
            .unregister_peer(app_id, account_id, device_id, endpoint_id)
            .await
    }

    /// Return one non-expired online peer.
    pub async fn get_online_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        now_ms: i64,
    ) -> P2pPeerResult<Option<P2pPeerRecord>> {
        self.store
            .get_peer(app_id, account_id, device_id, now_ms)
            .await
    }

    /// Returns online peers in one app, optionally filtered by a nonzero account ID.
    pub async fn list_online_peers(
        &self,
        app_id: i64,
        account_id: i64,
        now_ms: i64,
    ) -> P2pPeerResult<Vec<P2pPeerRecord>> {
        self.store.list_peers(app_id, account_id, now_ms).await
    }
}

/// In-memory P2P peer registry for tests and single-process development.
#[derive(Clone, Default)]
pub struct MemoryP2pPeerStore {
    peers: Arc<Mutex<HashMap<PeerKey, P2pPeerRecord>>>,
}

impl MemoryP2pPeerStore {
    fn key(peer: &P2pPeerRecord) -> PeerKey {
        (peer.app_id, peer.account_id, peer.device_id)
    }
}

#[async_trait]
impl P2pPeerStore for MemoryP2pPeerStore {
    async fn upsert_peer(&self, peer: P2pPeerRecord) -> P2pPeerResult<()> {
        validate_peer_record(&peer)?;
        self.peers.lock().insert(Self::key(&peer), peer);
        Ok(())
    }

    async fn unregister_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        endpoint_id: &str,
    ) -> P2pPeerResult<bool> {
        let key = (app_id, account_id, device_id);
        let mut peers = self.peers.lock();
        let Some(peer) = peers.get(&key) else {
            return Ok(false);
        };
        if peer.endpoint_id != endpoint_id {
            return Ok(false);
        }
        peers.remove(&key);
        Ok(true)
    }

    async fn get_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        now_ms: i64,
    ) -> P2pPeerResult<Option<P2pPeerRecord>> {
        Ok(self
            .peers
            .lock()
            .get(&(app_id, account_id, device_id))
            .filter(|peer| peer.expires_at > now_ms)
            .cloned())
    }

    async fn list_peers(
        &self,
        app_id: i64,
        account_id: i64,
        now_ms: i64,
    ) -> P2pPeerResult<Vec<P2pPeerRecord>> {
        let mut peers: Vec<P2pPeerRecord> = self
            .peers
            .lock()
            .values()
            .filter(|peer| {
                peer.app_id == app_id
                    && (account_id == 0 || peer.account_id == account_id)
                    && peer.expires_at > now_ms
            })
            .cloned()
            .collect();
        peers.sort_by(|left, right| {
            left.device_id
                .cmp(&right.device_id)
                .then_with(|| left.endpoint_id.cmp(&right.endpoint_id))
        });
        Ok(peers)
    }
}
