use super::{service::P2pServerState, P2pTransportEnvelope};

/// SDK-visible P2P service event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum P2pEvent {
    /// The local service lifecycle state changed.
    StateChanged(P2pServerState),
    /// An encrypted inbound transport envelope is ready for dispatch.
    InboundEnvelope(P2pTransportEnvelope),
}
