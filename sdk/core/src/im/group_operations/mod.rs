//! Durable, account-scoped group operations and retained canonical outcomes.
//!
//! Application hosts persist one operation UUID and keep using it while the result is unknown:
//!
//! ```no_run
//! # #[cfg(all(feature = "updates", not(target_arch = "wasm32")))]
//! # async fn enqueue(im: &mp_sdk_core::im::app_runtime::AppImSession, operation: uuid::Uuid) -> mp_sdk_core::SdkResult<()> {
//! im.queue_group_creation(operation, "项目讨论", &[9007199254740994]).await?;
//! let status = im.group_creation_status(operation).await?;
//! if let Some(mp_sdk_core::im::group_operations::GroupCreationStatus::Created(reference)) = status {
//!     assert!(reference.id > 0); // Fetch the current authorized view separately.
//! }
//! # Ok(()) }
//! ```

use im_protocol::protocol::ConversationRef;
mod creation;
pub use creation::create_basic_group;
mod info;
pub use info::{edit_basic_group_info, GroupInfoEdit};
mod membership;
pub use membership::{change_basic_group_membership, GroupMembershipChange};

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::NativeGroupOperations;

/// Durable local outcome of a stable group-creation operation.
#[derive(Debug, PartialEq)]
pub enum GroupCreationStatus {
    /// Original request is retained while its server outcome is unknown.
    Queued,
    /// The gateway confirmed the original canonical group reference.
    Created(ConversationRef),
    /// The gateway permanently denied this operation; this does not erase any earlier unknown commit.
    Rejected { code: i32 },
}

/// Durable local outcome of a stable group membership operation.
#[derive(Debug, PartialEq)]
pub enum GroupInvitationStatus {
    /// Original request bytes are retained while confirmation is unknown.
    Queued,
    /// The server confirmed the original outcome, independently of the current roster.
    Completed {
        /// Canonical group referenced by the operation.
        conversation: ConversationRef,
        /// Whether the original request changed the roster.
        changed: bool,
        /// Exact roster revision at the original commit.
        member_revision: i64,
    },
    /// A permanent public denial stopped replaying the operation.
    Rejected { code: i32 },
}

/// Durable local outcome of a stable group removal.
pub use GroupInvitationStatus as GroupRemovalStatus;

/// Durable local outcome of a stable administrator role change.
pub use GroupInvitationStatus as GroupRoleStatus;
