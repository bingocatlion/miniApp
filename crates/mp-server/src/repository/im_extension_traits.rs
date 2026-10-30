//! Repository ports for the mp-platform IM extensions of the upstream tables (S4-C06/C07/C09/C14, P2-IM).
//!
//! * [`ContactRequestRepository`]: contact request flow on `ab_im.user_contacts` (state/source/revision, D10).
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

/// Contact relation state (`user_contacts.state`, catalog im_contact).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContactState {
    /// Requested by the owner, waiting for the contact's answer.
    Requested,
    /// Accepted (upstream importContacts rows are accepted).
    Accepted,
    /// Declined by the contact.
    Declined,
    /// Removed by the owner.
    Removed,
}

impl ContactState {
    /// Stored value of the state.
    pub fn as_str(self) -> &'static str {
        match self {
            ContactState::Requested => "requested",
            ContactState::Accepted => "accepted",
            ContactState::Declined => "declined",
            ContactState::Removed => "removed",
        }
    }

    /// Parses a stored value; unknown values are a serialization error (no silent fallback).
    pub fn parse(raw: &str) -> Result<Self, RepositoryError> {
        match raw {
            "requested" => Ok(ContactState::Requested),
            "accepted" => Ok(ContactState::Accepted),
            "declined" => Ok(ContactState::Declined),
            "removed" => Ok(ContactState::Removed),
            other => Err(RepositoryError::Serialization(format!(
                "unknown contact state {other}"
            ))),
        }
    }
}

/// Origin of a contact relation (`user_contacts.source`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContactSource {
    /// Created by IM APIs.
    Native,
    /// Mirrored from a host IM by the server bridge; read-only for native APIs.
    HostMirror,
}

impl ContactSource {
    /// Stored value of the source.
    pub fn as_str(self) -> &'static str {
        match self {
            ContactSource::Native => "native",
            ContactSource::HostMirror => "host_mirror",
        }
    }

    /// Parses a stored value.
    pub fn parse(raw: &str) -> Result<Self, RepositoryError> {
        match raw {
            "native" => Ok(ContactSource::Native),
            "host_mirror" => Ok(ContactSource::HostMirror),
            other => Err(RepositoryError::Serialization(format!(
                "unknown contact source {other}"
            ))),
        }
    }
}

/// One directed contact relation (owner -> contact).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactRelation {
    pub app_id: i64,
    pub owner_user_id: i64,
    pub contact_user_id: i64,
    pub state: ContactState,
    pub source: ContactSource,
    /// Bumped on every state change.
    pub revision: i64,
}

/// Contact request flow (im.AddContact / im.RespondContact, D10).
#[async_trait]
pub trait ContactRequestRepository: Send + Sync {
    /// `user_id` asks `contact_user_id` to become a contact: the relation becomes `requested` (unchanged when it is
    /// already requested or accepted). Host-mirror relations are read-only (Validation error).
    async fn request_contact(
        &self,
        app_id: i64,
        user_id: i64,
        contact_user_id: i64,
    ) -> Result<ContactRelation, RepositoryError>;

    /// `user_id` answers the pending request of `requester_user_id`. Accept makes the requester's relation
    /// `accepted` and adds the reverse accepted relation; decline makes it `declined`. No pending request is
    /// NotFound.
    async fn respond_contact(
        &self,
        app_id: i64,
        user_id: i64,
        requester_user_id: i64,
        accept: bool,
    ) -> Result<ContactRelation, RepositoryError>;

    /// Current relation owner -> contact, if any.
    async fn contact_relation(
        &self,
        app_id: i64,
        owner_user_id: i64,
        contact_user_id: i64,
    ) -> Result<Option<ContactRelation>, RepositoryError>;
}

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
