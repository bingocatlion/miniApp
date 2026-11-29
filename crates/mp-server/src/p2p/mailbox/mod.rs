//! Platform adapters for the IM crate's P2P mailbox.

#[cfg(feature = "diesel-backend")]
pub mod diesel;
#[cfg(feature = "diesel-backend")]
mod worker;

#[cfg(feature = "diesel-backend")]
pub use diesel::DieselP2pMailboxStore;
pub(crate) use mp_im::p2p::mailbox::DEFAULT_MAILBOX_QUOTA_BYTES;
pub use mp_im::p2p::mailbox::{
    cleanup, memory, quota, service, traits, types, MemoryP2pMailboxStore,
    P2pMailboxCleanupService, P2pMailboxError, P2pMailboxItem, P2pMailboxPullQuery,
    P2pMailboxQuotaPolicy, P2pMailboxQuotaService, P2pMailboxService, P2pMailboxState,
    P2pMailboxStore,
};
#[cfg(feature = "diesel-backend")]
pub use worker::P2pMailboxCleaner;
