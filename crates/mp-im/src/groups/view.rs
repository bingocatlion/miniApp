//! Shared projection for current group RPC and state snapshots.

use super::{info::CHANGE_INFO, CurrentGroup};
use crate::routing::chat_details::{
    build_full_chat_response, chat_summary, FullChatDetails, FullChatMember, FullChatMemberRole,
};
use im_protocol::protocol::{
    chat, chat_admin_rights, ChatAdminRights, ChatAdminRightsCtor, MessagesGetFullChatResponse,
    PeerNotifySettings,
};

/// Preserves exact current revisions while reusing the legacy result/role projection.
pub(crate) fn project_current_group(
    group: &CurrentGroup,
    app_id: i64,
    recipient: i64,
) -> Option<MessagesGetFullChatResponse> {
    let caller = group
        .members
        .iter()
        .find(|member| member.user_id == recipient)?;
    let mut summary = chat_summary(
        group.id,
        &group.title,
        group.members.len() as i32,
        group.created_at_seconds,
        group.revision,
    );
    if let Some(chat::Kind::Chat(chat)) = summary.kind.as_mut() {
        chat.creator = Some(recipient == group.creator_id);
        chat.left = Some(false);
        chat.deactivated = Some(false);
        chat.app_id = Some(app_id);
        chat.admin_rights = (caller.role == "admin").then(|| admin_rights(caller.admin_rights));
    }
    let members = group
        .members
        .iter()
        .map(|member| {
            let role = match member.role.as_str() {
                "creator" => FullChatMemberRole::Creator,
                "admin" => FullChatMemberRole::Admin,
                "member" => FullChatMemberRole::Member,
                _ => return None,
            };
            Some(FullChatMember {
                user_id: member.user_id,
                role,
                inviter_id: member.inviter_id,
                joined_at_seconds: member.joined_at_seconds,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let mut response = build_full_chat_response(
        FullChatDetails {
            id: group.id,
            creator_id: group.creator_id,
            about: group.about.as_deref().unwrap_or_default(),
            pts: group.member_revision,
        },
        summary,
        members,
        PeerNotifySettings::default(),
    );
    response.revision = Some(group.revision);
    response.member_revision = Some(group.member_revision);
    Some(response)
}

/// Projects only the caller's current administrator mask using the protocol's established flag bits.
pub(crate) fn admin_rights(bits: i64) -> ChatAdminRights {
    let flag = |bit: u32| Some(bits & (1_i64 << bit) != 0_i64);
    ChatAdminRights {
        kind: Some(chat_admin_rights::Kind::ChatAdminRights(
            ChatAdminRightsCtor {
                change_info: Some(bits & CHANGE_INFO != 0),
                post_messages: flag(1),
                edit_messages: flag(2),
                delete_messages: flag(3),
                ban_users: flag(4),
                invite_users: flag(5),
                pin_messages: flag(7),
                add_admins: flag(9),
                anonymous: flag(10),
                manage_call: flag(11),
                other: flag(12),
                manage_topics: flag(13),
                post_stories: flag(14),
                edit_stories: flag(15),
                delete_stories: flag(16),
                manage_direct_messages: flag(17),
            },
        )),
    }
}
