//! SDK 对外公共 API（§11-§20）
//!
//! 面向应用层的统一入口，编排 UpdatesSyncManager + PeerSession + 存储。

mod push_tokens;

pub use push_tokens::PushTokenProvider;

use crate::dialog_id::{DialogId, PeerType as DialogPeerType};
use crate::errors::SdkError;
use crate::group_channel_session::SessionRpcTransport;
use crate::im_protocol_adapter::AccountWakeupHandler;
use crate::lock::Mutex;
use crate::messaging_client::ConnectionState;
#[cfg(feature = "p2p")]
use crate::p2p::{
    P2pMailboxStore, P2pMailboxSyncConfig, P2pMailboxSyncService, P2pMailboxSyncSummary,
};
use crate::updates::persistent_request::PersistentRequestManager;
use crate::updates::sync_manager::{
    E2eeMetricsSnapshot as UpdatesE2eeMetricsSnapshot, RpcTimeoutChecker,
};
use crate::updates::{
    PendingRequest, PendingRequestStatus, UpdateListener, UpdatesConfig, UpdatesStorage,
    UpdatesSyncManager,
};
use im_protocol::protocol::{
    account_authorizations, account_password, auth_sent_code, authorization, channel_participant,
    channel_participants_filter, channels_channel_participants, chat, chat_full, chat_participant,
    chat_participants, contact, contacts_blocked, contacts_contacts, contacts_found,
    contacts_imported_contacts, dialog, draft_message, forum_topic, imported_contact,
    input_channel, input_check_password_srp, input_dialog_peer, input_document, input_notify_peer,
    input_peer, input_sticker_set, input_user, message_action, message_reactions,
    messages_all_stickers, messages_chat_full, messages_faved_stickers, messages_featured_stickers,
    messages_forum_topics, messages_found_sticker_sets, messages_invited_users, messages_messages,
    messages_peer_dialogs, messages_recent_stickers, messages_sticker_set, messages_stickers,
    password_kdf_algo, peer, peer_blocked, reaction, send_message_action, sticker_set_covered,
    uk_message, uk_update, uk_updates, user, user_status, users_user_full,
    AccountGetAuthorizationsRequest, AccountGetAuthorizationsResponse,
    AccountGetNotifySettingsRequest, AccountGetNotifySettingsResponse, AccountGetPasswordRequest,
    AccountGetPasswordResponse, AccountGetPrivacyRequest, AccountGetPrivacyResponse,
    AccountPrivacyRules, AccountResetAuthorizationRequest, AccountResetAuthorizationResponse,
    AccountResetNotifySettingsRequest, AccountResetNotifySettingsResponse,
    AccountSetAuthorizationTtlRequest, AccountSetAuthorizationTtlResponse,
    AccountSetPrivacyRequest, AccountSetPrivacyResponse, AccountUpdateNotifySettingsRequest,
    AccountUpdateNotifySettingsResponse, AccountUpdateProfileRequest, AccountUpdateProfileResponse,
    AccountUpdateUsernameRequest, AccountUpdateUsernameResponse, ApiMethodId,
    AuthCancelCodeRequest, AuthCancelCodeResponse, AuthCheckPasswordRequest,
    AuthCheckPasswordResponse, AuthLogOutRequest, AuthLogOutResponse, AuthResendCodeRequest,
    AuthResendCodeResponse, AuthResetAuthorizationsRequest, AuthResetAuthorizationsResponse,
    AuthSendCodeRequest, AuthSendCodeResponse, AuthSignInRequest, AuthSignInResponse,
    AuthSignUpRequest, AuthSignUpResponse, ChannelParticipant, ChannelParticipantsAdminsCtor,
    ChannelParticipantsBannedCtor, ChannelParticipantsBotsCtor, ChannelParticipantsContactsCtor,
    ChannelParticipantsFilter, ChannelParticipantsKickedCtor, ChannelParticipantsRecentCtor,
    ChannelParticipantsSearchCtor, ChannelsCreateChannelRequest, ChannelsCreateChannelResponse,
    ChannelsDeleteMessagesRequest, ChannelsEditAdminRequest, ChannelsEditAdminResponse,
    ChannelsEditBannedRequest, ChannelsEditBannedResponse, ChannelsEditTitleRequest,
    ChannelsEditTitleResponse, ChannelsGetFullChannelRequest, ChannelsGetFullChannelResponse,
    ChannelsGetParticipantsRequest, ChannelsGetParticipantsResponse, ChannelsJoinChannelRequest,
    ChannelsJoinChannelResponse, ChannelsLeaveChannelRequest, ChannelsLeaveChannelResponse,
    ChannelsReadHistoryRequest, ChannelsReportAntiSpamFalsePositiveRequest,
    ChannelsReportAntiSpamFalsePositiveResponse, ChannelsReportSpamRequest,
    ChannelsReportSpamResponse, ChannelsToggleForumRequest, ChannelsToggleForumResponse,
    ChannelsToggleSlowModeRequest, ChannelsToggleSlowModeResponse, ChatAdminRights,
    ChatBannedRights, ChatFull, ChatParticipant, Contact, ContactsAddContactRequest,
    ContactsAddContactResponse, ContactsBlockRequest, ContactsBlockResponse,
    ContactsDeleteContactsRequest, ContactsDeleteContactsResponse, ContactsGetBlockedRequest,
    ContactsGetBlockedResponse, ContactsGetContactsRequest, ContactsGetContactsResponse,
    ContactsImportContactsRequest, ContactsImportContactsResponse, ContactsSearchRequest,
    ContactsSearchResponse, ContactsUnblockRequest, ContactsUnblockResponse, Document, ForumTopic,
    InputChannel, InputChannelCtor, InputChatPhoto, InputCheckPasswordSrp,
    InputCheckPasswordSrpCtor, InputContact, InputDialogPeer, InputDialogPeerCtor, InputDocument,
    InputDocumentCtor, InputMedia, InputNotifyPeer, InputNotifyPeerCtor, InputPeer,
    InputPeerChannelCtor, InputPeerChatCtor, InputPeerNotifySettings, InputPeerUserCtor,
    InputPrivacyKey, InputPrivacyRule, InputStickerSet, InputStickerSetIdCtor, InputUser,
    InputUserCtor, InputUserSelfCtor, MessageReactions, MessageReactionsCtor, MessageServiceCtor,
    MessagesAddChatUserRequest, MessagesAddChatUserResponse, MessagesChatFull,
    MessagesChatFullCtor, MessagesClearAllDraftsRequest, MessagesClearAllDraftsResponse,
    MessagesCreateChatRequest, MessagesCreateChatResponse, MessagesCreateForumTopicRequest,
    MessagesCreateForumTopicResponse, MessagesDeleteChatUserRequest,
    MessagesDeleteChatUserResponse, MessagesDeleteMessagesRequest,
    MessagesDeleteTopicHistoryRequest, MessagesDeleteTopicHistoryResponse,
    MessagesEditChatAboutRequest, MessagesEditChatAboutResponse, MessagesEditChatPhotoRequest,
    MessagesEditChatPhotoResponse, MessagesEditChatTitleRequest, MessagesEditChatTitleResponse,
    MessagesEditForumTopicRequest, MessagesEditForumTopicResponse, MessagesEditMessageRequest,
    MessagesFaveStickerRequest, MessagesFaveStickerResponse, MessagesForumTopics,
    MessagesForwardMessagesRequest, MessagesGetAllDraftsRequest, MessagesGetAllDraftsResponse,
    MessagesGetAllStickersRequest, MessagesGetAllStickersResponse,
    MessagesGetCustomEmojiDocumentsRequest, MessagesGetCustomEmojiDocumentsResponse,
    MessagesGetFavedStickersRequest, MessagesGetFavedStickersResponse,
    MessagesGetFeaturedStickersRequest, MessagesGetFeaturedStickersResponse,
    MessagesGetForumTopicsByIdRequest, MessagesGetForumTopicsByIdResponse,
    MessagesGetForumTopicsRequest, MessagesGetForumTopicsResponse, MessagesGetFullChatRequest,
    MessagesGetFullChatResponse, MessagesGetHistoryRequest, MessagesGetHistoryResponse,
    MessagesGetMessagesReactionsRequest, MessagesGetMessagesReactionsResponse,
    MessagesGetPeerDialogsRequest, MessagesGetPeerDialogsResponse,
    MessagesGetRecentStickersRequest, MessagesGetRecentStickersResponse,
    MessagesGetStickerSetRequest, MessagesGetStickerSetResponse, MessagesGetStickersRequest,
    MessagesGetStickersResponse, MessagesInstallStickerSetRequest,
    MessagesInstallStickerSetResponse, MessagesPeerDialogsCtor, MessagesReadHistoryRequest,
    MessagesReadHistoryResponse, MessagesReorderStickerSetsRequest,
    MessagesReorderStickerSetsResponse, MessagesSaveDraftRequest, MessagesSaveDraftResponse,
    MessagesSaveRecentStickerRequest, MessagesSaveRecentStickerResponse,
    MessagesSearchStickerSetsRequest, MessagesSearchStickerSetsResponse, MessagesSendMediaRequest,
    MessagesSendMessageRequest, MessagesSendReactionRequest, MessagesSendReactionResponse,
    MessagesSetTypingRequest, MessagesStickerSet, MessagesUninstallStickerSetRequest,
    MessagesUninstallStickerSetResponse, MessagesUpdatePinnedForumTopicRequest,
    MessagesUpdatePinnedForumTopicResponse, PeerNotifySettings, Reaction, ReactionCustomEmojiCtor,
    ReactionEmojiCtor, ReactionPaidCtor, SendMessageAction, SendMessageCancelActionCtor,
    SendMessageTypingActionCtor, StickerSet, UkUpdate, UkUpdates, UserFull,
    UsersGetFullUserRequest, UsersGetFullUserResponse, UsersGetUsersRequest, UsersGetUsersResponse,
};
use num_bigint::BigUint;
use pbkdf2::pbkdf2_hmac;
use prost::Message;
use sha2::{Digest, Sha256, Sha512};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use tracing::debug;

const PEER_TYPE_USER: i32 = 1;
const PEER_TYPE_CHAT: i32 = 2;
const PEER_TYPE_CHANNEL: i32 = 3;
const UNKNOWN_ACCESS_HASH: i64 = 0;

const PRIORITY_SEND_MESSAGE: i32 = 10;
const PRIORITY_EDIT_MESSAGE: i32 = 9;
const PRIORITY_DELETE_MESSAGE: i32 = 8;
const PRIORITY_FORWARD_MESSAGE: i32 = 8;
const DEFAULT_AUTH_API_ID: i32 = 1;
const DEFAULT_AUTH_API_HASH: &str = "mp-sdk";
const RETENTION_VACUUM_INTERVAL_SECS: i64 = 7 * 24 * 60 * 60;

static NEXT_RANDOM_ID: AtomicI64 = AtomicI64::new(1);

/// 已登录设备会话信息（§13.2）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkAuthorization {
    pub session_id: i64,
    pub device_model: String,
    pub platform: String,
    pub system_version: String,
    pub app_name: String,
    pub app_version: String,
    pub ip: String,
    pub country: String,
    pub region: String,
    pub api_id: i32,
    pub is_current: bool,
    pub date_created: i32,
    pub date_active: i32,
}

/// 联系人视图（联系人关系 + 用户资料）
#[derive(Debug, Clone)]
pub struct SdkContact {
    pub contact: crate::updates::LocalContact,
    pub user: Option<crate::updates::LocalUser>,
}

/// 导入联系人结果条目
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkImportedContact {
    pub user_id: i64,
    pub client_id: i64,
}

/// 导入联系人聚合结果
#[derive(Debug, Clone)]
pub struct SdkImportContactsResult {
    pub imported: Vec<SdkImportedContact>,
    pub retry_client_ids: Vec<i64>,
    pub users: Vec<crate::updates::LocalUser>,
}

/// 黑名单条目（§18.3）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkBlockedPeer {
    pub peer_type: i32,
    pub peer_id: i64,
    pub date: i32,
}

/// 草稿消息视图（§11.7）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkDraftMessage {
    pub message: String,
    pub date: i64,
    pub has_media: bool,
    pub no_webpage: bool,
}

/// 群成员角色（§12.1）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdkChatMemberRole {
    Member,
    Creator,
    Admin,
}

/// 群成员视图（§12.1）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkChatMember {
    pub user_id: i64,
    pub inviter_id: Option<i64>,
    pub date: Option<i32>,
    pub role: SdkChatMemberRole,
}

/// 频道成员角色（§12.2）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdkChannelMemberRole {
    Member,
    SelfMember,
    Creator,
    Admin,
    Banned,
    Left,
}

/// 频道成员视图（§12.2）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkChannelMember {
    pub role: SdkChannelMemberRole,
    pub user_id: Option<i64>,
    pub peer_type: Option<i32>,
    pub peer_id: Option<i64>,
    pub inviter_id: Option<i64>,
    pub promoted_by: Option<i64>,
    pub kicked_by: Option<i64>,
    pub date: Option<i32>,
    pub rank: Option<String>,
    pub is_left: bool,
}

/// 频道成员过滤器（§12.2）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SdkChannelMembersFilter {
    Recent,
    Admins,
    Kicked(String),
    Banned(String),
    Bots,
    Search(String),
    Contacts(String),
}

/// 论坛话题视图（§12.4）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkForumTopic {
    pub channel_id: i64,
    pub topic_id: i64,
    pub title: String,
    pub icon_color: Option<i32>,
    pub icon_emoji_id: Option<i64>,
    pub top_message_id: i64,
    pub date: i64,
    pub unread_count: i32,
    pub unread_mentions_count: i32,
    pub unread_reactions_count: i32,
    pub is_my: bool,
    pub is_closed: bool,
    pub is_pinned: bool,
    pub is_hidden: bool,
    pub is_deleted: bool,
}

/// 发送反应的 SDK 输入模型（§19.3）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SdkReactionInput {
    Emoji(String),
    CustomEmoji(i64),
    Paid,
}

/// 数据保留策略（§20.1）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SdkRetentionPolicy {
    /// 最大消息保留天数（None 表示不按天数清理）
    pub max_message_age_days: Option<u64>,
    /// 每个会话最大保留消息数（None 表示不限）
    pub max_messages_per_dialog: Option<u64>,
    /// 全局最大保留消息数（None 表示不限）
    pub max_total_messages: Option<u64>,
}

/// SDK 普通消息空洞指标快照。
///
/// 这些计数只包含本 `SdkApi` 实例经由高层 hole-aware 历史 API 产生的行为，
/// 用于应用层观测和测试，不包含直接调用底层 `UpdatesStorage` 的诊断路径。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SdkHoleMetricsSnapshot {
    /// 打开普通会话空洞的次数。
    pub hole_open_total: u64,
    /// 高层历史读取命中普通消息空洞的次数。
    pub hole_hit_total: u64,
    /// 远端返回消息后关闭普通消息空洞的次数。
    pub hole_close_total: u64,
    /// 因空洞命中触发 `messages.getHistory` 的次数。
    pub history_fetch_total: u64,
}

/// SDK E2EE/QTS 同步指标快照。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SdkE2eeMetricsSnapshot {
    /// E2EE/QTS 更新本地提交成功并发送确认的次数。
    pub e2ee_sync_batch_total: u64,
    /// 新 E2EE 更新因解密/验签/落库失败回滚的次数。
    pub e2ee_sync_rollback_total: u64,
    /// 新 E2EE 解密失败次数。
    pub decrypt_failure_total: u64,
}

impl From<UpdatesE2eeMetricsSnapshot> for SdkE2eeMetricsSnapshot {
    fn from(value: UpdatesE2eeMetricsSnapshot) -> Self {
        Self {
            e2ee_sync_batch_total: value.e2ee_sync_batch_total,
            e2ee_sync_rollback_total: value.e2ee_sync_rollback_total,
            decrypt_failure_total: value.decrypt_failure_total,
        }
    }
}

/// 应用层会话摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkDialogSummary {
    pub dialog_id: DialogId,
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
    pub updated_at: i64,
}

impl SdkDialogSummary {
    /// Builds from local.
    pub fn from_local(dialog: crate::updates::LocalDialog) -> std::result::Result<Self, SdkError> {
        let peer_type = dialog_peer_type_from_i32(dialog.peer_type)?;
        Ok(Self {
            dialog_id: DialogId::new(dialog.app_id, peer_type, dialog.peer_id),
            peer_type: dialog.peer_type,
            peer_id: dialog.peer_id,
            top_message: dialog.top_message,
            read_inbox_max: dialog.read_inbox_max,
            read_outbox_max: dialog.read_outbox_max,
            unread_count: dialog.unread_count,
            unread_mentions: dialog.unread_mentions,
            unread_reactions: dialog.unread_reactions,
            pts: dialog.pts,
            folder_id: dialog.folder_id,
            ttl_period: dialog.ttl_period,
            has_draft: dialog.has_draft,
            pinned_order: dialog.pinned_order,
            is_pinned: dialog.is_pinned,
            is_unread_mark: dialog.is_unread_mark,
            notify_mute_until: dialog.notify_mute_until,
            updated_at: dialog.updated_at,
        })
    }
}

/// 应用层会话分页结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkDialogPage {
    pub dialogs: Vec<SdkDialogSummary>,
    pub folder_id: i32,
    pub limit: usize,
    pub offset: usize,
    pub next_offset: Option<usize>,
}

#[derive(Debug, Default)]
struct SdkHoleMetrics {
    hole_open_total: AtomicU64,
    hole_hit_total: AtomicU64,
    hole_close_total: AtomicU64,
    history_fetch_total: AtomicU64,
}

impl SdkHoleMetrics {
    fn snapshot(&self) -> SdkHoleMetricsSnapshot {
        SdkHoleMetricsSnapshot {
            hole_open_total: self.hole_open_total.load(Ordering::Relaxed),
            hole_hit_total: self.hole_hit_total.load(Ordering::Relaxed),
            hole_close_total: self.hole_close_total.load(Ordering::Relaxed),
            history_fetch_total: self.history_fetch_total.load(Ordering::Relaxed),
        }
    }

    fn record_hole_open(&self) {
        self.hole_open_total.fetch_add(1, Ordering::Relaxed);
    }

    fn record_hole_hit(&self) {
        self.hole_hit_total.fetch_add(1, Ordering::Relaxed);
    }

    fn record_hole_close(&self) {
        self.hole_close_total.fetch_add(1, Ordering::Relaxed);
    }

    fn record_history_fetch(&self) {
        self.history_fetch_total.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(all(feature = "p2p", not(target_arch = "wasm32")))]
type MailboxStorage = Arc<dyn P2pMailboxStore>;
#[cfg(all(feature = "p2p", target_arch = "wasm32"))]
type MailboxStorage = send_wrapper::SendWrapper<Arc<dyn P2pMailboxStore>>;

/// SDK 对外公共 API
///
/// 应用层通过此结构调用所有 SDK 功能。
pub struct SdkApi {
    /// 初始化标记
    initialized: bool,
    /// Serializes token registration and logout for this runtime.
    push_tokens: tokio::sync::Mutex<push_tokens::PushTokens>,
    /// Updates 存储（用于 failed request 查询等）
    updates_storage: Option<Arc<dyn UpdatesStorage>>,
    /// 持久化请求管理器（用于重试/取消）
    persistent_requests: Option<Arc<PersistentRequestManager>>,
    /// 直接 RPC 传输（用于非持久化实时接口）
    rpc_transport: Option<Arc<dyn SessionRpcTransport>>,
    /// Updates 同步管理器（用于登录成功后初始化状态机）
    updates_sync_manager: Option<Arc<UpdatesSyncManager>>,
    /// P2P 存储（用于 mailbox pull 后本地持久化再 ack-delete）
    #[cfg(feature = "p2p")]
    p2p_mailbox_storage: Option<MailboxStorage>,
    /// 正在执行的历史补洞请求；相同 app/peer/range/方向并发时只允许一个 RPC。
    in_flight_history_fetches:
        Arc<Mutex<std::collections::HashMap<HistoryFetchKey, Arc<tokio::sync::Notify>>>>,
    /// SDK 空洞观测指标。
    hole_metrics: Arc<SdkHoleMetrics>,
    /// 当前 SDK 实例所属 app_id（0 表示兼容单租户/历史模式）
    app_id: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct HistoryFetchKey {
    app_id: i64,
    peer_type: i32,
    peer_id: i64,
    range_min: i64,
    range_max: i64,
    operation: &'static str,
}

impl SdkApi {
    /// 创建未接线的 API 壳层（兼容旧调用方）
    pub fn new() -> Self {
        Self {
            initialized: false,
            push_tokens: Default::default(),
            updates_storage: None,
            persistent_requests: None,
            rpc_transport: None,
            updates_sync_manager: None,
            #[cfg(feature = "p2p")]
            p2p_mailbox_storage: None,
            in_flight_history_fetches: Arc::new(Mutex::new(std::collections::HashMap::new())),
            hole_metrics: Arc::new(SdkHoleMetrics::default()),
            app_id: 0,
        }
    }

    /// 使用已创建的持久化请求依赖构造 API。
    pub fn with_persistent_request_manager(
        updates_storage: Arc<dyn UpdatesStorage>,
        persistent_requests: Arc<PersistentRequestManager>,
    ) -> Self {
        Self {
            initialized: true,
            push_tokens: Default::default(),
            updates_storage: Some(updates_storage),
            persistent_requests: Some(persistent_requests),
            rpc_transport: None,
            updates_sync_manager: None,
            #[cfg(feature = "p2p")]
            p2p_mailbox_storage: None,
            in_flight_history_fetches: Arc::new(Mutex::new(std::collections::HashMap::new())),
            hole_metrics: Arc::new(SdkHoleMetrics::default()),
            app_id: 0,
        }
    }

    /// 使用 Updates 配置构造并接线持久化请求管理器。
    pub fn with_updates_runtime(
        updates_storage: Arc<dyn UpdatesStorage>,
        rpc: Arc<dyn SessionRpcTransport>,
        updates_config: &UpdatesConfig,
    ) -> Self {
        let persistent_requests = Arc::new(PersistentRequestManager::new(
            updates_storage.clone(),
            rpc.clone(),
            updates_config.persistent_request_max_retries,
            updates_config.persistent_request_retry_delays_secs.clone(),
        ));
        let updates_sync_manager = Arc::new(UpdatesSyncManager::new(
            updates_storage.clone(),
            rpc.clone(),
            updates_config.clone(),
        ));
        let handler: Arc<dyn AccountWakeupHandler> = updates_sync_manager.clone();
        rpc.register_account_wakeup_handler(Arc::downgrade(&handler));
        Self {
            initialized: true,
            push_tokens: Default::default(),
            updates_storage: Some(updates_storage),
            persistent_requests: Some(persistent_requests),
            rpc_transport: Some(rpc),
            updates_sync_manager: Some(updates_sync_manager),
            #[cfg(feature = "p2p")]
            p2p_mailbox_storage: None,
            in_flight_history_fetches: Arc::new(Mutex::new(std::collections::HashMap::new())),
            hole_metrics: Arc::new(SdkHoleMetrics::default()),
            app_id: 0,
        }
    }

    /// 为 SDK API 设置 app_id 隔离域（返回更新后的实例）
    pub fn with_app_id(mut self, app_id: i64) -> Self {
        self.app_id = app_id;
        self
    }

    /// Checks the first committed account difference on the currently authenticated link.
    #[cfg(all(feature = "im", feature = "updates"))]
    pub(crate) fn envelope_caught_up(&self) -> bool {
        self.updates_sync_manager
            .as_ref()
            .is_some_and(|manager| manager.envelope_caught_up())
    }

    #[cfg(feature = "p2p")]
    /// 注入 SDK P2P 存储，用于 `p2p.mailboxPull` 拉取后的本地落库与 ack-delete。
    pub fn with_p2p_mailbox_storage(
        mut self,
        p2p_mailbox_storage: Arc<dyn P2pMailboxStore>,
    ) -> Self {
        // The browser backend stays on the event loop where it was created.
        #[cfg(target_arch = "wasm32")]
        let p2p_mailbox_storage = send_wrapper::SendWrapper::new(p2p_mailbox_storage);
        self.p2p_mailbox_storage = Some(p2p_mailbox_storage);
        self
    }

    #[cfg(feature = "p2p")]
    /// Alias for callers that already name the storage as P2P storage.
    pub fn with_p2p_storage(self, p2p_storage: Arc<dyn P2pMailboxStore>) -> Self {
        self.with_p2p_mailbox_storage(p2p_storage)
    }

    /// 获取当前 SDK API 的 app_id 隔离域
    pub fn app_id(&self) -> i64 {
        self.app_id
    }

    #[cfg(feature = "p2p")]
    /// 获取已注入的 P2P mailbox 存储。
    pub fn p2p_mailbox_storage(&self) -> Option<&Arc<dyn P2pMailboxStore>> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.p2p_mailbox_storage.as_ref();
        #[cfg(target_arch = "wasm32")]
        self.p2p_mailbox_storage.as_deref()
    }

    /// 读取 SDK 普通消息空洞指标快照。
    pub fn hole_metrics_snapshot(&self) -> SdkHoleMetricsSnapshot {
        self.hole_metrics.snapshot()
    }

    /// 读取 SDK E2EE/QTS 同步指标快照。
    pub fn e2ee_metrics_snapshot(&self) -> SdkE2eeMetricsSnapshot {
        self.updates_sync_manager
            .as_ref()
            .map(|manager| SdkE2eeMetricsSnapshot::from(manager.e2ee_metrics_snapshot()))
            .unwrap_or_default()
    }

    /// 分页读取本地会话列表。
    pub async fn get_dialogs_page(
        &self,
        folder_id: i32,
        limit: usize,
        offset: usize,
    ) -> std::result::Result<SdkDialogPage, SdkError> {
        if folder_id < 0 {
            return Err(SdkError::invalid_input("folder_id must be non-negative"));
        }
        if limit == 0 {
            return Err(SdkError::invalid_input("limit must be greater than zero"));
        }

        let dialogs = if let Some(manager) = &self.updates_sync_manager {
            manager.read_dialogs_page(folder_id, limit, offset).await?
        } else {
            self.storage("get_dialogs_page")?
                .get_dialogs(folder_id, limit, offset)
                .await?
        };
        let dialogs = dialogs
            .into_iter()
            .map(SdkDialogSummary::from_local)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let next_offset = (dialogs.len() == limit).then_some(offset.saturating_add(dialogs.len()));

        Ok(SdkDialogPage {
            dialogs,
            folder_id,
            limit,
            offset,
            next_offset,
        })
    }

    /// 按会话坐标读取本地会话摘要。
    pub async fn get_dialog(
        &self,
        peer_type: i32,
        peer_id: i64,
    ) -> std::result::Result<Option<SdkDialogSummary>, SdkError> {
        validate_peer(peer_type, peer_id)?;
        let dialog = if let Some(manager) = &self.updates_sync_manager {
            manager.read_dialog(peer_type, peer_id).await?
        } else {
            self.storage("get_dialog")?
                .get_dialog(peer_type, peer_id)
                .await?
        };
        dialog.map(SdkDialogSummary::from_local).transpose()
    }

    /// 按跨平台会话 ID 读取本地会话摘要。
    pub async fn get_dialog_by_id(
        &self,
        dialog_id: DialogId,
    ) -> std::result::Result<Option<SdkDialogSummary>, SdkError> {
        if dialog_id.app_id != self.app_id {
            return Err(SdkError::invalid_input(
                "dialog_id app_id must match SDK app_id",
            ));
        }
        let peer_type = dialog_peer_type_to_i32(dialog_id.peer_type);
        self.get_dialog(peer_type, dialog_id.peer_id).await
    }

    /// 读取本地会话顶部消息 ID。
    ///
    /// 高层历史加载入口可用该值作为 backward cursor，避免用无界 cursor
    /// 计算出远离真实会话的历史范围而绕过本地空洞表。
    pub async fn get_dialog_top_message(
        &self,
        peer_type: i32,
        peer_id: i64,
    ) -> std::result::Result<Option<i64>, SdkError> {
        validate_peer(peer_type, peer_id)?;
        Ok(self
            .storage("get_dialog_top_message")?
            .get_dialog(peer_type, peer_id)
            .await?
            .map(|dialog| dialog.top_message)
            .filter(|top_message| *top_message > 0))
    }

    /// 确保普通会话首次打开时已按顶部消息创建本地空洞。
    ///
    /// E2EE 会话不得调用该方法；E2EE 离线密文同步走 QTS 或 P2P mailbox。
    pub async fn ensure_dialog_holes_initialized(
        &self,
        peer_type: i32,
        peer_id: i64,
        top_message_id: i64,
    ) -> std::result::Result<(), SdkError> {
        validate_peer(peer_type, peer_id)?;
        if top_message_id <= 0 {
            return Err(SdkError::invalid_input("top_message_id must be positive"));
        }
        let storage = self.storage("ensure_dialog_holes_initialized")?;
        if storage.has_holes(peer_type, peer_id).await? {
            debug!(
                app_id = self.app_id,
                peer_type, peer_id, top_message_id, "sdk message holes already initialized"
            );
            return Ok(());
        }

        storage
            .create_first_holes(peer_type, peer_id, top_message_id)
            .await?;
        self.hole_metrics.record_hole_open();
        tracing::info!(
            app_id = self.app_id,
            peer_type,
            peer_id,
            top_message_id,
            "sdk_message_hole_open"
        );
        Ok(())
    }

    fn request_manager(
        &self,
        operation: &'static str,
    ) -> std::result::Result<&PersistentRequestManager, SdkError> {
        self.persistent_requests
            .as_deref()
            .ok_or_else(|| unwired_error(operation))
    }

    fn storage(
        &self,
        operation: &'static str,
    ) -> std::result::Result<&Arc<dyn UpdatesStorage>, SdkError> {
        self.updates_storage
            .as_ref()
            .ok_or_else(|| unwired_error(operation))
    }

    fn rpc(
        &self,
        operation: &'static str,
    ) -> std::result::Result<&Arc<dyn SessionRpcTransport>, SdkError> {
        self.rpc_transport
            .as_ref()
            .ok_or_else(|| unwired_error(operation))
    }

    #[cfg(feature = "p2p")]
    fn required_p2p_mailbox_storage(
        &self,
        operation: &'static str,
    ) -> std::result::Result<&Arc<dyn P2pMailboxStore>, SdkError> {
        self.p2p_mailbox_storage()
            .ok_or_else(|| unwired_error(operation))
    }

    async fn call_rpc_with_response<TReq, TResp>(
        &self,
        operation: &'static str,
        method_id: i32,
        request: &TReq,
    ) -> std::result::Result<TResp, SdkError>
    where
        TReq: Message,
        TResp: Message + Default,
    {
        let response_bytes = self
            .rpc(operation)?
            .call_with_response(method_id, request.encode_to_vec())
            .await?;

        TResp::decode(response_bytes.as_slice()).map_err(|err| {
            SdkError::Serialization(format!(
                "failed to decode '{}' response (method_id={}): {}",
                operation, method_id, err
            ))
        })
    }

    /// Update the authenticated user's authorization TTL through the configured SDK transport.
    pub async fn account_set_authorization_ttl(
        &self,
        authorization_ttl_days: i32,
    ) -> std::result::Result<bool, SdkError> {
        if !(1..=3650).contains(&authorization_ttl_days) {
            return Err(SdkError::invalid_input(
                "account.setAuthorizationTTL authorization_ttl_days must be in 1..=3650",
            ));
        }
        let response: AccountSetAuthorizationTtlResponse = self
            .call_rpc_with_response(
                "account_set_authorization_ttl",
                ApiMethodId::ApiAccountSetauthorizationttl as i32,
                &AccountSetAuthorizationTtlRequest {
                    authorization_ttl_days,
                },
            )
            .await?;
        Ok(response.result)
    }

    fn ensure_initialized(&self) -> std::result::Result<(), SdkError> {
        if !self.initialized {
            return Err(SdkError::invalid_input("sdk api is not initialized"));
        }
        Ok(())
    }

    fn input_peer_from_coords(
        &self,
        peer_type: i32,
        peer_id: i64,
    ) -> std::result::Result<InputPeer, SdkError> {
        input_peer_from_coords(peer_type, peer_id, normalized_app_id(self.app_id))
    }

    fn input_dialog_peer_from_coords(
        &self,
        peer_type: i32,
        peer_id: i64,
    ) -> std::result::Result<InputDialogPeer, SdkError> {
        input_dialog_peer_from_coords(peer_type, peer_id, normalized_app_id(self.app_id))
    }

    fn input_notify_peer_from_coords(
        &self,
        peer_type: i32,
        peer_id: i64,
    ) -> std::result::Result<InputNotifyPeer, SdkError> {
        input_notify_peer_from_coords(peer_type, peer_id, normalized_app_id(self.app_id))
    }

    /// 认证成功后的同步初始化（§13.1）
    async fn initialize_updates_after_auth(
        &self,
        operation: &'static str,
    ) -> std::result::Result<(), SdkError> {
        if let Some(sync_manager) = self.updates_sync_manager.as_ref() {
            debug!(
                operation,
                "sdk_api auth succeeded, initializing updates sync manager"
            );
            sync_manager.initialize().await?;
        }
        Ok(())
    }

    /// 注入 im-protocol RPC 超时检测器（§需求 2.9.3）
    pub fn attach_rpc_timeout_checker(
        &self,
        checker: Arc<dyn RpcTimeoutChecker>,
    ) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        if let Some(sync_manager) = self.updates_sync_manager.as_ref() {
            sync_manager.set_rpc_timeout_checker(checker);
            Ok(())
        } else {
            Err(unwired_error("attach_rpc_timeout_checker"))
        }
    }

    /// Register SDK update listener for `SdkUpdate` events.
    pub fn register_update_listener(
        &self,
        listener: Arc<dyn UpdateListener>,
    ) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        if let Some(sync_manager) = self.updates_sync_manager.as_ref() {
            sync_manager.register_listener(listener);
            Ok(())
        } else {
            Err(unwired_error("register_update_listener"))
        }
    }

    /// Unregister SDK update listener.
    pub fn unregister_update_listener(
        &self,
        listener: &Arc<dyn UpdateListener>,
    ) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        if let Some(sync_manager) = self.updates_sync_manager.as_ref() {
            sync_manager.unregister_listener(listener);
            Ok(())
        } else {
            Err(unwired_error("unregister_update_listener"))
        }
    }

    /// Trigger one `updates.getDifference` sync cycle.
    pub async fn trigger_updates_sync_once(&self) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        if let Some(sync_manager) = self.updates_sync_manager.as_ref() {
            let summary = sync_manager.trigger_get_difference_with_summary().await?;
            if summary.closed_message_holes > 0 {
                self.hole_metrics.record_hole_close();
                tracing::info!(
                    app_id = self.app_id,
                    closed_message_holes = summary.closed_message_holes,
                    new_messages_applied = summary.new_messages_applied,
                    "sdk_message_hole_close_difference"
                );
            }
            Ok(())
        } else {
            Err(unwired_error("trigger_updates_sync_once"))
        }
    }

    #[cfg(feature = "p2p")]
    /// Pull one batch from the server-side P2P mailbox and ack-delete only after local persistence.
    pub async fn sync_p2p_mailbox_once(
        &self,
        account_id: i64,
        device_id: i64,
        limit: i32,
        now_ms: u64,
    ) -> std::result::Result<P2pMailboxSyncSummary, SdkError> {
        self.ensure_initialized()?;
        let operation = "sync_p2p_mailbox_once";
        let app_id = self.app_id.max(0);
        let storage = self.required_p2p_mailbox_storage(operation)?.clone();
        let service = P2pMailboxSyncService::new(
            self.rpc(operation)?.clone(),
            storage,
            P2pMailboxSyncConfig {
                app_id,
                account_id,
                device_id,
                limit,
                now_ms,
            },
        );
        service.sync_once().await
    }

    /// 连接状态变化处理（§需求 10）
    pub async fn handle_connection_state_changed(
        &self,
        state: ConnectionState,
    ) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;

        if let Some(sync_manager) = self.updates_sync_manager.as_ref() {
            sync_manager
                .handle_connection_state_changed(state.clone())
                .await?;
        }

        if state == ConnectionState::Authenticated {
            if let Some(request_manager) = self.persistent_requests.as_ref() {
                request_manager.recover_pending().await?;
            }
        }

        Ok(())
    }

    // ===== 消息操作 (§11) =====

    /// 发送文本消息（§11.1，持久化请求）
    pub async fn send_message(
        &self,
        peer_type: i32,
        peer_id: i64,
        text: &str,
    ) -> std::result::Result<i64, SdkError> {
        validate_peer(peer_type, peer_id)?;
        if text.trim().is_empty() {
            return Err(SdkError::invalid_input("message text cannot be empty"));
        }
        let random_id = next_random_id();
        let request = MessagesSendMessageRequest {
            no_webpage: None,
            silent: None,
            background: None,
            clear_draft: None,
            noforwards: None,
            update_stickersets_order: None,
            invert_media: None,
            allow_paid_floodskip: None,
            peer: Some(self.input_peer_from_coords(peer_type, peer_id)?),
            reply_to: None,
            message: text.to_string(),
            random_id,
            reply_markup: None,
            entities: Vec::new(),
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
        };

        let local_request_id = self
            .request_manager("send_message")?
            .submit(
                ApiMethodId::ApiMessagesSendmessage as i32,
                "messages.sendMessage",
                request.encode_to_vec(),
                PRIORITY_SEND_MESSAGE,
                None,
            )
            .await?;
        if let Some(sync_manager) = self.updates_sync_manager.as_ref() {
            sync_manager.register_pending_random_id(random_id, local_request_id);
        }
        Ok(local_request_id)
    }

    /// 发送媒体消息（§11.1，持久化请求）
    pub async fn send_media(
        &self,
        peer_type: i32,
        peer_id: i64,
        media: InputMedia,
        caption: Option<&str>,
    ) -> std::result::Result<i64, SdkError> {
        validate_peer(peer_type, peer_id)?;
        if media.kind.is_none() {
            return Err(SdkError::invalid_input("media must be provided"));
        }
        let random_id = next_random_id();

        let request = MessagesSendMediaRequest {
            silent: None,
            background: None,
            clear_draft: None,
            noforwards: None,
            update_stickersets_order: None,
            invert_media: None,
            allow_paid_floodskip: None,
            peer: Some(self.input_peer_from_coords(peer_type, peer_id)?),
            reply_to: None,
            media: Some(media),
            message: caption.unwrap_or_default().to_string(),
            random_id,
            reply_markup: None,
            entities: Vec::new(),
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
        };

        let local_request_id = self
            .request_manager("send_media")?
            .submit(
                ApiMethodId::ApiMessagesSendmedia as i32,
                "messages.sendMedia",
                request.encode_to_vec(),
                PRIORITY_SEND_MESSAGE,
                None,
            )
            .await?;
        if let Some(sync_manager) = self.updates_sync_manager.as_ref() {
            sync_manager.register_pending_random_id(random_id, local_request_id);
        }
        Ok(local_request_id)
    }

    /// 编辑消息（§11.2）
    pub async fn edit_message(
        &self,
        peer_type: i32,
        peer_id: i64,
        message_id: i64,
        new_text: &str,
    ) -> std::result::Result<i64, SdkError> {
        validate_peer(peer_type, peer_id)?;
        if message_id <= 0 {
            return Err(SdkError::invalid_input("message_id must be positive"));
        }
        if new_text.trim().is_empty() {
            return Err(SdkError::invalid_input("new_text cannot be empty"));
        }
        let request = MessagesEditMessageRequest {
            no_webpage: None,
            invert_media: None,
            peer: Some(self.input_peer_from_coords(peer_type, peer_id)?),
            id: checked_i32(message_id, "message_id")?,
            message: Some(new_text.to_string()),
            media: None,
            reply_markup: None,
            entities: Vec::new(),
            schedule_date: None,
            schedule_repeat_period: None,
            quick_reply_shortcut_id: None,
        };

        self.request_manager("edit_message")?
            .submit(
                ApiMethodId::ApiMessagesEditmessage as i32,
                "messages.editMessage",
                request.encode_to_vec(),
                PRIORITY_EDIT_MESSAGE,
                None,
            )
            .await
    }

    /// 删除消息（§11.3）
    pub async fn delete_messages(
        &self,
        peer_type: i32,
        peer_id: i64,
        message_ids: &[i64],
        revoke: bool,
    ) -> std::result::Result<i64, SdkError> {
        validate_peer(peer_type, peer_id)?;
        if message_ids.is_empty() || message_ids.iter().any(|id| *id <= 0) {
            return Err(SdkError::invalid_input(
                "message_ids must be non-empty and positive",
            ));
        }

        let manager = self.request_manager("delete_messages")?;
        if peer_type == PEER_TYPE_CHANNEL {
            let request = ChannelsDeleteMessagesRequest {
                channel: Some(input_channel_from_id(peer_id)),
                id: checked_i32_vec(message_ids, "message_id")?,
            };
            return manager
                .submit(
                    ApiMethodId::ApiChannelsDeletemessages as i32,
                    "channels.deleteMessages",
                    request.encode_to_vec(),
                    PRIORITY_DELETE_MESSAGE,
                    None,
                )
                .await;
        }

        let request = MessagesDeleteMessagesRequest {
            revoke: revoke.then_some(true),
            id: checked_i32_vec(message_ids, "message_id")?,
        };
        manager
            .submit(
                ApiMethodId::ApiMessagesDeletemessages as i32,
                "messages.deleteMessages",
                request.encode_to_vec(),
                PRIORITY_DELETE_MESSAGE,
                None,
            )
            .await
    }

    /// 转发消息（§11.4）
    pub async fn forward_messages(
        &self,
        from_peer_type: i32,
        from_peer_id: i64,
        message_ids: &[i64],
        to_peer_type: i32,
        to_peer_id: i64,
    ) -> std::result::Result<i64, SdkError> {
        validate_peer(from_peer_type, from_peer_id)?;
        validate_peer(to_peer_type, to_peer_id)?;
        if message_ids.is_empty() || message_ids.iter().any(|id| *id <= 0) {
            return Err(SdkError::invalid_input(
                "message_ids must be non-empty and positive",
            ));
        }
        let ids = checked_i32_vec(message_ids, "message_id")?;
        let random_id: Vec<i64> = (0..ids.len()).map(|_| next_random_id()).collect();
        let random_ids_for_mapping = random_id.clone();

        let request = MessagesForwardMessagesRequest {
            silent: None,
            background: None,
            with_my_score: None,
            drop_author: None,
            drop_media_captions: None,
            noforwards: None,
            allow_paid_floodskip: None,
            from_peer: Some(self.input_peer_from_coords(from_peer_type, from_peer_id)?),
            id: ids,
            random_id,
            to_peer: Some(self.input_peer_from_coords(to_peer_type, to_peer_id)?),
            top_msg_id: None,
            reply_to: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            video_timestamp: None,
            allow_paid_stars: None,
            suggested_post: None,
        };
        let local_request_id = self
            .request_manager("forward_messages")?
            .submit(
                ApiMethodId::ApiMessagesForwardmessages as i32,
                "messages.forwardMessages",
                request.encode_to_vec(),
                PRIORITY_FORWARD_MESSAGE,
                None,
            )
            .await?;
        if let Some(sync_manager) = self.updates_sync_manager.as_ref() {
            for current_random_id in random_ids_for_mapping {
                sync_manager.register_pending_random_id(current_random_id, local_request_id);
            }
        }
        Ok(local_request_id)
    }

    /// 标记已读（§11.5，非持久化）
    pub async fn mark_as_read(
        &self,
        peer_type: i32,
        peer_id: i64,
        max_message_id: i64,
    ) -> std::result::Result<(), SdkError> {
        validate_peer(peer_type, peer_id)?;
        if max_message_id <= 0 {
            return Err(SdkError::invalid_input("max_message_id must be positive"));
        }
        let rpc = self.rpc("mark_as_read")?;

        if peer_type == PEER_TYPE_CHANNEL {
            let request = ChannelsReadHistoryRequest {
                channel: Some(input_channel_from_id(peer_id)),
                max_id: checked_i32(max_message_id, "max_message_id")?,
            };
            rpc.call(
                ApiMethodId::ApiChannelsReadhistory as i32,
                request.encode_to_vec(),
            )
            .await?;
        } else {
            let request = MessagesReadHistoryRequest {
                peer: Some(self.input_peer_from_coords(peer_type, peer_id)?),
                max_id: checked_i32(max_message_id, "max_message_id")?,
                ..Default::default()
            };
            rpc.call(
                ApiMethodId::ApiMessagesReadhistory as i32,
                request.encode_to_vec(),
            )
            .await?;
        }

        if let Some(storage) = self.updates_storage.as_ref() {
            storage
                .update_dialog_read_state(peer_type, peer_id, Some(max_message_id), None, Some(0))
                .await?;
        }
        Ok(())
    }

    /// 正在输入（§11.6，纯实时）
    pub async fn set_typing(
        &self,
        peer_type: i32,
        peer_id: i64,
    ) -> std::result::Result<(), SdkError> {
        validate_peer(peer_type, peer_id)?;
        let request = MessagesSetTypingRequest {
            peer: Some(self.input_peer_from_coords(peer_type, peer_id)?),
            top_msg_id: None,
            action: Some(build_typing_action(true)),
        };
        self.rpc("set_typing")?
            .call(
                ApiMethodId::ApiMessagesSettyping as i32,
                request.encode_to_vec(),
            )
            .await?;
        Ok(())
    }

    /// 保存草稿（§11.7，非持久化）
    pub async fn save_draft(
        &self,
        peer_type: i32,
        peer_id: i64,
        message: &str,
        media: Option<InputMedia>,
    ) -> std::result::Result<(), SdkError> {
        validate_peer(peer_type, peer_id)?;
        if let Some(media) = media.as_ref() {
            if media.kind.is_none() {
                return Err(SdkError::invalid_input("media.kind must be provided"));
            }
        }

        let request = MessagesSaveDraftRequest {
            no_webpage: None,
            invert_media: None,
            reply_to: None,
            peer: Some(self.input_peer_from_coords(peer_type, peer_id)?),
            message: message.to_string(),
            entities: Vec::new(),
            media,
            effect: None,
            suggested_post: None,
        };
        let response: MessagesSaveDraftResponse = self
            .call_rpc_with_response(
                "save_draft",
                ApiMethodId::ApiMessagesSavedraft as i32,
                &request,
            )
            .await?;

        if !response.result {
            return Err(SdkError::InternalError("save_draft returned false".into()));
        }
        Ok(())
    }

    /// 清空会话草稿（§11.7，非持久化）
    pub async fn clear_draft(
        &self,
        peer_type: i32,
        peer_id: i64,
    ) -> std::result::Result<(), SdkError> {
        self.save_draft(peer_type, peer_id, "", None).await
    }

    /// 获取会话草稿（§11.7，非持久化）
    pub async fn get_draft(
        &self,
        peer_type: i32,
        peer_id: i64,
    ) -> std::result::Result<Option<SdkDraftMessage>, SdkError> {
        validate_peer(peer_type, peer_id)?;
        let request = MessagesGetPeerDialogsRequest {
            session_ref: None,
            peers: vec![self.input_dialog_peer_from_coords(peer_type, peer_id)?],
        };
        let response: MessagesGetPeerDialogsResponse = self
            .call_rpc_with_response(
                "get_draft",
                ApiMethodId::ApiMessagesGetpeerdialogs as i32,
                &request,
            )
            .await?;
        let payload = extract_peer_dialogs_payload_from_get_peer_dialogs_response(&response)?;
        self.persist_users_and_chats_from_full_response(
            payload.users.as_slice(),
            payload.chats.as_slice(),
        )
        .await?;
        Ok(extract_draft_from_peer_dialogs(payload, peer_type, peer_id))
    }

    /// 拉取全部草稿（§11.7，非持久化）
    pub async fn get_all_drafts(&self) -> std::result::Result<UkUpdates, SdkError> {
        let response: MessagesGetAllDraftsResponse = self
            .call_rpc_with_response(
                "get_all_drafts",
                ApiMethodId::ApiMessagesGetalldrafts as i32,
                &MessagesGetAllDraftsRequest {},
            )
            .await?;
        response.result.ok_or_else(|| {
            SdkError::Serialization("get_all_drafts response is missing payload".into())
        })
    }

    /// 清空全部草稿（§11.7，非持久化）
    pub async fn clear_all_drafts(&self) -> std::result::Result<(), SdkError> {
        let response: MessagesClearAllDraftsResponse = self
            .call_rpc_with_response(
                "clear_all_drafts",
                ApiMethodId::ApiMessagesClearalldrafts as i32,
                &MessagesClearAllDraftsRequest {},
            )
            .await?;

        if !response.result {
            return Err(SdkError::InternalError(
                "clear_all_drafts returned false".into(),
            ));
        }
        Ok(())
    }

    /// 搜索消息（§11.8）
    pub async fn search_messages(
        &self,
        query: &str,
        limit: usize,
    ) -> std::result::Result<Vec<crate::updates::LocalMessage>, SdkError> {
        if query.trim().is_empty() {
            return Err(SdkError::invalid_input("query cannot be empty"));
        }
        if limit == 0 {
            return Err(SdkError::invalid_input("limit must be greater than zero"));
        }
        let messages = self
            .storage("search_messages")?
            .search_messages(query, limit)
            .await?;
        self.enrich_message_pending_status("search_messages", messages)
            .await
    }

    /// Reads canonical PLAIN history after the account's first Wire2 sync.
    /// Verified private coverage supports temporary bearer loss. Every group page
    /// requires a live authenticated gateway to check the current membership intervals.
    pub async fn get_envelope_history(
        &self,
        request: MessagesGetHistoryRequest,
    ) -> std::result::Result<MessagesGetHistoryResponse, SdkError> {
        let manager = self.updates_sync_manager.as_ref().ok_or_else(|| {
            SdkError::Config("canonical history requires the updates runtime".into())
        })?;
        manager.read_envelope_history(&request).await
    }

    /// Marks history read on the current online Wire2 account and returns its server receipt.
    pub async fn mark_envelope_history_read(
        &self,
        request: MessagesReadHistoryRequest,
    ) -> std::result::Result<MessagesReadHistoryResponse, SdkError> {
        let manager = self.updates_sync_manager.as_ref().ok_or_else(|| {
            SdkError::Config("canonical read history requires the updates runtime".into())
        })?;
        manager.mark_envelope_history_read(request).await
    }

    /// 向上加载会话历史（§2.3.5）
    pub async fn get_messages_backward(
        &self,
        peer_type: i32,
        peer_id: i64,
        before_message_id: i64,
        limit: usize,
    ) -> std::result::Result<Vec<crate::updates::LocalMessage>, SdkError> {
        validate_peer(peer_type, peer_id)?;
        if before_message_id <= 0 {
            return Err(SdkError::invalid_input(
                "before_message_id must be positive",
            ));
        }
        if limit == 0 {
            return Err(SdkError::invalid_input("limit must be greater than zero"));
        }

        let storage = self.storage("get_messages_backward")?;
        let (range_min, range_max) = history_range_backward(before_message_id, limit);
        if history_range_overlaps_holes(storage, peer_type, peer_id, range_min, range_max).await? {
            self.record_history_hole_hit(peer_type, peer_id, range_min, range_max, "backward");
            let request = MessagesGetHistoryRequest {
                peer: Some(self.input_peer_from_coords(peer_type, peer_id)?),
                offset_id: checked_i32(before_message_id, "before_message_id")?,
                offset_date: 0,
                add_offset: 0,
                limit: checked_usize_to_i32(limit, "limit")?,
                max_id: 0,
                min_id: 0,
                hash: 0,
                ..Default::default()
            };
            self.fetch_history_once_for_range(
                peer_type,
                peer_id,
                range_min,
                range_max,
                request,
                range_max,
                "get_messages_backward",
            )
            .await?;
        }

        let messages = storage
            .get_messages_backward(peer_type, peer_id, before_message_id, limit)
            .await?;
        self.enrich_message_pending_status("get_messages_backward", messages)
            .await
    }

    /// 只读取本地 Updates 消息，不触发空洞检测或远端 history 拉取。
    ///
    /// App-facing history 入口在主动执行 `updates.getDifference` 后使用该方法
    /// 读取已经落库的同步结果，避免把无界 cursor 传入 `messages.getHistory`。
    pub async fn get_local_messages_backward(
        &self,
        peer_type: i32,
        peer_id: i64,
        before_message_id: i64,
        limit: usize,
    ) -> std::result::Result<Vec<crate::updates::LocalMessage>, SdkError> {
        validate_peer(peer_type, peer_id)?;
        if before_message_id <= 0 {
            return Err(SdkError::invalid_input(
                "before_message_id must be positive",
            ));
        }
        if limit == 0 {
            return Err(SdkError::invalid_input("limit must be greater than zero"));
        }

        let messages = self
            .storage("get_local_messages_backward")?
            .get_messages_backward(peer_type, peer_id, before_message_id, limit)
            .await?;
        self.enrich_message_pending_status("get_local_messages_backward", messages)
            .await
    }

    /// 向下加载会话历史（§2.3.5）
    pub async fn get_messages_forward(
        &self,
        peer_type: i32,
        peer_id: i64,
        after_message_id: i64,
        limit: usize,
    ) -> std::result::Result<Vec<crate::updates::LocalMessage>, SdkError> {
        validate_peer(peer_type, peer_id)?;
        if after_message_id <= 0 {
            return Err(SdkError::invalid_input("after_message_id must be positive"));
        }
        if limit == 0 {
            return Err(SdkError::invalid_input("limit must be greater than zero"));
        }

        let storage = self.storage("get_messages_forward")?;
        let (range_min, range_max) = history_range_forward(after_message_id, limit);
        if history_range_overlaps_holes(storage, peer_type, peer_id, range_min, range_max).await? {
            self.record_history_hole_hit(peer_type, peer_id, range_min, range_max, "forward");
            let request = MessagesGetHistoryRequest {
                peer: Some(self.input_peer_from_coords(peer_type, peer_id)?),
                offset_id: 0,
                offset_date: 0,
                add_offset: 0,
                limit: checked_usize_to_i32(limit, "limit")?,
                max_id: 0,
                min_id: checked_i32(after_message_id, "after_message_id")?,
                hash: 0,
                ..Default::default()
            };
            self.fetch_history_once_for_range(
                peer_type,
                peer_id,
                range_min,
                range_max,
                request,
                range_max,
                "get_messages_forward",
            )
            .await?;
        }

        let messages = storage
            .get_messages_forward(peer_type, peer_id, after_message_id, limit)
            .await?;
        self.enrich_message_pending_status("get_messages_forward", messages)
            .await
    }

    /// 围绕消息定位加载历史（§2.3.5）
    pub async fn get_messages_around(
        &self,
        peer_type: i32,
        peer_id: i64,
        around_message_id: i64,
        limit: usize,
    ) -> std::result::Result<Vec<crate::updates::LocalMessage>, SdkError> {
        validate_peer(peer_type, peer_id)?;
        if around_message_id <= 0 {
            return Err(SdkError::invalid_input(
                "around_message_id must be positive",
            ));
        }
        if limit == 0 {
            return Err(SdkError::invalid_input("limit must be greater than zero"));
        }

        let storage = self.storage("get_messages_around")?;
        let half_limit = (limit / 2).max(1);
        let (range_min, range_max) = history_range_around(around_message_id, limit);
        if history_range_overlaps_holes(storage, peer_type, peer_id, range_min, range_max).await? {
            self.record_history_hole_hit(peer_type, peer_id, range_min, range_max, "around");
            let request = MessagesGetHistoryRequest {
                peer: Some(self.input_peer_from_coords(peer_type, peer_id)?),
                offset_id: checked_i32(around_message_id, "around_message_id")?,
                offset_date: 0,
                add_offset: checked_usize_to_i32(half_limit, "half_limit")?.saturating_neg(),
                limit: checked_usize_to_i32(limit, "limit")?,
                max_id: 0,
                min_id: 0,
                hash: 0,
                ..Default::default()
            };
            self.fetch_history_once_for_range(
                peer_type,
                peer_id,
                range_min,
                range_max,
                request,
                range_max,
                "get_messages_around",
            )
            .await?;
        }

        let messages = storage
            .get_messages_around(peer_type, peer_id, around_message_id, limit)
            .await?;
        self.enrich_message_pending_status("get_messages_around", messages)
            .await
    }

    async fn enrich_message_pending_status(
        &self,
        operation: &'static str,
        mut messages: Vec<crate::updates::LocalMessage>,
    ) -> std::result::Result<Vec<crate::updates::LocalMessage>, SdkError> {
        if messages.is_empty() {
            return Ok(messages);
        }

        let local_request_ids: std::collections::HashSet<i64> = messages
            .iter()
            .filter_map(|message| message.local_request_id)
            .collect();
        if local_request_ids.is_empty() {
            return Ok(messages);
        }

        let pending_requests = self.storage(operation)?.get_pending_requests().await?;
        let status_by_request_id: std::collections::HashMap<i64, PendingRequestStatus> =
            pending_requests
                .into_iter()
                .filter(|request| local_request_ids.contains(&request.local_request_id))
                .map(|request| (request.local_request_id, request.status))
                .collect();
        if status_by_request_id.is_empty() {
            return Ok(messages);
        }

        for message in &mut messages {
            if let Some(local_request_id) = message.local_request_id {
                message.pending_request_status =
                    status_by_request_id.get(&local_request_id).copied();
            }
        }
        Ok(messages)
    }

    async fn fetch_history_and_update_holes(
        &self,
        peer_type: i32,
        peer_id: i64,
        request: MessagesGetHistoryRequest,
        empty_done_max_id: i64,
        operation: &'static str,
    ) -> std::result::Result<(), SdkError> {
        self.hole_metrics.record_history_fetch();
        tracing::info!(
            app_id = self.app_id,
            peer_type,
            peer_id,
            operation,
            "sdk_message_history_fetch"
        );
        let response: MessagesGetHistoryResponse = self
            .call_rpc_with_response(
                operation,
                ApiMethodId::ApiMessagesGethistory as i32,
                &request,
            )
            .await?;
        let (uk_messages, users, chats) = extract_history_payload(&response)?;

        let local_messages =
            extract_local_messages_from_uk_messages(uk_messages.as_slice(), peer_type, peer_id);
        let local_users: Vec<crate::updates::LocalUser> =
            users.iter().filter_map(local_user_from_uk_user).collect();
        let local_chats: Vec<crate::updates::LocalChat> =
            chats.iter().filter_map(local_chat_from_uk_chat).collect();
        let local_channels: Vec<crate::updates::LocalChannel> = chats
            .iter()
            .filter_map(local_channel_from_uk_chat)
            .collect();

        if let Some(storage) = self.updates_storage.as_ref() {
            if !local_users.is_empty() {
                storage.upsert_users(local_users.as_slice()).await?;
            }
            if !local_chats.is_empty() {
                storage.upsert_chats(local_chats.as_slice()).await?;
            }
            if !local_channels.is_empty() {
                storage.upsert_channels(local_channels.as_slice()).await?;
            }
            if !local_messages.is_empty() {
                storage.upsert_messages(local_messages.as_slice()).await?;
                let min_id = local_messages
                    .iter()
                    .map(|message| message.message_id)
                    .min()
                    .unwrap_or(empty_done_max_id);
                let max_id = local_messages
                    .iter()
                    .map(|message| message.message_id)
                    .max()
                    .unwrap_or(empty_done_max_id);
                storage
                    .close_holes_in_table(peer_type, peer_id, min_id, max_id)
                    .await?;
                self.hole_metrics.record_hole_close();
                tracing::info!(
                    app_id = self.app_id,
                    peer_type,
                    peer_id,
                    min_id,
                    max_id,
                    operation,
                    "sdk_message_hole_close"
                );
            } else {
                storage
                    .done_holes_in_table(peer_type, peer_id, empty_done_max_id)
                    .await?;
                self.hole_metrics.record_hole_close();
                tracing::info!(
                    app_id = self.app_id,
                    peer_type,
                    peer_id,
                    max_id = empty_done_max_id,
                    operation,
                    "sdk_message_hole_done"
                );
            }
        }

        Ok(())
    }

    fn record_history_hole_hit(
        &self,
        peer_type: i32,
        peer_id: i64,
        range_min: i64,
        range_max: i64,
        direction: &'static str,
    ) {
        self.hole_metrics.record_hole_hit();
        tracing::info!(
            app_id = self.app_id,
            peer_type,
            peer_id,
            range_min,
            range_max,
            direction,
            "sdk_message_hole_hit"
        );
    }

    async fn fetch_history_once_for_range(
        &self,
        peer_type: i32,
        peer_id: i64,
        range_min: i64,
        range_max: i64,
        request: MessagesGetHistoryRequest,
        empty_done_max_id: i64,
        operation: &'static str,
    ) -> std::result::Result<(), SdkError> {
        let key = HistoryFetchKey {
            app_id: self.app_id,
            peer_type,
            peer_id,
            range_min,
            range_max,
            operation,
        };
        let notify = Arc::new(tokio::sync::Notify::new());
        let existing = {
            let mut in_flight = self.in_flight_history_fetches.lock();
            match in_flight.get(&key) {
                Some(existing) => Some(existing.clone().notified_owned()),
                None => {
                    in_flight.insert(key.clone(), notify.clone());
                    None
                }
            }
        };

        if let Some(existing) = existing {
            existing.await;
            return Ok(());
        }

        let result = self
            .fetch_history_and_update_holes(
                peer_type,
                peer_id,
                request,
                empty_done_max_id,
                operation,
            )
            .await;
        {
            let mut in_flight = self.in_flight_history_fetches.lock();
            in_flight.remove(&key);
        }
        notify.notify_waiters();
        result
    }

    // ===== 群组/频道 (§12) =====

    /// 创建群组（§12.1，委托 GroupSession）
    pub async fn create_chat(
        &self,
        title: &str,
        user_ids: &[i64],
    ) -> std::result::Result<crate::updates::LocalChat, SdkError> {
        if title.trim().is_empty() {
            return Err(SdkError::invalid_input("title cannot be empty"));
        }
        if user_ids.is_empty() || user_ids.iter().any(|user_id| *user_id <= 0) {
            return Err(SdkError::invalid_input(
                "user_ids must be non-empty and positive",
            ));
        }

        let request = MessagesCreateChatRequest {
            users: user_ids.iter().copied().map(input_user_from_id).collect(),
            title: title.to_string(),
            ttl_period: None,
            operation_id: None,
        };

        let response: MessagesCreateChatResponse = self
            .call_rpc_with_response(
                "create_chat",
                ApiMethodId::ApiMessagesCreatechat as i32,
                &request,
            )
            .await?;
        let local_chat =
            extract_local_chat_from_create_chat_response(&response).ok_or_else(|| {
                SdkError::Serialization(
                    "create_chat response did not include a chat in updates payload".into(),
                )
            })?;

        if let Some(storage) = self.updates_storage.as_ref() {
            storage
                .upsert_chats(std::slice::from_ref(&local_chat))
                .await?;
        }

        Ok(local_chat)
    }

    /// 创建频道（§12.2，委托 ChannelSession）
    pub async fn create_channel(
        &self,
        title: &str,
        about: &str,
        is_megagroup: bool,
    ) -> std::result::Result<crate::updates::LocalChannel, SdkError> {
        if title.trim().is_empty() {
            return Err(SdkError::invalid_input("title cannot be empty"));
        }

        let request = ChannelsCreateChannelRequest {
            broadcast: (!is_megagroup).then_some(true),
            megagroup: is_megagroup.then_some(true),
            for_import: None,
            forum: None,
            title: title.to_string(),
            about: about.to_string(),
            geo_point: None,
            address: None,
            ttl_period: None,
        };

        let response: ChannelsCreateChannelResponse = self
            .call_rpc_with_response(
                "create_channel",
                ApiMethodId::ApiChannelsCreatechannel as i32,
                &request,
            )
            .await?;
        let local_channel = extract_local_channel_from_create_channel_response(&response)
            .ok_or_else(|| {
                SdkError::Serialization(
                    "create_channel response did not include a channel in updates payload".into(),
                )
            })?;

        if let Some(storage) = self.updates_storage.as_ref() {
            storage
                .upsert_channels(std::slice::from_ref(&local_channel))
                .await?;
        }

        Ok(local_channel)
    }

    /// 编辑群标题（§12.1）
    pub async fn edit_chat_title(
        &self,
        chat_id: i64,
        title: &str,
    ) -> std::result::Result<(), SdkError> {
        if chat_id <= 0 {
            return Err(SdkError::invalid_input("chat_id must be positive"));
        }
        let normalized_title = title.trim();
        if normalized_title.is_empty() {
            return Err(SdkError::invalid_input("title cannot be empty"));
        }

        debug!(
            chat_id,
            title = normalized_title,
            "sdk_api edit_chat_title sending messages.editChatTitle"
        );
        let request = MessagesEditChatTitleRequest {
            chat_id,
            title: normalized_title.to_string(),
        };
        let response: MessagesEditChatTitleResponse = self
            .call_rpc_with_response(
                "edit_chat_title",
                ApiMethodId::ApiMessagesEditchattitle as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "edit_chat_title response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    /// 编辑群头像（§12.1）
    pub async fn edit_chat_photo(
        &self,
        chat_id: i64,
        photo: InputChatPhoto,
    ) -> std::result::Result<(), SdkError> {
        if chat_id <= 0 {
            return Err(SdkError::invalid_input("chat_id must be positive"));
        }
        if photo.kind.is_none() {
            return Err(SdkError::invalid_input("photo.kind must be provided"));
        }

        debug!(
            chat_id,
            "sdk_api edit_chat_photo sending messages.editChatPhoto"
        );
        let request = MessagesEditChatPhotoRequest {
            chat_id,
            photo: Some(photo),
        };
        let response: MessagesEditChatPhotoResponse = self
            .call_rpc_with_response(
                "edit_chat_photo",
                ApiMethodId::ApiMessagesEditchatphoto as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "edit_chat_photo response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    /// 邀请用户加入群（§12.1）
    pub async fn add_chat_user(
        &self,
        chat_id: i64,
        user_id: i64,
    ) -> std::result::Result<(), SdkError> {
        if chat_id <= 0 {
            return Err(SdkError::invalid_input("chat_id must be positive"));
        }
        if user_id <= 0 {
            return Err(SdkError::invalid_input("user_id must be positive"));
        }

        debug!(
            chat_id,
            user_id, "sdk_api add_chat_user sending messages.addChatUser"
        );
        let request = MessagesAddChatUserRequest {
            chat_id,
            user_id: Some(input_user_from_id(user_id)),
            fwd_limit: 0,
            operation_id: None,
        };
        let response: MessagesAddChatUserResponse = self
            .call_rpc_with_response(
                "add_chat_user",
                ApiMethodId::ApiMessagesAddchatuser as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "add_chat_user response is missing invited users payload".into(),
            ));
        }
        Ok(())
    }

    /// 移除群成员（§12.1）
    pub async fn delete_chat_user(
        &self,
        chat_id: i64,
        user_id: i64,
    ) -> std::result::Result<(), SdkError> {
        if chat_id <= 0 {
            return Err(SdkError::invalid_input("chat_id must be positive"));
        }
        if user_id <= 0 {
            return Err(SdkError::invalid_input("user_id must be positive"));
        }

        debug!(
            chat_id,
            user_id, "sdk_api delete_chat_user sending messages.deleteChatUser"
        );
        let request = MessagesDeleteChatUserRequest {
            revoke_history: None,
            chat_id,
            user_id: Some(input_user_from_id(user_id)),
            operation_id: None,
        };
        let response: MessagesDeleteChatUserResponse = self
            .call_rpc_with_response(
                "delete_chat_user",
                ApiMethodId::ApiMessagesDeletechatuser as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "delete_chat_user response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    /// 退出群聊（§12.1）
    pub async fn leave_chat(&self, chat_id: i64) -> std::result::Result<(), SdkError> {
        if chat_id <= 0 {
            return Err(SdkError::invalid_input("chat_id must be positive"));
        }

        debug!(
            chat_id,
            "sdk_api leave_chat sending messages.deleteChatUser"
        );
        let request = MessagesDeleteChatUserRequest {
            revoke_history: None,
            chat_id,
            user_id: Some(InputUser {
                kind: Some(input_user::Kind::InputUserSelf(InputUserSelfCtor {})),
            }),
            operation_id: None,
        };
        let response: MessagesDeleteChatUserResponse = self
            .call_rpc_with_response(
                "leave_chat",
                ApiMethodId::ApiMessagesDeletechatuser as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "leave_chat response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    /// 获取完整群资料（§12.1）
    pub async fn get_full_chat(&self, chat_id: i64) -> std::result::Result<ChatFull, SdkError> {
        if chat_id <= 0 {
            return Err(SdkError::invalid_input("chat_id must be positive"));
        }

        debug!(
            chat_id,
            "sdk_api get_full_chat sending messages.getFullChat"
        );
        let request = MessagesGetFullChatRequest { chat_id };
        let response: MessagesGetFullChatResponse = self
            .call_rpc_with_response(
                "get_full_chat",
                ApiMethodId::ApiMessagesGetfullchat as i32,
                &request,
            )
            .await?;
        let payload = extract_messages_chat_full_payload_from_messages_get_full_chat_response(
            &response,
            "get_full_chat",
        )?;
        self.persist_users_and_chats_from_full_response(
            payload.users.as_slice(),
            payload.chats.as_slice(),
        )
        .await?;
        let full_chat = payload.full_chat.clone().ok_or_else(|| {
            SdkError::Serialization("get_full_chat response is missing full_chat".into())
        })?;
        if !matches!(full_chat.kind.as_ref(), Some(chat_full::Kind::ChatFull(_))) {
            return Err(SdkError::Serialization(
                "get_full_chat expected chat_full payload but received non-chat variant".into(),
            ));
        }
        Ok(full_chat)
    }

    /// 获取群成员列表（§12.1）
    pub async fn get_chat_members(
        &self,
        chat_id: i64,
    ) -> std::result::Result<Vec<SdkChatMember>, SdkError> {
        let full_chat = self.get_full_chat(chat_id).await?;
        let members = extract_chat_members_from_chat_full(&full_chat)?;
        debug!(
            chat_id,
            member_count = members.len(),
            "sdk_api get_chat_members parsed members from chatFull"
        );
        Ok(members)
    }

    /// 编辑频道标题（§12.2）
    pub async fn edit_channel_title(
        &self,
        channel_id: i64,
        title: &str,
    ) -> std::result::Result<(), SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }
        let normalized_title = title.trim();
        if normalized_title.is_empty() {
            return Err(SdkError::invalid_input("title cannot be empty"));
        }

        debug!(
            channel_id,
            title = normalized_title,
            "sdk_api edit_channel_title sending channels.editTitle"
        );
        let request = ChannelsEditTitleRequest {
            channel: Some(input_channel_from_id(channel_id)),
            title: normalized_title.to_string(),
        };
        let response: ChannelsEditTitleResponse = self
            .call_rpc_with_response(
                "edit_channel_title",
                ApiMethodId::ApiChannelsEdittitle as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "edit_channel_title response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    /// Report channel spam and wait for the backend acknowledgement.
    ///
    /// Backend failures are intentionally returned to the caller, including the current
    /// `501` moderation-reporting contract, rather than being treated as fire-and-forget.
    pub async fn report_channel_spam(
        &self,
        channel_id: i64,
        channel_access_hash: i64,
        target_user_id: i64,
        message_ids: &[i64],
    ) -> std::result::Result<(), SdkError> {
        if channel_id <= 0 || channel_access_hash == 0 || target_user_id <= 0 {
            return Err(SdkError::invalid_input(
                "channel_id, channel_access_hash, and target_user_id must be positive",
            ));
        }
        if message_ids.is_empty() {
            return Err(SdkError::invalid_input("message_ids cannot be empty"));
        }

        let request = ChannelsReportSpamRequest {
            channel: Some(input_channel_with_access_hash(
                channel_id,
                channel_access_hash,
                normalized_app_id(self.app_id),
            )),
            participant: Some(self.input_peer_from_coords(PEER_TYPE_USER, target_user_id)?),
            id: checked_i32_vec(message_ids, "message_id")?,
        };
        let response: ChannelsReportSpamResponse = self
            .call_rpc_with_response(
                "report_channel_spam",
                ApiMethodId::ApiChannelsReportspam as i32,
                &request,
            )
            .await?;
        if !response.result {
            return Err(SdkError::InternalError(
                "channels.reportSpam returned false".into(),
            ));
        }
        Ok(())
    }

    /// Report a channel anti-spam false positive and wait for the backend acknowledgement.
    pub async fn report_channel_antispam_false_positive(
        &self,
        channel_id: i64,
        channel_access_hash: i64,
        message_id: i64,
    ) -> std::result::Result<(), SdkError> {
        if channel_id <= 0 || channel_access_hash == 0 || message_id <= 0 {
            return Err(SdkError::invalid_input(
                "channel_id, channel_access_hash, and message_id must be positive",
            ));
        }

        let request = ChannelsReportAntiSpamFalsePositiveRequest {
            channel: Some(input_channel_with_access_hash(
                channel_id,
                channel_access_hash,
                normalized_app_id(self.app_id),
            )),
            msg_id: checked_i32(message_id, "message_id")?,
        };
        let response: ChannelsReportAntiSpamFalsePositiveResponse = self
            .call_rpc_with_response(
                "report_channel_antispam_false_positive",
                ApiMethodId::ApiChannelsReportantispamfalsepositive as i32,
                &request,
            )
            .await?;
        if !response.result {
            return Err(SdkError::InternalError(
                "channels.reportAntiSpamFalsePositive returned false".into(),
            ));
        }
        Ok(())
    }

    /// 编辑频道简介（§12.2）
    ///
    /// 协议层使用 `messages.editChatAbout(peer=inputPeerChannel)`。
    pub async fn edit_channel_about(
        &self,
        channel_id: i64,
        about: &str,
    ) -> std::result::Result<(), SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }
        let normalized_about = about.trim();
        if normalized_about.is_empty() {
            return Err(SdkError::invalid_input("about cannot be empty"));
        }

        debug!(
            channel_id,
            "sdk_api edit_channel_about sending messages.editChatAbout"
        );
        let request = MessagesEditChatAboutRequest {
            peer: Some(self.input_peer_from_coords(PEER_TYPE_CHANNEL, channel_id)?),
            about: normalized_about.to_string(),
        };
        let response: MessagesEditChatAboutResponse = self
            .call_rpc_with_response(
                "edit_channel_about",
                ApiMethodId::ApiMessagesEditchatabout as i32,
                &request,
            )
            .await?;
        if !response.result {
            return Err(SdkError::InternalError(
                "edit_channel_about returned false".into(),
            ));
        }
        Ok(())
    }

    /// 加入频道（§12.2）
    pub async fn join_channel(&self, channel_id: i64) -> std::result::Result<(), SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }

        debug!(
            channel_id,
            "sdk_api join_channel sending channels.joinChannel"
        );
        let request = ChannelsJoinChannelRequest {
            channel: Some(input_channel_from_id(channel_id)),
        };
        let response: ChannelsJoinChannelResponse = self
            .call_rpc_with_response(
                "join_channel",
                ApiMethodId::ApiChannelsJoinchannel as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "join_channel response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    /// 退出频道（§12.2）
    pub async fn leave_channel(&self, channel_id: i64) -> std::result::Result<(), SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }

        debug!(
            channel_id,
            "sdk_api leave_channel sending channels.leaveChannel"
        );
        let request = ChannelsLeaveChannelRequest {
            channel: Some(input_channel_from_id(channel_id)),
        };
        let response: ChannelsLeaveChannelResponse = self
            .call_rpc_with_response(
                "leave_channel",
                ApiMethodId::ApiChannelsLeavechannel as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "leave_channel response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    /// 获取完整频道资料（§12.2）
    pub async fn get_full_channel(
        &self,
        channel_id: i64,
    ) -> std::result::Result<ChatFull, SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }

        debug!(
            channel_id,
            "sdk_api get_full_channel sending channels.getFullChannel"
        );
        let request = ChannelsGetFullChannelRequest {
            channel: Some(input_channel_from_id(channel_id)),
        };
        let response: ChannelsGetFullChannelResponse = self
            .call_rpc_with_response(
                "get_full_channel",
                ApiMethodId::ApiChannelsGetfullchannel as i32,
                &request,
            )
            .await?;
        let payload = extract_messages_chat_full_payload_from_channels_get_full_channel_response(
            &response,
            "get_full_channel",
        )?;
        self.persist_users_and_chats_from_full_response(
            payload.users.as_slice(),
            payload.chats.as_slice(),
        )
        .await?;
        let full_chat = payload.full_chat.clone().ok_or_else(|| {
            SdkError::Serialization("get_full_channel response is missing full_chat".into())
        })?;
        if !matches!(
            full_chat.kind.as_ref(),
            Some(chat_full::Kind::ChannelFull(_))
        ) {
            return Err(SdkError::Serialization(
                "get_full_channel expected channel_full payload but received non-channel variant"
                    .into(),
            ));
        }
        Ok(full_chat)
    }

    /// 获取频道成员列表（§12.2）
    pub async fn get_channel_members(
        &self,
        channel_id: i64,
        filter: SdkChannelMembersFilter,
        offset: i32,
        limit: usize,
    ) -> std::result::Result<Vec<SdkChannelMember>, SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }
        if offset < 0 {
            return Err(SdkError::invalid_input("offset must be non-negative"));
        }
        if limit == 0 {
            return Err(SdkError::invalid_input("limit must be greater than zero"));
        }

        debug!(
            channel_id,
            offset, limit, "sdk_api get_channel_members sending channels.getParticipants"
        );
        let request = ChannelsGetParticipantsRequest {
            channel: Some(input_channel_from_id(channel_id)),
            filter: Some(channel_members_filter_to_uk(&filter)?),
            offset,
            limit: checked_usize_to_i32(limit, "limit")?,
            hash: 0,
        };
        let response: ChannelsGetParticipantsResponse = self
            .call_rpc_with_response(
                "get_channel_members",
                ApiMethodId::ApiChannelsGetparticipants as i32,
                &request,
            )
            .await?;
        let members = extract_channel_members_from_get_participants_response(&response)?;
        debug!(
            channel_id,
            member_count = members.len(),
            "sdk_api get_channel_members parsed members"
        );
        Ok(members)
    }

    /// 编辑频道管理员（§12.2）
    pub async fn edit_admin(
        &self,
        channel_id: i64,
        user_id: i64,
        rights: ChatAdminRights,
        rank: &str,
    ) -> std::result::Result<(), SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }
        if user_id <= 0 {
            return Err(SdkError::invalid_input("user_id must be positive"));
        }
        if rights.kind.is_none() {
            return Err(SdkError::invalid_input("rights.kind must be provided"));
        }

        debug!(
            channel_id,
            user_id,
            rank = rank.trim(),
            "sdk_api edit_admin sending channels.editAdmin"
        );
        let request = ChannelsEditAdminRequest {
            channel: Some(input_channel_from_id(channel_id)),
            user_id: Some(input_user_from_id(user_id)),
            admin_rights: Some(rights),
            rank: rank.trim().to_string(),
        };
        let response: ChannelsEditAdminResponse = self
            .call_rpc_with_response(
                "edit_admin",
                ApiMethodId::ApiChannelsEditadmin as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "edit_admin response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    /// 编辑频道封禁权限（§12.2）
    pub async fn edit_banned(
        &self,
        channel_id: i64,
        user_id: i64,
        banned_rights: ChatBannedRights,
    ) -> std::result::Result<(), SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }
        if user_id <= 0 {
            return Err(SdkError::invalid_input("user_id must be positive"));
        }
        if banned_rights.kind.is_none() {
            return Err(SdkError::invalid_input(
                "banned_rights.kind must be provided",
            ));
        }

        debug!(
            channel_id,
            user_id, "sdk_api edit_banned sending channels.editBanned"
        );
        let request = ChannelsEditBannedRequest {
            channel: Some(input_channel_from_id(channel_id)),
            participant: Some(self.input_peer_from_coords(PEER_TYPE_USER, user_id)?),
            banned_rights: Some(banned_rights),
        };
        let response: ChannelsEditBannedResponse = self
            .call_rpc_with_response(
                "edit_banned",
                ApiMethodId::ApiChannelsEditbanned as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "edit_banned response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    /// 切换频道慢速模式（§12.2）
    pub async fn toggle_slow_mode(
        &self,
        channel_id: i64,
        seconds: i32,
    ) -> std::result::Result<(), SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }
        if seconds < 0 {
            return Err(SdkError::invalid_input("seconds must be non-negative"));
        }

        debug!(
            channel_id,
            seconds, "sdk_api toggle_slow_mode sending channels.toggleSlowMode"
        );
        let request = ChannelsToggleSlowModeRequest {
            channel: Some(input_channel_from_id(channel_id)),
            seconds,
        };
        let response: ChannelsToggleSlowModeResponse = self
            .call_rpc_with_response(
                "toggle_slow_mode",
                ApiMethodId::ApiChannelsToggleslowmode as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "toggle_slow_mode response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    async fn persist_users_and_chats_from_full_response(
        &self,
        users: &[im_protocol::protocol::User],
        chats: &[im_protocol::protocol::Chat],
    ) -> std::result::Result<(), SdkError> {
        let local_users: Vec<crate::updates::LocalUser> =
            users.iter().filter_map(local_user_from_uk_user).collect();
        let local_chats: Vec<crate::updates::LocalChat> =
            chats.iter().filter_map(local_chat_from_uk_chat).collect();
        let local_channels: Vec<crate::updates::LocalChannel> = chats
            .iter()
            .filter_map(local_channel_from_uk_chat)
            .collect();

        if let Some(storage) = self.updates_storage.as_ref() {
            if !local_users.is_empty() {
                storage.upsert_users(local_users.as_slice()).await?;
            }
            if !local_chats.is_empty() {
                storage.upsert_chats(local_chats.as_slice()).await?;
            }
            if !local_channels.is_empty() {
                storage.upsert_channels(local_channels.as_slice()).await?;
            }
        }
        Ok(())
    }

    /// 创建论坛话题（§12.4，仅超级群 forum 模式）
    pub async fn create_forum_topic(
        &self,
        channel_id: i64,
        title: &str,
        icon_color: Option<i32>,
        icon_emoji_id: Option<i64>,
    ) -> std::result::Result<SdkForumTopic, SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }
        let normalized_title = title.trim();
        if normalized_title.is_empty() {
            return Err(SdkError::invalid_input("title cannot be empty"));
        }

        let request = MessagesCreateForumTopicRequest {
            title_missing: None,
            peer: Some(self.input_peer_from_coords(PEER_TYPE_CHANNEL, channel_id)?),
            title: normalized_title.to_string(),
            icon_color,
            icon_emoji_id,
            random_id: next_random_id(),
            send_as: None,
        };
        let response: MessagesCreateForumTopicResponse = self
            .call_rpc_with_response(
                "create_forum_topic",
                ApiMethodId::ApiMessagesCreateforumtopic as i32,
                &request,
            )
            .await?;
        let updates = response.result.ok_or_else(|| {
            SdkError::Serialization("create_forum_topic response is missing updates payload".into())
        })?;
        let topic_id = extract_created_forum_topic_id_from_updates(&updates).ok_or_else(|| {
            SdkError::Serialization(
                "create_forum_topic response did not include topic create service message".into(),
            )
        })?;

        let topics = self.get_forum_topics_by_id(channel_id, &[topic_id]).await?;
        topics.into_iter().next().ok_or_else(|| {
            SdkError::Serialization(format!(
                "create_forum_topic succeeded but topic_id={} not found in get_forum_topics_by_id",
                topic_id
            ))
        })
    }

    /// 编辑论坛话题（§12.4）
    pub async fn edit_forum_topic(
        &self,
        channel_id: i64,
        topic_id: i64,
        title: Option<&str>,
        icon_emoji_id: Option<i64>,
        closed: Option<bool>,
        hidden: Option<bool>,
    ) -> std::result::Result<(), SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }
        if topic_id <= 0 {
            return Err(SdkError::invalid_input("topic_id must be positive"));
        }

        let normalized_title = title.map(str::trim).map(ToString::to_string);
        if matches!(normalized_title.as_deref(), Some("")) {
            return Err(SdkError::invalid_input("title cannot be empty"));
        }
        if normalized_title.is_none()
            && icon_emoji_id.is_none()
            && closed.is_none()
            && hidden.is_none()
        {
            return Err(SdkError::invalid_input(
                "at least one forum topic field must be provided",
            ));
        }

        let request = MessagesEditForumTopicRequest {
            peer: Some(self.input_peer_from_coords(PEER_TYPE_CHANNEL, channel_id)?),
            topic_id: checked_i32(topic_id, "topic_id")?,
            title: normalized_title,
            icon_emoji_id,
            closed,
            hidden,
        };
        let response: MessagesEditForumTopicResponse = self
            .call_rpc_with_response(
                "edit_forum_topic",
                ApiMethodId::ApiMessagesEditforumtopic as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "edit_forum_topic response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    /// 关闭论坛话题（§12.4）
    pub async fn close_forum_topic(
        &self,
        channel_id: i64,
        topic_id: i64,
    ) -> std::result::Result<(), SdkError> {
        self.edit_forum_topic(channel_id, topic_id, None, None, Some(true), None)
            .await
    }

    /// 重新打开论坛话题（§12.4）
    pub async fn reopen_forum_topic(
        &self,
        channel_id: i64,
        topic_id: i64,
    ) -> std::result::Result<(), SdkError> {
        self.edit_forum_topic(channel_id, topic_id, None, None, Some(false), None)
            .await
    }

    /// 置顶论坛话题（§12.4）
    pub async fn pin_forum_topic(
        &self,
        channel_id: i64,
        topic_id: i64,
    ) -> std::result::Result<(), SdkError> {
        self.update_pinned_forum_topic(channel_id, topic_id, true)
            .await
    }

    /// 取消置顶论坛话题（§12.4）
    pub async fn unpin_forum_topic(
        &self,
        channel_id: i64,
        topic_id: i64,
    ) -> std::result::Result<(), SdkError> {
        self.update_pinned_forum_topic(channel_id, topic_id, false)
            .await
    }

    /// 拉取论坛话题列表（§12.4）
    pub async fn get_forum_topics(
        &self,
        channel_id: i64,
        offset_topic: i64,
        limit: usize,
    ) -> std::result::Result<Vec<SdkForumTopic>, SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }
        if offset_topic < 0 {
            return Err(SdkError::invalid_input("offset_topic must be non-negative"));
        }
        if limit == 0 {
            return Err(SdkError::invalid_input("limit must be greater than zero"));
        }

        let request = MessagesGetForumTopicsRequest {
            peer: Some(self.input_peer_from_coords(PEER_TYPE_CHANNEL, channel_id)?),
            q: None,
            offset_date: 0,
            offset_id: 0,
            offset_topic: checked_i32(offset_topic, "offset_topic")?,
            limit: checked_usize_to_i32(limit, "limit")?,
        };
        let response: MessagesGetForumTopicsResponse = self
            .call_rpc_with_response(
                "get_forum_topics",
                ApiMethodId::ApiMessagesGetforumtopics as i32,
                &request,
            )
            .await?;
        extract_forum_topics_from_get_forum_topics_response(&response, channel_id)
    }

    /// 按 ID 拉取论坛话题（§12.4）
    pub async fn get_forum_topics_by_id(
        &self,
        channel_id: i64,
        topic_ids: &[i64],
    ) -> std::result::Result<Vec<SdkForumTopic>, SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }
        if topic_ids.is_empty() || topic_ids.iter().any(|topic_id| *topic_id <= 0) {
            return Err(SdkError::invalid_input(
                "topic_ids must be non-empty and positive",
            ));
        }

        let request = MessagesGetForumTopicsByIdRequest {
            peer: Some(self.input_peer_from_coords(PEER_TYPE_CHANNEL, channel_id)?),
            topics: checked_i32_vec(topic_ids, "topic_id")?,
        };
        let response: MessagesGetForumTopicsByIdResponse = self
            .call_rpc_with_response(
                "get_forum_topics_by_id",
                ApiMethodId::ApiMessagesGetforumtopicsbyid as i32,
                &request,
            )
            .await?;
        extract_forum_topics_from_get_forum_topics_by_id_response(&response, channel_id)
    }

    /// 删除论坛话题历史（§12.4）
    pub async fn delete_forum_topic_history(
        &self,
        channel_id: i64,
        topic_id: i64,
    ) -> std::result::Result<(), SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }
        if topic_id <= 0 {
            return Err(SdkError::invalid_input("topic_id must be positive"));
        }

        let request = MessagesDeleteTopicHistoryRequest {
            peer: Some(self.input_peer_from_coords(PEER_TYPE_CHANNEL, channel_id)?),
            top_msg_id: checked_i32(topic_id, "topic_id")?,
        };
        let response: MessagesDeleteTopicHistoryResponse = self
            .call_rpc_with_response(
                "delete_forum_topic_history",
                ApiMethodId::ApiMessagesDeletetopichistory as i32,
                &request,
            )
            .await?;
        if response
            .result
            .as_ref()
            .and_then(|result| result.kind.as_ref())
            .is_none()
        {
            return Err(SdkError::Serialization(
                "delete_forum_topic_history response is missing affected history payload".into(),
            ));
        }
        Ok(())
    }

    /// 切换超级群论坛模式（§12.4）
    pub async fn toggle_forum(
        &self,
        channel_id: i64,
        enabled: bool,
    ) -> std::result::Result<(), SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }

        let request = ChannelsToggleForumRequest {
            channel: Some(input_channel_from_id(channel_id)),
            enabled,
            tabs: enabled,
        };
        let response: ChannelsToggleForumResponse = self
            .call_rpc_with_response(
                "toggle_forum",
                ApiMethodId::ApiChannelsToggleforum as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "toggle_forum response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    async fn update_pinned_forum_topic(
        &self,
        channel_id: i64,
        topic_id: i64,
        pinned: bool,
    ) -> std::result::Result<(), SdkError> {
        if channel_id <= 0 {
            return Err(SdkError::invalid_input("channel_id must be positive"));
        }
        if topic_id <= 0 {
            return Err(SdkError::invalid_input("topic_id must be positive"));
        }

        let request = MessagesUpdatePinnedForumTopicRequest {
            peer: Some(self.input_peer_from_coords(PEER_TYPE_CHANNEL, channel_id)?),
            topic_id: checked_i32(topic_id, "topic_id")?,
            pinned,
        };
        let response: MessagesUpdatePinnedForumTopicResponse = self
            .call_rpc_with_response(
                "update_pinned_forum_topic",
                ApiMethodId::ApiMessagesUpdatepinnedforumtopic as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "update_pinned_forum_topic response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    // ===== 认证 (§13) =====

    /// 发送验证码（§13.1）
    pub async fn send_code(&self, phone_number: &str) -> std::result::Result<String, SdkError> {
        if phone_number.trim().is_empty() {
            return Err(SdkError::invalid_input("phone_number cannot be empty"));
        }

        let request = AuthSendCodeRequest {
            phone_number: phone_number.to_string(),
            api_id: resolve_auth_api_id(),
            api_hash: resolve_auth_api_hash(),
            settings: None,
        };
        let response: AuthSendCodeResponse = self
            .call_rpc_with_response("send_code", ApiMethodId::ApiAuthSendcode as i32, &request)
            .await?;

        extract_phone_code_hash(&response)
    }

    /// 重发验证码（§13.1）
    pub async fn resend_code(
        &self,
        phone_number: &str,
        phone_code_hash: &str,
    ) -> std::result::Result<String, SdkError> {
        if phone_number.trim().is_empty() || phone_code_hash.trim().is_empty() {
            return Err(SdkError::invalid_input(
                "phone_number and phone_code_hash are required",
            ));
        }

        let request = AuthResendCodeRequest {
            phone_number: phone_number.to_string(),
            phone_code_hash: phone_code_hash.to_string(),
            reason: None,
        };
        let response: AuthResendCodeResponse = self
            .call_rpc_with_response(
                "resend_code",
                ApiMethodId::ApiAuthResendcode as i32,
                &request,
            )
            .await?;

        extract_phone_code_hash_from_resend(&response)
    }

    /// 取消验证码流程（§13.1）
    pub async fn cancel_code(
        &self,
        phone_number: &str,
        phone_code_hash: &str,
    ) -> std::result::Result<bool, SdkError> {
        if phone_number.trim().is_empty() || phone_code_hash.trim().is_empty() {
            return Err(SdkError::invalid_input(
                "phone_number and phone_code_hash are required",
            ));
        }

        let request = AuthCancelCodeRequest {
            phone_number: phone_number.to_string(),
            phone_code_hash: phone_code_hash.to_string(),
        };
        let response: AuthCancelCodeResponse = self
            .call_rpc_with_response(
                "cancel_code",
                ApiMethodId::ApiAuthCancelcode as i32,
                &request,
            )
            .await?;

        Ok(response.result)
    }

    /// 登录（§13.1）
    pub async fn sign_in(
        &self,
        phone_number: &str,
        code: &str,
        phone_code_hash: &str,
    ) -> std::result::Result<(), SdkError> {
        if phone_number.trim().is_empty()
            || code.trim().is_empty()
            || phone_code_hash.trim().is_empty()
        {
            return Err(SdkError::invalid_input(
                "phone_number, code and phone_code_hash are required",
            ));
        }

        let request = AuthSignInRequest {
            phone_number: phone_number.to_string(),
            phone_code_hash: phone_code_hash.to_string(),
            phone_code: Some(code.to_string()),
            email_verification: None,
        };
        let response: AuthSignInResponse = self
            .call_rpc_with_response("sign_in", ApiMethodId::ApiAuthSignin as i32, &request)
            .await?;

        if response.result.is_none() {
            return Err(SdkError::Auth(
                "sign_in response is missing authorization payload".into(),
            ));
        }
        self.initialize_updates_after_auth("sign_in").await?;
        Ok(())
    }

    /// 注册（§13.1）
    pub async fn sign_up(
        &self,
        phone_number: &str,
        code: &str,
        phone_code_hash: &str,
        first_name: &str,
        last_name: &str,
    ) -> std::result::Result<(), SdkError> {
        if phone_number.trim().is_empty()
            || code.trim().is_empty()
            || phone_code_hash.trim().is_empty()
            || first_name.trim().is_empty()
        {
            return Err(SdkError::invalid_input(
                "phone_number, code, phone_code_hash and first_name are required",
            ));
        }

        let request = AuthSignUpRequest {
            no_joined_notifications: None,
            phone_number: phone_number.to_string(),
            phone_code_hash: phone_code_hash.to_string(),
            first_name: first_name.to_string(),
            last_name: last_name.to_string(),
        };
        let response: AuthSignUpResponse = self
            .call_rpc_with_response("sign_up", ApiMethodId::ApiAuthSignup as i32, &request)
            .await?;

        if response.result.is_none() {
            return Err(SdkError::Auth(
                "sign_up response is missing authorization payload".into(),
            ));
        }
        self.initialize_updates_after_auth("sign_up").await?;
        Ok(())
    }

    /// 登出（§13.2）
    pub async fn logout(&self) -> std::result::Result<(), SdkError> {
        self.logout_with_push_cleanup(false).await
    }

    /// Logs out the current host account after cleaning up its current device relations.
    pub async fn logout_host_account(&self) -> std::result::Result<(), SdkError> {
        self.logout_with_push_cleanup(true).await
    }

    /// Holds the token mutation lock through cleanup and authorization revocation.
    async fn logout_with_push_cleanup(
        &self,
        host_device: bool,
    ) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;

        let mut push_tokens = self.push_tokens.lock().await;
        if host_device {
            self.unregister_host_push_tokens_for_logout(&mut push_tokens)
                .await?;
        } else {
            self.unregister_push_tokens_for_logout(&mut push_tokens)
                .await?;
        }

        let request = AuthLogOutRequest {};
        let response: AuthLogOutResponse = self
            .call_rpc_with_response("logout", ApiMethodId::ApiUkAuthLogout as i32, &request)
            .await?;

        if response.result.is_none() {
            return Err(SdkError::Auth(
                "logout response is missing logged_out payload".into(),
            ));
        }

        if let Some(storage) = self.updates_storage.as_ref() {
            let pending = storage.get_pending_requests().await?;
            for request in pending {
                storage
                    .delete_pending_request(request.local_request_id)
                    .await?;
            }
        }

        Ok(())
    }

    /// 获取当前用户（§13.2）
    pub async fn get_current_user(
        &self,
    ) -> std::result::Result<crate::updates::LocalUser, SdkError> {
        self.ensure_initialized()?;

        let request = UsersGetFullUserRequest {
            id: Some(InputUser {
                kind: Some(input_user::Kind::InputUserSelf(InputUserSelfCtor {})),
            }),
        };
        let response: UsersGetFullUserResponse = self
            .call_rpc_with_response(
                "get_current_user",
                ApiMethodId::ApiUsersGetfulluser as i32,
                &request,
            )
            .await?;
        let user = extract_local_user_from_get_full_user_response(&response).ok_or_else(|| {
            SdkError::Serialization(
                "get_current_user response did not include a current user".into(),
            )
        })?;

        if let Some(storage) = self.updates_storage.as_ref() {
            storage.upsert_users(std::slice::from_ref(&user)).await?;
        }

        Ok(user)
    }

    /// 获取已登录设备会话列表（§13.2）
    pub async fn get_authorizations(&self) -> std::result::Result<Vec<SdkAuthorization>, SdkError> {
        self.ensure_initialized()?;

        let request = AccountGetAuthorizationsRequest {};
        let response: AccountGetAuthorizationsResponse = self
            .call_rpc_with_response(
                "get_authorizations",
                ApiMethodId::ApiAccountGetauthorizations as i32,
                &request,
            )
            .await?;

        extract_authorizations(&response)
    }

    /// 踢下线指定会话（§13.2）
    pub async fn terminate_session(&self, session_id: i64) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        if session_id <= 0 {
            return Err(SdkError::invalid_input("session_id must be positive"));
        }

        let request = AccountResetAuthorizationRequest { hash: session_id };
        let response: AccountResetAuthorizationResponse = self
            .call_rpc_with_response(
                "terminate_session",
                ApiMethodId::ApiAccountResetauthorization as i32,
                &request,
            )
            .await?;
        if !response.result {
            return Err(SdkError::Auth(
                "terminate_session returned false from server".into(),
            ));
        }
        Ok(())
    }

    /// 踢下线所有其他会话（§13.2）
    pub async fn terminate_all_sessions(&self) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;

        let request = AuthResetAuthorizationsRequest {};
        let response: AuthResetAuthorizationsResponse = self
            .call_rpc_with_response(
                "terminate_all_sessions",
                ApiMethodId::ApiAuthResetauthorizations as i32,
                &request,
            )
            .await?;
        if !response.result {
            return Err(SdkError::Auth(
                "terminate_all_sessions returned false from server".into(),
            ));
        }
        Ok(())
    }

    /// 二次验证密码（§13.1）
    ///
    /// 基于 `account.getPassword` 返回的 SRP 参数计算 `A/M1`，
    /// 再调用 `auth.checkPassword` 完成验证。
    pub async fn check_password(&self, password: &str) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        let password = password.trim();
        if password.is_empty() {
            return Err(SdkError::invalid_input("password cannot be empty"));
        }

        let get_password_response: AccountGetPasswordResponse = self
            .call_rpc_with_response(
                "check_password:get_password",
                ApiMethodId::ApiAccountGetpassword as i32,
                &AccountGetPasswordRequest {},
            )
            .await?;
        let check_password_input = build_password_srp_check(password, &get_password_response)?;
        debug!("sdk_api check_password built srp payload and requesting auth.checkPassword");

        let request = AuthCheckPasswordRequest {
            password: Some(check_password_input),
        };
        let response: AuthCheckPasswordResponse = self
            .call_rpc_with_response(
                "check_password",
                ApiMethodId::ApiAuthCheckpassword as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Auth(
                "check_password response is missing authorization payload".into(),
            ));
        }

        self.initialize_updates_after_auth("check_password").await?;
        Ok(())
    }

    // ===== 用户/联系人/隐私/通知（§18） =====

    /// 获取单个用户（优先本地缓存，缓存 miss 回源 `users.getUsers`）
    pub async fn get_user(
        &self,
        user_id: i64,
    ) -> std::result::Result<crate::updates::LocalUser, SdkError> {
        self.ensure_initialized()?;
        if user_id <= 0 {
            return Err(SdkError::invalid_input("user_id must be positive"));
        }

        if let Some(storage) = self.updates_storage.as_ref() {
            if let Some(user) = storage.get_user(user_id).await? {
                return Ok(user);
            }
        }

        let users = self.get_users(&[user_id]).await?;
        users
            .into_iter()
            .find(|user| user.user_id == user_id)
            .ok_or_else(|| {
                SdkError::Serialization(format!(
                    "get_user did not find requested user_id={} in users.getUsers response",
                    user_id
                ))
            })
    }

    /// 批量获取用户（`users.getUsers`）
    pub async fn get_users(
        &self,
        user_ids: &[i64],
    ) -> std::result::Result<Vec<crate::updates::LocalUser>, SdkError> {
        self.ensure_initialized()?;
        if user_ids.is_empty() || user_ids.iter().any(|user_id| *user_id <= 0) {
            return Err(SdkError::invalid_input(
                "user_ids must be non-empty and positive",
            ));
        }

        let request = UsersGetUsersRequest {
            id: user_ids.iter().copied().map(input_user_from_id).collect(),
        };
        let response: UsersGetUsersResponse = self
            .call_rpc_with_response("get_users", ApiMethodId::ApiUsersGetusers as i32, &request)
            .await?;
        let users = extract_local_users_from_get_users_response(&response);
        if users.is_empty() {
            return Err(SdkError::Serialization(
                "get_users response did not include any mappable users".into(),
            ));
        }

        if let Some(storage) = self.updates_storage.as_ref() {
            storage.upsert_users(users.as_slice()).await?;
        }
        Ok(users)
    }

    /// 获取完整用户资料（强制回源）
    pub async fn get_full_user(&self, user_id: i64) -> std::result::Result<UserFull, SdkError> {
        self.ensure_initialized()?;
        if user_id <= 0 {
            return Err(SdkError::invalid_input("user_id must be positive"));
        }

        let request = UsersGetFullUserRequest {
            id: Some(input_user_from_id(user_id)),
        };
        let response: UsersGetFullUserResponse = self
            .call_rpc_with_response(
                "get_full_user",
                ApiMethodId::ApiUsersGetfulluser as i32,
                &request,
            )
            .await?;

        let payload = response
            .result
            .as_ref()
            .and_then(|value| match value.kind.as_ref() {
                Some(users_user_full::Kind::UsersUserFull(inner)) => Some(inner),
                None => None,
            })
            .ok_or_else(|| {
                SdkError::Serialization(
                    "get_full_user response is missing users.userFull payload".into(),
                )
            })?;

        let users: Vec<crate::updates::LocalUser> = payload
            .users
            .iter()
            .filter_map(local_user_from_uk_user)
            .collect();
        if let Some(storage) = self.updates_storage.as_ref() {
            if !users.is_empty() {
                storage.upsert_users(users.as_slice()).await?;
            }
        }

        payload.full_user.clone().ok_or_else(|| {
            SdkError::Serialization("get_full_user response is missing full_user".into())
        })
    }

    /// 更新资料（§18.1）
    pub async fn update_profile(
        &self,
        first_name: Option<&str>,
        last_name: Option<&str>,
        about: Option<&str>,
    ) -> std::result::Result<crate::updates::LocalUser, SdkError> {
        self.ensure_initialized()?;

        let first_name = first_name
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned);
        let last_name = last_name
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned);
        let about = about
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned);

        if first_name.is_none() && last_name.is_none() && about.is_none() {
            return Err(SdkError::invalid_input(
                "at least one of first_name/last_name/about must be provided",
            ));
        }

        let request = AccountUpdateProfileRequest {
            first_name,
            last_name,
            about,
            gender: None,
            age: None,
            region: None,
        };
        let response: AccountUpdateProfileResponse = self
            .call_rpc_with_response(
                "update_profile",
                ApiMethodId::ApiAccountUpdateprofile as i32,
                &request,
            )
            .await?;
        let user =
            extract_local_user_from_optional_user(response.result.as_ref()).ok_or_else(|| {
                SdkError::Serialization(
                    "update_profile response did not include a mappable user".into(),
                )
            })?;

        if let Some(storage) = self.updates_storage.as_ref() {
            storage.upsert_users(std::slice::from_ref(&user)).await?;
        }
        Ok(user)
    }

    /// 更新用户名（§18.1）
    pub async fn update_username(
        &self,
        username: &str,
    ) -> std::result::Result<crate::updates::LocalUser, SdkError> {
        self.ensure_initialized()?;
        let username = username.trim();
        if username.is_empty() {
            return Err(SdkError::invalid_input("username cannot be empty"));
        }

        let request = AccountUpdateUsernameRequest {
            username: username.to_string(),
        };
        let response: AccountUpdateUsernameResponse = self
            .call_rpc_with_response(
                "update_username",
                ApiMethodId::ApiAccountUpdateusername as i32,
                &request,
            )
            .await?;
        let user =
            extract_local_user_from_optional_user(response.result.as_ref()).ok_or_else(|| {
                SdkError::Serialization(
                    "update_username response did not include a mappable user".into(),
                )
            })?;

        if let Some(storage) = self.updates_storage.as_ref() {
            storage.upsert_users(std::slice::from_ref(&user)).await?;
        }
        Ok(user)
    }

    /// 获取联系人（§18.2）
    pub async fn get_contacts(&self) -> std::result::Result<Vec<SdkContact>, SdkError> {
        self.ensure_initialized()?;

        let request = ContactsGetContactsRequest { hash: 0 };
        let response: ContactsGetContactsResponse = self
            .call_rpc_with_response(
                "get_contacts",
                ApiMethodId::ApiContactsGetcontacts as i32,
                &request,
            )
            .await?;

        if let Some((contacts, users)) = extract_contacts_payload(&response)? {
            if let Some(storage) = self.updates_storage.as_ref() {
                if !users.is_empty() {
                    storage.upsert_users(users.as_slice()).await?;
                }
                if !contacts.is_empty() {
                    storage.upsert_contacts(contacts.as_slice()).await?;
                }
            }

            let mut result = Vec::with_capacity(contacts.len());
            for contact in contacts {
                let mut user = users
                    .iter()
                    .find(|item| item.user_id == contact.user_id)
                    .cloned();
                if user.is_none() {
                    if let Some(storage) = self.updates_storage.as_ref() {
                        user = storage.get_user(contact.user_id).await?;
                    }
                }
                result.push(SdkContact { contact, user });
            }
            return Ok(result);
        }

        let Some(storage) = self.updates_storage.as_ref() else {
            return Ok(Vec::new());
        };
        let contacts = storage.get_contacts().await?;
        let mut result = Vec::with_capacity(contacts.len());
        for contact in contacts {
            let user = storage.get_user(contact.user_id).await?;
            result.push(SdkContact { contact, user });
        }
        Ok(result)
    }

    /// 添加联系人（§18.2）
    pub async fn add_contact(
        &self,
        user_id: i64,
        first_name: &str,
        last_name: &str,
        phone: &str,
    ) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        if user_id <= 0 {
            return Err(SdkError::invalid_input("user_id must be positive"));
        }
        if first_name.trim().is_empty() {
            return Err(SdkError::invalid_input("first_name cannot be empty"));
        }
        if phone.trim().is_empty() {
            return Err(SdkError::invalid_input("phone cannot be empty"));
        }

        let request = ContactsAddContactRequest {
            add_phone_privacy_exception: None,
            id: Some(input_user_from_id(user_id)),
            first_name: first_name.trim().to_string(),
            last_name: last_name.trim().to_string(),
            phone: phone.trim().to_string(),
            note: None,
        };
        let response: ContactsAddContactResponse = self
            .call_rpc_with_response(
                "add_contact",
                ApiMethodId::ApiContactsAddcontact as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "add_contact response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    /// 删除联系人（§18.2）
    pub async fn delete_contacts(&self, user_ids: &[i64]) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        if user_ids.is_empty() || user_ids.iter().any(|user_id| *user_id <= 0) {
            return Err(SdkError::invalid_input(
                "user_ids must be non-empty and positive",
            ));
        }

        let request = ContactsDeleteContactsRequest {
            id: user_ids.iter().copied().map(input_user_from_id).collect(),
        };
        let response: ContactsDeleteContactsResponse = self
            .call_rpc_with_response(
                "delete_contacts",
                ApiMethodId::ApiContactsDeletecontacts as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "delete_contacts response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    /// 导入联系人（§18.2）
    pub async fn import_contacts(
        &self,
        contacts: Vec<InputContact>,
    ) -> std::result::Result<SdkImportContactsResult, SdkError> {
        self.ensure_initialized()?;
        if contacts.is_empty() {
            return Err(SdkError::invalid_input("contacts cannot be empty"));
        }

        let request = ContactsImportContactsRequest { contacts };
        let response: ContactsImportContactsResponse = self
            .call_rpc_with_response(
                "import_contacts",
                ApiMethodId::ApiContactsImportcontacts as i32,
                &request,
            )
            .await?;
        let result = extract_import_contacts_result(&response)?;

        if let Some(storage) = self.updates_storage.as_ref() {
            if !result.users.is_empty() {
                storage.upsert_users(result.users.as_slice()).await?;
            }
            let imported_contacts: Vec<crate::updates::LocalContact> = result
                .imported
                .iter()
                .map(|item| crate::updates::LocalContact {
                    app_id: 0,
                    user_id: item.user_id,
                    is_mutual: false,
                    is_close_friend: false,
                    added_at: current_unix_ts(),
                })
                .collect();
            if !imported_contacts.is_empty() {
                storage
                    .upsert_contacts(imported_contacts.as_slice())
                    .await?;
            }
        }

        Ok(result)
    }

    /// 搜索联系人（§18.2）
    pub async fn search_contacts(
        &self,
        query: &str,
        limit: i32,
    ) -> std::result::Result<Vec<crate::updates::LocalUser>, SdkError> {
        self.ensure_initialized()?;
        if query.trim().is_empty() {
            return Err(SdkError::invalid_input("query cannot be empty"));
        }
        if limit <= 0 {
            return Err(SdkError::invalid_input("limit must be positive"));
        }

        let request = ContactsSearchRequest {
            q: query.trim().to_string(),
            limit,
        };
        let response: ContactsSearchResponse = self
            .call_rpc_with_response(
                "search_contacts",
                ApiMethodId::ApiContactsSearch as i32,
                &request,
            )
            .await?;
        let users = extract_local_users_from_contacts_search_response(&response)?;

        if let Some(storage) = self.updates_storage.as_ref() {
            if !users.is_empty() {
                storage.upsert_users(users.as_slice()).await?;
            }
        }
        Ok(users)
    }

    /// 拉黑用户（§18.3）
    pub async fn block_user(&self, user_id: i64) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        if user_id <= 0 {
            return Err(SdkError::invalid_input("user_id must be positive"));
        }

        let request = ContactsBlockRequest {
            my_stories_from: None,
            id: Some(self.input_peer_from_coords(PEER_TYPE_USER, user_id)?),
        };
        let response: ContactsBlockResponse = self
            .call_rpc_with_response("block_user", ApiMethodId::ApiContactsBlock as i32, &request)
            .await?;
        if !response.result {
            return Err(SdkError::InternalError("block_user returned false".into()));
        }
        Ok(())
    }

    /// 取消拉黑（§18.3）
    pub async fn unblock_user(&self, user_id: i64) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        if user_id <= 0 {
            return Err(SdkError::invalid_input("user_id must be positive"));
        }

        let request = ContactsUnblockRequest {
            my_stories_from: None,
            id: Some(self.input_peer_from_coords(PEER_TYPE_USER, user_id)?),
        };
        let response: ContactsUnblockResponse = self
            .call_rpc_with_response(
                "unblock_user",
                ApiMethodId::ApiContactsUnblock as i32,
                &request,
            )
            .await?;
        if !response.result {
            return Err(SdkError::InternalError(
                "unblock_user returned false".into(),
            ));
        }
        Ok(())
    }

    /// 获取黑名单（§18.3）
    pub async fn get_blocked_list(
        &self,
        offset: i32,
        limit: i32,
    ) -> std::result::Result<Vec<SdkBlockedPeer>, SdkError> {
        self.ensure_initialized()?;
        if offset < 0 {
            return Err(SdkError::invalid_input("offset cannot be negative"));
        }
        if limit <= 0 {
            return Err(SdkError::invalid_input("limit must be positive"));
        }

        let request = ContactsGetBlockedRequest {
            my_stories_from: None,
            offset,
            limit,
        };
        let response: ContactsGetBlockedResponse = self
            .call_rpc_with_response(
                "get_blocked_list",
                ApiMethodId::ApiContactsGetblocked as i32,
                &request,
            )
            .await?;
        let (blocked, users) = extract_blocked_peers(&response)?;

        if let Some(storage) = self.updates_storage.as_ref() {
            if !users.is_empty() {
                storage.upsert_users(users.as_slice()).await?;
            }
        }
        Ok(blocked)
    }

    /// 获取隐私规则（§18.4）
    pub async fn get_privacy(
        &self,
        key: InputPrivacyKey,
    ) -> std::result::Result<AccountPrivacyRules, SdkError> {
        self.ensure_initialized()?;
        if key.kind.is_none() {
            return Err(SdkError::invalid_input("privacy key is required"));
        }

        let request = AccountGetPrivacyRequest { key: Some(key) };
        let response: AccountGetPrivacyResponse = self
            .call_rpc_with_response(
                "get_privacy",
                ApiMethodId::ApiAccountGetprivacy as i32,
                &request,
            )
            .await?;

        response.result.ok_or_else(|| {
            SdkError::Serialization("get_privacy response is missing payload".into())
        })
    }

    /// 设置隐私规则（§18.4）
    pub async fn set_privacy(
        &self,
        key: InputPrivacyKey,
        rules: Vec<InputPrivacyRule>,
    ) -> std::result::Result<AccountPrivacyRules, SdkError> {
        self.ensure_initialized()?;
        if key.kind.is_none() {
            return Err(SdkError::invalid_input("privacy key is required"));
        }
        if rules.is_empty() || rules.iter().any(|rule| rule.kind.is_none()) {
            return Err(SdkError::invalid_input(
                "rules must be non-empty and each rule kind must be present",
            ));
        }

        let request = AccountSetPrivacyRequest {
            key: Some(key),
            rules,
        };
        let response: AccountSetPrivacyResponse = self
            .call_rpc_with_response(
                "set_privacy",
                ApiMethodId::ApiAccountSetprivacy as i32,
                &request,
            )
            .await?;

        response.result.ok_or_else(|| {
            SdkError::Serialization("set_privacy response is missing payload".into())
        })
    }

    /// 获取通知设置（§18.5）
    pub async fn get_notify_settings(
        &self,
        peer_type: i32,
        peer_id: i64,
    ) -> std::result::Result<PeerNotifySettings, SdkError> {
        self.ensure_initialized()?;
        validate_peer(peer_type, peer_id)?;

        let request = AccountGetNotifySettingsRequest {
            peer: Some(self.input_notify_peer_from_coords(peer_type, peer_id)?),
        };
        let response: AccountGetNotifySettingsResponse = self
            .call_rpc_with_response(
                "get_notify_settings",
                ApiMethodId::ApiAccountGetnotifysettings as i32,
                &request,
            )
            .await?;

        response.result.ok_or_else(|| {
            SdkError::Serialization("get_notify_settings response is missing payload".into())
        })
    }

    /// 设置通知设置（§18.5）
    pub async fn set_notify_settings(
        &self,
        peer_type: i32,
        peer_id: i64,
        settings: InputPeerNotifySettings,
    ) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        validate_peer(peer_type, peer_id)?;
        if settings.kind.is_none() {
            return Err(SdkError::invalid_input("settings is required"));
        }

        let request = AccountUpdateNotifySettingsRequest {
            peer: Some(self.input_notify_peer_from_coords(peer_type, peer_id)?),
            settings: Some(settings),
        };
        let response: AccountUpdateNotifySettingsResponse = self
            .call_rpc_with_response(
                "set_notify_settings",
                ApiMethodId::ApiAccountUpdatenotifysettings as i32,
                &request,
            )
            .await?;
        if !response.result {
            return Err(SdkError::InternalError(
                "set_notify_settings returned false".into(),
            ));
        }
        Ok(())
    }

    /// 重置通知设置（§18.5）
    pub async fn reset_notify_settings(&self) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;

        let request = AccountResetNotifySettingsRequest {};
        let response: AccountResetNotifySettingsResponse = self
            .call_rpc_with_response(
                "reset_notify_settings",
                ApiMethodId::ApiAccountResetnotifysettings as i32,
                &request,
            )
            .await?;
        if !response.result {
            return Err(SdkError::InternalError(
                "reset_notify_settings returned false".into(),
            ));
        }
        Ok(())
    }

    // ===== 贴纸/表情/反应（§19） =====

    /// 获取已安装贴纸包（§19.1）
    pub async fn get_installed_sticker_sets(
        &self,
    ) -> std::result::Result<Vec<StickerSet>, SdkError> {
        self.ensure_initialized()?;

        let request = MessagesGetAllStickersRequest { hash: 0 };
        let response: MessagesGetAllStickersResponse = self
            .call_rpc_with_response(
                "get_installed_sticker_sets",
                ApiMethodId::ApiMessagesGetallstickers as i32,
                &request,
            )
            .await?;
        extract_sticker_sets_from_all_stickers_response(&response)
    }

    /// 获取贴纸包详情（§19.1）
    pub async fn get_sticker_set(
        &self,
        set_id: i64,
    ) -> std::result::Result<MessagesStickerSet, SdkError> {
        self.ensure_initialized()?;
        if set_id <= 0 {
            return Err(SdkError::invalid_input("set_id must be positive"));
        }

        let request = MessagesGetStickerSetRequest {
            stickerset: Some(input_sticker_set_from_id(set_id)),
            hash: 0,
        };
        let response: MessagesGetStickerSetResponse = self
            .call_rpc_with_response(
                "get_sticker_set",
                ApiMethodId::ApiMessagesGetstickerset as i32,
                &request,
            )
            .await?;
        extract_sticker_set_from_get_sticker_set_response(&response)
    }

    /// 安装贴纸包（§19.1）
    pub async fn install_sticker_set(&self, set_id: i64) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        if set_id <= 0 {
            return Err(SdkError::invalid_input("set_id must be positive"));
        }

        let request = MessagesInstallStickerSetRequest {
            stickerset: Some(input_sticker_set_from_id(set_id)),
            archived: false,
        };
        let response: MessagesInstallStickerSetResponse = self
            .call_rpc_with_response(
                "install_sticker_set",
                ApiMethodId::ApiMessagesInstallstickerset as i32,
                &request,
            )
            .await?;
        if response
            .result
            .as_ref()
            .and_then(|result| result.kind.as_ref())
            .is_none()
        {
            return Err(SdkError::Serialization(
                "install_sticker_set response is missing payload".into(),
            ));
        }
        Ok(())
    }

    /// 卸载贴纸包（§19.1）
    pub async fn uninstall_sticker_set(&self, set_id: i64) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        if set_id <= 0 {
            return Err(SdkError::invalid_input("set_id must be positive"));
        }

        let request = MessagesUninstallStickerSetRequest {
            stickerset: Some(input_sticker_set_from_id(set_id)),
        };
        let response: MessagesUninstallStickerSetResponse = self
            .call_rpc_with_response(
                "uninstall_sticker_set",
                ApiMethodId::ApiMessagesUninstallstickerset as i32,
                &request,
            )
            .await?;
        if !response.result {
            return Err(SdkError::InternalError(
                "uninstall_sticker_set returned false".into(),
            ));
        }
        Ok(())
    }

    /// 调整贴纸包顺序（§19.1）
    pub async fn reorder_sticker_sets(&self, set_ids: &[i64]) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        if set_ids.is_empty() || set_ids.iter().any(|set_id| *set_id <= 0) {
            return Err(SdkError::invalid_input(
                "set_ids must be non-empty and positive",
            ));
        }

        let request = MessagesReorderStickerSetsRequest {
            masks: None,
            emojis: None,
            order: set_ids.to_vec(),
        };
        let response: MessagesReorderStickerSetsResponse = self
            .call_rpc_with_response(
                "reorder_sticker_sets",
                ApiMethodId::ApiMessagesReorderstickersets as i32,
                &request,
            )
            .await?;
        if !response.result {
            return Err(SdkError::InternalError(
                "reorder_sticker_sets returned false".into(),
            ));
        }
        Ok(())
    }

    /// 搜索贴纸包（§19.1）
    pub async fn search_sticker_sets(
        &self,
        query: &str,
    ) -> std::result::Result<Vec<StickerSet>, SdkError> {
        self.ensure_initialized()?;
        if query.trim().is_empty() {
            return Err(SdkError::invalid_input("query cannot be empty"));
        }

        let request = MessagesSearchStickerSetsRequest {
            exclude_featured: None,
            q: query.trim().to_string(),
            hash: 0,
        };
        let response: MessagesSearchStickerSetsResponse = self
            .call_rpc_with_response(
                "search_sticker_sets",
                ApiMethodId::ApiMessagesSearchstickersets as i32,
                &request,
            )
            .await?;
        extract_sticker_sets_from_search_sticker_sets_response(&response)
    }

    /// 获取推荐贴纸包（§19.1）
    pub async fn get_featured_sticker_sets(
        &self,
    ) -> std::result::Result<Vec<StickerSet>, SdkError> {
        self.ensure_initialized()?;

        let request = MessagesGetFeaturedStickersRequest { hash: 0 };
        let response: MessagesGetFeaturedStickersResponse = self
            .call_rpc_with_response(
                "get_featured_sticker_sets",
                ApiMethodId::ApiMessagesGetfeaturedstickers as i32,
                &request,
            )
            .await?;
        extract_sticker_sets_from_featured_stickers_response(&response)
    }

    /// 根据 emoji 获取贴纸（§19.2）
    pub async fn get_stickers_by_emoji(
        &self,
        emoji: &str,
    ) -> std::result::Result<Vec<Document>, SdkError> {
        self.ensure_initialized()?;
        if emoji.trim().is_empty() {
            return Err(SdkError::invalid_input("emoji cannot be empty"));
        }

        let request = MessagesGetStickersRequest {
            emoticon: emoji.trim().to_string(),
            hash: 0,
        };
        let response: MessagesGetStickersResponse = self
            .call_rpc_with_response(
                "get_stickers_by_emoji",
                ApiMethodId::ApiMessagesGetstickers as i32,
                &request,
            )
            .await?;
        extract_documents_from_get_stickers_response(&response)
    }

    /// 获取最近使用贴纸（§19.2）
    pub async fn get_recent_stickers(&self) -> std::result::Result<Vec<Document>, SdkError> {
        self.ensure_initialized()?;

        let request = MessagesGetRecentStickersRequest {
            attached: None,
            hash: 0,
        };
        let response: MessagesGetRecentStickersResponse = self
            .call_rpc_with_response(
                "get_recent_stickers",
                ApiMethodId::ApiMessagesGetrecentstickers as i32,
                &request,
            )
            .await?;
        extract_documents_from_recent_stickers_response(&response)
    }

    /// 保存最近贴纸（§19.2）
    pub async fn save_recent_sticker(&self, document_id: i64) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        if document_id <= 0 {
            return Err(SdkError::invalid_input("document_id must be positive"));
        }

        let request = MessagesSaveRecentStickerRequest {
            attached: None,
            id: Some(input_document_from_id(document_id)),
            unsave: false,
        };
        let response: MessagesSaveRecentStickerResponse = self
            .call_rpc_with_response(
                "save_recent_sticker",
                ApiMethodId::ApiMessagesSaverecentsticker as i32,
                &request,
            )
            .await?;
        if !response.result {
            return Err(SdkError::InternalError(
                "save_recent_sticker returned false".into(),
            ));
        }
        Ok(())
    }

    /// 获取收藏贴纸（§19.2）
    pub async fn get_faved_stickers(&self) -> std::result::Result<Vec<Document>, SdkError> {
        self.ensure_initialized()?;

        let request = MessagesGetFavedStickersRequest { hash: 0 };
        let response: MessagesGetFavedStickersResponse = self
            .call_rpc_with_response(
                "get_faved_stickers",
                ApiMethodId::ApiMessagesGetfavedstickers as i32,
                &request,
            )
            .await?;
        extract_documents_from_faved_stickers_response(&response)
    }

    /// 收藏贴纸（§19.2）
    pub async fn fave_sticker(&self, document_id: i64) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        if document_id <= 0 {
            return Err(SdkError::invalid_input("document_id must be positive"));
        }

        let request = MessagesFaveStickerRequest {
            id: Some(input_document_from_id(document_id)),
            unfave: false,
        };
        let response: MessagesFaveStickerResponse = self
            .call_rpc_with_response(
                "fave_sticker",
                ApiMethodId::ApiMessagesFavesticker as i32,
                &request,
            )
            .await?;
        if !response.result {
            return Err(SdkError::InternalError(
                "fave_sticker returned false".into(),
            ));
        }
        Ok(())
    }

    /// 获取自定义 emoji 文档（§19.2）
    pub async fn get_custom_emoji_documents(
        &self,
        document_ids: &[i64],
    ) -> std::result::Result<Vec<Document>, SdkError> {
        self.ensure_initialized()?;
        if document_ids.is_empty() || document_ids.iter().any(|id| *id <= 0) {
            return Err(SdkError::invalid_input(
                "document_ids must be non-empty and positive",
            ));
        }

        let request = MessagesGetCustomEmojiDocumentsRequest {
            document_id: document_ids.to_vec(),
        };
        let response: MessagesGetCustomEmojiDocumentsResponse = self
            .call_rpc_with_response(
                "get_custom_emoji_documents",
                ApiMethodId::ApiMessagesGetcustomemojidocuments as i32,
                &request,
            )
            .await?;
        Ok(response.result)
    }

    /// 发送消息反应（§19.3）
    pub async fn send_reaction(
        &self,
        peer_type: i32,
        peer_id: i64,
        message_id: i64,
        reactions: Vec<SdkReactionInput>,
        big: bool,
        add_to_recent: bool,
    ) -> std::result::Result<(), SdkError> {
        self.ensure_initialized()?;
        validate_peer(peer_type, peer_id)?;
        let msg_id = checked_i32(message_id, "message_id")?;

        let request = MessagesSendReactionRequest {
            big: big.then_some(true),
            add_to_recent: add_to_recent.then_some(true),
            peer: Some(self.input_peer_from_coords(peer_type, peer_id)?),
            msg_id,
            reaction: build_reactions(reactions.as_slice())?,
        };
        let response: MessagesSendReactionResponse = self
            .call_rpc_with_response(
                "send_reaction",
                ApiMethodId::ApiMessagesSendreaction as i32,
                &request,
            )
            .await?;
        if response.result.is_none() {
            return Err(SdkError::Serialization(
                "send_reaction response is missing updates payload".into(),
            ));
        }
        Ok(())
    }

    /// 获取消息反应快照（§19.3）
    pub async fn get_message_reactions(
        &self,
        peer_type: i32,
        peer_id: i64,
        message_id: i64,
    ) -> std::result::Result<MessageReactions, SdkError> {
        self.ensure_initialized()?;
        validate_peer(peer_type, peer_id)?;
        let msg_id = checked_i32(message_id, "message_id")?;

        let request = MessagesGetMessagesReactionsRequest {
            peer: Some(self.input_peer_from_coords(peer_type, peer_id)?),
            id: vec![msg_id],
        };
        let response: MessagesGetMessagesReactionsResponse = self
            .call_rpc_with_response(
                "get_message_reactions",
                ApiMethodId::ApiMessagesGetmessagesreactions as i32,
                &request,
            )
            .await?;
        let updates = response.result.ok_or_else(|| {
            SdkError::Serialization("get_message_reactions response is missing updates".into())
        })?;
        extract_message_reactions_from_updates(&updates, msg_id).ok_or_else(|| {
            SdkError::Serialization(format!(
                "get_message_reactions did not include reaction snapshot for msg_id={}",
                msg_id
            ))
        })
    }

    // ===== 持久化请求管理 (§2.8.4) =====

    /// Retries failed request.
    pub async fn retry_failed_request(
        &self,
        local_request_id: i64,
    ) -> std::result::Result<(), SdkError> {
        if local_request_id <= 0 {
            return Err(SdkError::invalid_input("local_request_id must be positive"));
        }
        debug!(local_request_id, "sdk_api retry_failed_request");
        self.request_manager("retry_failed_request")?
            .retry_failed(local_request_id)
            .await
    }

    /// Cancels failed request.
    pub async fn cancel_failed_request(
        &self,
        local_request_id: i64,
    ) -> std::result::Result<(), SdkError> {
        if local_request_id <= 0 {
            return Err(SdkError::invalid_input("local_request_id must be positive"));
        }
        debug!(local_request_id, "sdk_api cancel_failed_request");
        self.request_manager("cancel_failed_request")?
            .cancel_failed(local_request_id)
            .await
    }

    /// Returns failed requests.
    pub async fn get_failed_requests(&self) -> std::result::Result<Vec<PendingRequest>, SdkError> {
        let pending = self
            .storage("get_failed_requests")?
            .get_pending_requests()
            .await?;
        let failed: Vec<PendingRequest> = pending
            .into_iter()
            .filter(|request| matches!(request.status, PendingRequestStatus::Failed))
            .collect();
        debug!(failed_count = failed.len(), "sdk_api get_failed_requests");
        Ok(failed)
    }

    /// 获取全部待处理请求（包含 Pending/Sending/Failed/Expired）。
    pub async fn get_pending_requests(&self) -> std::result::Result<Vec<PendingRequest>, SdkError> {
        let pending = self
            .storage("get_pending_requests")?
            .get_pending_requests()
            .await?;
        debug!(
            pending_count = pending.len(),
            "sdk_api get_pending_requests"
        );
        Ok(pending)
    }

    /// 获取全部待处理请求数量。
    pub async fn pending_request_count(&self) -> std::result::Result<u64, SdkError> {
        let count = self.get_pending_requests().await?.len() as u64;
        debug!(pending_count = count, "sdk_api pending_request_count");
        Ok(count)
    }

    /// 重试所有失败/待联盟重试请求，返回成功触发重试的数量。
    pub async fn retry_all_failed_requests(&self) -> std::result::Result<u32, SdkError> {
        let failed = self.get_failed_requests().await?;
        let mut retried = 0u32;
        for request in failed {
            match self.retry_failed_request(request.local_request_id).await {
                Ok(()) => {
                    retried = retried.saturating_add(1);
                }
                Err(error) => {
                    debug!(
                        local_request_id = request.local_request_id,
                        err = %error,
                        "sdk_api retry_all_failed_requests: skip one failed request"
                    );
                }
            }
        }
        debug!(retried_count = retried, "sdk_api retry_all_failed_requests");
        Ok(retried)
    }

    // ===== 存储管理 (§20) =====

    /// 执行数据保留清理（§20.1 + §20.4）并触发数据库维护（§20.3）
    pub async fn run_data_retention_cleanup(
        &self,
        policy: &SdkRetentionPolicy,
    ) -> std::result::Result<crate::updates::UpdatesDataCleanupStats, SdkError> {
        self.ensure_initialized()?;
        let now_ts = current_unix_seconds();
        debug!(
            max_message_age_days = ?policy.max_message_age_days,
            max_messages_per_dialog = ?policy.max_messages_per_dialog,
            max_total_messages = ?policy.max_total_messages,
            now_ts,
            "sdk_api run_data_retention_cleanup start"
        );

        let stats = self
            .storage("run_data_retention_cleanup")?
            .run_data_retention_cleanup(
                policy.max_message_age_days,
                policy.max_messages_per_dialog,
                policy.max_total_messages,
                now_ts,
                RETENTION_VACUUM_INTERVAL_SECS,
            )
            .await?;

        debug!(
            deleted_by_age = stats.deleted_by_age,
            deleted_by_dialog_cap = stats.deleted_by_dialog_cap,
            deleted_by_total_cap = stats.deleted_by_total_cap,
            deleted_by_ttl = stats.deleted_by_ttl,
            vacuum_executed = stats.vacuum_executed,
            integrity_ok = stats.integrity_ok,
            database_size_bytes = stats.database_size_bytes,
            "sdk_api run_data_retention_cleanup done"
        );
        Ok(stats)
    }

    /// 获取数据库体积（字节，§20.3）
    pub async fn get_database_size(&self) -> std::result::Result<u64, SdkError> {
        if !self.initialized {
            return Ok(0);
        }
        self.storage("get_database_size")?
            .get_database_size_bytes()
            .await
    }

    /// Returns storage stats.
    pub async fn get_storage_stats(
        &self,
    ) -> std::result::Result<crate::updates::UpdatesStorageStats, SdkError> {
        if !self.initialized {
            return Ok(crate::updates::UpdatesStorageStats::default());
        }
        self.storage("get_storage_stats")?.get_storage_stats().await
    }
}

fn validate_peer(peer_type: i32, peer_id: i64) -> std::result::Result<(), SdkError> {
    if peer_type <= 0 {
        return Err(SdkError::invalid_input("peer_type must be positive"));
    }
    if peer_id <= 0 {
        return Err(SdkError::invalid_input("peer_id must be positive"));
    }
    Ok(())
}

fn dialog_peer_type_from_i32(peer_type: i32) -> std::result::Result<DialogPeerType, SdkError> {
    match peer_type {
        PEER_TYPE_USER => Ok(DialogPeerType::User),
        PEER_TYPE_CHAT => Ok(DialogPeerType::Chat),
        PEER_TYPE_CHANNEL => Ok(DialogPeerType::Channel),
        4 => Ok(DialogPeerType::SecretChat),
        _ => Err(SdkError::invalid_input(format!(
            "unsupported dialog peer_type: {peer_type}"
        ))),
    }
}

fn dialog_peer_type_to_i32(peer_type: DialogPeerType) -> i32 {
    match peer_type {
        DialogPeerType::User => PEER_TYPE_USER,
        DialogPeerType::Chat => PEER_TYPE_CHAT,
        DialogPeerType::Channel => PEER_TYPE_CHANNEL,
        DialogPeerType::SecretChat => 4,
    }
}

fn checked_i32(value: i64, field_name: &str) -> std::result::Result<i32, SdkError> {
    i32::try_from(value).map_err(|_| {
        SdkError::invalid_input(format!("{} out of range for int32: {}", field_name, value))
    })
}

fn checked_i32_vec(values: &[i64], field_name: &str) -> std::result::Result<Vec<i32>, SdkError> {
    values
        .iter()
        .map(|value| checked_i32(*value, field_name))
        .collect()
}

fn checked_usize_to_i32(value: usize, field_name: &str) -> std::result::Result<i32, SdkError> {
    i32::try_from(value).map_err(|_| {
        SdkError::invalid_input(format!("{} out of range for int32: {}", field_name, value))
    })
}

fn current_unix_seconds() -> i64 {
    (crate::utils::current_timestamp_ms() / 1000) as i64
}

#[derive(Debug, Clone)]
struct PasswordSrpParams {
    srp_id: i64,
    srp_b: Vec<u8>,
    salt1: Vec<u8>,
    salt2: Vec<u8>,
    g: i32,
    p: Vec<u8>,
}

fn build_password_srp_check(
    password: &str,
    response: &AccountGetPasswordResponse,
) -> std::result::Result<InputCheckPasswordSrp, SdkError> {
    let params = extract_password_srp_params(response)?;
    let proof = compute_password_srp_proof(password, &params)?;
    Ok(InputCheckPasswordSrp {
        kind: Some(input_check_password_srp::Kind::InputCheckPasswordSrp(
            InputCheckPasswordSrpCtor {
                srp_id: params.srp_id,
                a: proof.a,
                m1: proof.m1,
            },
        )),
    })
}

fn extract_password_srp_params(
    response: &AccountGetPasswordResponse,
) -> std::result::Result<PasswordSrpParams, SdkError> {
    let account_password = response
        .result
        .as_ref()
        .and_then(|value| value.kind.as_ref())
        .and_then(|kind| match kind {
            account_password::Kind::AccountPassword(value) => Some(value),
        })
        .ok_or_else(|| {
            SdkError::Serialization(
                "account.getPassword response is missing password payload".into(),
            )
        })?;

    if account_password.has_password != Some(true) {
        return Err(SdkError::Auth(
            "check_password failed: account does not have cloud password enabled".into(),
        ));
    }

    let srp_id = account_password.srp_id.ok_or_else(|| {
        SdkError::Auth("check_password failed: account.getPassword missing srp_id".into())
    })?;
    if srp_id <= 0 {
        return Err(SdkError::Auth(format!(
            "check_password failed: invalid srp_id={}",
            srp_id
        )));
    }

    let srp_b = account_password
        .srp_b
        .as_ref()
        .filter(|value| !value.is_empty())
        .cloned()
        .ok_or_else(|| {
            SdkError::Auth("check_password failed: account.getPassword missing srp_B".into())
        })?;

    let current_algo = account_password.current_algo.as_ref().ok_or_else(|| {
        SdkError::Auth("check_password failed: account.getPassword missing current_algo".into())
    })?;

    let (salt1, salt2, g, p) = match current_algo.kind.as_ref() {
        Some(
            password_kdf_algo::Kind::PasswordKdfAlgoSha256Sha256Pbkdf2Hmacsha512iter100000Sha256ModPow(
                algo,
            ),
        ) => (algo.salt1.clone(), algo.salt2.clone(), algo.g, algo.p.clone()),
        Some(password_kdf_algo::Kind::PasswordKdfAlgoUnknown(_)) | None => {
            return Err(SdkError::Auth(
                "check_password failed: unsupported password KDF algorithm".into(),
            ));
        }
    };

    if salt1.is_empty() || salt2.is_empty() || p.is_empty() || g <= 1 {
        return Err(SdkError::Auth(
            "check_password failed: invalid SRP parameters from server".into(),
        ));
    }

    Ok(PasswordSrpParams {
        srp_id,
        srp_b,
        salt1,
        salt2,
        g,
        p,
    })
}

#[derive(Debug, Clone)]
struct PasswordSrpProof {
    a: Vec<u8>,
    m1: Vec<u8>,
}

fn compute_password_srp_proof(
    password: &str,
    params: &PasswordSrpParams,
) -> std::result::Result<PasswordSrpProof, SdkError> {
    let p_bn = BigUint::from_bytes_be(params.p.as_slice());
    if p_bn <= BigUint::from(3u8) {
        return Err(SdkError::Auth(
            "check_password failed: invalid SRP prime modulus".into(),
        ));
    }

    let g_bn = BigUint::from(params.g as u32);
    let b_bn = BigUint::from_bytes_be(params.srp_b.as_slice());
    if b_bn == BigUint::from(0u8) || b_bn >= p_bn {
        return Err(SdkError::Auth(
            "check_password failed: invalid SRP server value B".into(),
        ));
    }

    let x_bytes = calculate_srp_password_hash(password.as_bytes(), &params.salt1, &params.salt2);
    let x_bn = BigUint::from_bytes_be(x_bytes.as_slice());
    if x_bn == BigUint::from(0u8) {
        return Err(SdkError::Auth(
            "check_password failed: invalid SRP password hash".into(),
        ));
    }

    let p_len = params.p.len().max(256);
    let mut random_bytes = vec![0u8; p_len];
    fill_secure_random(random_bytes.as_mut_slice())?;
    let mut a_bn = BigUint::from_bytes_be(random_bytes.as_slice()) % &p_bn;
    if a_bn == BigUint::from(0u8) {
        a_bn = BigUint::from(1u8);
    }

    let a_pub = g_bn.modpow(&a_bn, &p_bn);
    if a_pub == BigUint::from(0u8) {
        return Err(SdkError::Auth(
            "check_password failed: generated invalid SRP value A".into(),
        ));
    }

    let p_pad = left_pad(params.p.as_slice(), p_len);
    let g_pad = left_pad(&g_bn.to_bytes_be(), p_len);
    let a_pad = left_pad(&a_pub.to_bytes_be(), p_len);
    let b_pad = left_pad(&b_bn.to_bytes_be(), p_len);

    let k_bn =
        BigUint::from_bytes_be(sha256_concat([p_pad.as_slice(), g_pad.as_slice()]).as_slice());
    let u_bn =
        BigUint::from_bytes_be(sha256_concat([a_pad.as_slice(), b_pad.as_slice()]).as_slice());
    if u_bn == BigUint::from(0u8) {
        return Err(SdkError::Auth(
            "check_password failed: invalid SRP scrambling parameter u".into(),
        ));
    }

    let v_bn = g_bn.modpow(&x_bn, &p_bn);
    let kv_mod = (&k_bn * &v_bn) % &p_bn;
    let mut t_bn = if b_bn >= kv_mod {
        &b_bn - &kv_mod
    } else {
        &p_bn + &b_bn - &kv_mod
    };
    t_bn %= &p_bn;
    if t_bn == BigUint::from(0u8) {
        return Err(SdkError::Auth(
            "check_password failed: invalid SRP intermediate value".into(),
        ));
    }

    let exp = &a_bn + (&u_bn * &x_bn);
    let s_bn = t_bn.modpow(&exp, &p_bn);
    let s_pad = left_pad(&s_bn.to_bytes_be(), p_len);
    let k_bytes = sha256_bytes(s_pad.as_slice());

    let h_p = sha256_bytes(p_pad.as_slice());
    let h_g = sha256_bytes(g_pad.as_slice());
    let h_salt1 = sha256_bytes(params.salt1.as_slice());
    let h_salt2 = sha256_bytes(params.salt2.as_slice());
    let m1 = sha256_concat([
        xor_same_length(h_p.as_slice(), h_g.as_slice()).as_slice(),
        h_salt1.as_slice(),
        h_salt2.as_slice(),
        a_pad.as_slice(),
        b_pad.as_slice(),
        k_bytes.as_slice(),
    ]);

    if m1.is_empty() {
        return Err(SdkError::Auth(
            "check_password failed: computed empty SRP proof".into(),
        ));
    }

    Ok(PasswordSrpProof { a: a_pad, m1 })
}

fn calculate_srp_password_hash(password: &[u8], salt1: &[u8], salt2: &[u8]) -> Vec<u8> {
    let first = sha256_concat([salt1, password, salt1]);
    let mut pbkdf2_out = [0u8; 64];
    pbkdf2_hmac::<Sha512>(first.as_slice(), salt1, 100_000, &mut pbkdf2_out);
    sha256_concat([salt2, pbkdf2_out.as_slice(), salt2])
}

fn left_pad(value: &[u8], size: usize) -> Vec<u8> {
    if value.len() >= size {
        return value[value.len() - size..].to_vec();
    }
    let mut out = vec![0u8; size - value.len()];
    out.extend_from_slice(value);
    out
}

fn xor_same_length(left: &[u8], right: &[u8]) -> Vec<u8> {
    left.iter()
        .zip(right.iter())
        .map(|(lhs, rhs)| lhs ^ rhs)
        .collect()
}

fn sha256_bytes(data: &[u8]) -> Vec<u8> {
    Sha256::digest(data).to_vec()
}

fn sha256_concat<const N: usize>(parts: [&[u8]; N]) -> Vec<u8> {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().to_vec()
}

#[cfg(target_arch = "wasm32")]
fn fill_secure_random(buffer: &mut [u8]) -> std::result::Result<(), SdkError> {
    getrandom::getrandom(buffer)
        .map_err(|err| SdkError::InternalError(format!("fill secure random failed: {:?}", err)))
}

#[cfg(not(target_arch = "wasm32"))]
fn fill_secure_random(buffer: &mut [u8]) -> std::result::Result<(), SdkError> {
    use ring::rand::{SecureRandom, SystemRandom};
    let rng = SystemRandom::new();
    rng.fill(buffer)
        .map_err(|_| SdkError::InternalError("fill secure random failed".into()))
}

fn history_range_backward(before_message_id: i64, limit: usize) -> (i64, i64) {
    let span = i64::try_from(limit).unwrap_or(i64::MAX);
    let range_max = before_message_id.saturating_sub(1);
    if range_max <= 0 {
        return (1, 0);
    }
    let range_min = range_max.saturating_sub(span.saturating_sub(1)).max(1);
    (range_min, range_max)
}

fn history_range_forward(after_message_id: i64, limit: usize) -> (i64, i64) {
    let span = i64::try_from(limit).unwrap_or(i64::MAX);
    let range_min = after_message_id.saturating_add(1);
    let range_max = range_min.saturating_add(span.saturating_sub(1));
    (range_min, range_max)
}

fn history_range_around(around_message_id: i64, limit: usize) -> (i64, i64) {
    let half = i64::try_from((limit / 2).max(1)).unwrap_or(i64::MAX);
    let span = i64::try_from(limit).unwrap_or(i64::MAX);
    let range_min = around_message_id.saturating_sub(half).max(1);
    let range_max = range_min.saturating_add(span.saturating_sub(1));
    (range_min, range_max)
}

async fn history_range_overlaps_holes(
    storage: &Arc<dyn UpdatesStorage>,
    peer_type: i32,
    peer_id: i64,
    range_min: i64,
    range_max: i64,
) -> std::result::Result<bool, SdkError> {
    if range_max < range_min {
        return Ok(false);
    }
    let holes = storage.get_holes(peer_type, peer_id).await?;
    Ok(holes.iter().any(|hole| {
        let hole_min = hole.hole_start.min(hole.hole_end);
        let hole_max = hole.hole_start.max(hole.hole_end);
        hole_max >= range_min && hole_min <= range_max
    }))
}

fn build_typing_action(is_typing: bool) -> SendMessageAction {
    let kind = if is_typing {
        send_message_action::Kind::SendMessageTypingAction(SendMessageTypingActionCtor {})
    } else {
        send_message_action::Kind::SendMessageCancelAction(SendMessageCancelActionCtor {})
    };
    SendMessageAction { kind: Some(kind) }
}

fn normalized_app_id(app_id: i64) -> Option<i64> {
    if app_id == 0 {
        None
    } else {
        Some(app_id)
    }
}

fn input_peer_from_coords(
    peer_type: i32,
    peer_id: i64,
    app_id: Option<i64>,
) -> std::result::Result<InputPeer, SdkError> {
    let kind = match peer_type {
        PEER_TYPE_USER => input_peer::Kind::InputPeerUser(InputPeerUserCtor {
            user_id: peer_id,
            access_hash: UNKNOWN_ACCESS_HASH,
            app_id,
        }),
        PEER_TYPE_CHAT => input_peer::Kind::InputPeerChat(InputPeerChatCtor {
            chat_id: peer_id,
            app_id,
        }),
        PEER_TYPE_CHANNEL => input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
            channel_id: peer_id,
            access_hash: UNKNOWN_ACCESS_HASH,
            app_id,
        }),
        _ => {
            return Err(SdkError::invalid_input(format!(
                "unsupported peer_type: {}",
                peer_type
            )));
        }
    };

    Ok(InputPeer { kind: Some(kind) })
}

fn input_dialog_peer_from_coords(
    peer_type: i32,
    peer_id: i64,
    app_id: Option<i64>,
) -> std::result::Result<InputDialogPeer, SdkError> {
    Ok(InputDialogPeer {
        kind: Some(input_dialog_peer::Kind::InputDialogPeer(
            InputDialogPeerCtor {
                peer: Some(input_peer_from_coords(peer_type, peer_id, app_id)?),
            },
        )),
    })
}

fn input_channel_from_id(channel_id: i64) -> InputChannel {
    input_channel_with_access_hash(channel_id, UNKNOWN_ACCESS_HASH, None)
}

fn input_channel_with_access_hash(
    channel_id: i64,
    access_hash: i64,
    app_id: Option<i64>,
) -> InputChannel {
    InputChannel {
        kind: Some(input_channel::Kind::InputChannel(InputChannelCtor {
            channel_id,
            access_hash,
            app_id,
        })),
    }
}

fn input_user_from_id(user_id: i64) -> InputUser {
    InputUser {
        kind: Some(input_user::Kind::InputUser(InputUserCtor {
            user_id,
            access_hash: UNKNOWN_ACCESS_HASH,
            app_id: None,
        })),
    }
}

fn input_notify_peer_from_coords(
    peer_type: i32,
    peer_id: i64,
    app_id: Option<i64>,
) -> std::result::Result<InputNotifyPeer, SdkError> {
    Ok(InputNotifyPeer {
        kind: Some(input_notify_peer::Kind::InputNotifyPeer(
            InputNotifyPeerCtor {
                peer: Some(input_peer_from_coords(peer_type, peer_id, app_id)?),
            },
        )),
    })
}

fn input_document_from_id(document_id: i64) -> InputDocument {
    InputDocument {
        kind: Some(input_document::Kind::InputDocument(InputDocumentCtor {
            id: document_id,
            access_hash: UNKNOWN_ACCESS_HASH,
            file_reference: Vec::new(),
        })),
    }
}

fn input_sticker_set_from_id(set_id: i64) -> InputStickerSet {
    InputStickerSet {
        kind: Some(input_sticker_set::Kind::InputStickerSetId(
            InputStickerSetIdCtor {
                id: set_id,
                access_hash: UNKNOWN_ACCESS_HASH,
            },
        )),
    }
}

fn build_reactions(reactions: &[SdkReactionInput]) -> std::result::Result<Vec<Reaction>, SdkError> {
    reactions.iter().map(reaction_from_sdk_input).collect()
}

fn reaction_from_sdk_input(
    reaction_value: &SdkReactionInput,
) -> std::result::Result<Reaction, SdkError> {
    let kind = match reaction_value {
        SdkReactionInput::Emoji(emoticon) => {
            let normalized = emoticon.trim();
            if normalized.is_empty() {
                return Err(SdkError::invalid_input("reaction emoji cannot be empty"));
            }
            reaction::Kind::ReactionEmoji(ReactionEmojiCtor {
                emoticon: normalized.to_string(),
            })
        }
        SdkReactionInput::CustomEmoji(document_id) => {
            if *document_id <= 0 {
                return Err(SdkError::invalid_input(
                    "custom emoji document_id must be positive",
                ));
            }
            reaction::Kind::ReactionCustomEmoji(ReactionCustomEmojiCtor {
                document_id: *document_id,
            })
        }
        SdkReactionInput::Paid => reaction::Kind::ReactionPaid(ReactionPaidCtor {}),
    };
    Ok(Reaction { kind: Some(kind) })
}

fn extract_sticker_sets_from_all_stickers_response(
    response: &MessagesGetAllStickersResponse,
) -> std::result::Result<Vec<StickerSet>, SdkError> {
    let all = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("get_installed_sticker_sets response is missing payload".into())
    })?;
    match all.kind.as_ref() {
        Some(messages_all_stickers::Kind::MessagesAllStickers(value)) => Ok(value.sets.clone()),
        Some(messages_all_stickers::Kind::MessagesAllStickersNotModified(_)) => Ok(Vec::new()),
        None => Err(SdkError::Serialization(
            "get_installed_sticker_sets response payload is empty".into(),
        )),
    }
}

fn extract_sticker_set_from_get_sticker_set_response(
    response: &MessagesGetStickerSetResponse,
) -> std::result::Result<MessagesStickerSet, SdkError> {
    let sticker_set = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("get_sticker_set response is missing payload".into())
    })?;
    match sticker_set.kind.as_ref() {
        Some(messages_sticker_set::Kind::MessagesStickerSet(_)) => Ok(sticker_set.clone()),
        Some(messages_sticker_set::Kind::MessagesStickerSetNotModified(_)) => {
            Err(SdkError::Serialization(
                "get_sticker_set returned not_modified without local cache support".into(),
            ))
        }
        None => Err(SdkError::Serialization(
            "get_sticker_set response payload is empty".into(),
        )),
    }
}

fn sticker_set_from_covered(
    covered: &im_protocol::protocol::StickerSetCovered,
) -> Option<StickerSet> {
    match covered.kind.as_ref()? {
        sticker_set_covered::Kind::StickerSetCovered(value) => value.set.clone(),
        sticker_set_covered::Kind::StickerSetMultiCovered(value) => value.set.clone(),
        sticker_set_covered::Kind::StickerSetFullCovered(value) => value.set.clone(),
        sticker_set_covered::Kind::StickerSetNoCovered(value) => value.set.clone(),
    }
}

fn extract_sticker_sets_from_search_sticker_sets_response(
    response: &MessagesSearchStickerSetsResponse,
) -> std::result::Result<Vec<StickerSet>, SdkError> {
    let found = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("search_sticker_sets response is missing payload".into())
    })?;
    match found.kind.as_ref() {
        Some(messages_found_sticker_sets::Kind::MessagesFoundStickerSets(value)) => Ok(value
            .sets
            .iter()
            .filter_map(sticker_set_from_covered)
            .collect()),
        Some(messages_found_sticker_sets::Kind::MessagesFoundStickerSetsNotModified(_)) => {
            Ok(Vec::new())
        }
        None => Err(SdkError::Serialization(
            "search_sticker_sets response payload is empty".into(),
        )),
    }
}

fn extract_sticker_sets_from_featured_stickers_response(
    response: &MessagesGetFeaturedStickersResponse,
) -> std::result::Result<Vec<StickerSet>, SdkError> {
    let featured = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("get_featured_sticker_sets response is missing payload".into())
    })?;
    match featured.kind.as_ref() {
        Some(messages_featured_stickers::Kind::MessagesFeaturedStickers(value)) => Ok(value
            .sets
            .iter()
            .filter_map(sticker_set_from_covered)
            .collect()),
        Some(messages_featured_stickers::Kind::MessagesFeaturedStickersNotModified(_)) => {
            Ok(Vec::new())
        }
        None => Err(SdkError::Serialization(
            "get_featured_sticker_sets response payload is empty".into(),
        )),
    }
}

fn extract_documents_from_get_stickers_response(
    response: &MessagesGetStickersResponse,
) -> std::result::Result<Vec<Document>, SdkError> {
    let stickers = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("get_stickers_by_emoji response is missing payload".into())
    })?;
    match stickers.kind.as_ref() {
        Some(messages_stickers::Kind::MessagesStickers(value)) => Ok(value.stickers.clone()),
        Some(messages_stickers::Kind::MessagesStickersNotModified(_)) => Ok(Vec::new()),
        None => Err(SdkError::Serialization(
            "get_stickers_by_emoji response payload is empty".into(),
        )),
    }
}

fn extract_documents_from_recent_stickers_response(
    response: &MessagesGetRecentStickersResponse,
) -> std::result::Result<Vec<Document>, SdkError> {
    let stickers = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("get_recent_stickers response is missing payload".into())
    })?;
    match stickers.kind.as_ref() {
        Some(messages_recent_stickers::Kind::MessagesRecentStickers(value)) => {
            Ok(value.stickers.clone())
        }
        Some(messages_recent_stickers::Kind::MessagesRecentStickersNotModified(_)) => {
            Ok(Vec::new())
        }
        None => Err(SdkError::Serialization(
            "get_recent_stickers response payload is empty".into(),
        )),
    }
}

fn extract_documents_from_faved_stickers_response(
    response: &MessagesGetFavedStickersResponse,
) -> std::result::Result<Vec<Document>, SdkError> {
    let stickers = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("get_faved_stickers response is missing payload".into())
    })?;
    match stickers.kind.as_ref() {
        Some(messages_faved_stickers::Kind::MessagesFavedStickers(value)) => {
            Ok(value.stickers.clone())
        }
        Some(messages_faved_stickers::Kind::MessagesFavedStickersNotModified(_)) => Ok(Vec::new()),
        None => Err(SdkError::Serialization(
            "get_faved_stickers response payload is empty".into(),
        )),
    }
}

fn extract_message_reactions_from_updates(
    updates: &UkUpdates,
    target_msg_id: i32,
) -> Option<MessageReactions> {
    match updates.kind.as_ref() {
        Some(uk_updates::Kind::Updates(value)) => {
            extract_message_reactions_from_update_list(value.updates.as_slice(), target_msg_id)
        }
        Some(uk_updates::Kind::UpdatesCombined(value)) => {
            extract_message_reactions_from_update_list(value.updates.as_slice(), target_msg_id)
        }
        Some(uk_updates::Kind::UpdateShort(value)) => value.update.as_ref().and_then(|update| {
            extract_message_reactions_from_update_list(std::slice::from_ref(update), target_msg_id)
        }),
        _ => None,
    }
}

fn extract_message_reactions_from_update_list(
    updates: &[UkUpdate],
    target_msg_id: i32,
) -> Option<MessageReactions> {
    updates
        .iter()
        .find_map(|update| match update.kind.as_ref() {
            Some(uk_update::Kind::UpdateMessageReactions(value))
                if value.msg_id == target_msg_id =>
            {
                value.reactions.clone()
            }
            Some(uk_update::Kind::UpdateBotMessageReactions(value))
                if value.msg_id == target_msg_id =>
            {
                Some(MessageReactions {
                    kind: Some(message_reactions::Kind::MessageReactions(
                        MessageReactionsCtor {
                            min: None,
                            can_see_list: Some(true),
                            reactions_as_tags: None,
                            results: value.reactions.clone(),
                            recent_reactions: Vec::new(),
                            top_reactors: Vec::new(),
                        },
                    )),
                })
            }
            _ => None,
        })
}

fn extract_history_payload(
    response: &MessagesGetHistoryResponse,
) -> std::result::Result<
    (
        Vec<im_protocol::protocol::UkMessage>,
        Vec<im_protocol::protocol::User>,
        Vec<im_protocol::protocol::Chat>,
    ),
    SdkError,
> {
    let result = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("messages.getHistory response is missing payload".into())
    })?;
    match result.kind.as_ref() {
        Some(messages_messages::Kind::MessagesMessages(value)) => Ok((
            value.messages.clone(),
            value.users.clone(),
            value.chats.clone(),
        )),
        Some(messages_messages::Kind::MessagesMessagesSlice(value)) => Ok((
            value.messages.clone(),
            value.users.clone(),
            value.chats.clone(),
        )),
        Some(messages_messages::Kind::MessagesChannelMessages(value)) => Ok((
            value.messages.clone(),
            value.users.clone(),
            value.chats.clone(),
        )),
        Some(messages_messages::Kind::MessagesMessagesNotModified(_)) => {
            Ok((Vec::new(), Vec::new(), Vec::new()))
        }
        None => Err(SdkError::Serialization(
            "messages.getHistory response payload kind is empty".into(),
        )),
    }
}

fn extract_local_messages_from_uk_messages(
    uk_messages: &[im_protocol::protocol::UkMessage],
    fallback_peer_type: i32,
    fallback_peer_id: i64,
) -> Vec<crate::updates::LocalMessage> {
    uk_messages
        .iter()
        .filter_map(|message| {
            local_message_from_uk_message(message, fallback_peer_type, fallback_peer_id)
        })
        .collect()
}

fn local_message_from_uk_message(
    message: &im_protocol::protocol::UkMessage,
    fallback_peer_type: i32,
    fallback_peer_id: i64,
) -> Option<crate::updates::LocalMessage> {
    match message.kind.as_ref() {
        Some(uk_message::Kind::Message(inner)) => {
            let (peer_type, peer_id) = inner
                .peer_id
                .as_ref()
                .and_then(peer_coords_from_uk_peer)
                .unwrap_or((fallback_peer_type, fallback_peer_id));
            Some(crate::updates::LocalMessage::from_proto(
                inner, peer_type, peer_id,
            ))
        }
        Some(uk_message::Kind::MessageService(inner)) => {
            service_to_local_message(inner, fallback_peer_type, fallback_peer_id)
        }
        Some(uk_message::Kind::MessageZymix(inner)) => {
            let (peer_type, peer_id) = inner
                .peer_id
                .as_ref()
                .and_then(peer_coords_from_uk_peer)
                .unwrap_or((fallback_peer_type, fallback_peer_id));
            let app_id = inner
                .peer_id
                .as_ref()
                .and_then(peer_app_id_from_uk_peer)
                .unwrap_or(0);
            let (from_id_type, from_id) = inner
                .from_id
                .as_ref()
                .and_then(peer_coords_from_uk_peer)
                .unwrap_or((0, 0));
            Some(crate::updates::LocalMessage {
                app_id,
                message_id: i64::from(inner.id),
                peer_type,
                peer_id,
                from_id_type,
                from_id,
                date: i64::from(inner.date),
                message_text: if inner.payload.is_empty() {
                    None
                } else {
                    Some(inner.payload.clone())
                },
                media_type: 0,
                media_data: None,
                reply_to_msg_id: None,
                reply_to_peer_id: None,
                reply_to_type: None,
                fwd_from_data: None,
                entities_data: None,
                reply_markup_data: None,
                is_outgoing: false,
                is_mentioned: false,
                is_media_unread: false,
                is_silent: false,
                is_post: false,
                is_pinned: false,
                is_e2e: false,
                is_pending: false,
                is_service: false,
                edit_date: None,
                views: None,
                forwards: None,
                grouped_id: None,
                post_author: None,
                via_bot_id: None,
                ttl_period: None,
                reactions_data: None,
                replies_data: None,
                action_type: None,
                action_data: None,
                local_request_id: None,
                pending_request_status: None,
                raw_data: Some(inner.encode_to_vec()),
                created_at: current_unix_ts(),
            })
        }
        _ => None,
    }
}

fn service_to_local_message(
    service: &MessageServiceCtor,
    fallback_peer_type: i32,
    fallback_peer_id: i64,
) -> Option<crate::updates::LocalMessage> {
    let (peer_type, peer_id) = service
        .peer_id
        .as_ref()
        .and_then(peer_coords_from_uk_peer)
        .unwrap_or((fallback_peer_type, fallback_peer_id));
    let app_id = service
        .peer_id
        .as_ref()
        .and_then(peer_app_id_from_uk_peer)
        .unwrap_or(0);
    let (from_id_type, from_id) = service
        .from_id
        .as_ref()
        .and_then(peer_coords_from_uk_peer)
        .unwrap_or((0, 0));
    Some(crate::updates::LocalMessage {
        app_id,
        message_id: i64::from(service.id),
        peer_type,
        peer_id,
        from_id_type,
        from_id,
        date: i64::from(service.date),
        message_text: None,
        media_type: 0,
        media_data: None,
        reply_to_msg_id: None,
        reply_to_peer_id: None,
        reply_to_type: None,
        fwd_from_data: None,
        entities_data: None,
        reply_markup_data: None,
        is_outgoing: service.out.unwrap_or(false),
        is_mentioned: service.mentioned.unwrap_or(false),
        is_media_unread: service.media_unread.unwrap_or(false),
        is_silent: service.silent.unwrap_or(false),
        is_post: service.post.unwrap_or(false),
        is_pinned: false,
        is_e2e: false,
        is_pending: false,
        is_service: true,
        edit_date: None,
        views: None,
        forwards: None,
        grouped_id: None,
        post_author: None,
        via_bot_id: None,
        ttl_period: service.ttl_period,
        reactions_data: service.action.as_ref().map(Message::encode_to_vec),
        replies_data: service.reactions.as_ref().map(Message::encode_to_vec),
        action_type: service.action.as_ref().map(|_| 1),
        action_data: service.action.as_ref().map(Message::encode_to_vec),
        local_request_id: None,
        pending_request_status: None,
        raw_data: Some(service.encode_to_vec()),
        created_at: current_unix_ts(),
    })
}

fn extract_local_users_from_get_users_response(
    response: &UsersGetUsersResponse,
) -> Vec<crate::updates::LocalUser> {
    response
        .result
        .iter()
        .filter_map(local_user_from_uk_user)
        .collect()
}

fn extract_local_user_from_optional_user(
    user_value: Option<&im_protocol::protocol::User>,
) -> Option<crate::updates::LocalUser> {
    user_value.and_then(local_user_from_uk_user)
}

fn local_contact_from_uk_contact(contact_value: &Contact) -> Option<crate::updates::LocalContact> {
    match contact_value.kind.as_ref()? {
        contact::Kind::Contact(value) => Some(crate::updates::LocalContact {
            app_id: 0,
            user_id: value.user_id,
            is_mutual: value.mutual,
            is_close_friend: false,
            added_at: current_unix_ts(),
        }),
    }
}

fn extract_contacts_payload(
    response: &ContactsGetContactsResponse,
) -> std::result::Result<
    Option<(
        Vec<crate::updates::LocalContact>,
        Vec<crate::updates::LocalUser>,
    )>,
    SdkError,
> {
    let Some(contacts_result) = response.result.as_ref() else {
        return Err(SdkError::Serialization(
            "get_contacts response is missing contacts payload".into(),
        ));
    };

    match contacts_result.kind.as_ref() {
        Some(contacts_contacts::Kind::ContactsContacts(value)) => {
            let contacts = value
                .contacts
                .iter()
                .filter_map(local_contact_from_uk_contact)
                .collect();
            let users = value
                .users
                .iter()
                .filter_map(local_user_from_uk_user)
                .collect();
            Ok(Some((contacts, users)))
        }
        Some(contacts_contacts::Kind::ContactsContactsNotModified(_)) => Ok(None),
        None => Err(SdkError::Serialization(
            "get_contacts response contacts payload is empty".into(),
        )),
    }
}

fn extract_import_contacts_result(
    response: &ContactsImportContactsResponse,
) -> std::result::Result<SdkImportContactsResult, SdkError> {
    let imported = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("import_contacts response is missing payload".into())
    })?;
    let payload = match imported.kind.as_ref() {
        Some(contacts_imported_contacts::Kind::ContactsImportedContacts(value)) => value,
        None => {
            return Err(SdkError::Serialization(
                "import_contacts response payload is empty".into(),
            ))
        }
    };

    let imported_contacts = payload
        .imported
        .iter()
        .filter_map(|item| match item.kind.as_ref() {
            Some(imported_contact::Kind::ImportedContact(value)) => Some(SdkImportedContact {
                user_id: value.user_id,
                client_id: value.client_id,
            }),
            None => None,
        })
        .collect();
    let users = payload
        .users
        .iter()
        .filter_map(local_user_from_uk_user)
        .collect();

    Ok(SdkImportContactsResult {
        imported: imported_contacts,
        retry_client_ids: payload.retry_contacts.clone(),
        users,
    })
}

fn extract_local_users_from_contacts_search_response(
    response: &ContactsSearchResponse,
) -> std::result::Result<Vec<crate::updates::LocalUser>, SdkError> {
    let found = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("search_contacts response is missing payload".into())
    })?;
    let payload = match found.kind.as_ref() {
        Some(contacts_found::Kind::ContactsFound(value)) => value,
        None => {
            return Err(SdkError::Serialization(
                "search_contacts response payload is empty".into(),
            ))
        }
    };

    Ok(payload
        .users
        .iter()
        .filter_map(local_user_from_uk_user)
        .collect())
}

fn extract_peer_dialogs_payload_from_get_peer_dialogs_response(
    response: &MessagesGetPeerDialogsResponse,
) -> std::result::Result<&MessagesPeerDialogsCtor, SdkError> {
    let payload = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("get_draft response is missing messages.peerDialogs payload".into())
    })?;
    match payload.kind.as_ref() {
        Some(messages_peer_dialogs::Kind::MessagesPeerDialogs(value)) => Ok(value),
        None => Err(SdkError::Serialization(
            "get_draft response payload is empty".into(),
        )),
    }
}

fn extract_draft_from_peer_dialogs(
    payload: &MessagesPeerDialogsCtor,
    peer_type: i32,
    peer_id: i64,
) -> Option<SdkDraftMessage> {
    payload
        .dialogs
        .iter()
        .find_map(|dialog_value| draft_from_dialog(dialog_value, peer_type, peer_id))
}

fn draft_from_dialog(
    dialog_value: &im_protocol::protocol::Dialog,
    peer_type: i32,
    peer_id: i64,
) -> Option<SdkDraftMessage> {
    match dialog_value.kind.as_ref()? {
        dialog::Kind::Dialog(value) => {
            let (dialog_peer_type, dialog_peer_id) =
                value.peer.as_ref().and_then(peer_coords_from_uk_peer)?;
            if dialog_peer_type != peer_type || dialog_peer_id != peer_id {
                return None;
            }
            value.draft.as_ref().and_then(draft_from_uk_draft)
        }
        dialog::Kind::DialogFolder(_) => None,
    }
}

fn draft_from_uk_draft(draft: &im_protocol::protocol::DraftMessage) -> Option<SdkDraftMessage> {
    match draft.kind.as_ref()? {
        draft_message::Kind::DraftMessage(value) => Some(SdkDraftMessage {
            message: value.message.clone(),
            date: i64::from(value.date),
            has_media: value.media.is_some(),
            no_webpage: value.no_webpage.unwrap_or(false),
        }),
        draft_message::Kind::DraftMessageEmpty(_) => None,
    }
}

fn extract_blocked_peers(
    response: &ContactsGetBlockedResponse,
) -> std::result::Result<(Vec<SdkBlockedPeer>, Vec<crate::updates::LocalUser>), SdkError> {
    let blocked = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("get_blocked_list response is missing payload".into())
    })?;

    let (blocked_items, users) = match blocked.kind.as_ref() {
        Some(contacts_blocked::Kind::ContactsBlocked(value)) => (&value.blocked, &value.users),
        Some(contacts_blocked::Kind::ContactsBlockedSlice(value)) => (&value.blocked, &value.users),
        None => {
            return Err(SdkError::Serialization(
                "get_blocked_list response payload is empty".into(),
            ))
        }
    };

    let blocked_peers = blocked_items
        .iter()
        .filter_map(|item| match item.kind.as_ref() {
            Some(peer_blocked::Kind::PeerBlocked(value)) => {
                let peer = value.peer_id.as_ref()?;
                let (peer_type, peer_id) = peer_coords_from_uk_peer(peer)?;
                Some(SdkBlockedPeer {
                    peer_type,
                    peer_id,
                    date: value.date,
                })
            }
            None => None,
        })
        .collect();
    let users = users.iter().filter_map(local_user_from_uk_user).collect();

    Ok((blocked_peers, users))
}

fn peer_coords_from_uk_peer(peer_value: &im_protocol::protocol::Peer) -> Option<(i32, i64)> {
    match peer_value.kind.as_ref() {
        Some(peer::Kind::PeerUser(value)) => Some((PEER_TYPE_USER, value.user_id)),
        Some(peer::Kind::PeerChat(value)) => Some((PEER_TYPE_CHAT, value.chat_id)),
        Some(peer::Kind::PeerChannel(value)) => Some((PEER_TYPE_CHANNEL, value.channel_id)),
        Some(peer::Kind::PeerExtendedUser(value)) => value
            .user_id
            .parse::<i64>()
            .ok()
            .map(|id| (PEER_TYPE_USER, id)),
        Some(peer::Kind::PeerExtendedChat(value)) => value
            .chat_id
            .parse::<i64>()
            .ok()
            .map(|id| (PEER_TYPE_CHAT, id)),
        Some(peer::Kind::PeerExtendedChannel(value)) => value
            .channel_id
            .parse::<i64>()
            .ok()
            .map(|id| (PEER_TYPE_CHANNEL, id)),
        None => None,
    }
}

fn extract_local_chat_from_create_chat_response(
    response: &MessagesCreateChatResponse,
) -> Option<crate::updates::LocalChat> {
    let invited_users = response.result.as_ref()?;
    let invited = match invited_users.kind.as_ref()? {
        messages_invited_users::Kind::MessagesInvitedUsers(value) => value,
    };
    let updates = invited.updates.as_ref()?;
    extract_local_chat_from_updates(updates)
}

fn extract_local_channel_from_create_channel_response(
    response: &ChannelsCreateChannelResponse,
) -> Option<crate::updates::LocalChannel> {
    let updates = response.result.as_ref()?;
    extract_local_channel_from_updates(updates)
}

fn extract_messages_chat_full_payload_from_messages_get_full_chat_response<'a>(
    response: &'a MessagesGetFullChatResponse,
    operation: &'static str,
) -> std::result::Result<&'a MessagesChatFullCtor, SdkError> {
    let payload = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization(format!("{} response is missing payload", operation))
    })?;
    extract_messages_chat_full_payload(payload, operation)
}

fn extract_messages_chat_full_payload_from_channels_get_full_channel_response<'a>(
    response: &'a ChannelsGetFullChannelResponse,
    operation: &'static str,
) -> std::result::Result<&'a MessagesChatFullCtor, SdkError> {
    let payload = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization(format!("{} response is missing payload", operation))
    })?;
    extract_messages_chat_full_payload(payload, operation)
}

fn extract_messages_chat_full_payload<'a>(
    payload: &'a MessagesChatFull,
    operation: &'static str,
) -> std::result::Result<&'a MessagesChatFullCtor, SdkError> {
    match payload.kind.as_ref() {
        Some(messages_chat_full::Kind::MessagesChatFull(value)) => Ok(value),
        None => Err(SdkError::Serialization(format!(
            "{} response payload is empty",
            operation
        ))),
    }
}

fn extract_chat_members_from_chat_full(
    full_chat: &ChatFull,
) -> std::result::Result<Vec<SdkChatMember>, SdkError> {
    let chat_full_payload = match full_chat.kind.as_ref() {
        Some(chat_full::Kind::ChatFull(value)) => value,
        Some(chat_full::Kind::ChannelFull(_)) => {
            return Err(SdkError::Serialization(
                "get_chat_members expected chat_full payload but received channel_full".into(),
            ))
        }
        None => {
            return Err(SdkError::Serialization(
                "get_chat_members response full_chat payload is empty".into(),
            ))
        }
    };
    let participants = chat_full_payload.participants.as_ref().ok_or_else(|| {
        SdkError::Serialization("get_chat_members response is missing participants".into())
    })?;
    match participants.kind.as_ref() {
        Some(chat_participants::Kind::ChatParticipants(value)) => Ok(value
            .participants
            .iter()
            .filter_map(chat_member_from_uk_participant)
            .collect()),
        Some(chat_participants::Kind::ChatParticipantsForbidden(value)) => Ok(value
            .self_participant
            .iter()
            .filter_map(chat_member_from_uk_participant)
            .collect()),
        None => Err(SdkError::Serialization(
            "get_chat_members participants payload is empty".into(),
        )),
    }
}

fn chat_member_from_uk_participant(participant: &ChatParticipant) -> Option<SdkChatMember> {
    match participant.kind.as_ref()? {
        chat_participant::Kind::ChatParticipant(value) => Some(SdkChatMember {
            user_id: value.user_id,
            inviter_id: Some(value.inviter_id),
            date: Some(value.date),
            role: SdkChatMemberRole::Member,
        }),
        chat_participant::Kind::ChatParticipantCreator(value) => Some(SdkChatMember {
            user_id: value.user_id,
            inviter_id: None,
            date: None,
            role: SdkChatMemberRole::Creator,
        }),
        chat_participant::Kind::ChatParticipantAdmin(value) => Some(SdkChatMember {
            user_id: value.user_id,
            inviter_id: Some(value.inviter_id),
            date: Some(value.date),
            role: SdkChatMemberRole::Admin,
        }),
    }
}

fn channel_members_filter_to_uk(
    filter: &SdkChannelMembersFilter,
) -> std::result::Result<ChannelParticipantsFilter, SdkError> {
    let kind = match filter {
        SdkChannelMembersFilter::Recent => {
            channel_participants_filter::Kind::ChannelParticipantsRecent(
                ChannelParticipantsRecentCtor {},
            )
        }
        SdkChannelMembersFilter::Admins => {
            channel_participants_filter::Kind::ChannelParticipantsAdmins(
                ChannelParticipantsAdminsCtor {},
            )
        }
        SdkChannelMembersFilter::Kicked(query) => {
            channel_participants_filter::Kind::ChannelParticipantsKicked(
                ChannelParticipantsKickedCtor {
                    q: query.trim().to_string(),
                },
            )
        }
        SdkChannelMembersFilter::Banned(query) => {
            channel_participants_filter::Kind::ChannelParticipantsBanned(
                ChannelParticipantsBannedCtor {
                    q: query.trim().to_string(),
                },
            )
        }
        SdkChannelMembersFilter::Bots => {
            channel_participants_filter::Kind::ChannelParticipantsBots(
                ChannelParticipantsBotsCtor {},
            )
        }
        SdkChannelMembersFilter::Search(query) => {
            let normalized = query.trim();
            if normalized.is_empty() {
                return Err(SdkError::invalid_input(
                    "search filter query cannot be empty",
                ));
            }
            channel_participants_filter::Kind::ChannelParticipantsSearch(
                ChannelParticipantsSearchCtor {
                    q: normalized.to_string(),
                },
            )
        }
        SdkChannelMembersFilter::Contacts(query) => {
            channel_participants_filter::Kind::ChannelParticipantsContacts(
                ChannelParticipantsContactsCtor {
                    q: query.trim().to_string(),
                },
            )
        }
    };
    Ok(ChannelParticipantsFilter { kind: Some(kind) })
}

fn extract_channel_members_from_get_participants_response(
    response: &ChannelsGetParticipantsResponse,
) -> std::result::Result<Vec<SdkChannelMember>, SdkError> {
    let payload = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("get_channel_members response is missing payload".into())
    })?;
    match payload.kind.as_ref() {
        Some(channels_channel_participants::Kind::ChannelsChannelParticipants(value)) => Ok(value
            .participants
            .iter()
            .filter_map(channel_member_from_uk_participant)
            .collect()),
        Some(channels_channel_participants::Kind::ChannelsChannelParticipantsNotModified(_)) => {
            Ok(Vec::new())
        }
        None => Err(SdkError::Serialization(
            "get_channel_members response payload is empty".into(),
        )),
    }
}

fn channel_member_from_uk_participant(
    participant: &ChannelParticipant,
) -> Option<SdkChannelMember> {
    match participant.kind.as_ref()? {
        channel_participant::Kind::ChannelParticipant(value) => Some(SdkChannelMember {
            role: SdkChannelMemberRole::Member,
            user_id: Some(value.user_id),
            peer_type: Some(PEER_TYPE_USER),
            peer_id: Some(value.user_id),
            inviter_id: None,
            promoted_by: None,
            kicked_by: None,
            date: Some(value.date),
            rank: None,
            is_left: false,
        }),
        channel_participant::Kind::ChannelParticipantSelf(value) => Some(SdkChannelMember {
            role: SdkChannelMemberRole::SelfMember,
            user_id: Some(value.user_id),
            peer_type: Some(PEER_TYPE_USER),
            peer_id: Some(value.user_id),
            inviter_id: Some(value.inviter_id),
            promoted_by: None,
            kicked_by: None,
            date: Some(value.date),
            rank: None,
            is_left: false,
        }),
        channel_participant::Kind::ChannelParticipantCreator(value) => Some(SdkChannelMember {
            role: SdkChannelMemberRole::Creator,
            user_id: Some(value.user_id),
            peer_type: Some(PEER_TYPE_USER),
            peer_id: Some(value.user_id),
            inviter_id: None,
            promoted_by: None,
            kicked_by: None,
            date: None,
            rank: value.rank.clone(),
            is_left: false,
        }),
        channel_participant::Kind::ChannelParticipantAdmin(value) => Some(SdkChannelMember {
            role: SdkChannelMemberRole::Admin,
            user_id: Some(value.user_id),
            peer_type: Some(PEER_TYPE_USER),
            peer_id: Some(value.user_id),
            inviter_id: value.inviter_id,
            promoted_by: Some(value.promoted_by),
            kicked_by: None,
            date: Some(value.date),
            rank: value.rank.clone(),
            is_left: false,
        }),
        channel_participant::Kind::ChannelParticipantBanned(value) => {
            let (peer_type, peer_id) = value.peer.as_ref().and_then(peer_coords_from_uk_peer)?;
            Some(SdkChannelMember {
                role: SdkChannelMemberRole::Banned,
                user_id: (peer_type == PEER_TYPE_USER).then_some(peer_id),
                peer_type: Some(peer_type),
                peer_id: Some(peer_id),
                inviter_id: None,
                promoted_by: None,
                kicked_by: Some(value.kicked_by),
                date: Some(value.date),
                rank: None,
                is_left: value.left.unwrap_or(false),
            })
        }
        channel_participant::Kind::ChannelParticipantLeft(value) => {
            let (peer_type, peer_id) = value.peer.as_ref().and_then(peer_coords_from_uk_peer)?;
            Some(SdkChannelMember {
                role: SdkChannelMemberRole::Left,
                user_id: (peer_type == PEER_TYPE_USER).then_some(peer_id),
                peer_type: Some(peer_type),
                peer_id: Some(peer_id),
                inviter_id: None,
                promoted_by: None,
                kicked_by: None,
                date: None,
                rank: None,
                is_left: true,
            })
        }
    }
}

fn extract_forum_topics_from_get_forum_topics_response(
    response: &MessagesGetForumTopicsResponse,
    fallback_channel_id: i64,
) -> std::result::Result<Vec<SdkForumTopic>, SdkError> {
    let forum_topics = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("get_forum_topics response is missing payload".into())
    })?;
    extract_forum_topics(forum_topics, fallback_channel_id)
}

fn extract_forum_topics_from_get_forum_topics_by_id_response(
    response: &MessagesGetForumTopicsByIdResponse,
    fallback_channel_id: i64,
) -> std::result::Result<Vec<SdkForumTopic>, SdkError> {
    let forum_topics = response.result.as_ref().ok_or_else(|| {
        SdkError::Serialization("get_forum_topics_by_id response is missing payload".into())
    })?;
    extract_forum_topics(forum_topics, fallback_channel_id)
}

fn extract_forum_topics(
    forum_topics: &MessagesForumTopics,
    fallback_channel_id: i64,
) -> std::result::Result<Vec<SdkForumTopic>, SdkError> {
    let payload = match forum_topics.kind.as_ref() {
        Some(messages_forum_topics::Kind::MessagesForumTopics(value)) => value,
        None => {
            return Err(SdkError::Serialization(
                "forum topics payload is empty".into(),
            ))
        }
    };

    Ok(payload
        .topics
        .iter()
        .filter_map(|topic| forum_topic_from_uk(topic, fallback_channel_id))
        .collect())
}

fn forum_topic_from_uk(topic: &ForumTopic, fallback_channel_id: i64) -> Option<SdkForumTopic> {
    match topic.kind.as_ref()? {
        forum_topic::Kind::ForumTopicDeleted(value) => Some(SdkForumTopic {
            channel_id: fallback_channel_id,
            topic_id: i64::from(value.id),
            title: String::new(),
            icon_color: None,
            icon_emoji_id: None,
            top_message_id: 0,
            date: 0,
            unread_count: 0,
            unread_mentions_count: 0,
            unread_reactions_count: 0,
            is_my: false,
            is_closed: false,
            is_pinned: false,
            is_hidden: false,
            is_deleted: true,
        }),
        forum_topic::Kind::ForumTopic(value) => {
            let channel_id = value
                .peer
                .as_ref()
                .and_then(peer_coords_from_uk_peer)
                .and_then(|(peer_type, peer_id)| {
                    (peer_type == PEER_TYPE_CHANNEL).then_some(peer_id)
                })
                .unwrap_or(fallback_channel_id);
            Some(SdkForumTopic {
                channel_id,
                topic_id: i64::from(value.id),
                title: value.title.clone(),
                icon_color: Some(value.icon_color),
                icon_emoji_id: value.icon_emoji_id,
                top_message_id: i64::from(value.top_message),
                date: i64::from(value.date),
                unread_count: value.unread_count,
                unread_mentions_count: value.unread_mentions_count,
                unread_reactions_count: value.unread_reactions_count,
                is_my: value.my.unwrap_or(false),
                is_closed: value.closed.unwrap_or(false),
                is_pinned: value.pinned.unwrap_or(false),
                is_hidden: value.hidden.unwrap_or(false),
                is_deleted: false,
            })
        }
    }
}

fn extract_created_forum_topic_id_from_updates(updates: &UkUpdates) -> Option<i64> {
    match updates.kind.as_ref()? {
        uk_updates::Kind::Updates(value) => value
            .updates
            .iter()
            .find_map(extract_created_forum_topic_id_from_update),
        uk_updates::Kind::UpdatesCombined(value) => value
            .updates
            .iter()
            .find_map(extract_created_forum_topic_id_from_update),
        _ => None,
    }
}

fn extract_created_forum_topic_id_from_update(update: &UkUpdate) -> Option<i64> {
    match update.kind.as_ref()? {
        uk_update::Kind::UpdateNewMessage(value) => value
            .message
            .as_ref()
            .and_then(extract_created_forum_topic_id_from_message),
        uk_update::Kind::UpdateNewChannelMessage(value) => value
            .message
            .as_ref()
            .and_then(extract_created_forum_topic_id_from_message),
        _ => None,
    }
}

fn extract_created_forum_topic_id_from_message(
    message: &im_protocol::protocol::UkMessage,
) -> Option<i64> {
    let service = match message.kind.as_ref()? {
        uk_message::Kind::MessageService(value) => value,
        _ => return None,
    };
    match service
        .action
        .as_ref()
        .and_then(|action| action.kind.as_ref())
    {
        Some(message_action::Kind::MessageActionTopicCreate(_)) => Some(i64::from(service.id)),
        _ => None,
    }
}

fn extract_local_chat_from_updates(updates: &UkUpdates) -> Option<crate::updates::LocalChat> {
    match updates.kind.as_ref()? {
        uk_updates::Kind::Updates(inner) => inner.chats.iter().find_map(local_chat_from_uk_chat),
        uk_updates::Kind::UpdatesCombined(inner) => {
            inner.chats.iter().find_map(local_chat_from_uk_chat)
        }
        _ => None,
    }
}

fn extract_local_channel_from_updates(updates: &UkUpdates) -> Option<crate::updates::LocalChannel> {
    match updates.kind.as_ref()? {
        uk_updates::Kind::Updates(inner) => inner.chats.iter().find_map(local_channel_from_uk_chat),
        uk_updates::Kind::UpdatesCombined(inner) => {
            inner.chats.iter().find_map(local_channel_from_uk_chat)
        }
        _ => None,
    }
}

fn local_chat_from_uk_chat(
    chat_value: &im_protocol::protocol::Chat,
) -> Option<crate::updates::LocalChat> {
    let updated_at = current_unix_ts();

    match chat_value.kind.as_ref()? {
        chat::Kind::Chat(chat) => Some(crate::updates::LocalChat {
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
        chat::Kind::ChatForbidden(chat) => Some(crate::updates::LocalChat {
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
        chat::Kind::ChatEmpty(chat) => Some(crate::updates::LocalChat {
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

fn local_channel_from_uk_chat(
    chat_value: &im_protocol::protocol::Chat,
) -> Option<crate::updates::LocalChannel> {
    let updated_at = current_unix_ts();

    match chat_value.kind.as_ref()? {
        chat::Kind::Channel(channel) => Some(crate::updates::LocalChannel {
            app_id: 0,
            channel_id: channel.id,
            access_hash: channel.access_hash.unwrap_or(UNKNOWN_ACCESS_HASH),
            title: channel.title.clone(),
            username: channel.username.clone(),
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
        chat::Kind::ChannelForbidden(channel) => Some(crate::updates::LocalChannel {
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

fn extract_phone_code_hash(
    response: &AuthSendCodeResponse,
) -> std::result::Result<String, SdkError> {
    let sent_code = response
        .result
        .as_ref()
        .ok_or_else(|| SdkError::Auth("send_code response is missing sent_code payload".into()))?;

    match sent_code.kind.as_ref() {
        Some(auth_sent_code::Kind::AuthSentCode(inner)) => Ok(inner.phone_code_hash.clone()),
        Some(auth_sent_code::Kind::AuthSentCodePaymentRequired(inner)) => {
            Ok(inner.phone_code_hash.clone())
        }
        Some(auth_sent_code::Kind::AuthSentCodeSuccess(_)) => Err(SdkError::Auth(
            "send_code returned auth.sentCodeSuccess, no phone_code_hash available".into(),
        )),
        None => Err(SdkError::Auth(
            "send_code response sent_code payload is empty".into(),
        )),
    }
}

fn extract_phone_code_hash_from_resend(
    response: &AuthResendCodeResponse,
) -> std::result::Result<String, SdkError> {
    let sent_code = response.result.as_ref().ok_or_else(|| {
        SdkError::Auth("resend_code response is missing sent_code payload".into())
    })?;

    match sent_code.kind.as_ref() {
        Some(auth_sent_code::Kind::AuthSentCode(inner)) => Ok(inner.phone_code_hash.clone()),
        Some(auth_sent_code::Kind::AuthSentCodePaymentRequired(inner)) => {
            Ok(inner.phone_code_hash.clone())
        }
        Some(auth_sent_code::Kind::AuthSentCodeSuccess(_)) => Err(SdkError::Auth(
            "resend_code returned auth.sentCodeSuccess, no phone_code_hash available".into(),
        )),
        None => Err(SdkError::Auth(
            "resend_code response sent_code payload is empty".into(),
        )),
    }
}

fn extract_authorizations(
    response: &AccountGetAuthorizationsResponse,
) -> std::result::Result<Vec<SdkAuthorization>, SdkError> {
    let authorizations = response
        .result
        .as_ref()
        .ok_or_else(|| SdkError::Auth("get_authorizations response is missing payload".into()))?;
    let data = match authorizations.kind.as_ref() {
        Some(account_authorizations::Kind::AccountAuthorizations(value)) => value,
        None => {
            return Err(SdkError::Auth(
                "get_authorizations response payload is empty".into(),
            ))
        }
    };

    Ok(data
        .authorizations
        .iter()
        .filter_map(|item| match item.kind.as_ref() {
            Some(authorization::Kind::Authorization(value)) => Some(SdkAuthorization {
                session_id: value.hash,
                device_model: value.device_model.clone(),
                platform: value.platform.clone(),
                system_version: value.system_version.clone(),
                app_name: value.app_name.clone(),
                app_version: value.app_version.clone(),
                ip: value.ip.clone(),
                country: value.country.clone(),
                region: value.region.clone(),
                api_id: value.api_id,
                is_current: value.current.unwrap_or(false),
                date_created: value.date_created,
                date_active: value.date_active,
            }),
            None => None,
        })
        .collect())
}

fn extract_local_user_from_get_full_user_response(
    response: &UsersGetFullUserResponse,
) -> Option<crate::updates::LocalUser> {
    let user_full = response.result.as_ref()?;
    let payload = match user_full.kind.as_ref()? {
        users_user_full::Kind::UsersUserFull(value) => value,
    };
    payload.users.iter().find_map(local_user_from_uk_user)
}

fn local_user_from_uk_user(
    user_value: &im_protocol::protocol::User,
) -> Option<crate::updates::LocalUser> {
    let updated_at = current_unix_ts();

    match user_value.kind.as_ref()? {
        user::Kind::User(inner) => Some(crate::updates::LocalUser {
            app_id: 0,
            user_id: inner.id,
            access_hash: inner.access_hash.unwrap_or(UNKNOWN_ACCESS_HASH),
            first_name: inner.first_name.clone().unwrap_or_default(),
            last_name: inner.last_name.clone().unwrap_or_default(),
            username: inner.username.clone(),
            phone: inner.phone.clone(),
            photo_id: None,
            photo_stripped: None,
            status: inner
                .status
                .as_ref()
                .map(user_status_from_uk_user_status)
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
        user::Kind::UserEmpty(inner) => Some(crate::updates::LocalUser {
            app_id: 0,
            user_id: inner.id,
            access_hash: UNKNOWN_ACCESS_HASH,
            first_name: String::new(),
            last_name: String::new(),
            username: None,
            phone: None,
            photo_id: None,
            photo_stripped: None,
            status: crate::updates::UserStatus::Empty,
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

fn peer_app_id_from_uk_peer(peer_value: &im_protocol::protocol::Peer) -> Option<i64> {
    match peer_value.kind.as_ref() {
        Some(peer::Kind::PeerUser(value)) => Some(value.app_id.unwrap_or(0)),
        Some(peer::Kind::PeerChat(value)) => Some(value.app_id.unwrap_or(0)),
        Some(peer::Kind::PeerChannel(value)) => Some(value.app_id.unwrap_or(0)),
        _ => None,
    }
}

fn user_status_from_uk_user_status(
    status: &im_protocol::protocol::UserStatus,
) -> crate::updates::UserStatus {
    match status.kind.as_ref() {
        Some(user_status::Kind::UserStatusOnline(value)) => crate::updates::UserStatus::Online {
            expires: i64::from(value.expires),
        },
        Some(user_status::Kind::UserStatusOffline(value)) => crate::updates::UserStatus::Offline {
            was_online: i64::from(value.was_online),
        },
        Some(user_status::Kind::UserStatusRecently(_)) => crate::updates::UserStatus::Recently,
        Some(user_status::Kind::UserStatusLastWeek(_)) => crate::updates::UserStatus::LastWeek,
        Some(user_status::Kind::UserStatusLastMonth(_)) => crate::updates::UserStatus::LastMonth,
        _ => crate::updates::UserStatus::Empty,
    }
}

fn current_unix_ts() -> i64 {
    (crate::utils::current_timestamp_ms() / 1000) as i64
}

fn resolve_auth_api_id() -> i32 {
    std::env::var("MP_AUTH_API_ID")
        .ok()
        .and_then(|raw| raw.parse::<i32>().ok())
        .filter(|api_id| *api_id > 0)
        .unwrap_or(DEFAULT_AUTH_API_ID)
}

fn resolve_auth_api_hash() -> String {
    std::env::var("MP_AUTH_API_HASH")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_AUTH_API_HASH.to_string())
}

fn next_random_id() -> i64 {
    NEXT_RANDOM_ID.fetch_add(1, Ordering::SeqCst)
}

fn unwired_error(operation: &str) -> SdkError {
    SdkError::InternalError(format!(
        "SdkApi operation '{}' is not wired yet in current integration",
        operation
    ))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
