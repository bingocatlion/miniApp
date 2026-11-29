//! Platform storage adapter and IM call interfaces.

#[cfg(feature = "diesel-backend")]
mod postgres;

pub(crate) use mp_im::p2p::call::{
    call_counterpart_devices, target_identity, CallTermination, P2pCallRelay,
};
pub use mp_im::p2p::call::{
    IssuedP2pCallIceServers, MemoryP2pCallStateStore, P2pCallCleanupRunSummary,
    P2pCallCleanupService, P2pCallCleanupStats, P2pCallCleanupWorker, P2pCallCleanupWorkerConfig,
    P2pCallCleanupWorkerReport, P2pCallError, P2pCallIceServerConfig, P2pCallResult,
    P2pCallService, P2pCallStateRecord, P2pCallStateStore,
};
#[cfg(feature = "diesel-backend")]
pub use postgres::DieselP2pCallStateStore;
