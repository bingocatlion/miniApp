//! Repository ports for the mp-platform IM extensions of the upstream tables (S4-C06/C07/C09/C14, P2-IM).
//!
//! * [`GroupMembershipRepository`]: member interval history (`group_member_period`), member revision and the
//!   201st-member chat -> channel cutover (`group_migration`, CutoverGroup, D5).
//! * [`MessageVisibilityRepository`]: per-user message hiding ("delete for me", `im_message_hidden`; user decision
//!   2026-10-27).
//!
//! Every method is keyed by the protocol `app_id`, which is bound to exactly one tenant (D2); PostgreSQL
//! implementations run inside `TenantTx` (ADR-0005/ADR-0020).

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::error::RepositoryError;

/// Group conversation addressed by membership operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroupPeer {
    /// Normal group (`ab_im.chats`).
    Chat(i64),
    /// Supergroup / broadcast (`ab_im.channels`).
    Channel(i64),
}

impl GroupPeer {
    /// `group_member_period.peer_type` value.
    pub fn peer_type(self) -> &'static str {
        match self {
            GroupPeer::Chat(_) => "chat",
            GroupPeer::Channel(_) => "channel",
        }
    }

    /// Chat or channel id.
    pub fn peer_id(self) -> i64 {
        match self {
            GroupPeer::Chat(id) | GroupPeer::Channel(id) => id,
        }
    }
}

/// One membership interval (`group_member_period`); `left_pts == None` while the member is joined.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberPeriod {
    pub peer: GroupPeer,
    pub user_id: i64,
    pub joined_pts: i64,
    pub left_pts: Option<i64>,
    /// `joined`, `left` or `banned`.
    pub state: String,
}

/// Result of a chat -> channel cutover (CutoverGroup).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupCutover {
    pub chat_id: i64,
    pub channel_id: i64,
    /// Last message id of the old (chat) route; fixed once.
    pub cut_message_id: i64,
    pub route_epoch: i32,
    /// Members copied into the channel.
    pub members: i64,
}

/// Member intervals, member revision and cutover of group conversations (S4-C06/C07).
#[async_trait]
pub trait GroupMembershipRepository: Send + Sync {
    /// Membership intervals of `user_id` in `peer`, oldest first.
    async fn member_periods(
        &self,
        app_id: i64,
        peer: GroupPeer,
        user_id: i64,
    ) -> Result<Vec<MemberPeriod>, RepositoryError>;

    /// History visibility: true when `pts` lies in one of the member's intervals (joined_pts < pts <= left_pts,
    /// open intervals unbounded).
    async fn is_visible_to_member(
        &self,
        app_id: i64,
        peer: GroupPeer,
        user_id: i64,
        pts: i64,
    ) -> Result<bool, RepositoryError>;

    /// CutoverGroup: moves a normal group to a new megagroup channel in one short metadata transaction
    /// (channel row, members copied, cutover pointers set once, group_migration `metadata_committed`).
    /// A chat that is already migrated is AlreadyExists (no repeated or automatic downgrade).
    async fn cutover_chat_to_channel(
        &self,
        app_id: i64,
        chat_id: i64,
    ) -> Result<GroupCutover, RepositoryError>;
}

/// Per-user hidden messages ("delete for me"): the message stays for every other participant.
#[async_trait]
pub trait MessageVisibilityRepository: Send + Sync {
    /// Hides messages (msg_uid) for `user_id`; idempotent. Returns the number of newly hidden messages.
    async fn hide_messages_for_user(
        &self,
        app_id: i64,
        user_id: i64,
        message_ids: Vec<Uuid>,
    ) -> Result<usize, RepositoryError>;

    /// Makes previously hidden messages visible again for `user_id`; returns the number of rows removed.
    async fn unhide_messages_for_user(
        &self,
        app_id: i64,
        user_id: i64,
        message_ids: Vec<Uuid>,
    ) -> Result<usize, RepositoryError>;

    /// The subset of `message_ids` hidden for `user_id` (history reads filter these out).
    async fn hidden_message_ids(
        &self,
        app_id: i64,
        user_id: i64,
        message_ids: Vec<Uuid>,
    ) -> Result<Vec<Uuid>, RepositoryError>;
}
