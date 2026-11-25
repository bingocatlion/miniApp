//! P2P mailbox fallback domain.

pub mod cleanup;
#[cfg(feature = "diesel-backend")]
pub mod diesel;
pub mod memory;
pub mod quota;
pub mod service;
pub mod traits;
pub mod types;
#[cfg(feature = "diesel-backend")]
mod worker;

pub use cleanup::P2pMailboxCleanupService;
#[cfg(feature = "diesel-backend")]
pub use diesel::DieselP2pMailboxStore;
pub use memory::MemoryP2pMailboxStore;
pub(crate) use quota::DEFAULT_MAILBOX_QUOTA_BYTES;
pub use quota::{P2pMailboxQuotaPolicy, P2pMailboxQuotaService};
pub use service::P2pMailboxService;
pub use traits::{P2pMailboxError, P2pMailboxStore};
pub use types::{P2pMailboxItem, P2pMailboxPullQuery, P2pMailboxState};
#[cfg(feature = "diesel-backend")]
pub use worker::P2pMailboxCleaner;
