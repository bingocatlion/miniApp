use super::{
    certificate, P2pCertificateIdentity, P2pDeliveryAck, P2pTransport, P2pTransportCapability,
    P2pTransportEnvelope,
};
use crate::errors::{Result, SdkError};
use crate::lock::Mutex;
use crate::p2p::{P2pDevicePeer, P2pLocalIdentity};
use async_trait::async_trait;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use iroh::{
    endpoint::{presets, Builder, Connection, VarInt},
    Endpoint, EndpointAddr, SecretKey,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio::time::timeout;

const MP_P2P_ALPN: &[u8] = b"mp-p2p/1";
const IROH_TICKET_PREFIX: &str = "mp-iroh-v1:";
const MAX_ENVELOPE_BYTES: usize = 16 * 1024 * 1024;
const MAX_INBOUND_ENVELOPES: usize = 1024;
const DELIVERY_CONFIRM_TIMEOUT: Duration = Duration::from_secs(30);
const DEVICE_AUTH_TIMEOUT: Duration = Duration::from_secs(5);

/// Native iroh-backed P2P transport.
///
/// This implementation owns endpoint lifecycle, outbound envelope writes, and
/// inbound envelope dispatch. It transports encrypted envelopes only and keeps
/// chat, file, sync-space, and call semantics outside the transport boundary.
pub struct IrohNativeP2pTransport {
    endpoint: Mutex<Option<Endpoint>>,
    inbound: Arc<Mutex<Vec<ReceivedIrohEnvelope>>>,
    accept_task: Mutex<Option<JoinHandle<()>>>,
    certificate_identity: Option<Arc<P2pCertificateIdentity>>,
}

/// An inbound envelope and its independently authenticated connection identity.
pub(crate) struct ReceivedIrohEnvelope {
    pub(crate) envelope: P2pTransportEnvelope,
    #[cfg(feature = "updates")]
    pub(crate) endpoint_id: String,
    #[cfg(feature = "updates")]
    pub(crate) user_ref: String,
    #[cfg(feature = "updates")]
    pub(crate) device_key_ref: String,
}

/// A native peer link that completed its configured handshake.
pub(crate) struct IrohPeerConnection {
    connection: Connection,
    certificate_expiry: Option<i64>,
}

impl IrohNativeP2pTransport {
    /// Create a stopped native iroh transport.
    pub fn new() -> Self {
        Self {
            endpoint: Mutex::new(None),
            inbound: Arc::new(Mutex::new(Vec::new())),
            accept_task: Mutex::new(None),
            certificate_identity: None,
        }
    }

    /// Creates a transport that authenticates both platform devices before exchanging payloads.
    pub fn with_certificate_identity(identity: P2pCertificateIdentity) -> Self {
        Self {
            certificate_identity: Some(Arc::new(identity)),
            ..Self::new()
        }
    }

    /// Binds the carrier and starts accepting streams with the configured certificate identity.
    async fn start_endpoint(&self, builder: Builder) -> Result<()> {
        if self.endpoint.lock().is_some() {
            return Ok(());
        }
        let endpoint = builder
            .secret_key(SecretKey::generate())
            .alpns(vec![MP_P2P_ALPN.to_vec()])
            .bind()
            .await
            .map_err(|e| {
                SdkError::ConnectionError(format!("failed to start iroh endpoint: {e}"))
            })?;
        let accept_endpoint = endpoint.clone();
        let inbound = Arc::clone(&self.inbound);
        let accept_task =
            Self::spawn_accept_loop(accept_endpoint, inbound, self.certificate_identity.clone());
        *self.endpoint.lock() = Some(endpoint);
        *self.accept_task.lock() = Some(accept_task);
        Ok(())
    }

    /// Returns the running endpoint's iroh identity for registration.
    pub fn endpoint_id(&self) -> Option<String> {
        self.endpoint
            .lock()
            .as_ref()
            .map(|endpoint| endpoint.id().to_string())
    }

    /// Return this endpoint's local addressing material when running.
    pub fn endpoint_addr(&self) -> Option<String> {
        self.endpoint
            .lock()
            .as_ref()
            .map(|endpoint| endpoint.addr())
            .and_then(|addr| Self::encode_endpoint_ticket(&addr).ok())
    }

    /// Return a snapshot of inbound encrypted envelopes accepted by this endpoint.
    pub fn inbound_envelopes(&self) -> Vec<P2pTransportEnvelope> {
        self.inbound
            .lock()
            .iter()
            .map(|item| item.envelope.clone())
            .collect()
    }

    /// Drain and return inbound encrypted envelopes accepted by this endpoint.
    pub fn drain_inbound_envelopes(&self) -> Vec<P2pTransportEnvelope> {
        self.drain_peer_envelopes()
            .into_iter()
            .map(|item| item.envelope)
            .collect()
    }

    /// Drains received envelopes with the authenticated connection identity.
    pub(crate) fn drain_peer_envelopes(&self) -> Vec<ReceivedIrohEnvelope> {
        std::mem::take(&mut *self.inbound.lock())
    }

    /// Completes the configured device handshake on the registered peer's link.
    pub(crate) async fn connect_peer(&self, peer: &P2pDevicePeer) -> Result<IrohPeerConnection> {
        let endpoint = self.endpoint.lock().as_ref().cloned().ok_or_else(|| {
            SdkError::NotConnected("iroh p2p transport is not running".to_string())
        })?;
        let addr = Self::parse_peer_addr(peer)?;
        if self.certificate_identity.is_some() && addr.id.to_string() != peer.endpoint.endpoint_id {
            return Err(SdkError::Auth(
                "P2P endpoint does not match the registered identity".into(),
            ));
        }
        let connection = endpoint.connect(addr, MP_P2P_ALPN).await.map_err(|e| {
            SdkError::ConnectionError(format!(
                "failed to connect iroh peer account_id={}, device_id={}: {e}",
                peer.account_id, peer.device_id
            ))
        })?;
        let certificate_expiry = if let Some(identity) = &self.certificate_identity {
            match timeout(
                DEVICE_AUTH_TIMEOUT,
                certificate::initiate(&connection, identity),
            )
            .await
            {
                Ok(Ok(expiry)) => {
                    tracing::debug!("iroh outbound device authenticated");
                    Some(expiry.min(identity.not_after()))
                }
                _ => {
                    connection.close(VarInt::from_u32(1), b"device authentication failed");
                    return Err(SdkError::Auth("P2P device authentication failed".into()));
                }
            }
        } else {
            None
        };
        Ok(IrohPeerConnection {
            connection,
            certificate_expiry,
        })
    }

    fn parse_peer_addr(peer: &P2pDevicePeer) -> Result<EndpointAddr> {
        let ticket = peer.endpoint.endpoint_ticket.trim();
        Self::decode_endpoint_ticket(ticket).map_err(|e| {
            SdkError::ConnectionError(format!(
                "invalid iroh endpoint ticket for account_id={}, device_id={}: {e}",
                peer.account_id, peer.device_id
            ))
        })
    }

    fn encode_endpoint_ticket(addr: &EndpointAddr) -> Result<String> {
        let json = serde_json::to_vec(addr).map_err(|e| {
            SdkError::Serialization(format!("failed to encode iroh endpoint ticket: {e}"))
        })?;
        Ok(format!(
            "{IROH_TICKET_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(json)
        ))
    }

    fn decode_endpoint_ticket(ticket: &str) -> Result<EndpointAddr> {
        if let Some(encoded) = ticket.strip_prefix(IROH_TICKET_PREFIX) {
            let bytes = URL_SAFE_NO_PAD.decode(encoded).map_err(|e| {
                SdkError::Serialization(format!("failed to decode iroh endpoint ticket: {e}"))
            })?;
            return serde_json::from_slice::<EndpointAddr>(&bytes).map_err(|e| {
                SdkError::Serialization(format!("failed to parse iroh endpoint ticket: {e}"))
            });
        }

        serde_json::from_str::<EndpointAddr>(ticket).map_err(|e| {
            SdkError::Serialization(format!("failed to parse legacy iroh endpoint JSON: {e}"))
        })
    }

    fn spawn_accept_loop(
        endpoint: Endpoint,
        inbound: Arc<Mutex<Vec<ReceivedIrohEnvelope>>>,
        certificate_identity: Option<Arc<P2pCertificateIdentity>>,
    ) -> JoinHandle<()> {
        tokio::spawn(async move {
            while let Some(incoming) = endpoint.accept().await {
                let inbound = Arc::clone(&inbound);
                let identity = certificate_identity.clone();
                tokio::spawn(async move {
                    let accepting = match incoming.accept() {
                        Ok(accepting) => accepting,
                        Err(err) => {
                            tracing::warn!("failed to accept iroh incoming handshake: {err}");
                            return;
                        }
                    };
                    let connection = match accepting.await {
                        Ok(connection) => connection,
                        Err(err) => {
                            tracing::warn!("failed to accept iroh incoming connection: {err}");
                            return;
                        }
                    };
                    let certificate = if let Some(identity) = &identity {
                        let proved = timeout(
                            DEVICE_AUTH_TIMEOUT,
                            certificate::accept(&connection, identity),
                        )
                        .await;
                        match proved {
                            Ok(Ok(certificate)) => {
                                tracing::debug!("iroh inbound device authenticated");
                                Some(certificate)
                            }
                            _ => {
                                tracing::debug!("iroh inbound device authentication rejected");
                                connection
                                    .close(VarInt::from_u32(1), b"device authentication failed");
                                return;
                            }
                        }
                    } else {
                        None
                    };
                    #[cfg(feature = "updates")]
                    let endpoint_id = connection.remote_id().to_string();
                    let certificate_expiry = certificate
                        .as_ref()
                        .zip(identity.as_ref())
                        .map(|(remote, local)| remote.not_after.min(local.not_after()));

                    loop {
                        let mut stream = match connection.accept_uni().await {
                            Ok(stream) => stream,
                            Err(err) => {
                                tracing::debug!(
                                    "iroh connection closed for inbound uni streams: {err}"
                                );
                                return;
                            }
                        };
                        let bytes = match stream.read_to_end(MAX_ENVELOPE_BYTES).await {
                            Ok(bytes) => bytes,
                            Err(err) => {
                                tracing::warn!("failed to read iroh inbound envelope: {err}");
                                continue;
                            }
                        };
                        if certificate_expiry
                            .is_some_and(|expiry| expiry <= crate::time::utc_now().timestamp())
                        {
                            connection.close(VarInt::from_u32(1), b"device certificate expired");
                            return;
                        }
                        let envelope = match serde_json::from_slice::<P2pTransportEnvelope>(&bytes)
                        {
                            Ok(envelope) => envelope,
                            Err(err) => {
                                tracing::warn!("failed to decode iroh inbound envelope: {err}");
                                continue;
                            }
                        };
                        let mut inbound = inbound.lock();
                        inbound.push(ReceivedIrohEnvelope {
                            envelope,
                            #[cfg(feature = "updates")]
                            endpoint_id: endpoint_id.clone(),
                            #[cfg(feature = "updates")]
                            user_ref: certificate
                                .as_ref()
                                .map(|cert| cert.user_ref.clone())
                                .unwrap_or_default(),
                            #[cfg(feature = "updates")]
                            device_key_ref: certificate
                                .as_ref()
                                .map(|cert| cert.device_key_ref.clone())
                                .unwrap_or_default(),
                        });
                        if inbound.len() > MAX_INBOUND_ENVELOPES {
                            let overflow = inbound.len() - MAX_INBOUND_ENVELOPES;
                            inbound.drain(0..overflow);
                        }
                    }
                });
            }
        })
    }
}

impl Default for IrohNativeP2pTransport {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl P2pTransport for IrohNativeP2pTransport {
    fn capability(&self) -> P2pTransportCapability {
        P2pTransportCapability::native_full()
    }

    fn endpoint_ticket(&self) -> Option<String> {
        self.endpoint_addr()
    }

    async fn start(&self, _identity: &P2pLocalIdentity) -> Result<()> {
        self.start_endpoint(Endpoint::builder(presets::N0)).await
    }

    async fn stop(&self) -> Result<()> {
        let endpoint = self.endpoint.lock().take();
        if let Some(endpoint) = endpoint {
            endpoint.close().await;
        }
        if let Some(task) = self.accept_task.lock().take() {
            task.abort();
        }
        Ok(())
    }

    async fn send_envelope(
        &self,
        peer: &P2pDevicePeer,
        envelope: P2pTransportEnvelope,
    ) -> Result<P2pDeliveryAck> {
        self.connect_peer(peer).await?.send(envelope).await
    }

    async fn drain_inbound_envelopes(&self) -> Result<Vec<P2pTransportEnvelope>> {
        Ok(IrohNativeP2pTransport::drain_inbound_envelopes(self))
    }
}

#[cfg(test)]
#[path = "iroh_native/relay_capture_tests.rs"]
mod relay_capture_tests;

impl IrohPeerConnection {
    /// Sends one envelope on the authenticated link and waits for QUIC stream receipt.
    pub(crate) async fn send(&self, envelope: P2pTransportEnvelope) -> Result<P2pDeliveryAck> {
        if self
            .certificate_expiry
            .is_some_and(|expiry| expiry <= crate::time::utc_now().timestamp())
        {
            return Err(SdkError::Auth("P2P device certificate expired".into()));
        }
        let trace_id = envelope.trace_id.clone();
        let bytes = serde_json::to_vec(&envelope).map_err(|e| {
            SdkError::Serialization(format!("failed to encode p2p transport envelope: {e}"))
        })?;
        let mut stream = self.connection.open_uni().await.map_err(|e| {
            SdkError::ConnectionError(format!("failed to open iroh send stream: {e}"))
        })?;
        stream.write_all(&bytes).await.map_err(|e| {
            SdkError::ConnectionError(format!("failed to write iroh envelope: {e}"))
        })?;
        stream.finish().map_err(|e| {
            SdkError::ConnectionError(format!("failed to finish iroh send stream: {e}"))
        })?;
        let rejected = timeout(DELIVERY_CONFIRM_TIMEOUT, stream.stopped())
            .await
            .map_err(|_| {
                SdkError::ConnectionError("timed out confirming iroh send stream delivery".into())
            })?
            .map_err(|e| {
                SdkError::ConnectionError(format!(
                    "failed to confirm iroh send stream delivery: {e}"
                ))
            })?;
        if rejected.is_some() {
            return Err(SdkError::ConnectionError(
                "iroh peer stopped the send stream".into(),
            ));
        }

        Ok(P2pDeliveryAck {
            trace_id,
            success: true,
        })
    }
}
