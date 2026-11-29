//! Encrypted P2P mailbox fallback and storage contracts.

pub mod cleanup;
pub mod memory;
#[cfg(feature = "postgres")]
pub mod postgres;
pub mod quota;
pub mod service;
pub mod traits;
pub mod types;

pub use cleanup::P2pMailboxCleanupService;
pub use memory::MemoryP2pMailboxStore;
pub use quota::{P2pMailboxQuotaPolicy, P2pMailboxQuotaService, DEFAULT_MAILBOX_QUOTA_BYTES};
pub use service::P2pMailboxService;
pub use traits::{P2pMailboxError, P2pMailboxStore};
pub use types::{P2pMailboxItem, P2pMailboxPullQuery, P2pMailboxState};
