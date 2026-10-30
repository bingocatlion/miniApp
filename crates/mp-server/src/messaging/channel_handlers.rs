//! Channel (频道/超大群) RPC 处理器
//!
//! 实现设计文档 §7 频道核心方法，读扩散模型。
//! 所有 handler 遵循 im-protocol `RpcHandler` trait。

use std::cmp::Reverse;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use prost::Message;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    channel_admin_log_event, channel_admin_log_event_action, channel_participant,
    channels_admin_log_results, channels_channel_participant, chat, chat_admin_rights,
    chat_banned_rights, chat_full, input_channel, input_peer, input_user, messages_chat_full,
    messages_chats, messages_messages, peer, peer_notify_settings, photo, uk_message, user,
    ApiMethodId, ChannelAdminLogEvent, ChannelAdminLogEventAction,
    ChannelAdminLogEventActionChangeTitleCtor, ChannelAdminLogEventActionChangeUsernameCtor,
    ChannelAdminLogEventActionDeleteMessageCtor, ChannelAdminLogEventActionParticipantJoinCtor,
    ChannelAdminLogEventActionToggleAntiSpamCtor, ChannelAdminLogEventActionToggleForumCtor,
    ChannelAdminLogEventActionToggleInvitesCtor,
    ChannelAdminLogEventActionTogglePreHistoryHiddenCtor,
    ChannelAdminLogEventActionToggleSignaturesCtor, ChannelAdminLogEventActionToggleSlowModeCtor,
    ChannelAdminLogEventCtor, ChannelCtor, ChannelFullCtor, ChannelParticipant,
    ChannelParticipantAdminCtor, ChannelParticipantBannedCtor, ChannelParticipantCreatorCtor,
    ChannelParticipantCtor, ChannelsAdminLogResults, ChannelsAdminLogResultsCtor,
    ChannelsChannelParticipant, ChannelsChannelParticipantCtor, ChannelsGetAdminLogRequest,
    ChannelsGetAdminLogResponse, ChannelsGetFullChannelRequest, ChannelsGetFullChannelResponse,
    ChannelsGetParticipantRequest, ChannelsGetParticipantResponse, Chat, ChatAdminRights,
    ChatAdminRightsCtor, ChatBannedRights, ChatBannedRightsCtor, ChatFull, InputChannel, InputPeer,
    InputUser, MessagesChatFull, MessagesChatFullCtor, MessagesChats, MessagesChatsCtor,
    MessagesMessages, MessagesMessagesCtor, Peer, PeerChannelCtor, PeerNotifySettings,
    PeerNotifySettingsCtor, PeerUserCtor, Photo, PhotoEmptyCtor, UkMessage, User, UserEmptyCtor,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;

use crate::messaging::connection_manager::ConnectionManager;
#[cfg(test)]
use crate::messaging::protocol_id_allocator::CHANNEL_MIN_ID;
use crate::repository::chat_channel_entities::*;
use crate::repository::chat_channel_traits::*;
use crate::repository::traits::{MessageRepository, Pagination};
use crate::repository::{MessageEntity, RepositoryError};
use crate::services::billing_checker::BillingChecker;

const RIGHT_CHANGE_INFO: i64 = 1 << 0;
const RIGHT_EDIT_MESSAGES: i64 = 1 << 2;
const RIGHT_DELETE_MESSAGES: i64 = 1 << 3;
const RIGHT_BAN_USERS: i64 = 1 << 4;
const RIGHT_INVITE_USERS: i64 = 1 << 5;
const RIGHT_PIN_MESSAGES: i64 = 1 << 7;
const RIGHT_ADD_ADMINS: i64 = 1 << 9;

fn map_repository_error(err: RepositoryError) -> ProtocolError {
    match err {
        RepositoryError::NotFound(msg) => ProtocolError::RpcError {
            code: 404,
            message: msg,
        },
        RepositoryError::AlreadyExists(msg) => ProtocolError::RpcError {
            code: 409,
            message: msg,
        },
        RepositoryError::Validation(msg) => ProtocolError::RpcError {
            code: 400,
            message: msg,
        },
        other => ProtocolError::InternalError(other.to_string()),
    }
}

fn block_on_repo<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = Result<T, RepositoryError>> + Send,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| ProtocolError::InternalError(format!("runtime build failed: {}", e)))?;

        runtime.block_on(future).map_err(map_repository_error)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(ProtocolError::InternalError(
                "repo runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

/// 从 `InputChannel` oneof 中提取 channel_id (i64)
fn extract_channel_id(input: &InputChannel) -> Option<i64> {
    match input.kind.as_ref()? {
        input_channel::Kind::InputChannel(c) => Some(c.channel_id),
        input_channel::Kind::InputChannelFromMessage(c) => Some(c.channel_id),
        input_channel::Kind::InputExtendedChannel(c) => c.channel_id.parse::<i64>().ok(),
        _ => None,
    }
}

/// 从 `InputUser` 提取 user_id
fn extract_user_id(input: &InputUser) -> Option<i64> {
    match input.kind.as_ref()? {
        input_user::Kind::InputUser(u) => Some(u.user_id),
        input_user::Kind::InputUserFromMessage(u) => Some(u.user_id),
        input_user::Kind::InputExtendedUser(u) => u.user_id.parse::<i64>().ok(),
        input_user::Kind::InputUserSelf(_) => None,
        _ => None,
    }
}

/// 从 `InputPeer` 中提取 user_id（用于 channels.editBanned.participant）
fn extract_peer_user_id(input: &InputPeer) -> Option<i64> {
    match input.kind.as_ref()? {
        input_peer::Kind::InputPeerUser(u) => Some(u.user_id),
        input_peer::Kind::InputPeerUserFromMessage(u) => Some(u.user_id),
        input_peer::Kind::InputPeerExtendedUser(u) => u.user_id.parse::<i64>().ok(),
        _ => None,
    }
}

fn extract_channel_id_from_peer(peer: &InputPeer) -> Option<i64> {
    match peer.kind.as_ref()? {
        input_peer::Kind::InputPeerChannel(c) => Some(c.channel_id),
        input_peer::Kind::InputPeerChannelFromMessage(c) => Some(c.channel_id),
        input_peer::Kind::InputPeerExtendedChannel(c) => c.channel_id.parse::<i64>().ok(),
        _ => None,
    }
}

fn is_channel_admin(role: ChannelParticipantRole) -> bool {
    matches!(
        role,
        ChannelParticipantRole::Admin | ChannelParticipantRole::Creator
    )
}

fn i64_to_i32_saturating(value: i64) -> i32 {
    match i32::try_from(value) {
        Ok(v) => v,
        Err(_) if value.is_negative() => i32::MIN,
        Err(_) => i32::MAX,
    }
}

fn normalize_page_size(limit: i32) -> u32 {
    if limit <= 0 {
        20
    } else {
        (limit as u32).clamp(1, 100)
    }
}

fn decode_admin_rights(mask: i64) -> ChatAdminRights {
    let mut rights = ChatAdminRightsCtor::default();
    rights.change_info = Some((mask & RIGHT_CHANGE_INFO) != 0);
    rights.edit_messages = Some((mask & RIGHT_EDIT_MESSAGES) != 0);
    rights.delete_messages = Some((mask & RIGHT_DELETE_MESSAGES) != 0);
    rights.ban_users = Some((mask & RIGHT_BAN_USERS) != 0);
    rights.invite_users = Some((mask & RIGHT_INVITE_USERS) != 0);
    rights.pin_messages = Some((mask & RIGHT_PIN_MESSAGES) != 0);
    rights.add_admins = Some((mask & RIGHT_ADD_ADMINS) != 0);
    ChatAdminRights {
        kind: Some(chat_admin_rights::Kind::ChatAdminRights(rights)),
    }
}

fn decode_banned_rights(mask: i64, banned_until: Option<DateTime<Utc>>) -> ChatBannedRights {
    let mut rights = ChatBannedRightsCtor::default();
    rights.view_messages = Some((mask & (1 << 0)) != 0);
    rights.send_messages = Some((mask & (1 << 1)) != 0);
    rights.send_media = Some((mask & (1 << 2)) != 0);
    rights.send_stickers = Some((mask & (1 << 3)) != 0);
    rights.send_gifs = Some((mask & (1 << 4)) != 0);
    rights.send_games = Some((mask & (1 << 5)) != 0);
    rights.send_inline = Some((mask & (1 << 6)) != 0);
    rights.embed_links = Some((mask & (1 << 7)) != 0);
    rights.send_polls = Some((mask & (1 << 8)) != 0);
    rights.change_info = Some((mask & (1 << 10)) != 0);
    rights.invite_users = Some((mask & (1 << 15)) != 0);
    rights.pin_messages = Some((mask & (1 << 17)) != 0);
    rights.manage_topics = Some((mask & (1 << 18)) != 0);
    rights.until_date = banned_until
        .map(|value| value.timestamp() as i32)
        .unwrap_or_default();
    ChatBannedRights {
        kind: Some(chat_banned_rights::Kind::ChatBannedRights(rights)),
    }
}

fn to_protocol_channel_participant(
    participant: ChannelParticipantEntity,
    default_app_id: Option<i64>,
) -> ChannelParticipant {
    let date = i64_to_i32_saturating(participant.joined_at.timestamp());
    let kind = match participant.role {
        ChannelParticipantRole::Creator => {
            channel_participant::Kind::ChannelParticipantCreator(ChannelParticipantCreatorCtor {
                user_id: participant.user_id,
                admin_rights: Some(decode_admin_rights(participant.admin_rights)),
                rank: None,
            })
        }
        ChannelParticipantRole::Admin => {
            channel_participant::Kind::ChannelParticipantAdmin(ChannelParticipantAdminCtor {
                can_edit: Some(true),
                self_: Some(false),
                user_id: participant.user_id,
                inviter_id: participant.inviter_id,
                promoted_by: participant.inviter_id.unwrap_or(participant.user_id),
                date,
                admin_rights: Some(decode_admin_rights(participant.admin_rights)),
                rank: None,
            })
        }
        ChannelParticipantRole::Banned => {
            channel_participant::Kind::ChannelParticipantBanned(ChannelParticipantBannedCtor {
                left: Some(true),
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: participant.user_id,
                        app_id: default_app_id,
                    })),
                }),
                kicked_by: participant.inviter_id.unwrap_or(participant.user_id),
                date,
                banned_rights: Some(decode_banned_rights(
                    participant.banned_rights,
                    participant.banned_until,
                )),
            })
        }
        ChannelParticipantRole::Subscriber => {
            channel_participant::Kind::ChannelParticipant(ChannelParticipantCtor {
                user_id: participant.user_id,
                date,
                subscription_until_date: None,
            })
        }
    };

    ChannelParticipant { kind: Some(kind) }
}

fn default_peer_notify_settings() -> PeerNotifySettings {
    PeerNotifySettings {
        kind: Some(peer_notify_settings::Kind::PeerNotifySettings(
            PeerNotifySettingsCtor {
                show_previews: None,
                silent: None,
                mute_until: None,
                ios_sound: None,
                android_sound: None,
                other_sound: None,
                stories_muted: None,
                stories_hide_sender: None,
                stories_ios_sound: None,
                stories_android_sound: None,
                stories_other_sound: None,
            },
        )),
    }
}

fn channel_full_for_channel(channel: &ChannelEntity) -> ChatFull {
    ChatFull {
        kind: Some(chat_full::Kind::ChannelFull(ChannelFullCtor {
            can_view_participants: Some(true),
            can_set_username: Some(true),
            can_set_stickers: Some(false),
            hidden_prehistory: Some(false),
            can_set_location: Some(false),
            has_scheduled: Some(false),
            can_view_stats: Some(false),
            blocked: Some(false),
            can_delete_channel: Some(false),
            antispam: Some(channel.antispam_enabled),
            participants_hidden: Some(false),
            translations_disabled: Some(false),
            stories_pinned_available: Some(false),
            view_forum_as_messages: Some(false),
            restricted_sponsored: Some(false),
            can_view_revenue: Some(false),
            paid_media_allowed: Some(false),
            can_view_stars_revenue: Some(false),
            paid_reactions_available: Some(false),
            stargifts_available: Some(false),
            paid_messages_available: Some(false),
            id: channel.id,
            about: channel.about.clone().unwrap_or_default(),
            participants_count: Some(channel.participant_count.max(0)),
            admins_count: None,
            kicked_count: None,
            banned_count: None,
            online_count: None,
            read_inbox_max_id: 0,
            read_outbox_max_id: 0,
            unread_count: 0,
            chat_photo: Some(Photo {
                kind: Some(photo::Kind::PhotoEmpty(PhotoEmptyCtor { id: 0 })),
            }),
            notify_settings: Some(default_peer_notify_settings()),
            exported_invite: None,
            bot_info: vec![],
            migrated_from_chat_id: None,
            migrated_from_max_id: None,
            pinned_msg_id: None,
            stickerset: None,
            available_min_id: None,
            folder_id: None,
            linked_chat_id: None,
            location: None,
            slowmode_seconds: Some(channel.slowmode_seconds),
            slowmode_next_send_date: None,
            stats_dc: None,
            pts: i64_to_i32_saturating(channel.pts),
            call: None,
            ttl_period: None,
            pending_suggestions: vec![],
            groupcall_default_join_as: None,
            theme_emoticon: None,
            requests_pending: None,
            recent_requesters: vec![],
            default_send_as: None,
            available_reactions: None,
            reactions_limit: None,
            stories: None,
            wallpaper: None,
            boosts_applied: None,
            boosts_unrestrict: None,
            emojiset: None,
            bot_verification: None,
            stargifts_count: None,
            send_paid_messages_stars: None,
            main_tab: None,
        })),
    }
}

fn channel_participant_entity_for_user_for_app(
    channel: &ChannelEntity,
    app_id: i64,
    participant_repo: &Arc<dyn ChannelParticipantRepository>,
    participant_user_id: i64,
) -> ProtocolResult<Option<ChannelParticipantEntity>> {
    if participant_user_id == channel.creator_id {
        return Ok(Some(ChannelParticipantEntity {
            channel_id: channel.id,
            user_id: participant_user_id,
            role: ChannelParticipantRole::Creator,
            admin_rights: i64::MAX,
            banned_rights: 0,
            inviter_id: None,
            joined_at: channel.created_at,
            banned_until: None,
        }));
    }
    block_on_repo(participant_repo.get_for_app(app_id, channel.id, participant_user_id))
}

fn channel_matches_query(channel: &ChannelEntity, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }

    let lowered = query.to_ascii_lowercase();
    channel.title.to_ascii_lowercase().contains(&lowered)
        || channel
            .about
            .as_ref()
            .map(|about| about.to_ascii_lowercase().contains(&lowered))
            .unwrap_or(false)
        || channel
            .username
            .as_ref()
            .map(|username| username.to_ascii_lowercase().contains(&lowered))
            .unwrap_or(false)
}

fn channel_entity_to_chat(channel: &ChannelEntity) -> Chat {
    let mut ctor = ChannelCtor::default();
    ctor.id = channel.id;
    ctor.title = channel.title.clone();
    ctor.username = channel.username.clone();
    ctor.date = i64_to_i32_saturating(channel.created_at.timestamp());
    ctor.participants_count = Some(channel.participant_count);
    ctor.broadcast = Some(matches!(channel.channel_type, ChannelType::Broadcast));
    ctor.megagroup = Some(matches!(channel.channel_type, ChannelType::Megagroup));
    ctor.forum = Some(channel.forum_enabled);
    ctor.join_request = Some(channel.join_request_required);
    ctor.slowmode_enabled = Some(channel.slowmode_seconds > 0);

    Chat {
        kind: Some(chat::Kind::Channel(ctor)),
    }
}

fn messages_chats_response(channels: Vec<ChannelEntity>) -> MessagesChats {
    let mut ctor = MessagesChatsCtor::default();
    ctor.chats = channels.iter().map(channel_entity_to_chat).collect();
    MessagesChats {
        kind: Some(messages_chats::Kind::MessagesChats(ctor)),
    }
}

fn message_metadata_i64(message: &MessageEntity, key: &str) -> Option<i64> {
    message
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get(key))
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_u64().map(|raw| raw as i64))
                .or_else(|| value.as_str().and_then(|raw| raw.parse::<i64>().ok()))
        })
}

fn protocol_message_id_from_entity(message: &MessageEntity) -> i32 {
    if let Some(protocol_id) =
        message_metadata_i64(message, "protocol_message_id").filter(|value| *value > 0)
    {
        return i64_to_i32_saturating(protocol_id.max(1));
    }
    let mut hasher = DefaultHasher::new();
    message.id.hash(&mut hasher);
    let derived = (hasher.finish() & (i32::MAX as u64)) as i32;
    derived.max(1)
}

fn protocol_sender_peer_from_entity(
    message: &MessageEntity,
    default_app_id: Option<i64>,
) -> Option<Peer> {
    let sender_id =
        message_metadata_i64(message, "protocol_sender_id").filter(|value| *value > 0)?;
    Some(Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id: sender_id,
            app_id: default_app_id,
        })),
    })
}

fn require_channel_id(input: Option<&InputChannel>) -> ProtocolResult<i64> {
    input
        .and_then(extract_channel_id)
        .ok_or_else(|| ProtocolError::InternalError("invalid or missing channel".into()))
}

fn require_user_id(ctx: &RpcContext) -> ProtocolResult<i64> {
    ctx.user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))
}

fn normalize_optional_app_id(app_id: Option<i64>) -> Option<i64> {
    app_id.filter(|value| *value > 0)
}

fn normalized_context_app_id(context: &RpcContext) -> Option<i64> {
    normalize_optional_app_id(context.app_id())
}

#[cfg(test)]
fn required_context_app_id(context: &RpcContext) -> i64 {
    normalized_context_app_id(context).unwrap_or_else(crate::config::get_default_app_id)
}

fn get_channel_for_app_or_not_found(
    channel_repo: &Arc<dyn ChannelRepository>,
    app_id: i64,
    channel_id: i64,
) -> ProtocolResult<ChannelEntity> {
    let channel =
        block_on_repo(channel_repo.find_by_id_for_app(app_id, channel_id))?.ok_or_else(|| {
            ProtocolError::RpcError {
                code: 404,
                message: format!("channel {} not found", channel_id),
            }
        })?;

    if channel.deleted_at.is_some() {
        return Err(ProtocolError::RpcError {
            code: 404,
            message: format!("channel {} not found", channel_id),
        });
    }
    Ok(channel)
}

fn require_channel_permission_for_app(
    channel: &ChannelEntity,
    app_id: i64,
    caller_id: i64,
    participant_repo: &Arc<dyn ChannelParticipantRepository>,
    required_rights: i64,
) -> ProtocolResult<ChannelParticipantEntity> {
    if channel.creator_id == caller_id {
        return Ok(ChannelParticipantEntity {
            channel_id: channel.id,
            user_id: caller_id,
            role: ChannelParticipantRole::Creator,
            admin_rights: i64::MAX,
            banned_rights: 0,
            inviter_id: None,
            joined_at: Utc::now(),
            banned_until: None,
        });
    }

    let caller = block_on_repo(participant_repo.get_for_app(app_id, channel.id, caller_id))?
        .ok_or_else(|| {
            ProtocolError::AuthenticationFailed("caller is not channel participant".to_string())
        })?;

    if caller.role == ChannelParticipantRole::Banned {
        return Err(ProtocolError::AuthenticationFailed(
            "caller is banned from channel".to_string(),
        ));
    }

    if !is_channel_admin(caller.role) {
        return Err(ProtocolError::AuthenticationFailed(
            "insufficient channel permissions".to_string(),
        ));
    }

    if required_rights != 0 && (caller.admin_rights & required_rights) != required_rights {
        return Err(ProtocolError::AuthenticationFailed(
            "required channel admin right is missing".to_string(),
        ));
    }

    Ok(caller)
}

fn require_channel_member_for_app(
    channel: &ChannelEntity,
    app_id: i64,
    caller_id: i64,
    participant_repo: &Arc<dyn ChannelParticipantRepository>,
) -> ProtocolResult<()> {
    if channel.creator_id == caller_id {
        return Ok(());
    }

    if block_on_repo(participant_repo.is_member_for_app(app_id, channel.id, caller_id))? {
        Ok(())
    } else {
        Err(ProtocolError::AuthenticationFailed(
            "caller is not channel participant".to_string(),
        ))
    }
}

fn json_bool_value(data: Option<&serde_json::Value>, key: &str) -> bool {
    data.and_then(|value| value.get(key))
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

fn json_i32_value(data: Option<&serde_json::Value>, key: &str) -> i32 {
    data.and_then(|value| value.get(key))
        .and_then(|value| value.as_i64())
        .map(i64_to_i32_saturating)
        .unwrap_or(0)
}

fn json_string_value(data: Option<&serde_json::Value>, key: &str) -> String {
    data.and_then(|value| value.get(key))
        .and_then(|value| value.as_str())
        .map(|value| value.to_string())
        .unwrap_or_default()
}

fn build_admin_log_action(event: &AdminLogEventEntity) -> ChannelAdminLogEventAction {
    let data = event.action_data.as_ref();
    let kind = match event.action.as_str() {
        "channel.edit_title" => {
            channel_admin_log_event_action::Kind::ChannelAdminLogEventActionChangeTitle(
                ChannelAdminLogEventActionChangeTitleCtor {
                    prev_value: json_string_value(data, "before"),
                    new_value: json_string_value(data, "title"),
                },
            )
        }
        "channel.update_username"
        | "channel.toggle_username"
        | "channel.deactivate_all_usernames" => {
            channel_admin_log_event_action::Kind::ChannelAdminLogEventActionChangeUsername(
                ChannelAdminLogEventActionChangeUsernameCtor {
                    prev_value: json_string_value(data, "before"),
                    new_value: json_string_value(data, "after"),
                },
            )
        }
        "channel.toggle_join_request" => {
            channel_admin_log_event_action::Kind::ChannelAdminLogEventActionToggleInvites(
                ChannelAdminLogEventActionToggleInvitesCtor {
                    new_value: json_bool_value(data, "enabled"),
                },
            )
        }
        "channel.toggle_signatures" => {
            channel_admin_log_event_action::Kind::ChannelAdminLogEventActionToggleSignatures(
                ChannelAdminLogEventActionToggleSignaturesCtor {
                    new_value: json_bool_value(data, "signatures_enabled")
                        || json_bool_value(data, "profiles_enabled"),
                },
            )
        }
        "channel.toggle_prehistory_hidden" => {
            channel_admin_log_event_action::Kind::ChannelAdminLogEventActionTogglePreHistoryHidden(
                ChannelAdminLogEventActionTogglePreHistoryHiddenCtor {
                    new_value: json_bool_value(data, "enabled"),
                },
            )
        }
        "channel.toggle_slow_mode" => {
            channel_admin_log_event_action::Kind::ChannelAdminLogEventActionToggleSlowMode(
                ChannelAdminLogEventActionToggleSlowModeCtor {
                    prev_value: 0,
                    new_value: json_i32_value(data, "seconds"),
                },
            )
        }
        "channel.toggle_forum" => {
            channel_admin_log_event_action::Kind::ChannelAdminLogEventActionToggleForum(
                ChannelAdminLogEventActionToggleForumCtor {
                    new_value: json_bool_value(data, "enabled"),
                },
            )
        }
        "channel.toggle_antispam" => {
            channel_admin_log_event_action::Kind::ChannelAdminLogEventActionToggleAntiSpam(
                ChannelAdminLogEventActionToggleAntiSpamCtor {
                    new_value: json_bool_value(data, "enabled"),
                },
            )
        }
        "channel.delete_history" => {
            channel_admin_log_event_action::Kind::ChannelAdminLogEventActionDeleteMessage(
                ChannelAdminLogEventActionDeleteMessageCtor { message: None },
            )
        }
        _ => channel_admin_log_event_action::Kind::ChannelAdminLogEventActionParticipantJoin(
            ChannelAdminLogEventActionParticipantJoinCtor {},
        ),
    };

    ChannelAdminLogEventAction { kind: Some(kind) }
}

/// Rejects creation until Channel state can be committed and synchronized atomically.
pub struct CreateChannelHandler;

impl RpcHandler for CreateChannelHandler {
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::RpcError {
            code: 501,
            message: "channels.createChannel not implemented".to_string(),
        })
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiChannelsCreatechannel as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Rejects membership mutations until membership, count, and delivery are atomic.
struct ChannelMembershipNotImplementedHandler {
    method_id: i32,
    method_name: &'static str,
}

impl RpcHandler for ChannelMembershipNotImplementedHandler {
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::RpcError {
            code: 501,
            message: format!("{} not implemented", self.method_name),
        })
    }

    fn method_id(&self) -> i32 {
        self.method_id
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct GetParticipantHandler {
    channel_repo: Arc<dyn ChannelRepository>,
    participant_repo: Arc<dyn ChannelParticipantRepository>,
}

impl GetParticipantHandler {
    pub fn new(
        channel_repo: Arc<dyn ChannelRepository>,
        participant_repo: Arc<dyn ChannelParticipantRepository>,
    ) -> Self {
        Self {
            channel_repo,
            participant_repo,
        }
    }
}

impl RpcHandler for GetParticipantHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = normalized_context_app_id(context).ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "positive app_id is required for channels.getParticipant".to_string(),
        })?;

        let req = ChannelsGetParticipantRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let channel_id = require_channel_id(req.channel.as_ref())?;
        let participant_user_id = req
            .participant
            .as_ref()
            .and_then(extract_peer_user_id)
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "participant user peer is required".to_string(),
            })?;

        let channel = get_channel_for_app_or_not_found(&self.channel_repo, app_id, channel_id)?;
        require_channel_member_for_app(&channel, app_id, caller_id, &self.participant_repo)?;

        let participant = channel_participant_entity_for_user_for_app(
            &channel,
            app_id,
            &self.participant_repo,
            participant_user_id,
        )?
        .ok_or_else(|| ProtocolError::RpcError {
            code: 404,
            message: format!(
                "participant {} not found in channel {}",
                participant_user_id, channel_id
            ),
        })?;

        let resp = ChannelsGetParticipantResponse {
            result: Some(ChannelsChannelParticipant {
                kind: Some(
                    channels_channel_participant::Kind::ChannelsChannelParticipant(
                        ChannelsChannelParticipantCtor {
                            participant: Some(to_protocol_channel_participant(
                                participant,
                                Some(app_id),
                            )),
                            chats: vec![channel_entity_to_chat(&channel)],
                            users: vec![User {
                                kind: Some(user::Kind::UserEmpty(UserEmptyCtor {
                                    id: participant_user_id,
                                })),
                            }],
                        },
                    ),
                ),
            }),
        };
        Ok(resp.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiChannelsGetparticipant as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct GetFullChannelHandler {
    channel_repo: Arc<dyn ChannelRepository>,
    participant_repo: Arc<dyn ChannelParticipantRepository>,
}

impl GetFullChannelHandler {
    pub fn new(
        channel_repo: Arc<dyn ChannelRepository>,
        participant_repo: Arc<dyn ChannelParticipantRepository>,
    ) -> Self {
        Self {
            channel_repo,
            participant_repo,
        }
    }
}

impl RpcHandler for GetFullChannelHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = normalized_context_app_id(context).ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "positive app_id is required for channels.getFullChannel".to_string(),
        })?;

        let req = ChannelsGetFullChannelRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let channel_id = require_channel_id(req.channel.as_ref())?;
        let channel = get_channel_for_app_or_not_found(&self.channel_repo, app_id, channel_id)?;
        require_channel_member_for_app(&channel, app_id, caller_id, &self.participant_repo)?;

        let resp = ChannelsGetFullChannelResponse {
            result: Some(MessagesChatFull {
                kind: Some(messages_chat_full::Kind::MessagesChatFull(
                    MessagesChatFullCtor {
                        full_chat: Some(channel_full_for_channel(&channel)),
                        chats: vec![channel_entity_to_chat(&channel)],
                        users: vec![],
                    },
                )),
            }),
        };
        Ok(resp.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiChannelsGetfullchannel as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

use super::gateway::method_registry::{MethodMeta, MethodRegistry};

struct ChannelNotImplementedHandler {
    method_id: i32,
    method_name: &'static str,
}

impl ChannelNotImplementedHandler {
    fn new(method_id: i32, method_name: &'static str) -> Self {
        Self {
            method_id,
            method_name,
        }
    }
}

impl RpcHandler for ChannelNotImplementedHandler {
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::RpcError {
            code: 501,
            message: format!("{} not implemented", self.method_name),
        })
    }

    fn method_id(&self) -> i32 {
        self.method_id
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub fn register_channel_handlers(
    registry: &mut MethodRegistry,
    channel_repo: Arc<dyn ChannelRepository>,
    participant_repo: Arc<dyn ChannelParticipantRepository>,
    message_repo: Arc<dyn MessageRepository>,
    _join_request_repo: Arc<dyn JoinRequestRepository>,
    _forum_topic_repo: Arc<dyn ForumTopicRepository>,
    _connection_manager: Arc<ConnectionManager>,
    admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
    _billing_checker: Arc<dyn BillingChecker>,
) {
    let methods: Vec<(MethodMeta, Box<dyn RpcHandler>)> = vec![
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsGetchannels as i32,
                name: "channels.getChannels".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsGetchannels as i32,
                "channels.getChannels",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsGetparticipants as i32,
                name: "channels.getParticipants".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsGetparticipants as i32,
                "channels.getParticipants",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsGetmessages as i32,
                name: "channels.getMessages".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsGetmessages as i32,
                "channels.getMessages",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsGetparticipant as i32,
                name: "channels.getParticipant".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(GetParticipantHandler::new(
                channel_repo.clone(),
                participant_repo.clone(),
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsGetfullchannel as i32,
                name: "channels.getFullChannel".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(GetFullChannelHandler::new(
                channel_repo.clone(),
                participant_repo.clone(),
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsCreatechannel as i32,
                name: "channels.createChannel".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(CreateChannelHandler),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsJoinchannel as i32,
                name: "channels.joinChannel".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelMembershipNotImplementedHandler {
                method_id: ApiMethodId::ApiChannelsJoinchannel as i32,
                method_name: "channels.joinChannel",
            }),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsLeavechannel as i32,
                name: "channels.leaveChannel".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelMembershipNotImplementedHandler {
                method_id: ApiMethodId::ApiChannelsLeavechannel as i32,
                method_name: "channels.leaveChannel",
            }),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsEditadmin as i32,
                name: "channels.editAdmin".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsEditadmin as i32,
                "channels.editAdmin",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsEditbanned as i32,
                name: "channels.editBanned".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsEditbanned as i32,
                "channels.editBanned",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsEditcreator as i32,
                name: "channels.editCreator".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsEditcreator as i32,
                "channels.editCreator",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsEdittitle as i32,
                name: "channels.editTitle".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsEdittitle as i32,
                "channels.editTitle",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsEditphoto as i32,
                name: "channels.editPhoto".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsEditphoto as i32,
                "channels.editPhoto",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsEditlocation as i32,
                name: "channels.editLocation".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsEditlocation as i32,
                "channels.editLocation",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsCheckusername as i32,
                name: "channels.checkUsername".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsCheckusername as i32,
                "channels.checkUsername",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsUpdateusername as i32,
                name: "channels.updateUsername".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsUpdateusername as i32,
                "channels.updateUsername",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsToggleusername as i32,
                name: "channels.toggleUsername".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsToggleusername as i32,
                "channels.toggleUsername",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsDeactivateallusernames as i32,
                name: "channels.deactivateAllUsernames".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsDeactivateallusernames as i32,
                "channels.deactivateAllUsernames",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsReorderusernames as i32,
                name: "channels.reorderUsernames".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsReorderusernames as i32,
                "channels.reorderUsernames",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsConverttogigagroup as i32,
                name: "channels.convertToGigagroup".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsConverttogigagroup as i32,
                "channels.convertToGigagroup",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsDeletechannel as i32,
                name: "channels.deleteChannel".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsDeletechannel as i32,
                "channels.deleteChannel",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsToggleslowmode as i32,
                name: "channels.toggleSlowMode".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsToggleslowmode as i32,
                "channels.toggleSlowMode",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsToggleforum as i32,
                name: "channels.toggleForum".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsToggleforum as i32,
                "channels.toggleForum",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsTogglesignatures as i32,
                name: "channels.toggleSignatures".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsTogglesignatures as i32,
                "channels.toggleSignatures",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsToggleprehistoryhidden as i32,
                name: "channels.togglePreHistoryHidden".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsToggleprehistoryhidden as i32,
                "channels.togglePreHistoryHidden",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsToggleantispam as i32,
                name: "channels.toggleAntiSpam".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsToggleantispam as i32,
                "channels.toggleAntiSpam",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsSetstickers as i32,
                name: "channels.setStickers".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsSetstickers as i32,
                "channels.setStickers",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsSetemojistickers as i32,
                name: "channels.setEmojiStickers".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsSetemojistickers as i32,
                "channels.setEmojiStickers",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsRestrictsponsoredmessages as i32,
                name: "channels.restrictSponsoredMessages".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsRestrictsponsoredmessages as i32,
                "channels.restrictSponsoredMessages",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsSetbooststounblockrestrictions as i32,
                name: "channels.setBoostsToUnblockRestrictions".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsSetbooststounblockrestrictions as i32,
                "channels.setBoostsToUnblockRestrictions",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsDeletehistory as i32,
                name: "channels.deleteHistory".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsDeletehistory as i32,
                "channels.deleteHistory",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsDeleteparticipanthistory as i32,
                name: "channels.deleteParticipantHistory".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsDeleteparticipanthistory as i32,
                "channels.deleteParticipantHistory",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsGetadminlog as i32,
                name: "channels.getAdminLog".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsGetadminlog as i32,
                "channels.getAdminLog",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsExportmessagelink as i32,
                name: "channels.exportMessageLink".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsExportmessagelink as i32,
                "channels.exportMessageLink",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsGetadminedpublicchannels as i32,
                name: "channels.getAdminedPublicChannels".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsGetadminedpublicchannels as i32,
                "channels.getAdminedPublicChannels",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsGetleftchannels as i32,
                name: "channels.getLeftChannels".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsGetleftchannels as i32,
                "channels.getLeftChannels",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsGetgroupsfordiscussion as i32,
                name: "channels.getGroupsForDiscussion".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsGetgroupsfordiscussion as i32,
                "channels.getGroupsForDiscussion",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsSetdiscussiongroup as i32,
                name: "channels.setDiscussionGroup".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsSetdiscussiongroup as i32,
                "channels.setDiscussionGroup",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsGetchannelrecommendations as i32,
                name: "channels.getChannelRecommendations".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsGetchannelrecommendations as i32,
                "channels.getChannelRecommendations",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsGetinactivechannels as i32,
                name: "channels.getInactiveChannels".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsGetinactivechannels as i32,
                "channels.getInactiveChannels",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsGetsendas as i32,
                name: "channels.getSendAs".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsGetsendas as i32,
                "channels.getSendAs",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsGetmessageauthor as i32,
                name: "channels.getMessageAuthor".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsGetmessageauthor as i32,
                "channels.getMessageAuthor",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsReportspam as i32,
                name: "channels.reportSpam".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsReportspam as i32,
                "channels.reportSpam",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsReportantispamfalsepositive as i32,
                name: "channels.reportAntiSpamFalsePositive".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsReportantispamfalsepositive as i32,
                "channels.reportAntiSpamFalsePositive",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsTogglejoinrequest as i32,
                name: "channels.toggleJoinRequest".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsTogglejoinrequest as i32,
                "channels.toggleJoinRequest",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsTogglejointosend as i32,
                name: "channels.toggleJoinToSend".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsTogglejointosend as i32,
                "channels.toggleJoinToSend",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsToggleparticipantshidden as i32,
                name: "channels.toggleParticipantsHidden".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsToggleparticipantshidden as i32,
                "channels.toggleParticipantsHidden",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsToggleviewforumasmessages as i32,
                name: "channels.toggleViewForumAsMessages".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsToggleviewforumasmessages as i32,
                "channels.toggleViewForumAsMessages",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsUpdatecolor as i32,
                name: "channels.updateColor".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsUpdatecolor as i32,
                "channels.updateColor",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsUpdateemojistatus as i32,
                name: "channels.updateEmojiStatus".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsUpdateemojistatus as i32,
                "channels.updateEmojiStatus",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsUpdatepaidmessagesprice as i32,
                name: "channels.updatePaidMessagesPrice".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsUpdatepaidmessagesprice as i32,
                "channels.updatePaidMessagesPrice",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsChecksearchpostsflood as i32,
                name: "channels.checkSearchPostsFlood".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsChecksearchpostsflood as i32,
                "channels.checkSearchPostsFlood",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsSetmainprofiletab as i32,
                name: "channels.setMainProfileTab".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsSetmainprofiletab as i32,
                "channels.setMainProfileTab",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsToggleautotranslation as i32,
                name: "channels.toggleAutoTranslation".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsToggleautotranslation as i32,
                "channels.toggleAutoTranslation",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesHidechatjoinrequest as i32,
                name: "messages.hideChatJoinRequest".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiMessagesHidechatjoinrequest as i32,
                "messages.hideChatJoinRequest",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesHideallchatjoinrequests as i32,
                name: "messages.hideAllChatJoinRequests".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiMessagesHideallchatjoinrequests as i32,
                "messages.hideAllChatJoinRequests",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesSearch as i32,
                name: "messages.search".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiMessagesSearch as i32,
                "messages.search",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesGetforumtopics as i32,
                name: "messages.getForumTopics".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiMessagesGetforumtopics as i32,
                "messages.getForumTopics",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesGetforumtopicsbyid as i32,
                name: "messages.getForumTopicsByID".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiMessagesGetforumtopicsbyid as i32,
                "messages.getForumTopicsByID",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsSearchposts as i32,
                name: "channels.searchPosts".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsSearchposts as i32,
                "channels.searchPosts",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesCreateforumtopic as i32,
                name: "messages.createForumTopic".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiMessagesCreateforumtopic as i32,
                "messages.createForumTopic",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesEditforumtopic as i32,
                name: "messages.editForumTopic".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiMessagesEditforumtopic as i32,
                "messages.editForumTopic",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesUpdatepinnedforumtopic as i32,
                name: "messages.updatePinnedForumTopic".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiMessagesUpdatepinnedforumtopic as i32,
                "messages.updatePinnedForumTopic",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesDeletetopichistory as i32,
                name: "messages.deleteTopicHistory".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiMessagesDeletetopichistory as i32,
                "messages.deleteTopicHistory",
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiChannelsInvitetochannel as i32,
                name: "channels.inviteToChannel".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(
                ApiMethodId::ApiChannelsInvitetochannel as i32,
                "channels.inviteToChannel",
            )),
        ),
    ];

    for (meta, handler) in methods {
        registry.register(meta, handler);
    }

    let not_implemented_methods: Vec<(i32, &'static str, bool)> = vec![];

    for (method_id, method_name, mutating) in not_implemented_methods {
        registry.register(
            MethodMeta {
                method_id,
                name: method_name.to_string(),
                mutating,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ChannelNotImplementedHandler::new(method_id, method_name)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Mutex;

    use crate::repository::mock_message_repository::MockMessageRepository;
    use crate::repository::traits::{MessageRepository, PagedResult, Pagination};
    use crate::repository::NewMessageEntity;
    use chrono::Utc;
    use im_protocol::protocol::{
        channel_participant, channel_participants_filter, channels_admin_log_results,
        channels_channel_participant, channels_channel_participants, chat_full, messages_chat_full,
        ChannelsExportMessageLinkRequest, ChannelsExportMessageLinkResponse,
        ChannelsGetAdminLogRequest, ChannelsGetAdminLogResponse, ChannelsGetFullChannelRequest,
        ChannelsGetFullChannelResponse, ChannelsGetParticipantRequest,
        ChannelsGetParticipantResponse, InputChannelCtor, InputMessagesFilterEmptyCtor,
        InputPeerChannelCtor, InputPeerUserCtor, InputUserCtor, MessagesFilter,
    };

    struct TestChannelRepo {
        channels: Mutex<HashMap<i64, ChannelEntity>>,
        channels_by_app: Mutex<HashMap<(i64, i64), ChannelEntity>>,
        next_id: AtomicI64,
    }

    impl Default for TestChannelRepo {
        fn default() -> Self {
            Self::with_next_id(CHANNEL_MIN_ID)
        }
    }

    impl TestChannelRepo {
        fn with_app_channels(channels: Vec<(i64, ChannelEntity)>) -> Self {
            let mut by_app = HashMap::new();
            let mut max_id = 0_i64;
            for (app_id, channel) in channels {
                max_id = max_id.max(channel.id);
                by_app.insert((app_id, channel.id), channel);
            }
            Self {
                channels: Mutex::new(HashMap::new()),
                channels_by_app: Mutex::new(by_app),
                next_id: AtomicI64::new(max_id.saturating_add(1)),
            }
        }

        fn with_next_id(next_id: i64) -> Self {
            Self {
                channels: Mutex::new(HashMap::new()),
                channels_by_app: Mutex::new(HashMap::new()),
                next_id: AtomicI64::new(next_id),
            }
        }
    }

    #[async_trait::async_trait]
    impl ChannelRepository for TestChannelRepo {
        async fn find_by_id(&self, id: i64) -> Result<Option<ChannelEntity>, RepositoryError> {
            let guard = self
                .channels
                .lock()
                .map_err(|_| RepositoryError::Internal("channel repo lock poisoned".to_string()))?;
            Ok(guard.get(&id).cloned())
        }

        async fn find_by_id_for_app(
            &self,
            app_id: i64,
            id: i64,
        ) -> Result<Option<ChannelEntity>, RepositoryError> {
            if app_id <= 0 || id <= 0 {
                return Ok(None);
            }
            let guard = self.channels_by_app.lock().map_err(|_| {
                RepositoryError::Internal("channel repo app scope lock poisoned".to_string())
            })?;
            Ok(guard.get(&(app_id, id)).cloned())
        }

        async fn list_by_ids_for_app(
            &self,
            app_id: i64,
            ids: &[i64],
        ) -> Result<Vec<ChannelEntity>, RepositoryError> {
            if app_id <= 0 {
                return Ok(Vec::new());
            }
            let guard = self.channels_by_app.lock().map_err(|_| {
                RepositoryError::Internal("channel repo app scope lock poisoned".to_string())
            })?;
            let mut seen = std::collections::HashSet::new();
            Ok(ids
                .iter()
                .filter(|id| seen.insert(**id))
                .filter_map(|id| guard.get(&(app_id, *id)).cloned())
                .collect())
        }

        async fn list_by_creator_for_app(
            &self,
            app_id: i64,
            creator_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
            let guard = self.channels_by_app.lock().map_err(|_| {
                RepositoryError::Internal("channel repo app scope lock poisoned".to_string())
            })?;
            let mut items = guard
                .iter()
                .filter(|((stored_app_id, _), channel)| {
                    *stored_app_id == app_id
                        && channel.creator_id == creator_id
                        && channel.deleted_at.is_none()
                })
                .map(|(_, channel)| channel.clone())
                .collect::<Vec<_>>();
            items.sort_by(|left, right| {
                right
                    .updated_at
                    .cmp(&left.updated_at)
                    .then(right.id.cmp(&left.id))
            });
            let total = items.len() as i64;
            let page = pagination.page.max(1);
            let page_size = pagination.page_size.max(1);
            let start = ((page - 1) * page_size) as usize;
            Ok(PagedResult {
                items: items
                    .into_iter()
                    .skip(start)
                    .take(page_size as usize)
                    .collect(),
                total,
                page,
                page_size,
            })
        }

        async fn list_for_app(
            &self,
            app_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
            if app_id <= 0 {
                return Ok(PagedResult::new(Vec::new(), 0, &pagination));
            }
            let guard = self.channels_by_app.lock().map_err(|_| {
                RepositoryError::Internal("channel repo app scope lock poisoned".to_string())
            })?;
            let mut items = guard
                .iter()
                .filter(|((stored_app_id, _), channel)| {
                    *stored_app_id == app_id && channel.deleted_at.is_none()
                })
                .map(|(_, channel)| channel.clone())
                .collect::<Vec<_>>();
            items.sort_by(|left, right| {
                right
                    .updated_at
                    .cmp(&left.updated_at)
                    .then(right.id.cmp(&left.id))
            });
            let total = items.len() as i64;
            let page = pagination.page.max(1);
            let page_size = pagination.page_size.max(1);
            let start = ((page - 1) * page_size) as usize;
            Ok(PagedResult {
                items: items
                    .into_iter()
                    .skip(start)
                    .take(page_size as usize)
                    .collect(),
                total,
                page,
                page_size,
            })
        }

        async fn list_by_ids(&self, ids: &[i64]) -> Result<Vec<ChannelEntity>, RepositoryError> {
            let guard = self
                .channels
                .lock()
                .map_err(|_| RepositoryError::Internal("channel repo lock poisoned".to_string()))?;
            let mut seen_ids = std::collections::HashSet::new();
            let mut items = Vec::new();
            for id in ids {
                if !seen_ids.insert(*id) {
                    continue;
                }
                if let Some(channel) = guard.get(id) {
                    if channel.deleted_at.is_none() {
                        items.push(channel.clone());
                    }
                }
            }
            Ok(items)
        }

        async fn find_by_username(
            &self,
            username: &str,
        ) -> Result<Option<ChannelEntity>, RepositoryError> {
            let guard = self
                .channels
                .lock()
                .map_err(|_| RepositoryError::Internal("channel repo lock poisoned".to_string()))?;
            Ok(guard
                .values()
                .find(|channel| {
                    channel
                        .username
                        .as_ref()
                        .map(|value| value.eq_ignore_ascii_case(username))
                        .unwrap_or(false)
                })
                .cloned())
        }

        async fn create(
            &self,
            channel: NewChannelEntity,
        ) -> Result<ChannelEntity, RepositoryError> {
            let mut guard = self
                .channels
                .lock()
                .map_err(|_| RepositoryError::Internal("channel repo lock poisoned".to_string()))?;
            let now = Utc::now();
            let id = self.next_id.fetch_add(1, Ordering::SeqCst);
            let entity = ChannelEntity {
                id,
                title: channel.title,
                channel_type: channel.channel_type,
                username: channel.username,
                photo_id: None,
                about: channel.about,
                creator_id: channel.creator_id,
                participant_count: 0,
                pts: 1,
                slowmode_seconds: 0,
                forum_enabled: false,
                antispam_enabled: false,
                join_request_required: false,
                invite_link: None,
                admin_rights_default: 0,
                banned_rights_default: 0,
                created_at: now,
                updated_at: now,
                deleted_at: None,
            };
            guard.insert(id, entity.clone());
            Ok(entity)
        }

        async fn update(
            &self,
            id: i64,
            update: UpdateChannelEntity,
        ) -> Result<ChannelEntity, RepositoryError> {
            let mut guard = self
                .channels
                .lock()
                .map_err(|_| RepositoryError::Internal("channel repo lock poisoned".to_string()))?;
            let channel = guard
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound(format!("channel {} not found", id)))?;
            if let Some(title) = update.title {
                channel.title = title;
            }
            if let Some(creator_id) = update.creator_id {
                channel.creator_id = creator_id;
            }
            if let Some(channel_type) = update.channel_type {
                channel.channel_type = channel_type;
            }
            if update.clear_username.unwrap_or(false) {
                channel.username = None;
            }
            if let Some(username) = update.username {
                channel.username = Some(username);
            }
            if let Some(photo_id) = update.photo_id {
                channel.photo_id = Some(photo_id);
            }
            if let Some(about) = update.about {
                channel.about = Some(about);
            }
            if let Some(seconds) = update.slowmode_seconds {
                channel.slowmode_seconds = seconds;
            }
            if let Some(enabled) = update.forum_enabled {
                channel.forum_enabled = enabled;
            }
            if let Some(enabled) = update.antispam_enabled {
                channel.antispam_enabled = enabled;
            }
            if let Some(enabled) = update.join_request_required {
                channel.join_request_required = enabled;
            }
            if let Some(rights) = update.admin_rights_default {
                channel.admin_rights_default = rights;
            }
            if let Some(rights) = update.banned_rights_default {
                channel.banned_rights_default = rights;
            }
            channel.updated_at = Utc::now();
            Ok(channel.clone())
        }

        async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
            let mut guard = self
                .channels
                .lock()
                .map_err(|_| RepositoryError::Internal("channel repo lock poisoned".to_string()))?;
            let channel = guard
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound(format!("channel {} not found", id)))?;
            channel.deleted_at = Some(Utc::now());
            Ok(())
        }

        async fn username_exists(&self, _username: &str) -> Result<bool, RepositoryError> {
            Ok(false)
        }

        async fn increment_pts(&self, channel_id: i64) -> Result<i64, RepositoryError> {
            let mut guard = self
                .channels
                .lock()
                .map_err(|_| RepositoryError::Internal("channel repo lock poisoned".to_string()))?;
            let channel = guard.get_mut(&channel_id).ok_or_else(|| {
                RepositoryError::NotFound(format!("channel {} not found", channel_id))
            })?;
            channel.pts += 1;
            Ok(channel.pts)
        }

        async fn update_participant_count(
            &self,
            channel_id: i64,
            delta: i32,
        ) -> Result<i32, RepositoryError> {
            let mut guard = self
                .channels
                .lock()
                .map_err(|_| RepositoryError::Internal("channel repo lock poisoned".to_string()))?;
            let channel = guard.get_mut(&channel_id).ok_or_else(|| {
                RepositoryError::NotFound(format!("channel {} not found", channel_id))
            })?;
            channel.participant_count = channel.participant_count.saturating_add(delta);
            Ok(channel.participant_count)
        }

        async fn update_participant_count_for_app(
            &self,
            app_id: i64,
            channel_id: i64,
            delta: i32,
        ) -> Result<i32, RepositoryError> {
            let mut guard = self.channels_by_app.lock().map_err(|_| {
                RepositoryError::Internal("channel repo app scope lock poisoned".to_string())
            })?;
            let channel = guard.get_mut(&(app_id, channel_id)).ok_or_else(|| {
                RepositoryError::NotFound(format!("channel {channel_id} not found"))
            })?;
            channel.participant_count = channel.participant_count.saturating_add(delta).max(0);
            Ok(channel.participant_count)
        }

        async fn search(
            &self,
            query: &str,
            filter: ChannelFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
            let mut items = self
                .channels
                .lock()
                .map_err(|_| RepositoryError::Internal("channel repo lock poisoned".to_string()))?
                .values()
                .filter(|channel| channel.deleted_at.is_none())
                .filter(|channel| match filter.channel_type {
                    Some(channel_type) => channel.channel_type == channel_type,
                    None => true,
                })
                .filter(|channel| match filter.creator_id {
                    Some(creator_id) => channel.creator_id == creator_id,
                    None => true,
                })
                .filter(|channel| match filter.forum_enabled {
                    Some(forum_enabled) => channel.forum_enabled == forum_enabled,
                    None => true,
                })
                .filter(|channel| match filter.username.as_ref() {
                    Some(username) => channel
                        .username
                        .as_ref()
                        .map(|value| value.eq_ignore_ascii_case(username))
                        .unwrap_or(false),
                    None => true,
                })
                .filter(|channel| channel_matches_query(channel, query))
                .cloned()
                .collect::<Vec<_>>();
            items.sort_by_key(|channel| channel.id);

            let total = items.len() as i64;
            let page = pagination.page.max(1);
            let page_size = pagination.page_size.max(1);
            let start = ((page - 1) * page_size) as usize;
            let paged = items
                .into_iter()
                .skip(start)
                .take(page_size as usize)
                .collect::<Vec<_>>();
            Ok(PagedResult {
                items: paged,
                total,
                page,
                page_size,
            })
        }
    }

    #[derive(Default)]
    struct TestParticipantRepo {
        participants: Mutex<HashMap<(i64, i64), ChannelParticipantEntity>>,
        participants_by_app: Mutex<HashMap<(i64, i64, i64), ChannelParticipantEntity>>,
    }

    #[derive(Default)]
    struct TestJoinRequestRepo {
        requests: Mutex<HashMap<(i64, i64), chrono::DateTime<chrono::Utc>>>,
        requests_by_app: Mutex<HashMap<(i64, i64, i64), chrono::DateTime<chrono::Utc>>>,
    }

    #[async_trait::async_trait]
    impl JoinRequestRepository for TestJoinRequestRepo {
        async fn add(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
            let mut guard = self.requests.lock().map_err(|_| {
                RepositoryError::Internal("join-request repo lock poisoned".to_string())
            })?;
            let key = (channel_id, user_id);
            if guard.contains_key(&key) {
                return Ok(false);
            }
            guard.insert(key, chrono::Utc::now());
            Ok(true)
        }

        async fn add_for_app(
            &self,
            app_id: i64,
            channel_id: i64,
            user_id: i64,
        ) -> Result<bool, RepositoryError> {
            let mut guard = self.requests_by_app.lock().map_err(|_| {
                RepositoryError::Internal("join-request app scope lock poisoned".to_string())
            })?;
            let key = (app_id, channel_id, user_id);
            if guard.contains_key(&key) {
                return Ok(false);
            }
            guard.insert(key, chrono::Utc::now());
            Ok(true)
        }

        async fn remove(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
            let mut guard = self.requests.lock().map_err(|_| {
                RepositoryError::Internal("join-request repo lock poisoned".to_string())
            })?;
            Ok(guard.remove(&(channel_id, user_id)).is_some())
        }

        async fn remove_for_app(
            &self,
            app_id: i64,
            channel_id: i64,
            user_id: i64,
        ) -> Result<bool, RepositoryError> {
            Ok(self
                .requests_by_app
                .lock()
                .map_err(|_| {
                    RepositoryError::Internal("join-request app scope lock poisoned".to_string())
                })?
                .remove(&(app_id, channel_id, user_id))
                .is_some())
        }

        async fn list_by_channel(
            &self,
            channel_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<JoinRequestEntity>, RepositoryError> {
            let guard = self.requests.lock().map_err(|_| {
                RepositoryError::Internal("join-request repo lock poisoned".to_string())
            })?;
            let mut rows: Vec<JoinRequestEntity> = guard
                .iter()
                .filter_map(|((cid, uid), requested_at)| {
                    if *cid == channel_id {
                        Some(JoinRequestEntity {
                            channel_id: *cid,
                            user_id: *uid,
                            requested_at: *requested_at,
                        })
                    } else {
                        None
                    }
                })
                .collect();
            rows.sort_by(|left, right| {
                left.requested_at
                    .cmp(&right.requested_at)
                    .then(left.user_id.cmp(&right.user_id))
            });

            let total = rows.len() as i64;
            let page = pagination.page.max(1);
            let page_size = pagination.page_size.max(1);
            let start = ((page - 1) * page_size) as usize;
            let end = start.saturating_add(page_size as usize);
            let items = if start >= rows.len() {
                Vec::new()
            } else {
                rows.into_iter().skip(start).take(end - start).collect()
            };

            Ok(PagedResult::new(items, total, &pagination))
        }

        async fn take_all(&self, channel_id: i64) -> Result<Vec<i64>, RepositoryError> {
            let mut guard = self.requests.lock().map_err(|_| {
                RepositoryError::Internal("join-request repo lock poisoned".to_string())
            })?;
            let mut rows: Vec<(i64, chrono::DateTime<chrono::Utc>)> = guard
                .iter()
                .filter_map(|((cid, uid), requested_at)| {
                    if *cid == channel_id {
                        Some((*uid, *requested_at))
                    } else {
                        None
                    }
                })
                .collect();
            rows.sort_by(|left, right| left.1.cmp(&right.1).then(left.0.cmp(&right.0)));
            guard.retain(|(cid, _), _| *cid != channel_id);
            Ok(rows.into_iter().map(|(uid, _)| uid).collect())
        }

        async fn take_all_for_app(
            &self,
            app_id: i64,
            channel_id: i64,
        ) -> Result<Vec<i64>, RepositoryError> {
            let mut guard = self.requests_by_app.lock().map_err(|_| {
                RepositoryError::Internal("join-request app scope lock poisoned".to_string())
            })?;
            let mut rows: Vec<(i64, chrono::DateTime<chrono::Utc>)> = guard
                .iter()
                .filter_map(
                    |((stored_app_id, stored_channel_id, user_id), requested_at)| {
                        (*stored_app_id == app_id && *stored_channel_id == channel_id)
                            .then_some((*user_id, *requested_at))
                    },
                )
                .collect();
            rows.sort_by(|left, right| left.1.cmp(&right.1).then(left.0.cmp(&right.0)));
            guard.retain(|(stored_app_id, stored_channel_id, _), _| {
                *stored_app_id != app_id || *stored_channel_id != channel_id
            });
            Ok(rows.into_iter().map(|(user_id, _)| user_id).collect())
        }

        async fn exists(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
            let guard = self.requests.lock().map_err(|_| {
                RepositoryError::Internal("join-request repo lock poisoned".to_string())
            })?;
            Ok(guard.contains_key(&(channel_id, user_id)))
        }

        async fn exists_for_app(
            &self,
            app_id: i64,
            channel_id: i64,
            user_id: i64,
        ) -> Result<bool, RepositoryError> {
            Ok(self
                .requests_by_app
                .lock()
                .map_err(|_| {
                    RepositoryError::Internal("join-request app scope lock poisoned".to_string())
                })?
                .contains_key(&(app_id, channel_id, user_id)))
        }
    }

    impl TestParticipantRepo {
        fn with_app_participants(participants: Vec<(i64, ChannelParticipantEntity)>) -> Self {
            let mut by_app = HashMap::new();
            for (app_id, participant) in participants {
                by_app.insert(
                    (app_id, participant.channel_id, participant.user_id),
                    participant,
                );
            }
            Self {
                participants: Mutex::new(HashMap::new()),
                participants_by_app: Mutex::new(by_app),
            }
        }
    }

    #[async_trait::async_trait]
    impl ChannelParticipantRepository for TestParticipantRepo {
        async fn add(
            &self,
            participant: NewChannelParticipantEntity,
        ) -> Result<ChannelParticipantEntity, RepositoryError> {
            let mut guard = self.participants.lock().map_err(|_| {
                RepositoryError::Internal("participant repo lock poisoned".to_string())
            })?;

            let key = (participant.channel_id, participant.user_id);
            if guard.contains_key(&key) {
                return Err(RepositoryError::AlreadyExists(
                    "participant exists".to_string(),
                ));
            }

            let entity = ChannelParticipantEntity {
                channel_id: participant.channel_id,
                user_id: participant.user_id,
                role: participant.role,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: participant.inviter_id,
                joined_at: Utc::now(),
                banned_until: None,
            };
            guard.insert(key, entity.clone());
            Ok(entity)
        }

        async fn add_for_app(
            &self,
            app_id: i64,
            participant: NewChannelParticipantEntity,
        ) -> Result<ChannelParticipantEntity, RepositoryError> {
            let mut guard = self.participants_by_app.lock().map_err(|_| {
                RepositoryError::Internal("participant repo app scope lock poisoned".to_string())
            })?;
            let key = (app_id, participant.channel_id, participant.user_id);
            if guard.contains_key(&key) {
                return Err(RepositoryError::AlreadyExists(
                    "participant exists".to_string(),
                ));
            }
            let entity = ChannelParticipantEntity {
                channel_id: participant.channel_id,
                user_id: participant.user_id,
                role: participant.role,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: participant.inviter_id,
                joined_at: Utc::now(),
                banned_until: None,
            };
            guard.insert(key, entity.clone());
            Ok(entity)
        }

        async fn remove(&self, channel_id: i64, user_id: i64) -> Result<(), RepositoryError> {
            let mut guard = self.participants.lock().map_err(|_| {
                RepositoryError::Internal("participant repo lock poisoned".to_string())
            })?;
            guard.remove(&(channel_id, user_id));
            Ok(())
        }

        async fn remove_for_app(
            &self,
            app_id: i64,
            channel_id: i64,
            user_id: i64,
        ) -> Result<(), RepositoryError> {
            self.participants_by_app
                .lock()
                .map_err(|_| {
                    RepositoryError::Internal(
                        "participant repo app scope lock poisoned".to_string(),
                    )
                })?
                .remove(&(app_id, channel_id, user_id));
            Ok(())
        }

        async fn get(
            &self,
            channel_id: i64,
            user_id: i64,
        ) -> Result<Option<ChannelParticipantEntity>, RepositoryError> {
            let guard = self.participants.lock().map_err(|_| {
                RepositoryError::Internal("participant repo lock poisoned".to_string())
            })?;
            Ok(guard.get(&(channel_id, user_id)).cloned())
        }

        async fn get_for_app(
            &self,
            app_id: i64,
            channel_id: i64,
            user_id: i64,
        ) -> Result<Option<ChannelParticipantEntity>, RepositoryError> {
            Ok(self
                .participants_by_app
                .lock()
                .map_err(|_| {
                    RepositoryError::Internal(
                        "participant repo app scope lock poisoned".to_string(),
                    )
                })?
                .get(&(app_id, channel_id, user_id))
                .cloned())
        }

        async fn list_by_channel(
            &self,
            channel_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
            let guard = self.participants.lock().map_err(|_| {
                RepositoryError::Internal("participant repo lock poisoned".to_string())
            })?;
            let mut items: Vec<_> = guard
                .values()
                .filter(|participant| participant.channel_id == channel_id)
                .cloned()
                .collect();
            items.sort_by(|left, right| left.user_id.cmp(&right.user_id));

            let total = items.len() as i64;
            let page = if pagination.page == 0 {
                1
            } else {
                pagination.page
            };
            let page_size = if pagination.page_size == 0 {
                20
            } else {
                pagination.page_size
            };
            let start = ((page - 1) * page_size) as usize;
            let items = if start >= items.len() {
                vec![]
            } else {
                items
                    .into_iter()
                    .skip(start)
                    .take(page_size as usize)
                    .collect()
            };

            Ok(PagedResult {
                items,
                total,
                page,
                page_size,
            })
        }

        async fn list_by_channel_for_app(
            &self,
            app_id: i64,
            channel_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
            let guard = self.participants_by_app.lock().map_err(|_| {
                RepositoryError::Internal("participant repo app scope lock poisoned".to_string())
            })?;
            let mut items: Vec<_> = guard
                .iter()
                .filter(|((stored_app_id, stored_channel_id, _), _)| {
                    *stored_app_id == app_id && *stored_channel_id == channel_id
                })
                .map(|(_, participant)| participant.clone())
                .collect();
            items.sort_by(|left, right| left.user_id.cmp(&right.user_id));

            let total = items.len() as i64;
            let page = pagination.page.max(1);
            let page_size = pagination.page_size.max(1);
            let start = ((page - 1) * page_size) as usize;
            Ok(PagedResult {
                items: items
                    .into_iter()
                    .skip(start)
                    .take(page_size as usize)
                    .collect(),
                total,
                page,
                page_size,
            })
        }

        async fn list_by_user(
            &self,
            user_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
            let guard = self.participants.lock().map_err(|_| {
                RepositoryError::Internal("participant repo lock poisoned".to_string())
            })?;
            let mut items: Vec<_> = guard
                .values()
                .filter(|participant| {
                    participant.user_id == user_id
                        && participant.role != ChannelParticipantRole::Banned
                })
                .cloned()
                .collect();
            items.sort_by(|left, right| right.joined_at.cmp(&left.joined_at));

            let total = items.len() as i64;
            let page = if pagination.page == 0 {
                1
            } else {
                pagination.page
            };
            let page_size = if pagination.page_size == 0 {
                20
            } else {
                pagination.page_size
            };
            let start = ((page - 1) * page_size) as usize;
            let items = if start >= items.len() {
                vec![]
            } else {
                items
                    .into_iter()
                    .skip(start)
                    .take(page_size as usize)
                    .collect()
            };

            Ok(PagedResult {
                items,
                total,
                page,
                page_size,
            })
        }

        async fn list_by_user_for_app(
            &self,
            app_id: i64,
            user_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
            let guard = self.participants_by_app.lock().map_err(|_| {
                RepositoryError::Internal("participant repo app scope lock poisoned".to_string())
            })?;
            let mut items: Vec<_> = guard
                .iter()
                .filter(|((stored_app_id, _, stored_user_id), participant)| {
                    *stored_app_id == app_id
                        && *stored_user_id == user_id
                        && participant.role != ChannelParticipantRole::Banned
                })
                .map(|(_, participant)| participant.clone())
                .collect();
            items.sort_by(|left, right| right.joined_at.cmp(&left.joined_at));
            let total = items.len() as i64;
            let page = pagination.page.max(1);
            let page_size = pagination.page_size.max(1);
            let start = ((page - 1) * page_size) as usize;
            Ok(PagedResult {
                items: items
                    .into_iter()
                    .skip(start)
                    .take(page_size as usize)
                    .collect(),
                total,
                page,
                page_size,
            })
        }

        async fn count(&self, channel_id: i64) -> Result<i64, RepositoryError> {
            let guard = self.participants.lock().map_err(|_| {
                RepositoryError::Internal("participant repo lock poisoned".to_string())
            })?;
            Ok(guard
                .values()
                .filter(|participant| participant.channel_id == channel_id)
                .count() as i64)
        }

        async fn count_for_app(
            &self,
            app_id: i64,
            channel_id: i64,
        ) -> Result<i64, RepositoryError> {
            let guard = self.participants_by_app.lock().map_err(|_| {
                RepositoryError::Internal("participant repo app scope lock poisoned".to_string())
            })?;
            Ok(guard
                .iter()
                .filter(|((stored_app_id, stored_channel_id, _), _)| {
                    *stored_app_id == app_id && *stored_channel_id == channel_id
                })
                .map(|(_, participant)| participant)
                .filter(|participant| participant.role != ChannelParticipantRole::Banned)
                .count() as i64)
        }

        async fn update_role(
            &self,
            channel_id: i64,
            user_id: i64,
            role: ChannelParticipantRole,
            admin_rights: i64,
            banned_rights: i64,
        ) -> Result<(), RepositoryError> {
            let mut guard = self.participants.lock().map_err(|_| {
                RepositoryError::Internal("participant repo lock poisoned".to_string())
            })?;

            let participant = guard
                .get_mut(&(channel_id, user_id))
                .ok_or_else(|| RepositoryError::NotFound("participant not found".to_string()))?;

            participant.role = role;
            participant.admin_rights = admin_rights;
            participant.banned_rights = banned_rights;
            Ok(())
        }

        async fn update_role_for_app(
            &self,
            app_id: i64,
            channel_id: i64,
            user_id: i64,
            role: ChannelParticipantRole,
            admin_rights: i64,
            banned_rights: i64,
        ) -> Result<(), RepositoryError> {
            let mut guard = self.participants_by_app.lock().map_err(|_| {
                RepositoryError::Internal("participant repo app scope lock poisoned".to_string())
            })?;
            let participant = guard
                .get_mut(&(app_id, channel_id, user_id))
                .ok_or_else(|| RepositoryError::NotFound("participant not found".to_string()))?;
            participant.role = role;
            participant.admin_rights = admin_rights;
            participant.banned_rights = banned_rights;
            if role != ChannelParticipantRole::Banned {
                participant.banned_until = None;
            }
            Ok(())
        }

        async fn set_banned(
            &self,
            channel_id: i64,
            user_id: i64,
            banned_rights: i64,
            banned_until: Option<chrono::DateTime<chrono::Utc>>,
        ) -> Result<(), RepositoryError> {
            let mut guard = self.participants.lock().map_err(|_| {
                RepositoryError::Internal("participant repo lock poisoned".to_string())
            })?;

            let participant = guard
                .get_mut(&(channel_id, user_id))
                .ok_or_else(|| RepositoryError::NotFound("participant not found".to_string()))?;

            participant.banned_rights = banned_rights;
            participant.banned_until = banned_until;
            participant.role = if banned_rights == 0 {
                ChannelParticipantRole::Subscriber
            } else {
                ChannelParticipantRole::Banned
            };
            Ok(())
        }

        async fn set_banned_for_app(
            &self,
            app_id: i64,
            channel_id: i64,
            user_id: i64,
            banned_rights: i64,
            banned_until: Option<chrono::DateTime<chrono::Utc>>,
        ) -> Result<(), RepositoryError> {
            let mut guard = self.participants_by_app.lock().map_err(|_| {
                RepositoryError::Internal("participant repo app scope lock poisoned".to_string())
            })?;
            let participant = guard
                .get_mut(&(app_id, channel_id, user_id))
                .ok_or_else(|| RepositoryError::NotFound("participant not found".to_string()))?;
            participant.banned_rights = banned_rights;
            participant.banned_until = banned_until;
            participant.role = if banned_rights == 0 && participant.banned_until.is_none() {
                ChannelParticipantRole::Subscriber
            } else {
                ChannelParticipantRole::Banned
            };
            Ok(())
        }

        async fn is_member(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
            let guard = self.participants.lock().map_err(|_| {
                RepositoryError::Internal("participant repo lock poisoned".to_string())
            })?;
            Ok(guard
                .get(&(channel_id, user_id))
                .map(|participant| participant.role != ChannelParticipantRole::Banned)
                .unwrap_or(false))
        }

        async fn is_member_for_app(
            &self,
            app_id: i64,
            channel_id: i64,
            user_id: i64,
        ) -> Result<bool, RepositoryError> {
            if app_id <= 0 || channel_id <= 0 || user_id <= 0 {
                return Ok(false);
            }
            let guard = self.participants_by_app.lock().map_err(|_| {
                RepositoryError::Internal("participant repo app scope lock poisoned".to_string())
            })?;
            Ok(guard
                .get(&(app_id, channel_id, user_id))
                .map(|participant| participant.role != ChannelParticipantRole::Banned)
                .unwrap_or(false))
        }
    }

    fn build_context(user_id: i64) -> RpcContext {
        RpcContext::builder()
            .connection_id("test-conn".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(user_id))
            .request_id(1)
            .method_id(0)
            .timestamp(Utc::now().timestamp())
            .build()
    }

    fn build_context_with_app(user_id: i64, app_id: i64) -> RpcContext {
        RpcContext::builder()
            .connection_id("test-conn-with-app".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(user_id))
            .app_id(Some(app_id))
            .request_id(1)
            .method_id(0)
            .timestamp(Utc::now().timestamp())
            .build()
    }

    #[test]
    fn required_context_app_id_uses_default_scope_for_missing_or_non_positive_context() {
        let default_app_id = crate::config::get_default_app_id();

        assert_eq!(required_context_app_id(&build_context(42)), default_app_id);
        assert_eq!(
            required_context_app_id(&build_context_with_app(42, 0)),
            default_app_id
        );
        assert_eq!(
            required_context_app_id(&build_context_with_app(42, -8)),
            default_app_id
        );
        assert_eq!(required_context_app_id(&build_context_with_app(42, 8)), 8);
    }

    fn make_channel(channel_id: i64, creator_id: i64) -> ChannelEntity {
        ChannelEntity {
            id: channel_id,
            title: "test-channel".to_string(),
            channel_type: ChannelType::Megagroup,
            username: Some("test_channel".to_string()),
            photo_id: None,
            about: Some("test".to_string()),
            creator_id,
            participant_count: 3,
            pts: 1,
            slowmode_seconds: 0,
            forum_enabled: true,
            antispam_enabled: false,
            join_request_required: false,
            invite_link: None,
            admin_rights_default: 0,
            banned_rights_default: 0,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            deleted_at: None,
        }
    }

    fn make_participant(
        channel_id: i64,
        user_id: i64,
        role: ChannelParticipantRole,
        admin_rights: i64,
    ) -> ChannelParticipantEntity {
        ChannelParticipantEntity {
            channel_id,
            user_id,
            role,
            admin_rights,
            banned_rights: 0,
            inviter_id: None,
            joined_at: Utc::now(),
            banned_until: None,
        }
    }

    fn input_channel(channel_id: i64) -> InputChannel {
        InputChannel {
            kind: Some(input_channel::Kind::InputChannel(InputChannelCtor {
                channel_id,
                access_hash: 0,
                app_id: None,
            })),
        }
    }

    #[test]
    fn channels_get_channels_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsGetchannels as i32,
            "channels.getChannels",
        );

        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsGetchannels as i32
        );
        assert!(matches!(
            handler.handle(
                &build_context_with_app(42, 703),
                b"malformed channels.getChannels payload"
            ),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }

    fn input_user(user_id: i64) -> InputUser {
        InputUser {
            kind: Some(input_user::Kind::InputUser(InputUserCtor {
                user_id,
                access_hash: 0,
                app_id: None,
            })),
        }
    }

    fn input_peer_user(user_id: i64) -> InputPeer {
        InputPeer {
            kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id,
                access_hash: 0,
                app_id: None,
            })),
        }
    }

    #[test]
    fn channels_get_participants_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsGetparticipants as i32,
            "channels.getParticipants",
        );

        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsGetparticipants as i32
        );
        assert!(matches!(
            handler.handle(
                &build_context_with_app(2, 9300),
                b"malformed channels.getParticipants payload"
            ),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }

    #[test]
    fn channels_get_messages_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsGetmessages as i32,
            "channels.getMessages",
        );

        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsGetmessages as i32
        );
        assert!(matches!(
            handler.handle(
                &build_context_with_app(2, 93010),
                b"malformed channels.getMessages payload"
            ),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }

    #[test]
    fn channels_get_participant_returns_target_participant() {
        let channel_id = 9301;
        let creator_id = 1;
        let caller_id = 2;
        let target_id = 3;
        let app_id = 9301;

        let channel_repo: Arc<dyn ChannelRepository> =
            Arc::new(TestChannelRepo::with_app_channels(vec![(
                app_id,
                make_channel(channel_id, creator_id),
            )]));
        let participant_repo = Arc::new(TestParticipantRepo::with_app_participants(vec![
            (
                app_id,
                make_participant(
                    channel_id,
                    caller_id,
                    ChannelParticipantRole::Admin,
                    RIGHT_ADD_ADMINS | RIGHT_CHANGE_INFO,
                ),
            ),
            (
                app_id,
                make_participant(channel_id, target_id, ChannelParticipantRole::Subscriber, 0),
            ),
        ]));
        let participant_repo_trait: Arc<dyn ChannelParticipantRepository> = participant_repo;

        let handler = GetParticipantHandler::new(channel_repo, participant_repo_trait);
        let req = ChannelsGetParticipantRequest {
            channel: Some(input_channel(channel_id)),
            participant: Some(input_peer_user(target_id)),
        };

        let bytes = handler
            .handle(
                &build_context_with_app(caller_id, app_id),
                &req.encode_to_vec(),
            )
            .expect("channels.getParticipant should succeed");
        let decoded =
            ChannelsGetParticipantResponse::decode(bytes.as_slice()).expect("decode response");
        let result = decoded.result.expect("result");
        match result.kind {
            Some(channels_channel_participant::Kind::ChannelsChannelParticipant(payload)) => {
                assert_eq!(payload.chats.len(), 1);
                assert_eq!(payload.users.len(), 1);
                match payload.users[0].kind.as_ref() {
                    Some(user::Kind::UserEmpty(UserEmptyCtor { id })) => assert_eq!(*id, target_id),
                    other => panic!("unexpected users payload: {:?}", other),
                }
                match payload.participant.and_then(|participant| participant.kind) {
                    Some(channel_participant::Kind::ChannelParticipant(inner)) => {
                        assert_eq!(inner.user_id, target_id)
                    }
                    other => panic!("unexpected participant kind: {:?}", other),
                }
            }
            other => panic!("unexpected channels.getParticipant result: {:?}", other),
        }
    }

    #[test]
    fn channels_get_participant_rejects_missing_or_cross_app_scope() {
        let channel_id = 9304;
        let caller_id = 2;
        let target_id = 3;
        let current_app_id = 1;
        let other_app_id = 2;
        let req = ChannelsGetParticipantRequest {
            channel: Some(input_channel(channel_id)),
            participant: Some(input_peer_user(target_id)),
        };
        let handler = GetParticipantHandler::new(
            Arc::new(TestChannelRepo::with_app_channels(vec![(
                current_app_id,
                make_channel(channel_id, 1),
            )])),
            Arc::new(TestParticipantRepo::with_app_participants(vec![
                (
                    current_app_id,
                    make_participant(channel_id, caller_id, ChannelParticipantRole::Subscriber, 0),
                ),
                (
                    other_app_id,
                    make_participant(channel_id, target_id, ChannelParticipantRole::Subscriber, 0),
                ),
            ])),
        );

        let missing_app = handler
            .handle(&build_context(caller_id), &req.encode_to_vec())
            .expect_err("missing app_id must not fall back to the default app");
        assert!(matches!(
            missing_app,
            ProtocolError::RpcError { code: 400, .. }
        ));

        let cross_app_target = handler
            .handle(
                &build_context_with_app(caller_id, current_app_id),
                &req.encode_to_vec(),
            )
            .expect_err("target member in another app must appear absent");
        assert!(matches!(
            cross_app_target,
            ProtocolError::RpcError { code: 404, .. }
        ));

        let cross_app_channel = GetParticipantHandler::new(
            Arc::new(TestChannelRepo::with_app_channels(vec![(
                other_app_id,
                make_channel(channel_id, 1),
            )])),
            Arc::new(TestParticipantRepo::with_app_participants(vec![(
                other_app_id,
                make_participant(channel_id, caller_id, ChannelParticipantRole::Subscriber, 0),
            )])),
        )
        .handle(
            &build_context_with_app(caller_id, current_app_id),
            &req.encode_to_vec(),
        )
        .expect_err("channel in another app must appear absent");
        assert!(matches!(
            cross_app_channel,
            ProtocolError::RpcError { code: 404, .. }
        ));
    }

    #[test]
    fn channels_get_full_channel_returns_channel_full() {
        let channel_id = 9302;
        let creator_id = 1;
        let caller_id = 2;
        let app_id = 930_i64;
        let mut channel = make_channel(channel_id, creator_id);
        channel.about = Some("about-full-channel".to_string());
        channel.pts = 42;
        channel.slowmode_seconds = 60;

        let channel_repo: Arc<dyn ChannelRepository> =
            Arc::new(TestChannelRepo::with_app_channels(vec![(app_id, channel)]));
        let participant_repo = Arc::new(TestParticipantRepo::with_app_participants(vec![(
            app_id,
            make_participant(
                channel_id,
                caller_id,
                ChannelParticipantRole::Admin,
                RIGHT_ADD_ADMINS | RIGHT_CHANGE_INFO,
            ),
        )]));
        let participant_repo_trait: Arc<dyn ChannelParticipantRepository> = participant_repo;

        let handler = GetFullChannelHandler::new(channel_repo, participant_repo_trait);
        let req = ChannelsGetFullChannelRequest {
            channel: Some(input_channel(channel_id)),
        };

        let bytes = handler
            .handle(
                &build_context_with_app(caller_id, app_id),
                &req.encode_to_vec(),
            )
            .expect("channels.getFullChannel should succeed");
        let decoded =
            ChannelsGetFullChannelResponse::decode(bytes.as_slice()).expect("decode response");
        let result = decoded.result.expect("result");
        match result.kind {
            Some(messages_chat_full::Kind::MessagesChatFull(payload)) => {
                assert_eq!(payload.chats.len(), 1);
                match payload.full_chat.and_then(|full_chat| full_chat.kind) {
                    Some(chat_full::Kind::ChannelFull(inner)) => {
                        assert_eq!(inner.id, channel_id);
                        assert_eq!(inner.about, "about-full-channel");
                        assert_eq!(inner.pts, 42);
                        assert_eq!(inner.slowmode_seconds, Some(60));
                        assert_eq!(inner.participants_count, Some(3));
                    }
                    other => panic!("unexpected chat_full kind: {:?}", other),
                }
            }
            other => panic!("unexpected channels.getFullChannel result: {:?}", other),
        }
    }

    #[test]
    fn channels_get_full_channel_requires_app_scoped_channel_and_member_access() {
        let channel_id = 9303;
        let caller_id = 2;
        let current_app_id = 931_i64;
        let other_app_id = 932_i64;
        let channel = make_channel(channel_id, 1);
        let request = ChannelsGetFullChannelRequest {
            channel: Some(input_channel(channel_id)),
        }
        .encode_to_vec();

        let missing_scope_handler = GetFullChannelHandler::new(
            Arc::new(TestChannelRepo::with_app_channels(vec![(
                current_app_id,
                channel.clone(),
            )])),
            Arc::new(TestParticipantRepo::with_app_participants(vec![(
                current_app_id,
                make_participant(channel_id, caller_id, ChannelParticipantRole::Subscriber, 0),
            )])),
        );
        let missing_scope = missing_scope_handler
            .handle(&build_context(caller_id), &request)
            .expect_err("missing app scope must not fall back to the default app");
        assert!(matches!(
            missing_scope,
            ProtocolError::RpcError { code: 400, .. }
        ));

        let cross_app_channel_handler = GetFullChannelHandler::new(
            Arc::new(TestChannelRepo::with_app_channels(vec![(
                other_app_id,
                channel.clone(),
            )])),
            Arc::new(TestParticipantRepo::with_app_participants(vec![(
                current_app_id,
                make_participant(channel_id, caller_id, ChannelParticipantRole::Subscriber, 0),
            )])),
        );
        let cross_app_channel = cross_app_channel_handler
            .handle(&build_context_with_app(caller_id, current_app_id), &request)
            .expect_err("channel in another app must not be returned");
        assert!(matches!(
            cross_app_channel,
            ProtocolError::RpcError { code: 404, .. }
        ));

        let cross_app_member_handler = GetFullChannelHandler::new(
            Arc::new(TestChannelRepo::with_app_channels(vec![(
                current_app_id,
                channel,
            )])),
            Arc::new(TestParticipantRepo::with_app_participants(vec![(
                other_app_id,
                make_participant(channel_id, caller_id, ChannelParticipantRole::Subscriber, 0),
            )])),
        );
        let cross_app_member = cross_app_member_handler
            .handle(&build_context_with_app(caller_id, current_app_id), &request)
            .expect_err("member record in another app must not authorize access");
        assert!(matches!(
            cross_app_member,
            ProtocolError::AuthenticationFailed(_)
        ));
    }

    #[test]
    fn channels_profile_mutations_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9306);
        for (method_id, method_name) in [
            (ApiMethodId::ApiChannelsEdittitle, "channels.editTitle"),
            (ApiMethodId::ApiChannelsEditphoto, "channels.editPhoto"),
            (
                ApiMethodId::ApiChannelsEditlocation,
                "channels.editLocation",
            ),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "profile mutation must not decode or mutate before its state service exists",
            );
            assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
        }
    }

    #[test]
    fn channels_edit_creator_is_fixed_route_and_fail_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsEditcreator as i32,
            "channels.editCreator",
        );
        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsEditcreator as i32
        );
        let error = handler
            .handle(&build_context_with_app(11, 9307), &[0xff])
            .expect_err("editCreator must not decode or mutate before its state service exists");
        assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
    }

    #[test]
    fn channels_delete_channel_is_fixed_route_and_fail_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsDeletechannel as i32,
            "channels.deleteChannel",
        );
        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsDeletechannel as i32
        );
        let error = handler
            .handle(&build_context_with_app(11, 9309), &[0xff])
            .expect_err("deleteChannel must not decode or mutate before its state service exists");
        assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
    }

    #[test]
    fn channel_join_visibility_mutations_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9310);
        for (method_id, method_name) in [
            (
                ApiMethodId::ApiChannelsTogglejoinrequest,
                "channels.toggleJoinRequest",
            ),
            (
                ApiMethodId::ApiChannelsTogglejointosend,
                "channels.toggleJoinToSend",
            ),
            (
                ApiMethodId::ApiChannelsToggleparticipantshidden,
                "channels.toggleParticipantsHidden",
            ),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "join or visibility mutation must not decode or mutate before its state service exists",
            );
            assert!(
                matches!(error, ProtocolError::RpcError { code: 501, .. }),
                "{method_name} must fail closed with 501"
            );
        }
    }

    #[test]
    fn channel_presentation_mutations_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9311);
        for (method_id, method_name) in [
            (ApiMethodId::ApiChannelsUpdatecolor, "channels.updateColor"),
            (
                ApiMethodId::ApiChannelsUpdateemojistatus,
                "channels.updateEmojiStatus",
            ),
            (
                ApiMethodId::ApiChannelsUpdatepaidmessagesprice,
                "channels.updatePaidMessagesPrice",
            ),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "presentation mutation must not decode or mutate before its state service exists",
            );
            assert!(
                matches!(error, ProtocolError::RpcError { code: 501, .. }),
                "{method_name} must fail closed with 501"
            );
        }
    }

    #[test]
    fn channels_create_channel_is_fixed_route_and_fail_closed() {
        let handler = CreateChannelHandler;
        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsCreatechannel as i32
        );
        let error = handler
            .handle(&build_context_with_app(110, 92001), &[0xff])
            .expect_err("createChannel must not decode or mutate before its state service exists");
        assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
    }

    #[test]
    fn channels_membership_mutations_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9304);
        for (method_id, method_name) in [
            (ApiMethodId::ApiChannelsJoinchannel, "channels.joinChannel"),
            (
                ApiMethodId::ApiChannelsLeavechannel,
                "channels.leaveChannel",
            ),
        ] {
            let handler = ChannelMembershipNotImplementedHandler {
                method_id: method_id as i32,
                method_name,
            };
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "membership mutation must not decode or mutate before its state service exists",
            );
            assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
        }
    }

    #[test]
    fn channel_display_preferences_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9312);
        for (method_id, method_name) in [
            (
                ApiMethodId::ApiChannelsToggleviewforumasmessages,
                "channels.toggleViewForumAsMessages",
            ),
            (
                ApiMethodId::ApiChannelsSetmainprofiletab,
                "channels.setMainProfileTab",
            ),
            (
                ApiMethodId::ApiChannelsToggleautotranslation,
                "channels.toggleAutoTranslation",
            ),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "display preference mutation must not decode or mutate before its state service exists",
            );
            assert!(
                matches!(error, ProtocolError::RpcError { code: 501, .. }),
                "{method_name} must fail closed with 501"
            );
        }
    }

    #[test]
    fn channel_search_posts_flood_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsChecksearchpostsflood as i32,
            "channels.checkSearchPostsFlood",
        );
        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsChecksearchpostsflood as i32
        );
        let error = handler
            .handle(&build_context_with_app(2, 9316), &[0xff])
            .expect_err("search flood must not decode or invent quota state");
        assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
    }

    #[test]
    fn channel_commercial_policy_is_fixed_routes_and_fails_closed() {
        let context = build_context_with_app(11, 9317);
        for (method_id, method_name) in [
            (
                ApiMethodId::ApiChannelsRestrictsponsoredmessages,
                "channels.restrictSponsoredMessages",
            ),
            (
                ApiMethodId::ApiChannelsSetbooststounblockrestrictions,
                "channels.setBoostsToUnblockRestrictions",
            ),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "commercial policy mutation must not decode or mutate before its state service exists",
            );
            assert!(
                matches!(error, ProtocolError::RpcError { code: 501, .. }),
                "{method_name} must fail closed with 501"
            );
        }
    }

    #[test]
    fn channel_antispam_policy_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsToggleantispam as i32,
            "channels.toggleAntiSpam",
        );
        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsToggleantispam as i32
        );
        let error = handler
            .handle(&build_context_with_app(11, 9318), &[0xff])
            .expect_err(
                "anti-spam policy must not decode or mutate before its state service exists",
            );
        assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
    }

    #[test]
    fn channel_policy_mutations_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9308);
        for (method_id, method_name) in [
            (
                ApiMethodId::ApiChannelsToggleslowmode,
                "channels.toggleSlowMode",
            ),
            (ApiMethodId::ApiChannelsToggleforum, "channels.toggleForum"),
            (
                ApiMethodId::ApiChannelsTogglesignatures,
                "channels.toggleSignatures",
            ),
            (
                ApiMethodId::ApiChannelsToggleprehistoryhidden,
                "channels.togglePreHistoryHidden",
            ),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "channel policy mutation must not decode or mutate before its state service exists",
            );
            assert!(
                matches!(error, ProtocolError::RpcError { code: 501, .. }),
                "{method_name} must fail closed with 501"
            );
        }
    }

    #[test]
    fn channel_directory_queries_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9315);
        for (method_id, method_name) in [
            (
                ApiMethodId::ApiChannelsCheckusername,
                "channels.checkUsername",
            ),
            (ApiMethodId::ApiChannelsSearchposts, "channels.searchPosts"),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "channel directory query must not decode or read before its tenant-app scope exists",
            );
            assert!(
                matches!(error, ProtocolError::RpcError { code: 501, .. }),
                "{method_name} must fail closed with 501"
            );
        }
    }

    #[test]
    fn forum_topic_queries_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9319);
        for (method_id, method_name) in [
            (
                ApiMethodId::ApiMessagesGetforumtopics,
                "messages.getForumTopics",
            ),
            (
                ApiMethodId::ApiMessagesGetforumtopicsbyid,
                "messages.getForumTopicsByID",
            ),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "forum topic query must not decode or read before its tenant-app scope exists",
            );
            assert!(
                matches!(error, ProtocolError::RpcError { code: 501, .. }),
                "{method_name} must fail closed with 501"
            );
        }
    }

    #[test]
    fn channel_public_usernames_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9315);
        for (method_id, method_name) in [
            (
                ApiMethodId::ApiChannelsUpdateusername,
                "channels.updateUsername",
            ),
            (
                ApiMethodId::ApiChannelsToggleusername,
                "channels.toggleUsername",
            ),
            (
                ApiMethodId::ApiChannelsDeactivateallusernames,
                "channels.deactivateAllUsernames",
            ),
            (
                ApiMethodId::ApiChannelsReorderusernames,
                "channels.reorderUsernames",
            ),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "public username mutation must not decode or mutate before its state service exists",
            );
            assert!(
                matches!(error, ProtocolError::RpcError { code: 501, .. }),
                "{method_name} must fail closed with 501"
            );
        }
    }

    #[test]
    fn channel_gigagroup_conversion_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsConverttogigagroup as i32,
            "channels.convertToGigagroup",
        );
        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsConverttogigagroup as i32
        );
        let error = handler
            .handle(&build_context_with_app(11, 9314), &[0xff])
            .expect_err(
                "gigagroup conversion must not decode or mutate before its state service exists",
            );
        assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
    }

    #[test]
    fn channel_history_deletions_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9322);
        for (method_id, method_name) in [
            (
                ApiMethodId::ApiChannelsDeletehistory,
                "channels.deleteHistory",
            ),
            (
                ApiMethodId::ApiChannelsDeleteparticipanthistory,
                "channels.deleteParticipantHistory",
            ),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "history deletion must not decode or mutate before its state service exists",
            );
            assert!(
                matches!(error, ProtocolError::RpcError { code: 501, .. }),
                "{method_name} must fail closed with 501"
            );
        }
    }

    #[test]
    fn channel_admin_log_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsGetadminlog as i32,
            "channels.getAdminLog",
        );
        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsGetadminlog as i32
        );
        let error = handler
            .handle(&build_context_with_app(2, 9321), &[0xff])
            .expect_err("admin log must not decode or read unscoped audit records");
        assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
    }

    #[test]
    fn channel_export_message_link_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsExportmessagelink as i32,
            "channels.exportMessageLink",
        );
        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsExportmessagelink as i32
        );
        let error = handler
            .handle(&build_context_with_app(2, 9323), &[0xff])
            .expect_err(
                "message link must not decode or fabricate a link without message visibility",
            );
        assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
    }

    #[test]
    fn channels_get_admined_public_channels_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsGetadminedpublicchannels as i32,
            "channels.getAdminedPublicChannels",
        );

        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsGetadminedpublicchannels as i32
        );
        assert!(matches!(
            handler.handle(
                &build_context_with_app(2, 9332),
                b"malformed channels.getAdminedPublicChannels payload"
            ),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }

    #[test]
    fn channels_get_left_channels_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsGetleftchannels as i32,
            "channels.getLeftChannels",
        );

        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsGetleftchannels as i32
        );
        assert!(matches!(
            handler.handle(
                &build_context_with_app(2, 9341),
                b"malformed channels.getLeftChannels payload"
            ),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }

    #[test]
    fn channels_get_groups_for_discussion_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsGetgroupsfordiscussion as i32,
            "channels.getGroupsForDiscussion",
        );

        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsGetgroupsfordiscussion as i32
        );
        assert!(matches!(
            handler.handle(
                &build_context_with_app(2, 9343),
                b"malformed channels.getGroupsForDiscussion payload"
            ),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }

    #[test]
    fn channels_get_channel_recommendations_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsGetchannelrecommendations as i32,
            "channels.getChannelRecommendations",
        );

        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsGetchannelrecommendations as i32
        );
        assert!(matches!(
            handler.handle(
                &build_context_with_app(2, 9346),
                b"malformed channels.getChannelRecommendations payload"
            ),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }

    #[test]
    fn channels_get_inactive_channels_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsGetinactivechannels as i32,
            "channels.getInactiveChannels",
        );

        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsGetinactivechannels as i32
        );
        assert!(matches!(
            handler.handle(
                &build_context_with_app(2, 9351),
                b"malformed channels.getInactiveChannels payload"
            ),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }

    #[test]
    fn channels_get_send_as_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsGetsendas as i32,
            "channels.getSendAs",
        );

        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsGetsendas as i32
        );
        assert!(matches!(
            handler.handle(
                &build_context_with_app(2, 9338),
                b"malformed channels.getSendAs payload"
            ),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }

    #[test]
    fn channels_get_message_author_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsGetmessageauthor as i32,
            "channels.getMessageAuthor",
        );

        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsGetmessageauthor as i32
        );
        assert!(matches!(
            handler.handle(
                &build_context_with_app(2, 9339),
                b"malformed channels.getMessageAuthor payload"
            ),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }

    #[test]
    fn messages_search_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiMessagesSearch as i32,
            "messages.search",
        );

        assert_eq!(handler.method_id(), ApiMethodId::ApiMessagesSearch as i32);
        assert!(matches!(
            handler.handle(
                &build_context_with_app(12, 9311),
                b"malformed messages.search payload"
            ),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }

    #[test]
    fn join_request_repo_roundtrip() {
        let repo = TestJoinRequestRepo::default();
        let runtime = tokio::runtime::Runtime::new().unwrap();

        runtime.block_on(async {
            let channel_id = 9001;
            let user_id = 42;

            assert_eq!(repo.add(channel_id, user_id).await.unwrap(), true);
            assert_eq!(repo.exists(channel_id, user_id).await.unwrap(), true);

            assert_eq!(repo.add(channel_id, user_id).await.unwrap(), false);

            assert_eq!(repo.remove(channel_id, user_id).await.unwrap(), true);
            assert_eq!(repo.exists(channel_id, user_id).await.unwrap(), false);
        });
    }

    #[test]
    fn take_all_join_requests_clears_repo() {
        let repo = TestJoinRequestRepo::default();
        let runtime = tokio::runtime::Runtime::new().unwrap();

        runtime.block_on(async {
            let channel_id = 9002;
            let _ = repo.add(channel_id, 1).await.unwrap();
            let _ = repo.add(channel_id, 2).await.unwrap();

            let mut users = repo.take_all(channel_id).await.unwrap();
            users.sort_unstable();
            assert_eq!(users, vec![1, 2]);

            let empty = repo.take_all(channel_id).await.unwrap();
            assert!(empty.is_empty());
        });
    }

    #[test]
    fn take_all_join_requests_returns_oldest_first() {
        let repo = TestJoinRequestRepo::default();
        let runtime = tokio::runtime::Runtime::new().unwrap();

        runtime.block_on(async {
            let channel_id = 9003;

            let _ = repo.add(channel_id, 101).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            let _ = repo.add(channel_id, 102).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            let _ = repo.add(channel_id, 103).await.unwrap();

            let users = repo.take_all(channel_id).await.unwrap();
            assert_eq!(users, vec![101, 102, 103]);
        });
    }

    #[test]
    fn take_all_join_requests_tie_breaks_by_user_id() {
        let repo = TestJoinRequestRepo::default();
        let runtime = tokio::runtime::Runtime::new().unwrap();

        runtime.block_on(async {
            let channel_id = 9004;
            {
                let mut guard = repo
                    .requests
                    .lock()
                    .map_err(|_| {
                        RepositoryError::Internal("join-request repo lock poisoned".to_string())
                    })
                    .unwrap();
                let same_time = chrono::Utc::now();
                guard.insert((channel_id, 300), same_time);
                guard.insert((channel_id, 100), same_time);
                guard.insert((channel_id, 200), same_time);
            }

            let users = repo.take_all(channel_id).await.unwrap();
            assert_eq!(users, vec![100, 200, 300]);
        });
    }

    #[test]
    fn channels_role_mutations_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9305);
        for (method_id, method_name) in [
            (ApiMethodId::ApiChannelsEditadmin, "channels.editAdmin"),
            (ApiMethodId::ApiChannelsEditbanned, "channels.editBanned"),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "role mutation must not decode or mutate before its state service exists",
            );
            assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
        }
    }

    #[test]
    fn channel_membership_admission_mutations_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9321);
        for (method_id, method_name) in [
            (
                ApiMethodId::ApiMessagesHidechatjoinrequest,
                "messages.hideChatJoinRequest",
            ),
            (
                ApiMethodId::ApiMessagesHideallchatjoinrequests,
                "messages.hideAllChatJoinRequests",
            ),
            (
                ApiMethodId::ApiChannelsInvitetochannel,
                "channels.inviteToChannel",
            ),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "admission mutation must not decode or mutate before its state service exists",
            );
            assert!(
                matches!(error, ProtocolError::RpcError { code: 501, .. }),
                "{method_name} must fail closed with 501"
            );
        }
    }

    #[test]
    fn channel_sticker_catalogs_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9316);
        for (method_id, method_name) in [
            (ApiMethodId::ApiChannelsSetstickers, "channels.setStickers"),
            (
                ApiMethodId::ApiChannelsSetemojistickers,
                "channels.setEmojiStickers",
            ),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "sticker catalog mutation must not decode or mutate before its state service exists",
            );
            assert!(
                matches!(error, ProtocolError::RpcError { code: 501, .. }),
                "{method_name} must fail closed with 501"
            );
        }
    }

    #[test]
    fn channel_discussion_link_is_a_fixed_route_and_fails_closed() {
        let handler = ChannelNotImplementedHandler::new(
            ApiMethodId::ApiChannelsSetdiscussiongroup as i32,
            "channels.setDiscussionGroup",
        );
        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiChannelsSetdiscussiongroup as i32
        );
        let error = handler
            .handle(&build_context_with_app(11, 9313), &[0xff])
            .expect_err(
                "discussion link must not decode or mutate before its state service exists",
            );
        assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
    }

    #[test]
    fn channel_moderation_reports_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9319);
        for (method_id, method_name) in [
            (ApiMethodId::ApiChannelsReportspam, "channels.reportSpam"),
            (
                ApiMethodId::ApiChannelsReportantispamfalsepositive,
                "channels.reportAntiSpamFalsePositive",
            ),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "moderation report must not decode or acknowledge before its report service exists",
            );
            assert!(
                matches!(error, ProtocolError::RpcError { code: 501, .. }),
                "{method_name} must fail closed with 501"
            );
        }
    }

    #[test]
    fn forum_topic_mutations_are_fixed_routes_and_fail_closed() {
        let context = build_context_with_app(11, 9320);
        for (method_id, method_name) in [
            (
                ApiMethodId::ApiMessagesCreateforumtopic,
                "messages.createForumTopic",
            ),
            (
                ApiMethodId::ApiMessagesEditforumtopic,
                "messages.editForumTopic",
            ),
            (
                ApiMethodId::ApiMessagesUpdatepinnedforumtopic,
                "messages.updatePinnedForumTopic",
            ),
            (
                ApiMethodId::ApiMessagesDeletetopichistory,
                "messages.deleteTopicHistory",
            ),
        ] {
            let handler = ChannelNotImplementedHandler::new(method_id as i32, method_name);
            assert_eq!(handler.method_id(), method_id as i32);
            let error = handler.handle(&context, &[0xff]).expect_err(
                "forum topic mutation must not decode or mutate before its state service exists",
            );
            assert!(
                matches!(error, ProtocolError::RpcError { code: 501, .. }),
                "{method_name} must fail closed with 501"
            );
        }
    }
}
