//! Platform storage adapter and IM peer registry interfaces.

#[cfg(feature = "diesel-backend")]
mod postgres;

pub use mp_im::p2p::peer::{
    MemoryP2pPeerStore, P2pPeerError, P2pPeerRecord, P2pPeerResult, P2pPeerService, P2pPeerStore,
};
#[cfg(feature = "diesel-backend")]
pub use postgres::DieselP2pPeerStore;
