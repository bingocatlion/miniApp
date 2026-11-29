//! Platform storage adapter and IM peer registry interfaces.

#[cfg(feature = "diesel-backend")]
pub use mp_im::p2p::peer::postgres::DieselP2pPeerStore;
pub use mp_im::p2p::peer::{
    MemoryP2pPeerStore, P2pPeerError, P2pPeerRecord, P2pPeerResult, P2pPeerService, P2pPeerStore,
};
