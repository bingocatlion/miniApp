//! Updates 系统本地实体类型定义
//!
//! 这些类型对应 SQLite 数据库表行，由 im-protocol protobuf 类型转换而来。
//! 使用平坦结构（非嵌套），便于数据库 ORM 操作。

use im_protocol::protocol::{peer, uk_update, uk_updates, UkUpdate, UkUpdates};
use prost::Message;
use serde::{Deserialize, Serialize};

/// Message and dialog key for a basic group, distinct from a user or channel.
pub(super) const CHAT_PEER_TYPE: i32 = 2;

/// Borrows enclosed updates in their original delivery order.
pub(crate) fn extract_update_list(updates: &UkUpdates) -> &[UkUpdate] {
    match updates.kind.as_ref() {
        Some(uk_updates::Kind::UpdateShort(update)) => update.update.as_slice(),
        Some(uk_updates::Kind::Updates(update)) => &update.updates,
        Some(uk_updates::Kind::UpdatesCombined(update)) => &update.updates,
        _ => &[],
    }
}

/// Identifies a private or ordinary group typing event without durable positions.
pub(crate) fn realtime_typing_push(updates: &UkUpdates, app_id: i64) -> Option<&UkUpdate> {
    let Some(uk_updates::Kind::Updates(packet)) = updates.kind.as_ref() else {
        return None;
    };
    if packet.seq != 0 || !packet.users.is_empty() || !packet.chats.is_empty() {
        return None;
    }
    let [update] = packet.updates.as_slice() else {
        return None;
    };
    match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateUserTyping(typing)) if typing.user_id > 0 => Some(update),
        Some(uk_update::Kind::UpdateChatUserTyping(typing)) if typing.chat_id > 0 => {
            let actor = typing.from_id.as_ref().and_then(|peer| peer.kind.as_ref());
            matches!(actor, Some(peer::Kind::PeerUser(user)) if user.user_id > 0 && user.app_id == Some(app_id))
                .then_some(update)
        }
        _ => None,
    }
}

/// Returns local coordinates for legacy numeric peers.
pub(super) fn extract_peer_coords(
    peer_value: Option<&im_protocol::protocol::Peer>,
) -> Option<(i32, i64)> {
    let peer_value = peer_value?;
    match peer_value.kind.as_ref() {
        Some(peer::Kind::PeerUser(value)) => Some((1, value.user_id)),
        Some(peer::Kind::PeerChat(value)) => Some((CHAT_PEER_TYPE, value.chat_id)),
        Some(peer::Kind::PeerChannel(value)) => Some((3, value.channel_id)),
        _ => None,
    }
}

pub const SYSTEM_SERVICE_STRUCTURED_ACTION_TYPE: i32 = 10_001;
pub const SYSTEM_SERVICE_STRUCTURED_ACTION_SCHEMA_VERSION: u8 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SystemServiceActionEnvelope {
    pub schema_version: u8,
    pub source: String,
    pub raw_data_len: usize,
    pub text: String,
}

// ---------------------------------------------------------------------------
// 本地消息（对应 messages 表, §3.2.4）
// ---------------------------------------------------------------------------
/// 本地消息实体，从 `im_protocol::protocol::MessageCtor` 展平而来
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalMessage {
    pub app_id: i64,
    pub message_id: i64,
    pub peer_type: i32,
    pub peer_id: i64,
    pub from_id_type: i32,
    pub from_id: i64,
    pub date: i64,
    pub message_text: Option<String>,
    pub media_type: i32,
    pub media_data: Option<Vec<u8>>,
    pub reply_to_msg_id: Option<i64>,
    pub reply_to_peer_id: Option<i64>,
    pub reply_to_type: Option<i32>,
    pub fwd_from_data: Option<Vec<u8>>,
    pub entities_data: Option<Vec<u8>>,
    pub reply_markup_data: Option<Vec<u8>>,
    pub is_outgoing: bool,
    pub is_mentioned: bool,
    pub is_media_unread: bool,
    pub is_silent: bool,
    pub is_post: bool,
    pub is_pinned: bool,
    pub is_e2e: bool,
    pub is_pending: bool,
    pub is_service: bool,
    pub edit_date: Option<i64>,
    pub views: Option<i32>,
    pub forwards: Option<i32>,
    pub grouped_id: Option<i64>,
    pub post_author: Option<String>,
    pub via_bot_id: Option<i64>,
    pub ttl_period: Option<i32>,
    pub reactions_data: Option<Vec<u8>>,
    pub replies_data: Option<Vec<u8>>,
    pub action_type: Option<i32>,
    pub action_data: Option<Vec<u8>>,
    pub local_request_id: Option<i64>,
    #[serde(default)]
    pub pending_request_status: Option<PendingRequestStatus>,
    pub raw_data: Option<Vec<u8>>,
    pub created_at: i64,
}

impl LocalMessage {
    /// 从 im-protocol protobuf MessageCtor 构造
    pub fn from_proto(
        msg: &im_protocol::protocol::MessageCtor,
        peer_type: i32,
        peer_id: i64,
    ) -> Self {
        let (from_id_type, from_id) = msg
            .from_id
            .as_ref()
            .and_then(peer_to_coords)
            .unwrap_or((0, 0));

        let (reply_to_msg_id, reply_to_peer_id, reply_to_type) = msg
            .reply_to
            .as_ref()
            .map(|reply| match reply.kind.as_ref() {
                Some(im_protocol::protocol::message_reply_header::Kind::MessageReplyHeader(
                    header,
                )) => {
                    let (reply_type, reply_peer) = header
                        .reply_to_peer_id
                        .as_ref()
                        .and_then(peer_to_coords)
                        .map(|(kind, id)| (Some(kind), Some(id)))
                        .unwrap_or((None, None));
                    (
                        header.reply_to_msg_id.map(i64::from),
                        reply_peer,
                        reply_type,
                    )
                }
                _ => (None, None, None),
            })
            .unwrap_or((None, None, None));

        let media_data = msg.media.as_ref().map(Message::encode_to_vec);
        let media_type = if media_data.is_some() { 1 } else { 0 };
        let entities_data = if msg.entities.is_empty() {
            None
        } else {
            let mut bytes = Vec::new();
            for entity in &msg.entities {
                bytes.extend(entity.encode_to_vec());
            }
            Some(bytes)
        };
        let message_text = if msg.message.is_empty() {
            None
        } else {
            Some(msg.message.clone())
        };
        let now = current_ts();

        Self {
            app_id: msg.app_id.unwrap_or(0),
            message_id: i64::from(msg.id),
            peer_type,
            peer_id,
            from_id_type,
            from_id,
            date: i64::from(msg.date),
            message_text,
            media_type,
            media_data,
            reply_to_msg_id,
            reply_to_peer_id,
            reply_to_type,
            fwd_from_data: msg.fwd_from.as_ref().map(Message::encode_to_vec),
            entities_data,
            reply_markup_data: msg.reply_markup.as_ref().map(Message::encode_to_vec),
            is_outgoing: msg.out.unwrap_or(false),
            is_mentioned: msg.mentioned.unwrap_or(false),
            is_media_unread: msg.media_unread.unwrap_or(false),
            is_silent: msg.silent.unwrap_or(false),
            is_post: msg.post.unwrap_or(false),
            is_pinned: msg.pinned.unwrap_or(false),
            is_e2e: false,
            is_pending: false,
            is_service: false,
            edit_date: msg.edit_date.map(i64::from),
            views: msg.views,
            forwards: msg.forwards,
            grouped_id: msg.grouped_id,
            post_author: msg.post_author.clone(),
            via_bot_id: msg.via_bot_id,
            ttl_period: msg.ttl_period,
            reactions_data: msg.reactions.as_ref().map(Message::encode_to_vec),
            replies_data: msg.replies.as_ref().map(Message::encode_to_vec),
            action_type: None,
            action_data: None,
            local_request_id: None,
            pending_request_status: None,
            raw_data: Some(msg.encode_to_vec()),
            created_at: now,
        }
    }

    pub fn is_expired_pending_request(&self) -> bool {
        self.pending_request_status == Some(PendingRequestStatus::Expired)
    }

    /// UI 侧可直接使用的 pending request 状态枚举。
    pub fn pending_request_ui_state(&self) -> Option<PendingRequestUiState> {
        self.pending_request_status
            .and_then(PendingRequestStatus::to_ui_state)
    }

    /// UI 侧稳定状态 key，可映射图标/文案。
    pub fn pending_request_ui_status_key(&self) -> Option<&'static str> {
        self.pending_request_ui_state()
            .map(PendingRequestUiState::status_key)
    }

    /// 当前消息是否展示“重试”入口。
    pub fn can_retry_pending_request(&self) -> bool {
        self.pending_request_status
            .is_some_and(PendingRequestStatus::allows_manual_retry)
    }

    /// 当前消息是否展示“丢弃”入口。
    pub fn can_discard_pending_request(&self) -> bool {
        self.pending_request_status
            .is_some_and(PendingRequestStatus::allows_manual_discard)
    }

    /// 解析系统服务消息的结构化 action 数据（若存在且格式合法）。
    pub fn system_service_action_envelope(&self) -> Option<SystemServiceActionEnvelope> {
        if self.action_type != Some(SYSTEM_SERVICE_STRUCTURED_ACTION_TYPE) {
            return None;
        }
        let raw = self.action_data.as_ref()?;
        let envelope = serde_json::from_slice::<SystemServiceActionEnvelope>(raw).ok()?;
        (envelope.schema_version == SYSTEM_SERVICE_STRUCTURED_ACTION_SCHEMA_VERSION)
            .then_some(envelope)
    }
}

fn current_ts() -> i64 {
    (crate::utils::current_timestamp_ms() / 1000) as i64
}

fn peer_to_coords(peer_value: &im_protocol::protocol::Peer) -> Option<(i32, i64)> {
    match peer_value.kind.as_ref() {
        Some(peer::Kind::PeerUser(value)) => Some((1, value.user_id)),
        Some(peer::Kind::PeerChat(value)) => Some((2, value.chat_id)),
        Some(peer::Kind::PeerChannel(value)) => Some((3, value.channel_id)),
        Some(peer::Kind::PeerExtendedUser(value)) => {
            value.user_id.parse::<i64>().ok().map(|id| (1, id))
        }
        Some(peer::Kind::PeerExtendedChat(value)) => {
            value.chat_id.parse::<i64>().ok().map(|id| (2, id))
        }
        Some(peer::Kind::PeerExtendedChannel(value)) => {
            value.channel_id.parse::<i64>().ok().map(|id| (3, id))
        }
        None => None,
    }
}

fn peer_app_id(peer_value: &im_protocol::protocol::Peer) -> Option<i64> {
    match peer_value.kind.as_ref() {
        Some(peer::Kind::PeerUser(value)) => value.app_id,
        Some(peer::Kind::PeerChat(value)) => value.app_id,
        Some(peer::Kind::PeerChannel(value)) => value.app_id,
        _ => None,
    }
}

fn notify_mute_until_from_proto(
    settings: &im_protocol::protocol::PeerNotifySettings,
) -> Option<i64> {
    match settings.kind.as_ref()? {
        im_protocol::protocol::peer_notify_settings::Kind::PeerNotifySettings(inner) => {
            inner.mute_until.map(i64::from)
        }
    }
}

fn extract_primary_username(usernames: &[im_protocol::protocol::Username]) -> Option<String> {
    let mut fallback = None;
    for username in usernames {
        let Some(im_protocol::protocol::username::Kind::Username(inner)) = username.kind.as_ref()
        else {
            continue;
        };
        if inner.username.trim().is_empty() {
            continue;
        }
        if fallback.is_none() {
            fallback = Some(inner.username.clone());
        }
        if inner.active.unwrap_or(false) {
            return Some(inner.username.clone());
        }
    }
    fallback
}

fn user_status_from_proto(status: &im_protocol::protocol::UserStatus) -> UserStatus {
    match status.kind.as_ref() {
        Some(im_protocol::protocol::user_status::Kind::UserStatusOnline(value)) => {
            UserStatus::Online {
                expires: i64::from(value.expires),
            }
        }
        Some(im_protocol::protocol::user_status::Kind::UserStatusOffline(value)) => {
            UserStatus::Offline {
                was_online: i64::from(value.was_online),
            }
        }
        Some(im_protocol::protocol::user_status::Kind::UserStatusRecently(_)) => {
            UserStatus::Recently
        }
        Some(im_protocol::protocol::user_status::Kind::UserStatusLastWeek(_)) => {
            UserStatus::LastWeek
        }
        Some(im_protocol::protocol::user_status::Kind::UserStatusLastMonth(_)) => {
            UserStatus::LastMonth
        }
        _ => UserStatus::Empty,
    }
}

// ---------------------------------------------------------------------------
// 本地会话（对应 dialogs 表, §3.2.5）
// ---------------------------------------------------------------------------
/// One Wire2 dialog or the account's bootstrap progress. Key zero holds progress.
#[derive(Clone, PartialEq, Message)]
pub struct EnvelopeDialogRecord {
    #[prost(message, optional, tag = "1")]
    pub item: Option<im_protocol::protocol::DialogItem>,
    #[prost(int64, tag = "2")]
    pub pts: i64,
    #[prost(int64, tag = "3")]
    pub seq: i64,
    #[prost(string, tag = "4")]
    pub next_cursor: String,
    /// Generation of the canonical cache, stored on the progress record.
    #[prost(uint64, tag = "5")]
    pub generation: u64,
    /// Durable checkpoint of a scoped cache rebuild, stored on the progress record.
    #[prost(enumeration = "EnvelopeSnapshotPhase", tag = "6")]
    pub phase: i32,
    /// Whether the durable cursor covers private dialogs and basic-group membership.
    #[prost(bool, tag = "7")]
    pub includes_basic_groups: bool,
}

/// Bootstrap progress for one authenticated Wire2 account and device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
pub enum EnvelopeSnapshotPhase {
    /// The first snapshot page is available, including when written by older SDKs.
    Ready = 0,
    /// The plain cache was invalidated and a fresh baseline is required.
    AwaitingBaseline = 1,
    /// The new positions are durable and the first snapshot page is still pending.
    AwaitingSnapshot = 2,
}

impl EnvelopeDialogRecord {
    /// Returns the cursor of an already published initial snapshot.
    pub(super) fn ready_cursor(&self) -> Option<&str> {
        (self.phase == EnvelopeSnapshotPhase::Ready as i32).then_some(self.next_cursor.as_str())
    }

    /// Reuses a cursor only when the negotiated page has the same membership coverage.
    pub(super) fn cursor_for_snapshot(&self, include_basic_groups: bool) -> Option<&str> {
        if self.includes_basic_groups != include_basic_groups {
            return None;
        }
        self.ready_cursor()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalDialog {
    pub app_id: i64,
    pub peer_type: i32,
    pub peer_id: i64,
    pub top_message: i64,
    pub read_inbox_max: i64,
    pub read_outbox_max: i64,
    pub unread_count: i32,
    pub unread_mentions: i32,
    pub unread_reactions: i32,
    pub pts: i32,
    pub folder_id: i32,
    pub ttl_period: Option<i32>,
    pub has_draft: bool,
    pub pinned_order: i32,
    pub is_pinned: bool,
    pub is_unread_mark: bool,
    pub notify_mute_until: Option<i64>,
    pub notify_settings: Option<Vec<u8>>,
    pub updated_at: i64,
}

impl LocalDialog {
    pub fn from_proto(dialog: &im_protocol::protocol::DialogCtor) -> Self {
        let (peer_type, peer_id) = dialog
            .peer
            .as_ref()
            .and_then(peer_to_coords)
            .unwrap_or((0, 0));
        let app_id = dialog
            .peer
            .as_ref()
            .and_then(peer_app_id)
            .unwrap_or_default();
        let is_pinned = dialog.pinned.unwrap_or(false);

        Self {
            app_id,
            peer_type,
            peer_id,
            top_message: i64::from(dialog.top_message),
            read_inbox_max: i64::from(dialog.read_inbox_max_id),
            read_outbox_max: i64::from(dialog.read_outbox_max_id),
            unread_count: dialog.unread_count,
            unread_mentions: dialog.unread_mentions_count,
            unread_reactions: dialog.unread_reactions_count,
            pts: dialog.pts.unwrap_or_default(),
            folder_id: dialog.folder_id.unwrap_or_default(),
            ttl_period: dialog.ttl_period,
            has_draft: dialog.draft.is_some(),
            pinned_order: if is_pinned { 1 } else { 0 },
            is_pinned,
            is_unread_mark: dialog.unread_mark.unwrap_or(false),
            notify_mute_until: dialog
                .notify_settings
                .as_ref()
                .and_then(notify_mute_until_from_proto),
            notify_settings: dialog.notify_settings.as_ref().map(Message::encode_to_vec),
            updated_at: current_ts(),
        }
    }
}

// ---------------------------------------------------------------------------
// 本地用户（对应 users 表, §3.2.2）
// ---------------------------------------------------------------------------
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalUser {
    pub app_id: i64,
    pub user_id: i64,
    pub access_hash: i64,
    pub first_name: String,
    pub last_name: String,
    pub username: Option<String>,
    pub phone: Option<String>,
    pub photo_id: Option<i64>,
    pub photo_stripped: Option<Vec<u8>>,
    pub status: UserStatus,
    pub is_bot: bool,
    pub is_verified: bool,
    pub is_premium: bool,
    pub is_scam: bool,
    pub is_fake: bool,
    pub is_deleted: bool,
    pub is_restricted: bool,
    pub raw_data: Option<Vec<u8>>,
    pub updated_at: i64,
}

impl LocalUser {
    pub fn from_proto(user_value: &im_protocol::protocol::User) -> Option<Self> {
        let updated_at = current_ts();
        match user_value.kind.as_ref()? {
            im_protocol::protocol::user::Kind::User(inner) => Some(Self {
                app_id: 0,
                user_id: inner.id,
                access_hash: inner.access_hash.unwrap_or_default(),
                first_name: inner.first_name.clone().unwrap_or_default(),
                last_name: inner.last_name.clone().unwrap_or_default(),
                username: extract_primary_username(inner.usernames.as_slice())
                    .or_else(|| inner.username.clone()),
                phone: inner.phone.clone(),
                photo_id: None,
                photo_stripped: None,
                status: inner
                    .status
                    .as_ref()
                    .map(user_status_from_proto)
                    .unwrap_or_default(),
                is_bot: inner.bot.unwrap_or(false),
                is_verified: inner.verified.unwrap_or(false),
                is_premium: inner.premium.unwrap_or(false),
                is_scam: inner.scam.unwrap_or(false),
                is_fake: inner.fake.unwrap_or(false),
                is_deleted: inner.deleted.unwrap_or(false),
                is_restricted: inner.restricted.unwrap_or(false),
                raw_data: Some(user_value.encode_to_vec()),
                updated_at,
            }),
            im_protocol::protocol::user::Kind::UserEmpty(inner) => Some(Self {
                app_id: 0,
                user_id: inner.id,
                access_hash: 0,
                first_name: String::new(),
                last_name: String::new(),
                username: None,
                phone: None,
                photo_id: None,
                photo_stripped: None,
                status: UserStatus::Empty,
                is_bot: false,
                is_verified: false,
                is_premium: false,
                is_scam: false,
                is_fake: false,
                is_deleted: true,
                is_restricted: false,
                raw_data: Some(user_value.encode_to_vec()),
                updated_at,
            }),
        }
    }
}

/// 用户在线状态
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UserStatus {
    Empty,
    Online { expires: i64 },
    Offline { was_online: i64 },
    Recently,
    LastWeek,
    LastMonth,
}

impl Default for UserStatus {
    fn default() -> Self {
        Self::Empty
    }
}

// ---------------------------------------------------------------------------
// 本地联系人（对应 contacts 表, §3.2.6）
// ---------------------------------------------------------------------------
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalContact {
    pub app_id: i64,
    pub user_id: i64,
    pub is_mutual: bool,
    pub is_close_friend: bool,
    pub added_at: i64,
}

// ---------------------------------------------------------------------------
// 本地群组（对应 chats 表, §3.2.7）
// ---------------------------------------------------------------------------
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalChat {
    pub app_id: i64,
    pub chat_id: i64,
    pub title: String,
    pub photo_id: Option<i64>,
    pub photo_stripped: Option<Vec<u8>>,
    pub participants_count: i32,
    pub date: i64,
    pub version: i32,
    pub is_creator: bool,
    pub is_left: bool,
    pub is_deactivated: bool,
    pub admin_rights: i64,
    pub default_banned_rights: i64,
    pub raw_data: Option<Vec<u8>>,
    pub updated_at: i64,
}

impl LocalChat {
    pub fn from_proto(chat_value: &im_protocol::protocol::Chat) -> Option<Self> {
        let updated_at = current_ts();
        match chat_value.kind.as_ref()? {
            im_protocol::protocol::chat::Kind::Chat(chat) => Some(Self {
                app_id: 0,
                chat_id: chat.id,
                title: chat.title.clone(),
                photo_id: None,
                photo_stripped: None,
                participants_count: chat.participants_count,
                date: i64::from(chat.date),
                version: chat.version,
                is_creator: chat.creator.unwrap_or(false),
                is_left: chat.left.unwrap_or(false),
                is_deactivated: chat.deactivated.unwrap_or(false),
                admin_rights: if chat.admin_rights.is_some() { 1 } else { 0 },
                default_banned_rights: if chat.default_banned_rights.is_some() {
                    1
                } else {
                    0
                },
                raw_data: Some(chat_value.encode_to_vec()),
                updated_at,
            }),
            im_protocol::protocol::chat::Kind::ChatForbidden(chat) => Some(Self {
                app_id: 0,
                chat_id: chat.id,
                title: chat.title.clone(),
                photo_id: None,
                photo_stripped: None,
                participants_count: 0,
                date: 0,
                version: 0,
                is_creator: false,
                is_left: true,
                is_deactivated: false,
                admin_rights: 0,
                default_banned_rights: 0,
                raw_data: Some(chat_value.encode_to_vec()),
                updated_at,
            }),
            im_protocol::protocol::chat::Kind::ChatEmpty(chat) => Some(Self {
                app_id: 0,
                chat_id: chat.id,
                title: String::new(),
                photo_id: None,
                photo_stripped: None,
                participants_count: 0,
                date: 0,
                version: 0,
                is_creator: false,
                is_left: false,
                is_deactivated: false,
                admin_rights: 0,
                default_banned_rights: 0,
                raw_data: Some(chat_value.encode_to_vec()),
                updated_at,
            }),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// 本地频道/超级群（对应 channels 表, §3.2.8）
// ---------------------------------------------------------------------------
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalChannel {
    pub app_id: i64,
    pub channel_id: i64,
    pub access_hash: i64,
    pub title: String,
    pub username: Option<String>,
    pub photo_id: Option<i64>,
    pub photo_stripped: Option<Vec<u8>>,
    pub date: i64,
    pub participants_count: Option<i32>,
    pub is_broadcast: bool,
    pub is_megagroup: bool,
    pub is_gigagroup: bool,
    pub is_forum: bool,
    pub is_creator: bool,
    pub is_left: bool,
    pub is_verified: bool,
    pub is_restricted: bool,
    pub admin_rights: i64,
    pub banned_rights: i64,
    pub default_banned_rights: i64,
    pub raw_data: Option<Vec<u8>>,
    pub updated_at: i64,
}

impl LocalChannel {
    pub fn from_proto(chat_value: &im_protocol::protocol::Chat) -> Option<Self> {
        let updated_at = current_ts();
        match chat_value.kind.as_ref()? {
            im_protocol::protocol::chat::Kind::Channel(channel) => Some(Self {
                app_id: 0,
                channel_id: channel.id,
                access_hash: channel.access_hash.unwrap_or_default(),
                title: channel.title.clone(),
                username: extract_primary_username(channel.usernames.as_slice())
                    .or_else(|| channel.username.clone()),
                photo_id: None,
                photo_stripped: None,
                date: i64::from(channel.date),
                participants_count: channel.participants_count,
                is_broadcast: channel.broadcast.unwrap_or(false),
                is_megagroup: channel.megagroup.unwrap_or(false),
                is_gigagroup: channel.gigagroup.unwrap_or(false),
                is_forum: channel.forum.unwrap_or(false),
                is_creator: channel.creator.unwrap_or(false),
                is_left: channel.left.unwrap_or(false),
                is_verified: channel.verified.unwrap_or(false),
                is_restricted: channel.restricted.unwrap_or(false),
                admin_rights: if channel.admin_rights.is_some() { 1 } else { 0 },
                banned_rights: if channel.banned_rights.is_some() {
                    1
                } else {
                    0
                },
                default_banned_rights: if channel.default_banned_rights.is_some() {
                    1
                } else {
                    0
                },
                raw_data: Some(chat_value.encode_to_vec()),
                updated_at,
            }),
            im_protocol::protocol::chat::Kind::ChannelForbidden(channel) => Some(Self {
                app_id: 0,
                channel_id: channel.id,
                access_hash: channel.access_hash,
                title: channel.title.clone(),
                username: None,
                photo_id: None,
                photo_stripped: None,
                date: 0,
                participants_count: None,
                is_broadcast: channel.broadcast.unwrap_or(false),
                is_megagroup: channel.megagroup.unwrap_or(false),
                is_gigagroup: false,
                is_forum: false,
                is_creator: false,
                is_left: true,
                is_verified: false,
                is_restricted: true,
                admin_rights: 0,
                banned_rights: 0,
                default_banned_rights: 0,
                raw_data: Some(chat_value.encode_to_vec()),
                updated_at,
            }),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Updates 状态（对应 updates_state 表, §2.1.1）
// ---------------------------------------------------------------------------
/// Stores full-width account synchronization positions for one application.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalUpdatesState {
    pub app_id: i64,
    pub pts: i64,
    pub qts: i64,
    pub date: i64,
    pub seq: i64,
}

/// The fixed-width bincode account cursor used by earlier SDK releases.
#[cfg(any(not(target_arch = "wasm32"), feature = "sqlite"))]
#[derive(Deserialize)]
pub(super) struct LegacyLocalUpdatesState {
    pub app_id: i64,
    pub pts: i32,
    pub qts: i32,
    pub date: i32,
    pub seq: i32,
}

#[cfg(any(not(target_arch = "wasm32"), feature = "sqlite"))]
impl From<LegacyLocalUpdatesState> for LocalUpdatesState {
    /// Widens a previously stored cursor without changing its positions.
    fn from(state: LegacyLocalUpdatesState) -> Self {
        Self {
            app_id: state.app_id,
            pts: i64::from(state.pts),
            qts: i64::from(state.qts),
            date: i64::from(state.date),
            seq: i64::from(state.seq),
        }
    }
}

/// 频道 PTS 状态（对应 channel_pts_state 表）
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct LocalChannelState {
    pub app_id: i64,
    pub channel_id: i64,
    pub pts: i32,
}

// ---------------------------------------------------------------------------
// 消息空洞（对应 messages_holes 表, §2.3）
// ---------------------------------------------------------------------------
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageHole {
    pub peer_type: i32,
    pub peer_id: i64,
    pub hole_start: i64,
    pub hole_end: i64,
}

// ---------------------------------------------------------------------------
// 待处理更新（空洞期间暂存, §2.2.5）
// ---------------------------------------------------------------------------
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingUpdate {
    pub update_type: PendingUpdateType,
    pub sequence_value: i64,
    pub pts_count: i32,
    pub channel_id: Option<i64>,
    pub raw_data: Vec<u8>,
    pub received_at: i64,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PendingUpdateType {
    Pts,
    Qts,
    Seq,
    ChannelPts,
}

// ---------------------------------------------------------------------------
// 持久化请求（对应 pending_requests 表, §2.8）
// ---------------------------------------------------------------------------
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingRequest {
    pub local_request_id: i64,
    pub method_id: i32,
    pub method_name: String,
    pub params_data: Vec<u8>,
    pub created_at: i64,
    pub retry_count: i32,
    pub max_retries: i32,
    pub status: PendingRequestStatus,
    pub last_error: Option<String>,
    pub depends_on: Option<i64>,
    pub priority: i32,
    pub extra_data: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(i32)]
pub enum PendingRequestStatus {
    Pending = 0,
    Sending = 1,
    Success = 2,
    Failed = 3,
    // 4 was the removed cross-server pending status (user decision 2026-10-27); never reuse.
    Expired = 5,
}

impl PendingRequestStatus {
    pub fn to_ui_state(self) -> Option<PendingRequestUiState> {
        match self {
            PendingRequestStatus::Pending | PendingRequestStatus::Sending => {
                Some(PendingRequestUiState::Sending)
            }
            PendingRequestStatus::Failed => Some(PendingRequestUiState::Failed),
            PendingRequestStatus::Expired => Some(PendingRequestUiState::Expired),
            PendingRequestStatus::Success => None,
        }
    }

    pub fn allows_manual_retry(self) -> bool {
        matches!(
            self,
            PendingRequestStatus::Failed | PendingRequestStatus::Expired
        )
    }

    pub fn allows_manual_discard(self) -> bool {
        matches!(
            self,
            PendingRequestStatus::Failed | PendingRequestStatus::Expired
        )
    }
}

/// pending request 状态在 UI 侧的标准语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingRequestUiState {
    Sending,
    Failed,
    Expired,
}

impl PendingRequestUiState {
    pub const fn status_key(self) -> &'static str {
        match self {
            PendingRequestUiState::Sending => "sending",
            PendingRequestUiState::Failed => "failed",
            PendingRequestUiState::Expired => "expired",
        }
    }
}

// ---------------------------------------------------------------------------
// 统一更新事件（§2.7.1）
// ---------------------------------------------------------------------------
/// Reason for an account sync error delivered to application listeners.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum SyncErrorReason {
    /// The link tried to confirm beyond the device position delivered to it.
    AckBeyondDelivered,
    /// The server reported a position behind a previously corrected queue.
    PositionAhead { queue: SyncPositionQueue },
}

impl SyncErrorReason {
    /// Creates the stable `sync_error` payload shared by the Web and FFI bindings.
    pub fn event_payload(self, fatal: bool) -> serde_json::Value {
        #[derive(serde::Serialize)]
        struct Payload {
            kind: &'static str,
            fatal: bool,
            #[serde(flatten)]
            reason: SyncErrorReason,
        }

        serde_json::json!(Payload {
            kind: "sync_error",
            fatal,
            reason: self
        })
    }
}

/// Account sync queue reported by a server position guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncPositionQueue {
    /// The authenticated device inbox.
    Qts,
}

/// SDK 统一更新事件类型
///
/// 服务器推送更新和本地操作产生的事件，应用层通过 `UpdateListener` 注册接收。
#[derive(Debug, Clone)]
pub enum SdkUpdate {
    // ===== 服务器推送 =====
    /// 新消息
    NewMessage { message: LocalMessage },
    /// 消息编辑
    MessageEdited { message: LocalMessage },
    /// 消息删除
    MessagesDeleted {
        peer_type: i32,
        peer_id: i64,
        message_ids: Vec<i64>,
    },
    /// 会话更新（未读数/置顶等）
    DialogUpdated { dialog: LocalDialog },
    /// 联系人更新
    ContactUpdated { contact: LocalContact },
    /// 群组/频道信息更新
    ChatUpdated { chat: LocalChat },
    /// 用户在线状态变更
    UserStatusChanged { user_id: i64, status: UserStatus },
    /// 正在输入
    UserTyping {
        peer_type: i32,
        peer_id: i64,
        user_id: i64,
        /// Action state when the update includes an action.
        is_typing: Option<bool>,
    },
    /// 已读回执
    ReadHistoryUpdated {
        peer_type: i32,
        peer_id: i64,
        max_id: i64,
        is_outbox: bool,
    },

    // ===== 本地操作 =====
    /// 持久化请求成功
    PersistentRequestSuccess {
        local_request_id: i64,
        method_id: i32,
        response_data: Vec<u8>,
    },
    /// 持久化请求失败
    PersistentRequestFailed {
        local_request_id: i64,
        method_id: i32,
        error: String,
        retry_count: i32,
    },
    /// 发送消息成功
    MessageSentSuccess {
        local_request_id: i64,
        local_message_id: i64,
        server_message: LocalMessage,
    },
    /// 发送消息失败
    MessageSentFailed {
        local_request_id: i64,
        local_message_id: i64,
        error: String,
    },
    /// 数据库重建完成（updatesTooLong）
    DatabaseRebuilt,
    /// 本地历史区间已失效，应用应刷新对应会话历史。
    HistoryInvalidated {
        peer_type: i32,
        peer_id: i64,
        min_id: i64,
        max_id: i64,
        reason: String,
    },
    /// 加密会话出现同步缺口，应用应触发完整 E2EE 恢复。
    EncryptedSessionGap {
        chat_id: i64,
        from_qts: i64,
        to_qts: i64,
        reason: String,
    },
    /// getDifference 同步完成
    SyncCompleted { updates_applied: u32 },
    /// getDifference 同步进行中
    SyncProgress { current: u32, total: u32 },
    /// A server sync guard rejected a request. Fatal errors halt sync on the link.
    SyncError {
        reason: SyncErrorReason,
        fatal: bool,
    },

    // ===== 连接/状态 =====
    /// 连接状态变化
    ConnectionStateChanged {
        state: crate::messaging_client::ConnectionState,
    },
    /// SDK 初始化完成
    SdkReady,
}

// ---------------------------------------------------------------------------
// 更新侦听器 trait（§2.7.2）
// ---------------------------------------------------------------------------
/// 统一更新侦听器
///
/// 应用层实现此 trait 并通过 `UpdatesSyncManager::register_listener()` 注册。
/// SDK 处理完服务器更新或本地操作后，通过此回调通知应用层。
pub trait UpdateListener: Send + Sync {
    /// 收到更新事件（在 SDK 内部线程调用，不应阻塞）
    fn on_update(&self, update: SdkUpdate);
}

/// No-op 侦听器
pub struct NoOpUpdateListener;

impl UpdateListener for NoOpUpdateListener {
    fn on_update(&self, _update: SdkUpdate) {}
}

// ---------------------------------------------------------------------------
// 辅助类型
// ---------------------------------------------------------------------------
/// 同步进度
#[derive(Debug, Clone)]
pub struct SyncProgress {
    pub current: u32,
    pub total: u32,
    pub is_complete: bool,
}

/// 存储统计
#[derive(Debug, Clone, Default)]
pub struct UpdatesStorageStats {
    pub database_size_bytes: u64,
    pub message_count: u64,
    pub dialog_count: u64,
}

/// 数据保留与维护结果（§20）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdatesDataCleanupStats {
    /// 因“最大保留天数”删除的消息数量（仅非 E2E）
    pub deleted_by_age: u64,
    /// 因“每会话最大消息数”删除的消息数量（仅非 E2E）
    pub deleted_by_dialog_cap: u64,
    /// 因“全局最大消息数”删除的消息数量（仅非 E2E）
    pub deleted_by_total_cap: u64,
    /// 因 TTL 到期删除的消息数量
    pub deleted_by_ttl: u64,
    /// 本次是否执行了 VACUUM
    pub vacuum_executed: bool,
    /// `PRAGMA integrity_check` 是否通过
    pub integrity_ok: bool,
    /// 清理完成后的数据库大小（字节）
    pub database_size_bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::{
        LocalChannel, LocalChat, LocalDialog, LocalMessage, LocalUser, PendingRequestStatus,
        PendingRequestUiState, SystemServiceActionEnvelope, UserStatus,
        SYSTEM_SERVICE_STRUCTURED_ACTION_SCHEMA_VERSION, SYSTEM_SERVICE_STRUCTURED_ACTION_TYPE,
    };
    use im_protocol::protocol::{
        chat, message_reply_header, peer, peer_notify_settings, user, user_status, ChannelCtor,
        Chat, DialogCtor, MessageCtor, MessageReplyHeader, MessageReplyHeaderCtor, Peer,
        PeerChannelCtor, PeerNotifySettings, PeerNotifySettingsCtor, PeerUserCtor, User, UserCtor,
        UserStatus as UkUserStatus, UserStatusOnlineCtor, Username, UsernameCtor,
    };

    #[test]
    fn from_proto_maps_basic_fields() {
        let message = MessageCtor {
            out: Some(true),
            mentioned: Some(true),
            media_unread: Some(false),
            silent: Some(false),
            post: Some(false),
            pinned: Some(true),
            id: 101,
            app_id: None,
            from_id: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: 42,
                    app_id: None,
                })),
            }),
            from_boosts_applied: None,
            peer_id: Some(Peer {
                kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                    channel_id: 5001,
                    app_id: None,
                })),
            }),
            saved_peer_id: None,
            fwd_from: None,
            via_bot_id: Some(77),
            via_business_bot_id: None,
            reply_to: None,
            date: 1_700_000_000,
            message: "hello".to_string(),
            media: None,
            reply_markup: None,
            entities: Vec::new(),
            views: Some(10),
            forwards: Some(2),
            replies: None,
            edit_date: Some(1_700_000_111),
            post_author: Some("author".to_string()),
            grouped_id: Some(9001),
            reactions: None,
            restriction_reason: Vec::new(),
            ttl_period: Some(60),
            quick_reply_shortcut_id: None,
            effect: None,
            factcheck: None,
            report_delivery_until_date: None,
            paid_message_stars: None,
            suggested_post: None,
            schedule_repeat_period: None,
            from_scheduled: None,
            legacy: None,
            edit_hide: None,
            noforwards: None,
            invert_media: None,
            offline: None,
            video_processing_pending: None,
            paid_suggested_post_stars: None,
            paid_suggested_post_ton: None,
        };

        let local = LocalMessage::from_proto(&message, 3, 5001);
        assert_eq!(local.message_id, 101);
        assert_eq!(local.peer_type, 3);
        assert_eq!(local.peer_id, 5001);
        assert_eq!(local.from_id_type, 1);
        assert_eq!(local.from_id, 42);
        assert_eq!(local.message_text.as_deref(), Some("hello"));
        assert_eq!(local.via_bot_id, Some(77));
        assert_eq!(local.views, Some(10));
        assert_eq!(local.forwards, Some(2));
        assert_eq!(local.pending_request_status, None);
        assert!(!local.is_expired_pending_request());
        assert!(local.raw_data.is_some());
    }

    #[test]
    fn from_proto_maps_reply_header_fields() {
        let message = MessageCtor {
            id: 8,
            app_id: None,
            peer_id: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: 1,
                    app_id: None,
                })),
            }),
            date: 123,
            message: String::new(),
            reply_to: Some(MessageReplyHeader {
                kind: Some(message_reply_header::Kind::MessageReplyHeader(
                    MessageReplyHeaderCtor {
                        reply_to_msg_id: Some(66),
                        reply_to_peer_id: Some(Peer {
                            kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                                channel_id: 99,
                                app_id: None,
                            })),
                        }),
                        reply_to_scheduled: None,
                        forum_topic: None,
                        quote: None,
                        reply_from: None,
                        reply_media: None,
                        reply_to_top_id: None,
                        quote_text: None,
                        quote_entities: Vec::new(),
                        quote_offset: None,
                        todo_item_id: None,
                    },
                )),
            }),
            ..Default::default()
        };

        let local = LocalMessage::from_proto(&message, 1, 1);
        assert_eq!(local.reply_to_msg_id, Some(66));
        assert_eq!(local.reply_to_type, Some(3));
        assert_eq!(local.reply_to_peer_id, Some(99));
    }

    #[test]
    fn pending_request_ui_helpers_follow_status_contract() {
        let message = MessageCtor {
            id: 9,
            app_id: None,
            peer_id: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: 11,
                    app_id: None,
                })),
            }),
            date: 123,
            message: "pending".to_string(),
            ..Default::default()
        };
        let mut local = LocalMessage::from_proto(&message, 1, 11);

        local.pending_request_status = Some(PendingRequestStatus::Expired);
        assert_eq!(
            local.pending_request_ui_state(),
            Some(PendingRequestUiState::Expired)
        );
        assert_eq!(local.pending_request_ui_status_key(), Some("expired"));
        assert!(local.can_retry_pending_request());
        assert!(local.can_discard_pending_request());

        local.pending_request_status = Some(PendingRequestStatus::Pending);
        assert_eq!(
            local.pending_request_ui_state(),
            Some(PendingRequestUiState::Sending)
        );
        assert_eq!(local.pending_request_ui_status_key(), Some("sending"));
        assert!(!local.can_retry_pending_request());
        assert!(!local.can_discard_pending_request());

        local.pending_request_status = Some(PendingRequestStatus::Success);
        assert_eq!(local.pending_request_ui_state(), None);
        assert_eq!(local.pending_request_ui_status_key(), None);
        assert!(!local.can_retry_pending_request());
        assert!(!local.can_discard_pending_request());
    }

    #[test]
    fn system_service_action_envelope_parses_when_action_matches() {
        let message = MessageCtor {
            id: 10,
            app_id: None,
            peer_id: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: 12,
                    app_id: None,
                })),
            }),
            date: 123,
            message: "system".to_string(),
            ..Default::default()
        };
        let mut local = LocalMessage::from_proto(&message, 1, 12);
        local.action_type = Some(SYSTEM_SERVICE_STRUCTURED_ACTION_TYPE);
        local.action_data = Some(
            serde_json::to_vec(&SystemServiceActionEnvelope {
                schema_version: SYSTEM_SERVICE_STRUCTURED_ACTION_SCHEMA_VERSION,
                source: "update_applier.system_service".to_string(),
                raw_data_len: 9,
                text: "system".to_string(),
            })
            .expect("encode envelope"),
        );

        let envelope = local
            .system_service_action_envelope()
            .expect("decode envelope");
        assert_eq!(envelope.schema_version, 1);
        assert_eq!(envelope.source, "update_applier.system_service");
        assert_eq!(envelope.raw_data_len, 9);
        assert_eq!(envelope.text, "system");
    }

    #[test]
    fn system_service_action_envelope_returns_none_for_non_matching_action_type() {
        let message = MessageCtor {
            id: 11,
            app_id: None,
            peer_id: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: 13,
                    app_id: None,
                })),
            }),
            date: 123,
            message: "system".to_string(),
            ..Default::default()
        };
        let mut local = LocalMessage::from_proto(&message, 1, 13);
        local.action_type = Some(1);
        local.action_data = Some(br#"{"schema_version":1}"#.to_vec());
        assert!(local.system_service_action_envelope().is_none());
    }

    #[test]
    fn local_dialog_from_proto_maps_peer_and_notify_settings() {
        let dialog = DialogCtor {
            pinned: Some(true),
            unread_mark: Some(true),
            peer: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: 7001,
                    app_id: Some(9),
                })),
            }),
            top_message: 91,
            read_inbox_max_id: 50,
            read_outbox_max_id: 49,
            unread_count: 3,
            unread_mentions_count: 2,
            unread_reactions_count: 1,
            notify_settings: Some(PeerNotifySettings {
                kind: Some(peer_notify_settings::Kind::PeerNotifySettings(
                    PeerNotifySettingsCtor {
                        mute_until: Some(1234),
                        ..Default::default()
                    },
                )),
            }),
            pts: Some(8),
            draft: None,
            folder_id: Some(2),
            ttl_period: Some(60),
            ..Default::default()
        };

        let local = LocalDialog::from_proto(&dialog);
        assert_eq!(local.app_id, 9);
        assert_eq!(local.peer_type, 1);
        assert_eq!(local.peer_id, 7001);
        assert_eq!(local.top_message, 91);
        assert_eq!(local.pts, 8);
        assert_eq!(local.folder_id, 2);
        assert_eq!(local.ttl_period, Some(60));
        assert_eq!(local.notify_mute_until, Some(1234));
        assert!(local.is_pinned);
        assert!(local.is_unread_mark);
    }

    #[test]
    fn local_user_from_proto_maps_active_username_and_status() {
        let user = User {
            kind: Some(user::Kind::User(UserCtor {
                id: 9001,
                first_name: Some("Ada".into()),
                last_name: Some("Lovelace".into()),
                username: Some("legacy_name".into()),
                usernames: vec![Username {
                    kind: Some(im_protocol::protocol::username::Kind::Username(
                        UsernameCtor {
                            username: "ada_active".into(),
                            editable: Some(false),
                            active: Some(true),
                        },
                    )),
                }],
                status: Some(UkUserStatus {
                    kind: Some(user_status::Kind::UserStatusOnline(UserStatusOnlineCtor {
                        expires: 999,
                    })),
                }),
                verified: Some(true),
                premium: Some(true),
                ..Default::default()
            })),
        };

        let local = LocalUser::from_proto(&user).expect("user should map");
        assert_eq!(local.app_id, 0);
        assert_eq!(local.user_id, 9001);
        assert_eq!(local.first_name, "Ada");
        assert_eq!(local.last_name, "Lovelace");
        assert_eq!(local.username.as_deref(), Some("ada_active"));
        assert_eq!(local.status, UserStatus::Online { expires: 999 });
        assert!(local.is_verified);
        assert!(local.is_premium);
    }

    #[test]
    fn local_chat_and_channel_from_proto_map_variants() {
        let chat = Chat {
            kind: Some(chat::Kind::Chat(im_protocol::protocol::ChatCtor {
                id: 2001,
                title: "Group".into(),
                participants_count: 20,
                date: 123,
                version: 2,
                creator: Some(true),
                ..Default::default()
            })),
        };
        let local_chat = LocalChat::from_proto(&chat).expect("chat should map");
        assert_eq!(local_chat.app_id, 0);
        assert_eq!(local_chat.chat_id, 2001);
        assert_eq!(local_chat.title, "Group");
        assert_eq!(local_chat.participants_count, 20);
        assert!(local_chat.is_creator);

        let channel = Chat {
            kind: Some(chat::Kind::Channel(ChannelCtor {
                id: 3001,
                access_hash: Some(88),
                title: "News".into(),
                megagroup: Some(true),
                forum: Some(true),
                participants_count: Some(99),
                ..Default::default()
            })),
        };
        let local_channel = LocalChannel::from_proto(&channel).expect("channel should map");
        assert_eq!(local_channel.app_id, 0);
        assert_eq!(local_channel.channel_id, 3001);
        assert_eq!(local_channel.access_hash, 88);
        assert_eq!(local_channel.title, "News");
        assert_eq!(local_channel.participants_count, Some(99));
        assert!(local_channel.is_megagroup);
        assert!(local_channel.is_forum);
    }
}
