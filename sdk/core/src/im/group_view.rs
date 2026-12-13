//! Current, authorized basic-group views, independent of creation receipts and message positions.

use crate::{
    group_channel_session::SessionRpcTransport, wire2_config::EnvelopeSyncScope, SdkError,
    SdkResult,
};
use im_protocol::protocol::{
    chat, chat_admin_rights, chat_banned_rights, chat_full, chat_participant, chat_participants,
    messages_chat_full, ApiMethodId, ChatAdminRightsCtor, ChatBannedRightsCtor, ChatParticipant,
    ConversationKind, ConversationRef, MessagesGetFullChatRequest, MessagesGetFullChatResponse,
};
use im_protocol::wire2::control::MESSAGE_ENVELOPE_V2;
use prost::Message;

/// The current role explicitly returned for one group participant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupMemberRole {
    /// The group's unique creator.
    Creator,
    /// An administrator whose current rights come from the server.
    Admin,
    /// A regular member.
    Member,
}

/// A current participant, without inventing absent compatibility fields.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupMember {
    /// Complete protocol identity, never a JavaScript floating-point number.
    pub user_id: i64,
    /// Current server-reported role.
    pub role: GroupMemberRole,
    /// Actual wire inviter; creator constructors do not carry one.
    pub inviter_id: Option<i64>,
    /// Signed compatibility Unix seconds widened to i64; absent on creator constructors.
    pub joined_at_seconds: Option<i64>,
}

/// A fresh group snapshot authorized for its explicit application and caller.
#[derive(Clone, Debug, PartialEq)]
pub struct CurrentGroupView {
    /// Verified application owning the group.
    pub app_id: i64,
    /// Verified account for which the snapshot was requested.
    pub caller_id: i64,
    /// Canonical Chat reference, independent of any initial operation result.
    pub conversation: ConversationRef,
    /// Current stored title, preserved as text.
    pub title: String,
    /// Current description, as represented by the wire's required string.
    pub about: String,
    /// Signed compatibility creation seconds widened without substituting local time.
    pub created_at_seconds: i64,
    /// Explicit full-width metadata revision; not message PTS or state-resource rev.
    pub revision: i64,
    /// Explicit full-width member-set revision with its own counter domain.
    pub member_revision: i64,
    /// Current roster sorted by complete user ID.
    pub members: Vec<GroupMember>,
    /// Current role of caller_id, derived from the roster rather than a stale creation result.
    pub self_role: GroupMemberRole,
    /// Current caller's explicit wire administrator rights when present.
    pub admin_rights: Option<ChatAdminRightsCtor>,
    /// Current wire default restrictions when present.
    pub default_banned_rights: Option<ChatBannedRightsCtor>,
}

/// Fetches one current view on a matching authenticated v2 transport, without cache fallback.
pub async fn fetch_current_group(
    transport: &dyn SessionRpcTransport,
    group_id: i64,
) -> SdkResult<CurrentGroupView> {
    if group_id <= 0 {
        return Err(SdkError::InvalidInput("group id must be positive".into()));
    }
    let scope = verified_scope(transport)?;
    let outcome = transport
        .call_with_response(
            ApiMethodId::ApiMessagesGetfullchat as i32,
            MessagesGetFullChatRequest { chat_id: group_id }.encode_to_vec(),
        )
        .await;
    if verified_scope(transport)? != scope {
        return Err(unavailable());
    }
    let bytes = outcome?;
    let response = MessagesGetFullChatResponse::decode(bytes.as_slice()).map_err(|_| invalid())?;
    let view = project(response, &scope, group_id)?;
    tracing::debug!(
        app_id = view.app_id,
        members = view.members.len(),
        "read current group view"
    );
    Ok(view)
}

/// Reads only a negotiated, complete application/account/device identity before issuing a query.
fn verified_scope(transport: &dyn SessionRpcTransport) -> SdkResult<EnvelopeSyncScope> {
    let scope = transport.envelope_sync_scope().ok_or_else(unavailable)?;
    if !transport.has_negotiated_capability(MESSAGE_ENVELOPE_V2)
        || scope.validate(scope.app_id).is_err()
        || scope.account_user_id().is_none()
    {
        return Err(unavailable());
    }
    Ok(scope)
}

/// Extracts current wire values without consulting message positions or initial creation metadata.
fn project(
    response: MessagesGetFullChatResponse,
    scope: &EnvelopeSyncScope,
    group_id: i64,
) -> SdkResult<CurrentGroupView> {
    let caller_id = scope.account_user_id().ok_or_else(unavailable)?;
    let revision = response
        .revision
        .filter(|value| *value >= 0)
        .ok_or_else(invalid)?;
    let member_revision = response
        .member_revision
        .filter(|value| *value >= 0)
        .ok_or_else(invalid)?;
    let Some(messages_chat_full::Kind::MessagesChatFull(body)) =
        response.result.and_then(|value| value.kind)
    else {
        return Err(invalid());
    };
    let mut summaries = body.chats.into_iter().filter_map(|value| match value.kind {
        Some(chat::Kind::Chat(summary))
            if summary.id == group_id && summary.app_id == Some(scope.app_id) =>
        {
            Some(summary)
        }
        _ => None,
    });
    let summary = summaries.next().ok_or_else(invalid)?;
    if summaries.next().is_some()
        || summary.left == Some(true)
        || summary.deactivated == Some(true)
        || summary.migrated_to.is_some()
        || summary.title.trim().is_empty()
        || summary.title.chars().count() > 255
        || summary.title.contains('\0')
    {
        return Err(invalid());
    }
    let Some(chat_full::Kind::ChatFull(full)) = body.full_chat.and_then(|value| value.kind) else {
        return Err(invalid());
    };
    let Some(chat_participants::Kind::ChatParticipants(roster)) =
        full.participants.and_then(|value| value.kind)
    else {
        return Err(invalid());
    };
    if full.id != group_id
        || roster.chat_id != group_id
        || !(1..=200).contains(&roster.participants.len())
        || summary.participants_count != roster.participants.len() as i32
    {
        return Err(invalid());
    }
    let mut members = roster
        .participants
        .into_iter()
        .map(member)
        .collect::<SdkResult<Vec<_>>>()?;
    members.sort_unstable_by_key(|member| member.user_id);
    if members
        .iter()
        .any(|member| member.user_id <= 0 || member.inviter_id.is_some_and(|id| id <= 0))
        || members
            .windows(2)
            .any(|pair| pair[0].user_id == pair[1].user_id)
        || members
            .iter()
            .filter(|member| member.role == GroupMemberRole::Creator)
            .count()
            > 1
    {
        return Err(invalid());
    }
    let self_role = members
        .iter()
        .find(|member| member.user_id == caller_id)
        .ok_or_else(invalid)?
        .role;
    if summary.creator.unwrap_or(false) != (self_role == GroupMemberRole::Creator)
        || (self_role == GroupMemberRole::Member && summary.admin_rights.is_some())
    {
        return Err(invalid());
    }
    let admin_rights = summary
        .admin_rights
        .map(|rights| match rights.kind {
            Some(chat_admin_rights::Kind::ChatAdminRights(rights)) => Ok(rights),
            _ => Err(invalid()),
        })
        .transpose()?;
    let default_banned_rights = summary
        .default_banned_rights
        .map(|rights| match rights.kind {
            Some(chat_banned_rights::Kind::ChatBannedRights(rights)) => Ok(rights),
            _ => Err(invalid()),
        })
        .transpose()?;
    Ok(CurrentGroupView {
        app_id: scope.app_id,
        caller_id,
        conversation: ConversationRef {
            kind: ConversationKind::Chat as i32,
            id: full.id,
            user_lo: 0,
            user_hi: 0,
        },
        title: summary.title,
        about: full.about,
        created_at_seconds: i64::from(summary.date),
        revision,
        member_revision,
        members,
        self_role,
        admin_rights,
        default_banned_rights,
    })
}

/// Preserves role-specific wire fields; creators have no inviter or join date in this constructor.
fn member(value: ChatParticipant) -> SdkResult<GroupMember> {
    Ok(match value.kind {
        Some(chat_participant::Kind::ChatParticipantCreator(member)) => GroupMember {
            user_id: member.user_id,
            role: GroupMemberRole::Creator,
            inviter_id: None,
            joined_at_seconds: None,
        },
        Some(chat_participant::Kind::ChatParticipantAdmin(member)) => GroupMember {
            user_id: member.user_id,
            role: GroupMemberRole::Admin,
            inviter_id: Some(member.inviter_id),
            joined_at_seconds: Some(i64::from(member.date)),
        },
        Some(chat_participant::Kind::ChatParticipant(member)) => GroupMember {
            user_id: member.user_id,
            role: GroupMemberRole::Member,
            inviter_id: Some(member.inviter_id),
            joined_at_seconds: Some(i64::from(member.date)),
        },
        _ => return Err(invalid()),
    })
}

/// Does not reflect response bytes, group metadata or identities in malformed-response errors.
fn invalid() -> SdkError {
    SdkError::SerializationError("invalid current group view".into())
}

/// Uses one bounded error for an unavailable verified account binding.
fn unavailable() -> SdkError {
    SdkError::AuthenticationError("current group requires a verified Wire2 account".into())
}

#[cfg(test)]
mod tests;
