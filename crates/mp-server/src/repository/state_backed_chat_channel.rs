#![allow(dead_code)]

//! 通用状态驱动的 Chat/Channel 仓储实现
//!
//! 为 ScyllaDB / MongoDB / FoundationDB 提供统一行为语义：
//! - Chat / ChatParticipant
//! - Channel / ChannelParticipant
//! - JoinRequest / ForumTopic
//! - Matchmaking

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::messaging::offline_handler::OfflineMessage;
use crate::repository::chat_channel_entities::{
    AdminLogEventEntity, ChannelEntity, ChannelParticipantEntity, ChannelParticipantRole,
    ChatEntity, ChatParticipantEntity, FeedAuthorFollowStateEntity, FeedMessageRefEntity,
    FeedPostInteractionEntity, FeedShareEntity, ForumTopicEntity, JoinRequestEntity,
    MatchmakingEntity, MatchmakingFilter, MatchmakingStatus, MatchmakingTemplateEntity,
    NewAdminLogEventEntity, NewChannelEntity, NewChannelParticipantEntity, NewChatEntity,
    NewChatParticipantEntity, NewForumTopicEntity, NewMatchmakingEntity,
    NewMatchmakingTemplateEntity, NewModerationKeywordEntity, NewReportEntity, ParticipantRole,
    PrivacyRuleEntity, ReportEntity, ReportFilter, ReportStatus, UpdateChannelEntity,
    UpdateChatEntity, UpdateForumTopicEntity, UpdateMatchmakingEntity,
    UpdateMatchmakingTemplateEntity, UpdateModerationKeywordEntity,
};
use crate::repository::chat_channel_traits::{
    AdminLogRepository, ChannelFilter, ChannelParticipantRepository, ChannelRepository, ChatFilter,
    ChatParticipantRepository, ChatRepository, ContactRepository, FeedInteractionRepository,
    ForumTopicRepository, JoinRequestRepository, MatchmakingRepository,
    MatchmakingTemplateRepository, ModerationKeywordRepository, ReportRepository,
};
use crate::repository::dialog_repository::{
    paginate_dialog_list, sort_dialog_list, DialogData, DialogRepository,
};
use crate::repository::{
    merge_message_metadata, message_content_read_metadata_patch, DocumentEntity, FileEntity,
    HistoryDeleteScope, MessageEntity, MessageRepository, ModerationKeywordEntity,
    NewMessageEntity, PagedResult, Pagination, RepositoryError,
};

const BLOCKED_USERNAMES: &[&str] = &[
    "admin",
    "administrator",
    "support",
    "system",
    "root",
    "api",
    "official",
    "security",
    "help",
];

fn normalize_public_username(username: &str) -> String {
    username.trim().to_ascii_lowercase()
}

fn is_blocked_public_username(username: &str) -> bool {
    let normalized = normalize_public_username(username);
    BLOCKED_USERNAMES
        .iter()
        .any(|blocked| *blocked == normalized)
}

fn pair_key(left: i64, right: i64) -> String {
    format!("{}:{}", left, right)
}

fn user_scope_key(user_id: i64, scope: &str) -> String {
    format!("{}:{}", user_id, scope)
}

fn feed_message_ref_key(channel_id: i64, message_id: i64) -> String {
    format!("{}:{}", channel_id, message_id)
}

fn feed_user_item_key(user_id: i64, feed_id: &str) -> String {
    format!("{}|{}", user_id, feed_id)
}

fn feed_user_author_key(user_id: i64, author_id: i64) -> String {
    format!("{}:{}", user_id, author_id)
}

fn dialog_key(app_id: i64, peer_type: &str, peer_id: i64) -> String {
    format!("{}:{}:{}", app_id, peer_type, peer_id)
}

fn owner_dialog_key(
    app_id: i64,
    owner_user_id: Option<i64>,
    peer_type: &str,
    peer_id: i64,
) -> String {
    format!(
        "{}:{}:{}:{}",
        app_id,
        owner_user_id
            .map(|value| value.to_string())
            .unwrap_or_else(|| "_".to_string()),
        peer_type,
        peer_id
    )
}

fn dialog_matches_identity(
    dialog: &DialogData,
    app_id: i64,
    peer_type: &str,
    peer_id: i64,
) -> bool {
    dialog.app_id == app_id && dialog.peer_type == peer_type && dialog.peer_id == peer_id
}

fn dialog_visible_for_owner(dialog: &DialogData, owner_user_id: i64) -> bool {
    dialog.owner_user_id == Some(owner_user_id)
        || (dialog.owner_user_id.is_none() && !dialog.peer_type.eq_ignore_ascii_case("user"))
}

fn parse_feed_user_item_key(key: &str) -> Option<(i64, &str)> {
    let (user_id_raw, feed_id) = key.split_once('|')?;
    if feed_id.is_empty() {
        return None;
    }
    let user_id = user_id_raw.parse::<i64>().ok()?;
    Some((user_id, feed_id))
}

fn parse_feed_message_ref_key(key: &str) -> Option<(i64, i64)> {
    let mut iter = key.split(':');
    let channel_id = iter.next()?.parse::<i64>().ok()?;
    let message_id = iter.next()?.parse::<i64>().ok()?;
    if iter.next().is_some() {
        return None;
    }
    Some((channel_id, message_id))
}

fn parse_pair_key(pair: &str) -> Option<(i64, i64)> {
    let (left, right) = pair.split_once(':')?;
    let left = left.parse::<i64>().ok()?;
    let right = right.parse::<i64>().ok()?;
    Some((left, right))
}

fn normalize_pagination(pagination: Pagination) -> (u32, u32, usize, usize) {
    let page = pagination.page.max(1);
    let page_size = pagination.page_size.max(1);
    let start = ((page - 1) * page_size) as usize;
    let end = start.saturating_add(page_size as usize);
    (page, page_size, start, end)
}

fn paginate_vec<T: Clone>(mut items: Vec<T>, pagination: Pagination) -> PagedResult<T> {
    let total = items.len() as i64;
    let (page, page_size, start, end) = normalize_pagination(pagination);
    if start >= items.len() {
        items.clear();
    } else {
        items = items.into_iter().skip(start).take(end - start).collect();
    }
    PagedResult {
        items,
        total,
        page,
        page_size,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedChatChannelState {
    pub next_chat_id: i64,
    pub next_channel_id: i64,
    pub next_topic_id: i64,
    pub next_matchmaking_id: i64,
    #[serde(default = "default_next_matchmaking_template_id")]
    pub next_matchmaking_template_id: i64,
    #[serde(default = "default_next_report_id")]
    pub next_report_id: i64,
    #[serde(default = "default_next_moderation_keyword_id")]
    pub next_moderation_keyword_id: i64,
    #[serde(default = "default_next_feed_share_id")]
    pub next_feed_share_id: i64,
    #[serde(default = "default_next_admin_log_id")]
    pub next_admin_log_id: i64,
    pub chats: HashMap<i64, ChatEntity>,
    pub chat_participants: HashMap<String, ChatParticipantEntity>,
    pub channels: HashMap<i64, ChannelEntity>,
    pub channel_participants: HashMap<String, ChannelParticipantEntity>,
    pub join_requests: HashMap<String, JoinRequestEntity>,
    pub topics: HashMap<i64, ForumTopicEntity>,
    pub matchmaking: HashMap<i64, MatchmakingEntity>,
    #[serde(default)]
    pub matchmaking_templates: HashMap<i64, MatchmakingTemplateEntity>,
    #[serde(default)]
    pub reports: HashMap<i64, ReportEntity>,
    #[serde(default)]
    pub moderation_keywords: HashMap<i64, ModerationKeywordEntity>,
    #[serde(default)]
    pub files: HashMap<Uuid, FileEntity>,
    #[serde(default)]
    pub documents: HashMap<Uuid, DocumentEntity>,
    #[serde(default)]
    pub messages: HashMap<Uuid, MessageEntity>,
    #[serde(default)]
    pub offline_messages: HashMap<Uuid, OfflineMessage>,
    #[serde(default)]
    pub contacts: HashMap<String, DateTime<Utc>>,
    #[serde(default)]
    pub blocked_users: HashMap<String, DateTime<Utc>>,
    #[serde(default)]
    pub privacy_rules: HashMap<String, Vec<PrivacyRuleEntity>>,
    #[serde(default)]
    pub feed_message_refs: HashMap<String, FeedMessageRefEntity>,
    #[serde(default)]
    pub feed_item_favorites: HashMap<String, DateTime<Utc>>,
    #[serde(default)]
    pub feed_item_shares: HashMap<i64, FeedShareEntity>,
    #[serde(default)]
    pub feed_author_follows: HashMap<String, DateTime<Utc>>,
    #[serde(default)]
    pub admin_logs: HashMap<i64, AdminLogEventEntity>,
    #[serde(default)]
    pub dialogs: HashMap<String, DialogData>,
}

impl Default for PersistedChatChannelState {
    fn default() -> Self {
        Self {
            next_chat_id: 1,
            next_channel_id: 1,
            next_topic_id: 1,
            next_matchmaking_id: 1,
            next_matchmaking_template_id: 1,
            next_report_id: 1,
            next_moderation_keyword_id: 1,
            next_feed_share_id: 1,
            next_admin_log_id: 1,
            chats: HashMap::new(),
            chat_participants: HashMap::new(),
            channels: HashMap::new(),
            channel_participants: HashMap::new(),
            join_requests: HashMap::new(),
            topics: HashMap::new(),
            matchmaking: HashMap::new(),
            matchmaking_templates: HashMap::new(),
            reports: HashMap::new(),
            moderation_keywords: HashMap::new(),
            files: HashMap::new(),
            documents: HashMap::new(),
            messages: HashMap::new(),
            offline_messages: HashMap::new(),
            contacts: HashMap::new(),
            blocked_users: HashMap::new(),
            privacy_rules: HashMap::new(),
            feed_message_refs: HashMap::new(),
            feed_item_favorites: HashMap::new(),
            feed_item_shares: HashMap::new(),
            feed_author_follows: HashMap::new(),
            admin_logs: HashMap::new(),
            dialogs: HashMap::new(),
        }
    }
}

impl PersistedChatChannelState {
    fn normalize_counters(&mut self) {
        if self.next_chat_id <= 0 {
            self.next_chat_id = self
                .chats
                .keys()
                .max()
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
        }
        if self.next_channel_id <= 0 {
            self.next_channel_id = self
                .channels
                .keys()
                .max()
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
        }
        if self.next_topic_id <= 0 {
            self.next_topic_id = self
                .topics
                .keys()
                .max()
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
        }
        if self.next_matchmaking_id <= 0 {
            self.next_matchmaking_id = self
                .matchmaking
                .keys()
                .max()
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
        }
        if self.next_matchmaking_template_id <= 0 {
            self.next_matchmaking_template_id = self
                .matchmaking_templates
                .keys()
                .max()
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
        }
        if self.next_report_id <= 0 {
            self.next_report_id = self
                .reports
                .keys()
                .max()
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
        }
        if self.next_moderation_keyword_id <= 0 {
            self.next_moderation_keyword_id = self
                .moderation_keywords
                .keys()
                .max()
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
        }
        if self.next_feed_share_id <= 0 {
            self.next_feed_share_id = self
                .feed_item_shares
                .keys()
                .max()
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
        }
        if self.next_admin_log_id <= 0 {
            self.next_admin_log_id = self
                .admin_logs
                .keys()
                .max()
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
        }
    }

    fn alloc_chat_id(&mut self) -> i64 {
        self.normalize_counters();
        let id = self.next_chat_id;
        self.next_chat_id = self.next_chat_id.saturating_add(1);
        id
    }

    fn alloc_channel_id(&mut self) -> i64 {
        self.normalize_counters();
        let id = self.next_channel_id;
        self.next_channel_id = self.next_channel_id.saturating_add(1);
        id
    }

    fn alloc_topic_id(&mut self) -> i64 {
        self.normalize_counters();
        let id = self.next_topic_id;
        self.next_topic_id = self.next_topic_id.saturating_add(1);
        id
    }

    fn alloc_matchmaking_id(&mut self) -> i64 {
        self.normalize_counters();
        let id = self.next_matchmaking_id;
        self.next_matchmaking_id = self.next_matchmaking_id.saturating_add(1);
        id
    }

    fn alloc_matchmaking_template_id(&mut self) -> i64 {
        self.normalize_counters();
        let id = self.next_matchmaking_template_id;
        self.next_matchmaking_template_id = self.next_matchmaking_template_id.saturating_add(1);
        id
    }

    fn alloc_report_id(&mut self) -> i64 {
        self.normalize_counters();
        let id = self.next_report_id;
        self.next_report_id = self.next_report_id.saturating_add(1);
        id
    }

    fn alloc_moderation_keyword_id(&mut self) -> i64 {
        self.normalize_counters();
        let id = self.next_moderation_keyword_id;
        self.next_moderation_keyword_id = self.next_moderation_keyword_id.saturating_add(1);
        id
    }

    fn alloc_feed_share_id(&mut self) -> i64 {
        self.normalize_counters();
        let id = self.next_feed_share_id;
        self.next_feed_share_id = self.next_feed_share_id.saturating_add(1);
        id
    }

    fn alloc_admin_log_id(&mut self) -> i64 {
        self.normalize_counters();
        let id = self.next_admin_log_id;
        self.next_admin_log_id = self.next_admin_log_id.saturating_add(1);
        id
    }
}

fn default_next_moderation_keyword_id() -> i64 {
    1
}

fn default_next_matchmaking_template_id() -> i64 {
    1
}

fn default_next_report_id() -> i64 {
    1
}

fn default_next_feed_share_id() -> i64 {
    1
}

fn default_next_admin_log_id() -> i64 {
    1
}

#[async_trait]
pub trait ChatChannelStateStorage: Send + Sync {
    async fn load_state(&self) -> Result<PersistedChatChannelState, RepositoryError>;
    async fn save_state(&self, state: &PersistedChatChannelState) -> Result<(), RepositoryError>;
}

#[derive(Clone)]
pub struct StateBackedChatRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

#[derive(Clone)]
pub struct StateBackedChatParticipantRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

#[derive(Clone)]
pub struct StateBackedChannelRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

#[derive(Clone)]
pub struct StateBackedChannelParticipantRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

#[derive(Clone)]
pub struct StateBackedJoinRequestRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

#[derive(Clone)]
pub struct StateBackedForumTopicRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

#[derive(Clone)]
pub struct StateBackedMatchmakingRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

#[derive(Clone)]
pub struct StateBackedMatchmakingTemplateRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

#[derive(Clone)]
pub struct StateBackedReportRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

#[derive(Clone)]
pub struct StateBackedModerationKeywordRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

#[derive(Clone)]
pub struct StateBackedMessageRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

#[derive(Clone)]
pub struct StateBackedContactRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

#[derive(Clone)]
pub struct StateBackedFeedInteractionRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

#[derive(Clone)]
pub struct StateBackedAdminLogRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

#[derive(Clone)]
pub struct StateBackedDialogRepository<S: ChatChannelStateStorage> {
    storage: Arc<S>,
}

impl<S: ChatChannelStateStorage> StateBackedChatRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S: ChatChannelStateStorage> StateBackedChatParticipantRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S: ChatChannelStateStorage> StateBackedChannelRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S: ChatChannelStateStorage> StateBackedChannelParticipantRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S: ChatChannelStateStorage> StateBackedJoinRequestRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S: ChatChannelStateStorage> StateBackedForumTopicRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S: ChatChannelStateStorage> StateBackedMatchmakingRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S: ChatChannelStateStorage> StateBackedMatchmakingTemplateRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S: ChatChannelStateStorage> StateBackedReportRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S: ChatChannelStateStorage> StateBackedModerationKeywordRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S: ChatChannelStateStorage> StateBackedMessageRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S: ChatChannelStateStorage> StateBackedContactRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S: ChatChannelStateStorage> StateBackedFeedInteractionRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S: ChatChannelStateStorage> StateBackedAdminLogRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S: ChatChannelStateStorage> StateBackedDialogRepository<S> {
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

fn block_on_state<F, T>(future: F) -> Result<T, RepositoryError>
where
    F: Future<Output = Result<T, RepositoryError>> + Send,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| RepositoryError::Internal(format!("runtime build failed: {}", e)))?;
        runtime.block_on(future)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(RepositoryError::Internal(
                "repo runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

fn map_repo_error_to_protocol(err: RepositoryError) -> im_protocol::ProtocolError {
    match err {
        RepositoryError::Validation(message) => {
            im_protocol::ProtocolError::RpcError { code: 400, message }
        }
        RepositoryError::NotFound(message) => {
            im_protocol::ProtocolError::RpcError { code: 404, message }
        }
        RepositoryError::AlreadyExists(message) => {
            im_protocol::ProtocolError::RpcError { code: 409, message }
        }
        other => im_protocol::ProtocolError::InternalError(other.to_string()),
    }
}

async fn read_state<S: ChatChannelStateStorage, R>(
    storage: &Arc<S>,
    f: impl FnOnce(&PersistedChatChannelState) -> Result<R, RepositoryError>,
) -> Result<R, RepositoryError> {
    let mut state = storage.load_state().await?;
    state.normalize_counters();
    f(&state)
}

async fn write_state<S: ChatChannelStateStorage, R>(
    storage: &Arc<S>,
    f: impl FnOnce(&mut PersistedChatChannelState) -> Result<R, RepositoryError>,
) -> Result<R, RepositoryError> {
    let mut state = storage.load_state().await?;
    state.normalize_counters();
    let result = f(&mut state)?;
    storage.save_state(&state).await?;
    Ok(result)
}

#[async_trait]
impl<S: ChatChannelStateStorage + 'static> ChatRepository for StateBackedChatRepository<S> {
    async fn find_by_id(&self, id: i64) -> Result<Option<ChatEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            Ok(state
                .chats
                .get(&id)
                .filter(|chat| chat.deleted_at.is_none())
                .cloned())
        })
        .await
    }

    async fn create(&self, chat: NewChatEntity) -> Result<ChatEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            let id = state.alloc_chat_id();
            let now = Utc::now();
            let entity = ChatEntity {
                id,
                title: chat.title,
                chat_type: chat.chat_type,
                photo_id: None,
                about: chat.about,
                creator_id: chat.creator_id,
                participant_count: 0,
                max_participants: chat.max_participants,
                admin_rights_default: 0,
                banned_rights_default: 0,
                pts: 0,
                created_at: now,
                updated_at: now,
                deleted_at: None,
            };
            state.chats.insert(id, entity.clone());
            Ok(entity)
        })
        .await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateChatEntity,
    ) -> Result<ChatEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            let chat = state
                .chats
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound(format!("chat {} not found", id)))?;

            if chat.deleted_at.is_some() {
                return Err(RepositoryError::NotFound(format!("chat {} not found", id)));
            }

            if let Some(title) = update.title {
                chat.title = title;
            }
            if let Some(photo_id) = update.photo_id {
                chat.photo_id = Some(photo_id);
            }
            if let Some(about) = update.about {
                chat.about = Some(about);
            }
            if let Some(admin_rights_default) = update.admin_rights_default {
                chat.admin_rights_default = admin_rights_default;
            }
            if let Some(banned_rights_default) = update.banned_rights_default {
                chat.banned_rights_default = banned_rights_default;
            }
            chat.updated_at = Utc::now();
            Ok(chat.clone())
        })
        .await
    }

    async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
        write_state(&self.storage, |state| {
            let chat = state
                .chats
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound(format!("chat {} not found", id)))?;
            chat.deleted_at = Some(Utc::now());
            chat.updated_at = Utc::now();
            Ok(())
        })
        .await
    }

    async fn list_by_user(&self, user_id: i64) -> Result<Vec<ChatEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let mut chats = Vec::new();
            for participant in state.chat_participants.values() {
                if participant.user_id != user_id {
                    continue;
                }
                if let Some(chat) = state.chats.get(&participant.chat_id) {
                    if chat.deleted_at.is_none() {
                        chats.push(chat.clone());
                    }
                }
            }
            Ok(chats)
        })
        .await
    }

    async fn search(
        &self,
        query: &str,
        filter: ChatFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let query_norm = query.trim().to_ascii_lowercase();
            let mut items: Vec<_> = state
                .chats
                .values()
                .filter(|chat| chat.deleted_at.is_none())
                .filter(|chat| {
                    if let Some(chat_type) = filter.chat_type {
                        if chat.chat_type != chat_type {
                            return false;
                        }
                    }
                    true
                })
                .filter(|chat| {
                    if let Some(creator_id) = filter.creator_id {
                        if chat.creator_id != creator_id {
                            return false;
                        }
                    }
                    true
                })
                .filter(|chat| {
                    if query_norm.is_empty() {
                        return true;
                    }
                    let title = chat.title.to_ascii_lowercase();
                    let about = chat
                        .about
                        .as_deref()
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    title.contains(&query_norm) || about.contains(&query_norm)
                })
                .cloned()
                .collect();

            items.sort_by(|left, right| {
                right
                    .updated_at
                    .cmp(&left.updated_at)
                    .then_with(|| right.id.cmp(&left.id))
            });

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
            let total = items.len() as i64;
            let start = ((page - 1) * page_size) as usize;
            let paged = if start >= items.len() {
                Vec::new()
            } else {
                items
                    .into_iter()
                    .skip(start)
                    .take(page_size as usize)
                    .collect()
            };

            Ok(PagedResult {
                items: paged,
                total,
                page,
                page_size,
            })
        })
        .await
    }

    async fn increment_pts(&self, chat_id: i64) -> Result<i64, RepositoryError> {
        write_state(&self.storage, |state| {
            let chat = state
                .chats
                .get_mut(&chat_id)
                .ok_or_else(|| RepositoryError::NotFound(format!("chat {} not found", chat_id)))?;
            chat.pts += 1;
            chat.updated_at = Utc::now();
            Ok(chat.pts)
        })
        .await
    }

    async fn update_participant_count(
        &self,
        chat_id: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError> {
        write_state(&self.storage, |state| {
            let chat = state
                .chats
                .get_mut(&chat_id)
                .ok_or_else(|| RepositoryError::NotFound(format!("chat {} not found", chat_id)))?;
            chat.participant_count = chat.participant_count.saturating_add(delta).max(0);
            chat.updated_at = Utc::now();
            Ok(chat.participant_count)
        })
        .await
    }
}

impl<S: ChatChannelStateStorage + 'static> DialogRepository for StateBackedDialogRepository<S> {
    fn upsert_dialog(&self, dialog: &DialogData) -> im_protocol::ProtocolResult<()> {
        let storage = Arc::clone(&self.storage);
        let dialog = dialog.clone();
        block_on_state(write_state(&storage, move |state| {
            state.dialogs.insert(
                owner_dialog_key(
                    dialog.app_id,
                    dialog.owner_user_id,
                    &dialog.peer_type,
                    dialog.peer_id,
                ),
                dialog,
            );
            Ok(())
        }))
        .map_err(map_repo_error_to_protocol)
    }

    fn get_dialog(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
    ) -> im_protocol::ProtocolResult<Option<DialogData>> {
        let storage = Arc::clone(&self.storage);
        let peer_type = peer_type.to_string();
        block_on_state(read_state(&storage, move |state| {
            Ok(state
                .dialogs
                .values()
                .find(|dialog| dialog_matches_identity(dialog, app_id, &peer_type, peer_id))
                .cloned())
        }))
        .map_err(map_repo_error_to_protocol)
    }

    fn get_dialog_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
    ) -> im_protocol::ProtocolResult<Option<DialogData>> {
        let storage = Arc::clone(&self.storage);
        let peer_type = peer_type.to_string();
        block_on_state(read_state(&storage, move |state| {
            Ok(state
                .dialogs
                .get(&owner_dialog_key(
                    app_id,
                    owner_user_id,
                    &peer_type,
                    peer_id,
                ))
                .cloned())
        }))
        .map_err(map_repo_error_to_protocol)
    }

    fn get_pinned_dialogs(
        &self,
        app_id: i64,
        limit: i32,
    ) -> im_protocol::ProtocolResult<Vec<DialogData>> {
        let storage = Arc::clone(&self.storage);
        block_on_state(read_state(&storage, move |state| {
            let mut dialogs = state
                .dialogs
                .values()
                .filter(|dialog| dialog.app_id == app_id && dialog.pinned_order.is_some())
                .cloned()
                .collect::<Vec<_>>();
            sort_dialog_list(&mut dialogs);
            if limit > 0 && dialogs.len() > limit as usize {
                dialogs.truncate(limit as usize);
            }
            Ok(dialogs)
        }))
        .map_err(map_repo_error_to_protocol)
    }

    fn list_dialogs_by_folder(
        &self,
        app_id: i64,
        folder_id: i32,
        limit: i32,
    ) -> im_protocol::ProtocolResult<Vec<DialogData>> {
        let storage = Arc::clone(&self.storage);
        block_on_state(read_state(&storage, move |state| {
            let mut dialogs = state
                .dialogs
                .values()
                .filter(|dialog| dialog.app_id == app_id && dialog.folder_id == folder_id)
                .cloned()
                .collect::<Vec<_>>();
            dialogs.sort_by(|left, right| {
                left.pinned_order
                    .unwrap_or(i32::MAX)
                    .cmp(&right.pinned_order.unwrap_or(i32::MAX))
                    .then_with(|| left.peer_type.cmp(&right.peer_type))
                    .then_with(|| left.peer_id.cmp(&right.peer_id))
            });
            if limit > 0 && dialogs.len() > limit as usize {
                dialogs.truncate(limit as usize);
            }
            Ok(dialogs)
        }))
        .map_err(map_repo_error_to_protocol)
    }

    fn list_all_dialogs(
        &self,
        app_id: i64,
        offset: i32,
        limit: i32,
    ) -> im_protocol::ProtocolResult<Vec<DialogData>> {
        let storage = Arc::clone(&self.storage);
        block_on_state(read_state(&storage, move |state| {
            let dialogs = state
                .dialogs
                .values()
                .filter(|dialog| dialog.app_id == app_id)
                .cloned()
                .collect::<Vec<_>>();
            Ok(paginate_dialog_list(dialogs, offset, limit))
        }))
        .map_err(map_repo_error_to_protocol)
    }

    fn list_all_dialogs_for_owner(
        &self,
        app_id: i64,
        owner_user_id: i64,
        offset: i32,
        limit: i32,
    ) -> im_protocol::ProtocolResult<Vec<DialogData>> {
        let storage = Arc::clone(&self.storage);
        block_on_state(read_state(&storage, move |state| {
            let dialogs = state
                .dialogs
                .values()
                .filter(|dialog| {
                    dialog.app_id == app_id && dialog_visible_for_owner(dialog, owner_user_id)
                })
                .cloned()
                .collect::<Vec<_>>();
            Ok(paginate_dialog_list(dialogs, offset, limit))
        }))
        .map_err(map_repo_error_to_protocol)
    }

    fn update_pinned_order(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
        pinned_order: Option<i32>,
    ) -> im_protocol::ProtocolResult<()> {
        let storage = Arc::clone(&self.storage);
        let peer_type = peer_type.to_string();
        block_on_state(write_state(&storage, move |state| {
            if let Some(dialog) = state
                .dialogs
                .values_mut()
                .find(|dialog| dialog_matches_identity(dialog, app_id, &peer_type, peer_id))
            {
                dialog.pinned_order = pinned_order;
            } else {
                state.dialogs.insert(
                    owner_dialog_key(app_id, None, &peer_type, peer_id),
                    DialogData {
                        app_id,
                        owner_user_id: None,
                        peer_type: peer_type.clone(),
                        peer_id,
                        top_message: 0,
                        read_inbox_max: 0,
                        unread_count: 0,
                        pts: 0,
                        folder_id: 0,
                        pinned_order,
                        notify_settings: None,
                        notify_settings_from: None,
                        updated_at: 0,
                    },
                );
            }
            Ok(())
        }))
        .map_err(map_repo_error_to_protocol)
    }

    fn bulk_update_pinned_orders(
        &self,
        app_id: i64,
        updates: Vec<(String, i64, i32)>,
    ) -> im_protocol::ProtocolResult<()> {
        let storage = Arc::clone(&self.storage);
        block_on_state(write_state(&storage, move |state| {
            for (peer_type, peer_id, order) in updates {
                if let Some(dialog) = state
                    .dialogs
                    .values_mut()
                    .find(|dialog| dialog_matches_identity(dialog, app_id, &peer_type, peer_id))
                {
                    dialog.pinned_order = Some(order);
                } else {
                    state.dialogs.insert(
                        owner_dialog_key(app_id, None, &peer_type, peer_id),
                        DialogData {
                            app_id,
                            owner_user_id: None,
                            peer_type,
                            peer_id,
                            top_message: 0,
                            read_inbox_max: 0,
                            unread_count: 0,
                            pts: 0,
                            folder_id: 0,
                            pinned_order: Some(order),
                            notify_settings: None,
                            notify_settings_from: None,
                            updated_at: 0,
                        },
                    );
                }
            }
            Ok(())
        }))
        .map_err(map_repo_error_to_protocol)
    }

    fn update_dialog_fields(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
        unread_count: Option<i32>,
        read_inbox_max: Option<i64>,
        pts: Option<i64>,
        folder_id: Option<i32>,
    ) -> im_protocol::ProtocolResult<()> {
        let storage = Arc::clone(&self.storage);
        let peer_type = peer_type.to_string();
        block_on_state(write_state(&storage, move |state| {
            if let Some(dialog) = state
                .dialogs
                .values_mut()
                .find(|dialog| dialog_matches_identity(dialog, app_id, &peer_type, peer_id))
            {
                if let Some(v) = unread_count {
                    dialog.unread_count = v;
                }
                if let Some(v) = read_inbox_max {
                    dialog.read_inbox_max = v;
                }
                if let Some(v) = pts {
                    dialog.pts = v;
                }
                if let Some(v) = folder_id {
                    dialog.folder_id = v;
                }
            }
            Ok(())
        }))
        .map_err(map_repo_error_to_protocol)
    }

    fn delete_dialog(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
    ) -> im_protocol::ProtocolResult<()> {
        let storage = Arc::clone(&self.storage);
        let peer_type = peer_type.to_string();
        block_on_state(write_state(&storage, move |state| {
            state
                .dialogs
                .retain(|_, dialog| !dialog_matches_identity(dialog, app_id, &peer_type, peer_id));
            Ok(())
        }))
        .map_err(map_repo_error_to_protocol)
    }

    fn delete_dialog_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
    ) -> im_protocol::ProtocolResult<()> {
        let storage = Arc::clone(&self.storage);
        let peer_type = peer_type.to_string();
        block_on_state(write_state(&storage, move |state| {
            if peer_type == "user" {
                let target_key = owner_dialog_key(app_id, owner_user_id, &peer_type, peer_id);
                if state.dialogs.remove(&target_key).is_none() && owner_user_id.is_some() {
                    state
                        .dialogs
                        .remove(&owner_dialog_key(app_id, None, &peer_type, peer_id));
                }
                return Ok(());
            }

            state
                .dialogs
                .retain(|_, dialog| !dialog_matches_identity(dialog, app_id, &peer_type, peer_id));
            Ok(())
        }))
        .map_err(map_repo_error_to_protocol)
    }

    fn get_next_pinned_order(&self, app_id: i64) -> im_protocol::ProtocolResult<i32> {
        let storage = Arc::clone(&self.storage);
        block_on_state(read_state(&storage, move |state| {
            let next = state
                .dialogs
                .values()
                .filter(|dialog| dialog.app_id == app_id)
                .filter_map(|dialog| dialog.pinned_order)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            Ok(next)
        }))
        .map_err(map_repo_error_to_protocol)
    }

    fn count_dialogs(&self, app_id: i64) -> im_protocol::ProtocolResult<i64> {
        let storage = Arc::clone(&self.storage);
        block_on_state(read_state(&storage, move |state| {
            Ok(state
                .dialogs
                .values()
                .filter(|dialog| dialog.app_id == app_id)
                .count() as i64)
        }))
        .map_err(map_repo_error_to_protocol)
    }
}

#[async_trait]
impl<S: ChatChannelStateStorage + 'static> ChatParticipantRepository
    for StateBackedChatParticipantRepository<S>
{
    async fn add(
        &self,
        participant: NewChatParticipantEntity,
    ) -> Result<ChatParticipantEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            let chat = state.chats.get(&participant.chat_id).ok_or_else(|| {
                RepositoryError::NotFound(format!("chat {} not found", participant.chat_id))
            })?;
            if chat.deleted_at.is_some() {
                return Err(RepositoryError::NotFound(format!(
                    "chat {} not found",
                    participant.chat_id
                )));
            }

            let key = pair_key(participant.chat_id, participant.user_id);
            if state.chat_participants.contains_key(&key) {
                return Err(RepositoryError::AlreadyExists(format!(
                    "chat participant ({}, {}) exists",
                    participant.chat_id, participant.user_id
                )));
            }

            let entity = ChatParticipantEntity {
                chat_id: participant.chat_id,
                user_id: participant.user_id,
                role: participant.role,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: participant.inviter_id,
                joined_at: Utc::now(),
            };

            state.chat_participants.insert(key, entity.clone());
            Ok(entity)
        })
        .await
    }

    async fn remove(&self, chat_id: i64, user_id: i64) -> Result<(), RepositoryError> {
        write_state(&self.storage, |state| {
            state.chat_participants.remove(&pair_key(chat_id, user_id));
            Ok(())
        })
        .await
    }

    async fn get(
        &self,
        chat_id: i64,
        user_id: i64,
    ) -> Result<Option<ChatParticipantEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            Ok(state
                .chat_participants
                .get(&pair_key(chat_id, user_id))
                .cloned())
        })
        .await
    }

    async fn list_by_chat(
        &self,
        chat_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatParticipantEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let items = state
                .chat_participants
                .values()
                .filter(|participant| participant.chat_id == chat_id)
                .cloned()
                .collect();
            Ok(paginate_vec(items, pagination))
        })
        .await
    }

    async fn count(&self, chat_id: i64) -> Result<i64, RepositoryError> {
        read_state(&self.storage, |state| {
            Ok(state
                .chat_participants
                .values()
                .filter(|participant| participant.chat_id == chat_id)
                .count() as i64)
        })
        .await
    }

    async fn update_role(
        &self,
        chat_id: i64,
        user_id: i64,
        role: ParticipantRole,
        admin_rights: i64,
    ) -> Result<(), RepositoryError> {
        write_state(&self.storage, |state| {
            let participant = state
                .chat_participants
                .get_mut(&pair_key(chat_id, user_id))
                .ok_or_else(|| {
                    RepositoryError::NotFound(format!(
                        "chat participant ({}, {}) not found",
                        chat_id, user_id
                    ))
                })?;
            participant.role = role;
            participant.admin_rights = admin_rights;
            Ok(())
        })
        .await
    }

    async fn is_member(&self, chat_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        read_state(&self.storage, |state| {
            Ok(state
                .chat_participants
                .contains_key(&pair_key(chat_id, user_id)))
        })
        .await
    }
}

#[async_trait]
impl<S: ChatChannelStateStorage + 'static> ContactRepository for StateBackedContactRepository<S> {
    async fn add_contacts(
        &self,
        user_id: i64,
        contact_user_ids: Vec<i64>,
    ) -> Result<Vec<i64>, RepositoryError> {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }

        write_state(&self.storage, |state| {
            let mut unique_ids = contact_user_ids
                .into_iter()
                .filter(|contact_id| *contact_id > 0 && *contact_id != user_id)
                .collect::<Vec<_>>();
            unique_ids.sort_unstable();
            unique_ids.dedup();

            let now = Utc::now();
            for contact_id in &unique_ids {
                state.contacts.insert(pair_key(user_id, *contact_id), now);
            }
            Ok(unique_ids)
        })
        .await
    }

    async fn get_contacts(&self, user_id: i64) -> Result<Vec<i64>, RepositoryError> {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }

        read_state(&self.storage, |state| {
            let mut contacts = state
                .contacts
                .keys()
                .filter_map(|key| parse_pair_key(key))
                .filter_map(|(owner, contact)| (owner == user_id).then_some(contact))
                .collect::<Vec<_>>();
            contacts.sort_unstable();
            contacts.dedup();
            Ok(contacts)
        })
        .await
    }

    async fn remove_contacts(
        &self,
        user_id: i64,
        contact_user_ids: Vec<i64>,
    ) -> Result<(), RepositoryError> {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }

        write_state(&self.storage, |state| {
            for contact_id in contact_user_ids {
                if contact_id <= 0 || contact_id == user_id {
                    continue;
                }
                state.contacts.remove(&pair_key(user_id, contact_id));
            }
            Ok(())
        })
        .await
    }

    async fn has_contact(
        &self,
        user_id: i64,
        contact_user_id: i64,
    ) -> Result<bool, RepositoryError> {
        if user_id <= 0 || contact_user_id <= 0 {
            return Ok(false);
        }

        read_state(&self.storage, |state| {
            Ok(state
                .contacts
                .contains_key(&pair_key(user_id, contact_user_id)))
        })
        .await
    }

    async fn block_users(
        &self,
        user_id: i64,
        blocked_user_ids: Vec<i64>,
    ) -> Result<Vec<i64>, RepositoryError> {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }

        write_state(&self.storage, |state| {
            let mut unique_ids = blocked_user_ids
                .into_iter()
                .filter(|blocked_id| *blocked_id > 0 && *blocked_id != user_id)
                .collect::<Vec<_>>();
            unique_ids.sort_unstable();
            unique_ids.dedup();

            let now = Utc::now();
            for blocked_id in &unique_ids {
                state
                    .blocked_users
                    .insert(pair_key(user_id, *blocked_id), now);
            }
            Ok(unique_ids)
        })
        .await
    }

    async fn unblock_users(
        &self,
        user_id: i64,
        blocked_user_ids: Vec<i64>,
    ) -> Result<(), RepositoryError> {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }

        write_state(&self.storage, |state| {
            for blocked_id in blocked_user_ids {
                if blocked_id <= 0 || blocked_id == user_id {
                    continue;
                }
                state.blocked_users.remove(&pair_key(user_id, blocked_id));
            }
            Ok(())
        })
        .await
    }

    async fn get_blocked_users(&self, user_id: i64) -> Result<Vec<i64>, RepositoryError> {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }

        read_state(&self.storage, |state| {
            let mut blocked_users = state
                .blocked_users
                .keys()
                .filter_map(|key| parse_pair_key(key))
                .filter_map(|(owner, blocked)| (owner == user_id).then_some(blocked))
                .collect::<Vec<_>>();
            blocked_users.sort_unstable();
            blocked_users.dedup();
            Ok(blocked_users)
        })
        .await
    }

    async fn is_blocked(
        &self,
        user_id: i64,
        blocked_user_id: i64,
    ) -> Result<bool, RepositoryError> {
        if user_id <= 0 || blocked_user_id <= 0 {
            return Ok(false);
        }

        read_state(&self.storage, |state| {
            Ok(state
                .blocked_users
                .contains_key(&pair_key(user_id, blocked_user_id)))
        })
        .await
    }

    async fn set_privacy_rules(
        &self,
        user_id: i64,
        privacy_key: String,
        mut rules: Vec<PrivacyRuleEntity>,
    ) -> Result<(), RepositoryError> {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }
        let normalized_key = privacy_key.trim().to_ascii_lowercase();
        if normalized_key.is_empty() {
            return Err(RepositoryError::Validation(
                "privacy_key must not be empty".to_string(),
            ));
        }

        for rule in &mut rules {
            rule.user_ids.sort_unstable();
            rule.user_ids.dedup();
            rule.chat_ids.sort_unstable();
            rule.chat_ids.dedup();
        }

        write_state(&self.storage, |state| {
            state
                .privacy_rules
                .insert(user_scope_key(user_id, &normalized_key), rules);
            Ok(())
        })
        .await
    }

    async fn get_privacy_rules(
        &self,
        user_id: i64,
        privacy_key: &str,
    ) -> Result<Vec<PrivacyRuleEntity>, RepositoryError> {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }
        let normalized_key = privacy_key.trim().to_ascii_lowercase();
        if normalized_key.is_empty() {
            return Ok(vec![]);
        }

        read_state(&self.storage, |state| {
            Ok(state
                .privacy_rules
                .get(&user_scope_key(user_id, &normalized_key))
                .cloned()
                .unwrap_or_default())
        })
        .await
    }
}

#[async_trait]
impl<S: ChatChannelStateStorage + 'static> FeedInteractionRepository
    for StateBackedFeedInteractionRepository<S>
{
    async fn bind_message_feed(
        &self,
        channel_id: i64,
        message_id: i64,
        feed_id: String,
        source_channel_id: Option<i64>,
        source_message_id: Option<i64>,
    ) -> Result<FeedMessageRefEntity, RepositoryError> {
        if channel_id <= 0 || message_id <= 0 {
            return Err(RepositoryError::Validation(
                "channel_id/message_id must be positive".to_string(),
            ));
        }
        let feed_id = feed_id.trim().to_string();
        if feed_id.is_empty() {
            return Err(RepositoryError::Validation(
                "feed_id must not be empty".to_string(),
            ));
        }
        if source_channel_id.is_some() ^ source_message_id.is_some() {
            return Err(RepositoryError::Validation(
                "source_channel_id/source_message_id must both be set or both be empty".to_string(),
            ));
        }
        if source_channel_id.is_some_and(|value| value <= 0)
            || source_message_id.is_some_and(|value| value <= 0)
        {
            return Err(RepositoryError::Validation(
                "source_channel_id/source_message_id must be positive".to_string(),
            ));
        }

        write_state(&self.storage, |state| {
            let now = Utc::now();
            let key = feed_message_ref_key(channel_id, message_id);
            let entity = match state.feed_message_refs.get(&key) {
                Some(existing) => FeedMessageRefEntity {
                    channel_id,
                    message_id,
                    feed_id: feed_id.clone(),
                    source_channel_id,
                    source_message_id,
                    created_at: existing.created_at,
                    updated_at: now,
                },
                None => FeedMessageRefEntity {
                    channel_id,
                    message_id,
                    feed_id: feed_id.clone(),
                    source_channel_id,
                    source_message_id,
                    created_at: now,
                    updated_at: now,
                },
            };
            state.feed_message_refs.insert(key, entity.clone());
            Ok(entity)
        })
        .await
    }

    async fn get_message_feed(
        &self,
        channel_id: i64,
        message_id: i64,
    ) -> Result<Option<FeedMessageRefEntity>, RepositoryError> {
        if channel_id <= 0 || message_id <= 0 {
            return Err(RepositoryError::Validation(
                "channel_id/message_id must be positive".to_string(),
            ));
        }

        read_state(&self.storage, |state| {
            let key = feed_message_ref_key(channel_id, message_id);
            Ok(state.feed_message_refs.get(&key).cloned())
        })
        .await
    }

    async fn list_message_feeds(
        &self,
        feed_id: Option<String>,
        pagination: Pagination,
    ) -> Result<PagedResult<FeedMessageRefEntity>, RepositoryError> {
        let feed_id = feed_id.and_then(|value| {
            let normalized = value.trim().to_string();
            (!normalized.is_empty()).then_some(normalized)
        });
        read_state(&self.storage, |state| {
            let page = pagination.page.max(1);
            let page_size = pagination.page_size.max(1);
            let offset = ((page - 1) * page_size) as usize;
            let mut items = state
                .feed_message_refs
                .values()
                .filter(|item| {
                    feed_id
                        .as_deref()
                        .map(|expected| item.feed_id == expected)
                        .unwrap_or(true)
                })
                .cloned()
                .collect::<Vec<_>>();
            items.sort_by(|left, right| {
                right
                    .updated_at
                    .cmp(&left.updated_at)
                    .then(right.created_at.cmp(&left.created_at))
                    .then(left.feed_id.cmp(&right.feed_id))
            });
            let total = items.len() as i64;
            let page_items = items
                .into_iter()
                .skip(offset)
                .take(page_size as usize)
                .collect();
            Ok(PagedResult {
                items: page_items,
                total,
                page,
                page_size,
            })
        })
        .await
    }

    async fn get_post_interaction(
        &self,
        feed_id: &str,
        user_id: Option<i64>,
    ) -> Result<FeedPostInteractionEntity, RepositoryError> {
        let feed_id = feed_id.trim().to_string();
        if feed_id.is_empty() {
            return Err(RepositoryError::Validation(
                "feed_id must not be empty".to_string(),
            ));
        }
        if user_id.is_some_and(|id| id <= 0) {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }

        read_state(&self.storage, |state| {
            let favorite_count = state
                .feed_item_favorites
                .keys()
                .filter_map(|key| parse_feed_user_item_key(key))
                .filter(|(_, item_feed_id)| *item_feed_id == feed_id)
                .count() as i64;

            let share_count = state
                .feed_item_shares
                .values()
                .filter(|share| share.feed_id == feed_id)
                .count() as i64;

            let favorited = user_id
                .map(|uid| {
                    state
                        .feed_item_favorites
                        .contains_key(&feed_user_item_key(uid, &feed_id))
                })
                .unwrap_or(false);

            Ok(FeedPostInteractionEntity {
                feed_id: feed_id.clone(),
                favorited,
                favorite_count,
                share_count,
            })
        })
        .await
    }

    async fn set_post_favorite(
        &self,
        user_id: i64,
        feed_id: &str,
        favorited: bool,
    ) -> Result<FeedPostInteractionEntity, RepositoryError> {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }
        let feed_id = feed_id.trim().to_string();
        if feed_id.is_empty() {
            return Err(RepositoryError::Validation(
                "feed_id must not be empty".to_string(),
            ));
        }

        write_state(&self.storage, |state| {
            let key = feed_user_item_key(user_id, &feed_id);
            if favorited {
                state.feed_item_favorites.insert(key, Utc::now());
            } else {
                state.feed_item_favorites.remove(&key);
            }

            let favorite_count = state
                .feed_item_favorites
                .keys()
                .filter_map(|item| parse_feed_user_item_key(item))
                .filter(|(_, item_feed_id)| *item_feed_id == feed_id)
                .count() as i64;

            let share_count = state
                .feed_item_shares
                .values()
                .filter(|share| share.feed_id == feed_id)
                .count() as i64;

            Ok(FeedPostInteractionEntity {
                feed_id: feed_id.clone(),
                favorited: state
                    .feed_item_favorites
                    .contains_key(&feed_user_item_key(user_id, &feed_id)),
                favorite_count,
                share_count,
            })
        })
        .await
    }

    async fn create_post_share(
        &self,
        user_id: i64,
        feed_id: &str,
        target: Option<String>,
    ) -> Result<FeedShareEntity, RepositoryError> {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }
        let feed_id = feed_id.trim().to_string();
        if feed_id.is_empty() {
            return Err(RepositoryError::Validation(
                "feed_id must not be empty".to_string(),
            ));
        }

        write_state(&self.storage, |state| {
            let share_id = state.alloc_feed_share_id();
            let now = Utc::now();

            let favorite_count = state
                .feed_item_favorites
                .keys()
                .filter_map(|item| parse_feed_user_item_key(item))
                .filter(|(_, item_feed_id)| *item_feed_id == feed_id)
                .count() as i64;

            let share_count = state
                .feed_item_shares
                .values()
                .filter(|share| share.feed_id == feed_id)
                .count() as i64
                + 1;

            let favorited = state
                .feed_item_favorites
                .contains_key(&feed_user_item_key(user_id, &feed_id));

            let entity = FeedShareEntity {
                share_id,
                feed_id: feed_id.clone(),
                user_id,
                target,
                favorited,
                favorite_count,
                share_count,
                created_at: now,
            };
            state.feed_item_shares.insert(share_id, entity.clone());
            Ok(entity)
        })
        .await
    }

    async fn get_author_follow_state(
        &self,
        author_id: i64,
        user_id: Option<i64>,
    ) -> Result<FeedAuthorFollowStateEntity, RepositoryError> {
        if author_id <= 0 {
            return Err(RepositoryError::Validation(
                "author_id must be positive".to_string(),
            ));
        }
        if user_id.is_some_and(|id| id <= 0) {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }

        read_state(&self.storage, |state| {
            let follower_count = state
                .feed_author_follows
                .keys()
                .filter_map(|key| parse_pair_key(key))
                .filter(|(_, followed_author_id)| *followed_author_id == author_id)
                .count() as i64;

            let followed = user_id
                .map(|uid| {
                    state
                        .feed_author_follows
                        .contains_key(&feed_user_author_key(uid, author_id))
                })
                .unwrap_or(false);

            Ok(FeedAuthorFollowStateEntity {
                author_id,
                followed,
                follower_count,
            })
        })
        .await
    }

    async fn set_author_follow(
        &self,
        user_id: i64,
        author_id: i64,
        followed: bool,
    ) -> Result<FeedAuthorFollowStateEntity, RepositoryError> {
        if user_id <= 0 || author_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id/author_id must be positive".to_string(),
            ));
        }

        write_state(&self.storage, |state| {
            let key = feed_user_author_key(user_id, author_id);
            if followed {
                state.feed_author_follows.insert(key, Utc::now());
            } else {
                state.feed_author_follows.remove(&key);
            }

            let follower_count = state
                .feed_author_follows
                .keys()
                .filter_map(|item| parse_pair_key(item))
                .filter(|(_, followed_author_id)| *followed_author_id == author_id)
                .count() as i64;

            Ok(FeedAuthorFollowStateEntity {
                author_id,
                followed: state
                    .feed_author_follows
                    .contains_key(&feed_user_author_key(user_id, author_id)),
                follower_count,
            })
        })
        .await
    }
}

#[async_trait]
impl<S: ChatChannelStateStorage + 'static> ChannelRepository for StateBackedChannelRepository<S> {
    async fn find_by_id(&self, id: i64) -> Result<Option<ChannelEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            Ok(state
                .channels
                .get(&id)
                .filter(|channel| channel.deleted_at.is_none())
                .cloned())
        })
        .await
    }

    async fn list_by_ids(&self, ids: &[i64]) -> Result<Vec<ChannelEntity>, RepositoryError> {
        let requested_ids = ids.to_vec();
        read_state(&self.storage, move |state| {
            let mut items = Vec::new();
            let mut seen_ids = HashSet::new();
            for id in &requested_ids {
                if !seen_ids.insert(*id) {
                    continue;
                }
                if let Some(channel) = state.channels.get(id) {
                    if channel.deleted_at.is_none() {
                        items.push(channel.clone());
                    }
                }
            }
            Ok(items)
        })
        .await
    }

    async fn find_by_username(
        &self,
        username: &str,
    ) -> Result<Option<ChannelEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let normalized = normalize_public_username(username);
            Ok(state
                .channels
                .values()
                .find(|channel| {
                    channel.deleted_at.is_none()
                        && channel
                            .username
                            .as_ref()
                            .map(|value| normalize_public_username(value) == normalized)
                            .unwrap_or(false)
                })
                .cloned())
        })
        .await
    }

    async fn create(&self, channel: NewChannelEntity) -> Result<ChannelEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            if let Some(username) = channel.username.as_ref() {
                if is_blocked_public_username(username) {
                    return Err(RepositoryError::Validation(format!(
                        "channel username '{}' is blocked",
                        username
                    )));
                }

                let normalized = normalize_public_username(username);
                let conflict = state.channels.values().any(|existing| {
                    existing.deleted_at.is_none()
                        && existing
                            .username
                            .as_ref()
                            .map(|value| normalize_public_username(value) == normalized)
                            .unwrap_or(false)
                });
                if conflict {
                    return Err(RepositoryError::AlreadyExists(format!(
                        "channel username '{}' already exists",
                        username
                    )));
                }
            }

            let id = state.alloc_channel_id();
            let now = Utc::now();
            let entity = ChannelEntity {
                id,
                title: channel.title,
                channel_type: channel.channel_type,
                username: channel.username,
                photo_id: None,
                about: channel.about,
                creator_id: channel.creator_id,
                participant_count: 0,
                pts: 0,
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
            state.channels.insert(id, entity.clone());
            Ok(entity)
        })
        .await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateChannelEntity,
    ) -> Result<ChannelEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            if let Some(username) = update.username.as_ref() {
                if is_blocked_public_username(username) {
                    return Err(RepositoryError::Validation(format!(
                        "channel username '{}' is blocked",
                        username
                    )));
                }

                let normalized = normalize_public_username(username);
                let conflict = state.channels.values().any(|existing| {
                    existing.id != id
                        && existing.deleted_at.is_none()
                        && existing
                            .username
                            .as_ref()
                            .map(|value| normalize_public_username(value) == normalized)
                            .unwrap_or(false)
                });
                if conflict {
                    return Err(RepositoryError::AlreadyExists(format!(
                        "channel username '{}' already exists",
                        username
                    )));
                }
            }

            let channel = state
                .channels
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound(format!("channel {} not found", id)))?;

            if channel.deleted_at.is_some() {
                return Err(RepositoryError::NotFound(format!(
                    "channel {} not found",
                    id
                )));
            }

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
            if let Some(value) = update.slowmode_seconds {
                channel.slowmode_seconds = value;
            }
            if let Some(value) = update.forum_enabled {
                channel.forum_enabled = value;
            }
            if let Some(value) = update.antispam_enabled {
                channel.antispam_enabled = value;
            }
            if let Some(value) = update.join_request_required {
                channel.join_request_required = value;
            }
            if let Some(value) = update.admin_rights_default {
                channel.admin_rights_default = value;
            }
            if let Some(value) = update.banned_rights_default {
                channel.banned_rights_default = value;
            }
            channel.updated_at = Utc::now();
            Ok(channel.clone())
        })
        .await
    }

    async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
        write_state(&self.storage, |state| {
            let channel = state
                .channels
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound(format!("channel {} not found", id)))?;
            channel.deleted_at = Some(Utc::now());
            channel.updated_at = Utc::now();
            Ok(())
        })
        .await
    }

    async fn username_exists(&self, username: &str) -> Result<bool, RepositoryError> {
        read_state(&self.storage, |state| {
            if is_blocked_public_username(username) {
                return Ok(true);
            }
            let normalized = normalize_public_username(username);
            Ok(state.channels.values().any(|channel| {
                channel.deleted_at.is_none()
                    && channel
                        .username
                        .as_ref()
                        .map(|value| normalize_public_username(value) == normalized)
                        .unwrap_or(false)
            }))
        })
        .await
    }

    async fn increment_pts(&self, channel_id: i64) -> Result<i64, RepositoryError> {
        write_state(&self.storage, |state| {
            let channel = state.channels.get_mut(&channel_id).ok_or_else(|| {
                RepositoryError::NotFound(format!("channel {} not found", channel_id))
            })?;
            channel.pts += 1;
            channel.updated_at = Utc::now();
            Ok(channel.pts)
        })
        .await
    }

    async fn update_participant_count(
        &self,
        channel_id: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError> {
        write_state(&self.storage, |state| {
            let channel = state.channels.get_mut(&channel_id).ok_or_else(|| {
                RepositoryError::NotFound(format!("channel {} not found", channel_id))
            })?;
            channel.participant_count = channel.participant_count.saturating_add(delta).max(0);
            channel.updated_at = Utc::now();
            Ok(channel.participant_count)
        })
        .await
    }

    async fn search(
        &self,
        query: &str,
        filter: ChannelFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let q = query.to_ascii_lowercase();
            let mut items: Vec<_> = state
                .channels
                .values()
                .filter(|channel| channel.deleted_at.is_none())
                .filter(|channel| {
                    q.is_empty()
                        || channel.title.to_ascii_lowercase().contains(&q)
                        || channel
                            .about
                            .as_ref()
                            .map(|about| about.to_ascii_lowercase().contains(&q))
                            .unwrap_or(false)
                })
                .filter(|channel| {
                    filter
                        .channel_type
                        .map(|value| value == channel.channel_type)
                        .unwrap_or(true)
                })
                .filter(|channel| {
                    filter
                        .creator_id
                        .map(|value| value == channel.creator_id)
                        .unwrap_or(true)
                })
                .filter(|channel| {
                    filter
                        .forum_enabled
                        .map(|value| value == channel.forum_enabled)
                        .unwrap_or(true)
                })
                .filter(|channel| {
                    filter
                        .username
                        .as_ref()
                        .map(|username| {
                            channel
                                .username
                                .as_ref()
                                .map(|value| value.eq_ignore_ascii_case(username))
                                .unwrap_or(false)
                        })
                        .unwrap_or(true)
                })
                .cloned()
                .collect();

            items.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
            Ok(paginate_vec(items, pagination))
        })
        .await
    }
}

#[async_trait]
impl<S: ChatChannelStateStorage + 'static> ChannelParticipantRepository
    for StateBackedChannelParticipantRepository<S>
{
    async fn add(
        &self,
        participant: NewChannelParticipantEntity,
    ) -> Result<ChannelParticipantEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            let channel = state.channels.get(&participant.channel_id).ok_or_else(|| {
                RepositoryError::NotFound(format!("channel {} not found", participant.channel_id))
            })?;
            if channel.deleted_at.is_some() {
                return Err(RepositoryError::NotFound(format!(
                    "channel {} not found",
                    participant.channel_id
                )));
            }

            let key = pair_key(participant.channel_id, participant.user_id);
            if state.channel_participants.contains_key(&key) {
                return Err(RepositoryError::AlreadyExists(format!(
                    "channel participant ({}, {}) exists",
                    participant.channel_id, participant.user_id
                )));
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
            state.channel_participants.insert(key, entity.clone());
            Ok(entity)
        })
        .await
    }

    async fn remove(&self, channel_id: i64, user_id: i64) -> Result<(), RepositoryError> {
        write_state(&self.storage, |state| {
            state
                .channel_participants
                .remove(&pair_key(channel_id, user_id));
            Ok(())
        })
        .await
    }

    async fn get(
        &self,
        channel_id: i64,
        user_id: i64,
    ) -> Result<Option<ChannelParticipantEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            Ok(state
                .channel_participants
                .get(&pair_key(channel_id, user_id))
                .cloned())
        })
        .await
    }

    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let items = state
                .channel_participants
                .values()
                .filter(|participant| participant.channel_id == channel_id)
                .cloned()
                .collect();
            Ok(paginate_vec(items, pagination))
        })
        .await
    }

    async fn list_by_user(
        &self,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let mut items = state
                .channel_participants
                .values()
                .filter(|participant| {
                    participant.user_id == user_id
                        && participant.role != ChannelParticipantRole::Banned
                })
                .cloned()
                .collect::<Vec<_>>();
            items.sort_by(|left, right| right.joined_at.cmp(&left.joined_at));
            Ok(paginate_vec(items, pagination))
        })
        .await
    }

    async fn count(&self, channel_id: i64) -> Result<i64, RepositoryError> {
        read_state(&self.storage, |state| {
            Ok(state
                .channel_participants
                .values()
                .filter(|participant| {
                    participant.channel_id == channel_id
                        && participant.role != ChannelParticipantRole::Banned
                })
                .count() as i64)
        })
        .await
    }

    async fn update_role(
        &self,
        channel_id: i64,
        user_id: i64,
        role: ChannelParticipantRole,
        admin_rights: i64,
        banned_rights: i64,
    ) -> Result<(), RepositoryError> {
        write_state(&self.storage, |state| {
            let participant = state
                .channel_participants
                .get_mut(&pair_key(channel_id, user_id))
                .ok_or_else(|| {
                    RepositoryError::NotFound(format!(
                        "channel participant ({}, {}) not found",
                        channel_id, user_id
                    ))
                })?;
            participant.role = role;
            participant.admin_rights = admin_rights;
            participant.banned_rights = banned_rights;
            if role != ChannelParticipantRole::Banned {
                participant.banned_until = None;
            }
            Ok(())
        })
        .await
    }

    async fn set_banned(
        &self,
        channel_id: i64,
        user_id: i64,
        banned_rights: i64,
        banned_until: Option<DateTime<Utc>>,
    ) -> Result<(), RepositoryError> {
        write_state(&self.storage, |state| {
            let key = pair_key(channel_id, user_id);
            if let Some(participant) = state.channel_participants.get_mut(&key) {
                if banned_rights == 0 && banned_until.is_none() {
                    participant.role = ChannelParticipantRole::Subscriber;
                    participant.banned_rights = 0;
                    participant.banned_until = None;
                } else {
                    participant.role = ChannelParticipantRole::Banned;
                    participant.banned_rights = banned_rights;
                    participant.banned_until = banned_until;
                }
                return Ok(());
            }

            if banned_rights == 0 && banned_until.is_none() {
                return Ok(());
            }

            state.channel_participants.insert(
                key,
                ChannelParticipantEntity {
                    channel_id,
                    user_id,
                    role: ChannelParticipantRole::Banned,
                    admin_rights: 0,
                    banned_rights,
                    inviter_id: None,
                    joined_at: Utc::now(),
                    banned_until,
                },
            );
            Ok(())
        })
        .await
    }

    async fn is_member(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        read_state(&self.storage, |state| {
            Ok(state
                .channel_participants
                .get(&pair_key(channel_id, user_id))
                .map(|participant| participant.role != ChannelParticipantRole::Banned)
                .unwrap_or(false))
        })
        .await
    }
}

#[async_trait]
impl<S: ChatChannelStateStorage + 'static> JoinRequestRepository
    for StateBackedJoinRequestRepository<S>
{
    async fn add(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        write_state(&self.storage, |state| {
            let key = pair_key(channel_id, user_id);
            if state.join_requests.contains_key(&key) {
                return Ok(false);
            }
            state.join_requests.insert(
                key,
                JoinRequestEntity {
                    channel_id,
                    user_id,
                    requested_at: Utc::now(),
                },
            );
            Ok(true)
        })
        .await
    }

    async fn remove(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        write_state(&self.storage, |state| {
            Ok(state
                .join_requests
                .remove(&pair_key(channel_id, user_id))
                .is_some())
        })
        .await
    }

    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<JoinRequestEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let mut rows: Vec<JoinRequestEntity> = state
                .join_requests
                .values()
                .filter(|request| request.channel_id == channel_id)
                .cloned()
                .collect();

            rows.sort_by(|left, right| {
                left.requested_at
                    .cmp(&right.requested_at)
                    .then(left.user_id.cmp(&right.user_id))
            });

            Ok(paginate_vec(rows, pagination))
        })
        .await
    }

    async fn take_all(&self, channel_id: i64) -> Result<Vec<i64>, RepositoryError> {
        write_state(&self.storage, |state| {
            let mut rows: Vec<(String, JoinRequestEntity)> = state
                .join_requests
                .iter()
                .filter_map(|(key, request)| {
                    if request.channel_id == channel_id {
                        Some((key.clone(), request.clone()))
                    } else {
                        None
                    }
                })
                .collect();

            rows.sort_by(|left, right| {
                left.1
                    .requested_at
                    .cmp(&right.1.requested_at)
                    .then(left.1.user_id.cmp(&right.1.user_id))
            });

            for (key, _) in &rows {
                state.join_requests.remove(key);
            }

            Ok(rows
                .into_iter()
                .map(|(_, request)| request.user_id)
                .collect())
        })
        .await
    }

    async fn exists(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        read_state(&self.storage, |state| {
            Ok(state
                .join_requests
                .contains_key(&pair_key(channel_id, user_id)))
        })
        .await
    }
}

#[async_trait]
impl<S: ChatChannelStateStorage + 'static> ForumTopicRepository
    for StateBackedForumTopicRepository<S>
{
    async fn find_by_id(&self, id: i64) -> Result<Option<ForumTopicEntity>, RepositoryError> {
        read_state(&self.storage, |state| Ok(state.topics.get(&id).cloned())).await
    }

    async fn create(
        &self,
        topic: NewForumTopicEntity,
    ) -> Result<ForumTopicEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            let channel = state.channels.get(&topic.channel_id).ok_or_else(|| {
                RepositoryError::NotFound(format!("channel {} not found", topic.channel_id))
            })?;
            if channel.deleted_at.is_some() {
                return Err(RepositoryError::NotFound(format!(
                    "channel {} not found",
                    topic.channel_id
                )));
            }

            let id = state.alloc_topic_id();
            let now = Utc::now();
            let entity = ForumTopicEntity {
                id,
                channel_id: topic.channel_id,
                title: topic.title,
                icon_color: topic.icon_color,
                icon_emoji_id: topic.icon_emoji_id,
                creator_id: topic.creator_id,
                pinned: false,
                closed: false,
                message_count: 0,
                last_message_id: None,
                created_at: now,
                updated_at: now,
            };
            state.topics.insert(id, entity.clone());
            Ok(entity)
        })
        .await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateForumTopicEntity,
    ) -> Result<ForumTopicEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            let topic = state.topics.get_mut(&id).ok_or_else(|| {
                RepositoryError::NotFound(format!("forum topic {} not found", id))
            })?;

            if let Some(title) = update.title {
                topic.title = title;
            }
            if let Some(icon_color) = update.icon_color {
                topic.icon_color = Some(icon_color);
            }
            if let Some(icon_emoji_id) = update.icon_emoji_id {
                topic.icon_emoji_id = Some(icon_emoji_id);
            }
            if let Some(pinned) = update.pinned {
                topic.pinned = pinned;
            }
            if let Some(closed) = update.closed {
                topic.closed = closed;
            }

            topic.updated_at = Utc::now();
            Ok(topic.clone())
        })
        .await
    }

    async fn delete(&self, id: i64) -> Result<(), RepositoryError> {
        write_state(&self.storage, |state| {
            if state.topics.remove(&id).is_none() {
                return Err(RepositoryError::NotFound(format!(
                    "forum topic {} not found",
                    id
                )));
            }
            Ok(())
        })
        .await
    }

    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ForumTopicEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let mut items: Vec<_> = state
                .topics
                .values()
                .filter(|topic| topic.channel_id == channel_id)
                .cloned()
                .collect();
            items.sort_by(|left, right| left.id.cmp(&right.id));
            Ok(paginate_vec(items, pagination))
        })
        .await
    }

    async fn count(&self, channel_id: i64) -> Result<i64, RepositoryError> {
        read_state(&self.storage, |state| {
            Ok(state
                .topics
                .values()
                .filter(|topic| topic.channel_id == channel_id)
                .count() as i64)
        })
        .await
    }
}

#[async_trait]
impl<S: ChatChannelStateStorage + 'static> MatchmakingRepository
    for StateBackedMatchmakingRepository<S>
{
    async fn find_by_id(&self, id: i64) -> Result<Option<MatchmakingEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            Ok(state.matchmaking.get(&id).cloned())
        })
        .await
    }

    async fn find_by_chat_message(
        &self,
        chat_id: i64,
        message_id: i64,
    ) -> Result<Option<MatchmakingEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            Ok(state
                .matchmaking
                .values()
                .find(|entity| entity.chat_id == chat_id && entity.message_id == message_id)
                .cloned())
        })
        .await
    }

    async fn create(
        &self,
        entity: NewMatchmakingEntity,
    ) -> Result<MatchmakingEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            if entity.total_seats < 1 {
                return Err(RepositoryError::Validation(
                    "total_seats must be greater than 0".to_string(),
                ));
            }

            let duplicated = state.matchmaking.values().any(|existing| {
                existing.chat_id == entity.chat_id && existing.message_id == entity.message_id
            });
            if duplicated {
                return Err(RepositoryError::AlreadyExists(format!(
                    "matchmaking already exists for chat_id={} message_id={}",
                    entity.chat_id, entity.message_id
                )));
            }

            let id = state.alloc_matchmaking_id();
            let now = Utc::now();
            let created = MatchmakingEntity {
                id,
                title: entity.title,
                game: entity.game,
                mode: entity.mode,
                rank: entity.rank,
                start_time: entity.start_time,
                total_seats: entity.total_seats,
                filled_seats: 1,
                chat_id: entity.chat_id,
                message_id: entity.message_id,
                status: MatchmakingStatus::Waiting,
                creator_id: entity.creator_id,
                template_id: entity.template_id,
                metadata: entity.metadata,
                created_at: now,
                updated_at: now,
            };

            state.matchmaking.insert(id, created.clone());
            Ok(created)
        })
        .await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateMatchmakingEntity,
    ) -> Result<MatchmakingEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            let entity = state.matchmaking.get_mut(&id).ok_or_else(|| {
                RepositoryError::NotFound(format!("matchmaking {} not found", id))
            })?;

            if let Some(title) = update.title {
                entity.title = title;
            }
            if let Some(filled_seats) = update.filled_seats {
                if filled_seats < 0 {
                    return Err(RepositoryError::Validation(
                        "filled_seats cannot be negative".to_string(),
                    ));
                }
                if filled_seats > entity.total_seats {
                    return Err(RepositoryError::Validation(format!(
                        "filled_seats {} exceeds total_seats {}",
                        filled_seats, entity.total_seats
                    )));
                }
                entity.filled_seats = filled_seats;
            }
            if let Some(status) = update.status {
                entity.status = status;
            }
            if let Some(start_time) = update.start_time {
                entity.start_time = Some(start_time);
            }
            if let Some(metadata) = update.metadata {
                entity.metadata = Some(metadata);
            }
            entity.updated_at = Utc::now();

            Ok(entity.clone())
        })
        .await
    }

    async fn search(
        &self,
        filter: MatchmakingFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<MatchmakingEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let game = filter.game.map(|value| value.to_ascii_lowercase());
            let mode = filter.mode.map(|value| value.to_ascii_lowercase());

            let mut items: Vec<_> = state
                .matchmaking
                .values()
                .filter(|entity| {
                    game.as_ref()
                        .map(|value| entity.game.to_ascii_lowercase().contains(value))
                        .unwrap_or(true)
                })
                .filter(|entity| {
                    mode.as_ref()
                        .map(|value| {
                            entity
                                .mode
                                .as_ref()
                                .map(|mode_value| mode_value.to_ascii_lowercase().contains(value))
                                .unwrap_or(false)
                        })
                        .unwrap_or(true)
                })
                .filter(|entity| {
                    filter
                        .status
                        .map(|status| entity.status == status)
                        .unwrap_or(true)
                })
                .filter(|entity| {
                    filter
                        .creator_id
                        .map(|creator_id| entity.creator_id == creator_id)
                        .unwrap_or(true)
                })
                .filter(|entity| {
                    filter
                        .start_time_after
                        .map(|start_time_after| {
                            entity
                                .start_time
                                .map(|start_time| start_time >= start_time_after)
                                .unwrap_or(false)
                        })
                        .unwrap_or(true)
                })
                .filter(|entity| {
                    filter
                        .start_time_before
                        .map(|start_time_before| {
                            entity
                                .start_time
                                .map(|start_time| start_time <= start_time_before)
                                .unwrap_or(false)
                        })
                        .unwrap_or(true)
                })
                .filter(|entity| {
                    filter
                        .has_open_seats
                        .map(|has_open_seats| {
                            if has_open_seats {
                                entity.filled_seats < entity.total_seats
                            } else {
                                entity.filled_seats >= entity.total_seats
                            }
                        })
                        .unwrap_or(true)
                })
                .cloned()
                .collect();

            items.sort_by(|left, right| {
                right
                    .updated_at
                    .cmp(&left.updated_at)
                    .then(right.id.cmp(&left.id))
            });

            Ok(paginate_vec(items, pagination))
        })
        .await
    }

    async fn increment_seats(&self, id: i64) -> Result<i32, RepositoryError> {
        write_state(&self.storage, |state| {
            let entity = state.matchmaking.get_mut(&id).ok_or_else(|| {
                RepositoryError::NotFound(format!("matchmaking {} not found", id))
            })?;
            if entity.filled_seats >= entity.total_seats {
                return Err(RepositoryError::Validation(format!(
                    "matchmaking {} is already full ({}/{})",
                    id, entity.filled_seats, entity.total_seats
                )));
            }
            entity.filled_seats += 1;
            entity.updated_at = Utc::now();
            Ok(entity.filled_seats)
        })
        .await
    }

    async fn decrement_seats(&self, id: i64) -> Result<i32, RepositoryError> {
        write_state(&self.storage, |state| {
            let entity = state.matchmaking.get_mut(&id).ok_or_else(|| {
                RepositoryError::NotFound(format!("matchmaking {} not found", id))
            })?;
            if entity.filled_seats <= 0 {
                return Err(RepositoryError::Validation(format!(
                    "matchmaking {} has no participants to remove",
                    id
                )));
            }
            entity.filled_seats -= 1;
            entity.updated_at = Utc::now();
            Ok(entity.filled_seats)
        })
        .await
    }
}

fn normalize_matchmaking_template_text(raw: &str) -> String {
    raw.trim().to_string()
}

#[async_trait]
impl<S: ChatChannelStateStorage + 'static> MatchmakingTemplateRepository
    for StateBackedMatchmakingTemplateRepository<S>
{
    async fn find_by_id(
        &self,
        id: i64,
    ) -> Result<Option<MatchmakingTemplateEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            Ok(state.matchmaking_templates.get(&id).cloned())
        })
        .await
    }

    async fn create(
        &self,
        entity: NewMatchmakingTemplateEntity,
    ) -> Result<MatchmakingTemplateEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            let title = normalize_matchmaking_template_text(&entity.title);
            if title.is_empty() {
                return Err(RepositoryError::Validation(
                    "matchmaking template title cannot be empty".to_string(),
                ));
            }
            let game = normalize_matchmaking_template_text(&entity.game);
            if game.is_empty() {
                return Err(RepositoryError::Validation(
                    "matchmaking template game cannot be empty".to_string(),
                ));
            }
            if entity.total_seats < 1 {
                return Err(RepositoryError::Validation(
                    "matchmaking template total_seats must be greater than 0".to_string(),
                ));
            }

            let id = state.alloc_matchmaking_template_id();
            let now = Utc::now();
            let created = MatchmakingTemplateEntity {
                id,
                title,
                game,
                mode: entity.mode.and_then(|value| {
                    let normalized = normalize_matchmaking_template_text(&value);
                    if normalized.is_empty() {
                        None
                    } else {
                        Some(normalized)
                    }
                }),
                rank: entity.rank.and_then(|value| {
                    let normalized = normalize_matchmaking_template_text(&value);
                    if normalized.is_empty() {
                        None
                    } else {
                        Some(normalized)
                    }
                }),
                total_seats: entity.total_seats,
                enabled: entity.enabled,
                source_matchmaking_id: entity.source_matchmaking_id,
                metadata: entity.metadata,
                created_at: now,
                updated_at: now,
            };
            state.matchmaking_templates.insert(id, created.clone());
            Ok(created)
        })
        .await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateMatchmakingTemplateEntity,
    ) -> Result<MatchmakingTemplateEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            let entity = state
                .matchmaking_templates
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound(format!("template {} not found", id)))?;

            if let Some(title) = update.title {
                let normalized = normalize_matchmaking_template_text(&title);
                if normalized.is_empty() {
                    return Err(RepositoryError::Validation(
                        "matchmaking template title cannot be empty".to_string(),
                    ));
                }
                entity.title = normalized;
            }

            if let Some(game) = update.game {
                let normalized = normalize_matchmaking_template_text(&game);
                if normalized.is_empty() {
                    return Err(RepositoryError::Validation(
                        "matchmaking template game cannot be empty".to_string(),
                    ));
                }
                entity.game = normalized;
            }

            if let Some(mode) = update.mode {
                let normalized = normalize_matchmaking_template_text(&mode);
                entity.mode = if normalized.is_empty() {
                    None
                } else {
                    Some(normalized)
                };
            }

            if let Some(rank) = update.rank {
                let normalized = normalize_matchmaking_template_text(&rank);
                entity.rank = if normalized.is_empty() {
                    None
                } else {
                    Some(normalized)
                };
            }

            if let Some(total_seats) = update.total_seats {
                if total_seats < 1 {
                    return Err(RepositoryError::Validation(
                        "matchmaking template total_seats must be greater than 0".to_string(),
                    ));
                }
                entity.total_seats = total_seats;
            }

            if let Some(enabled) = update.enabled {
                entity.enabled = enabled;
            }

            if let Some(source_matchmaking_id) = update.source_matchmaking_id {
                entity.source_matchmaking_id = source_matchmaking_id;
            }

            if let Some(metadata) = update.metadata {
                entity.metadata = metadata;
            }

            entity.updated_at = Utc::now();
            Ok(entity.clone())
        })
        .await
    }

    async fn delete(&self, id: i64) -> Result<(), RepositoryError> {
        write_state(&self.storage, |state| {
            if state.matchmaking_templates.remove(&id).is_none() {
                return Err(RepositoryError::NotFound(format!(
                    "template {} not found",
                    id
                )));
            }
            Ok(())
        })
        .await
    }

    async fn list(
        &self,
        pagination: Pagination,
    ) -> Result<PagedResult<MatchmakingTemplateEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let mut items: Vec<_> = state.matchmaking_templates.values().cloned().collect();
            items.sort_by(|left, right| {
                right
                    .updated_at
                    .cmp(&left.updated_at)
                    .then(right.id.cmp(&left.id))
            });
            Ok(paginate_vec(items, pagination))
        })
        .await
    }
}

#[async_trait]
impl<S: ChatChannelStateStorage + 'static> ReportRepository for StateBackedReportRepository<S> {
    async fn find_by_id(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        id: i64,
    ) -> Result<Option<ReportEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            Ok(state
                .reports
                .get(&id)
                .filter(|report| report.tenant_id == tenant_id && report.app_id == app_id)
                .cloned())
        })
        .await
    }

    async fn create(&self, entity: NewReportEntity) -> Result<ReportEntity, RepositoryError> {
        self.create_or_get(entity).await.map(|(report, _)| report)
    }

    async fn create_or_get(
        &self,
        entity: NewReportEntity,
    ) -> Result<(ReportEntity, bool), RepositoryError> {
        write_state(&self.storage, |state| {
            if entity.app_id <= 0 {
                return Err(RepositoryError::Validation(
                    "app_id must be positive".to_string(),
                ));
            }
            if entity.idempotency_key.len() != 64
                || !entity
                    .idempotency_key
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(RepositoryError::Validation(
                    "idempotency_key must be a 64-character hexadecimal digest".to_string(),
                ));
            }
            if let Some(existing) = state.reports.values().find(|report| {
                report.tenant_id == entity.tenant_id
                    && report.app_id == entity.app_id
                    && report.reporter_user_id == entity.reporter_user_id
                    && report.idempotency_key == entity.idempotency_key
            }) {
                return Ok((existing.clone(), false));
            }

            let now = Utc::now();
            let id = state.alloc_report_id();
            let created = ReportEntity {
                id,
                tenant_id: entity.tenant_id,
                app_id: entity.app_id,
                reporter_user_id: entity.reporter_user_id,
                idempotency_key: entity.idempotency_key,
                target_type: entity.target_type,
                target_id: entity.target_id,
                reason: entity.reason,
                details: entity.details,
                status: ReportStatus::Open,
                reviewed_by: None,
                review_reason: None,
                reviewed_at: None,
                created_at: now,
                updated_at: now,
            };
            state.reports.insert(id, created.clone());
            Ok((created, true))
        })
        .await
    }

    async fn search(
        &self,
        tenant_id: Uuid,
        filter: ReportFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ReportEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let target_type = filter.target_type.map(|value| value.to_ascii_lowercase());
            let mut items: Vec<_> = state
                .reports
                .values()
                .filter(|report| report.tenant_id == tenant_id)
                .filter(|report| {
                    filter
                        .app_id
                        .map(|app_id| report.app_id == app_id)
                        .unwrap_or(true)
                })
                .filter(|report| {
                    filter
                        .status
                        .map(|status| report.status == status)
                        .unwrap_or(true)
                })
                .filter(|report| {
                    filter
                        .reporter_user_id
                        .map(|reporter_user_id| report.reporter_user_id == Some(reporter_user_id))
                        .unwrap_or(true)
                })
                .filter(|report| {
                    target_type
                        .as_ref()
                        .map(|target_type| report.target_type.to_ascii_lowercase() == *target_type)
                        .unwrap_or(true)
                })
                .cloned()
                .collect();

            items.sort_by(|left, right| {
                right
                    .created_at
                    .cmp(&left.created_at)
                    .then(right.id.cmp(&left.id))
            });

            Ok(paginate_vec(items, pagination))
        })
        .await
    }

    async fn update_status(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        id: i64,
        status: ReportStatus,
        reviewed_by: Option<String>,
        review_reason: Option<String>,
    ) -> Result<ReportEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            let report = state
                .reports
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound(format!("report {} not found", id)))?;

            if report.tenant_id != tenant_id || report.app_id != app_id {
                return Err(RepositoryError::NotFound(format!(
                    "report {} not found",
                    id
                )));
            }

            report.status = status;
            report.reviewed_by = reviewed_by;
            report.review_reason = review_reason;
            report.reviewed_at = Some(Utc::now());
            report.updated_at = Utc::now();
            Ok(report.clone())
        })
        .await
    }
}

fn normalize_moderation_keyword(keyword: &str) -> String {
    keyword.trim().to_ascii_lowercase()
}

#[async_trait]
impl<S: ChatChannelStateStorage + 'static> ModerationKeywordRepository
    for StateBackedModerationKeywordRepository<S>
{
    async fn list_by_tenant(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<ModerationKeywordEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let mut items: Vec<_> = state
                .moderation_keywords
                .values()
                .filter(|item| item.tenant_id == tenant_id)
                .cloned()
                .collect();
            items.sort_by(|left, right| {
                left.keyword
                    .cmp(&right.keyword)
                    .then(left.id.cmp(&right.id))
            });
            Ok(items)
        })
        .await
    }

    async fn create(
        &self,
        entity: NewModerationKeywordEntity,
    ) -> Result<ModerationKeywordEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            let normalized = normalize_moderation_keyword(&entity.keyword);
            if normalized.is_empty() {
                return Err(RepositoryError::Validation(
                    "moderation keyword cannot be empty".to_string(),
                ));
            }
            if state
                .moderation_keywords
                .values()
                .any(|item| item.tenant_id == entity.tenant_id && item.keyword == normalized)
            {
                return Err(RepositoryError::AlreadyExists(format!(
                    "moderation keyword '{}' already exists",
                    normalized
                )));
            }

            let now = Utc::now();
            let created = ModerationKeywordEntity {
                id: state.alloc_moderation_keyword_id(),
                tenant_id: entity.tenant_id,
                keyword: normalized,
                enabled: true,
                version: 1,
                created_at: now,
                updated_at: now,
            };
            state
                .moderation_keywords
                .insert(created.id, created.clone());
            Ok(created)
        })
        .await
    }

    async fn update(
        &self,
        tenant_id: Uuid,
        id: i64,
        update: UpdateModerationKeywordEntity,
    ) -> Result<ModerationKeywordEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            let next_keyword = if let Some(keyword) = update.keyword.as_ref() {
                let normalized = normalize_moderation_keyword(keyword);
                if normalized.is_empty() {
                    return Err(RepositoryError::Validation(
                        "moderation keyword cannot be empty".to_string(),
                    ));
                }
                if state.moderation_keywords.values().any(|item| {
                    item.tenant_id == tenant_id && item.id != id && item.keyword == normalized
                }) {
                    return Err(RepositoryError::AlreadyExists(format!(
                        "moderation keyword '{}' already exists",
                        normalized
                    )));
                }
                Some(normalized)
            } else {
                None
            };

            let keyword = state
                .moderation_keywords
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound(format!("keyword {} not found", id)))?;

            if keyword.tenant_id != tenant_id {
                return Err(RepositoryError::NotFound(format!(
                    "keyword {} not found",
                    id
                )));
            }

            if let Some(value) = next_keyword {
                keyword.keyword = value;
            }
            if let Some(enabled) = update.enabled {
                keyword.enabled = enabled;
            }
            keyword.version = keyword.version.saturating_add(1);
            keyword.updated_at = Utc::now();
            Ok(keyword.clone())
        })
        .await
    }

    async fn delete(&self, tenant_id: Uuid, id: i64) -> Result<(), RepositoryError> {
        write_state(&self.storage, |state| {
            let keyword = state
                .moderation_keywords
                .get(&id)
                .ok_or_else(|| RepositoryError::NotFound(format!("keyword {} not found", id)))?;
            if keyword.tenant_id != tenant_id {
                return Err(RepositoryError::NotFound(format!(
                    "keyword {} not found",
                    id
                )));
            }
            state.moderation_keywords.remove(&id);
            Ok(())
        })
        .await
    }
}

#[async_trait]
impl<S: ChatChannelStateStorage + 'static> MessageRepository for StateBackedMessageRepository<S> {
    async fn find_by_id(&self, id: Uuid) -> Result<Option<MessageEntity>, RepositoryError> {
        read_state(&self.storage, |state| Ok(state.messages.get(&id).cloned())).await
    }

    async fn create(&self, message: NewMessageEntity) -> Result<MessageEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            if state.messages.contains_key(&message.id) {
                return Err(RepositoryError::AlreadyExists(format!(
                    "message {} already exists",
                    message.id
                )));
            }
            let entity = MessageEntity {
                id: message.id,
                app_id: message.app_id,
                protocol_message_id: message.normalized_protocol_message_id(),
                sender_id: message.sender_id,
                message_type: message.message_type,
                target_type: message.target_type,
                target_id: message.target_id,
                content: message.content,
                metadata: message.metadata,
                created_at: Utc::now(),
            };
            state.messages.insert(entity.id, entity.clone());
            Ok(entity)
        })
        .await
    }

    async fn find_by_user(
        &self,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<MessageEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let user_id_str = user_id.to_string();
            let mut items: Vec<_> = state
                .messages
                .values()
                .filter(|message| {
                    message.sender_id == user_id
                        || (message.target_type.eq_ignore_ascii_case("user")
                            && message.target_id.as_deref() == Some(user_id_str.as_str()))
                })
                .cloned()
                .collect();
            items.sort_by(|left, right| {
                right
                    .created_at
                    .cmp(&left.created_at)
                    .then(right.id.cmp(&left.id))
            });
            Ok(paginate_vec(items, pagination))
        })
        .await
    }

    async fn find_latest_by_target(
        &self,
        target_type: &str,
        target_id: &str,
        limit: u32,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        if target_id.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let target_type = target_type.to_string();
        let target_id = target_id.to_string();
        let take_limit = limit as usize;
        read_state(&self.storage, |state| {
            let mut items: Vec<_> = state
                .messages
                .values()
                .filter(|message| {
                    message
                        .target_type
                        .eq_ignore_ascii_case(target_type.as_str())
                        && message.target_id.as_deref() == Some(target_id.as_str())
                })
                .cloned()
                .collect();
            items.sort_by(|left, right| {
                right
                    .created_at
                    .cmp(&left.created_at)
                    .then(right.id.cmp(&left.id))
            });
            items.truncate(take_limit);
            Ok(items)
        })
        .await
    }

    async fn find_latest_by_target_for_app(
        &self,
        app_id: i64,
        target_type: &str,
        target_id: &str,
        limit: u32,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        if target_id.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let target_type = target_type.to_string();
        let target_id = target_id.to_string();
        let take_limit = limit as usize;
        read_state(&self.storage, |state| {
            let mut items: Vec<_> = state
                .messages
                .values()
                .filter(|message| {
                    message.app_id == app_id
                        && message
                            .target_type
                            .eq_ignore_ascii_case(target_type.as_str())
                        && message.target_id.as_deref() == Some(target_id.as_str())
                })
                .cloned()
                .collect();
            items.sort_by(|left, right| {
                right
                    .created_at
                    .cmp(&left.created_at)
                    .then(right.id.cmp(&left.id))
            });
            items.truncate(take_limit);
            Ok(items)
        })
        .await
    }

    async fn mark_as_read(&self, _message_id: Uuid, _user_id: i64) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn find_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        let ids = protocol_message_ids
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        read_state(&self.storage, |state| {
            let mut items = state
                .messages
                .values()
                .filter(|message| {
                    message.app_id == app_id
                        && message
                            .protocol_message_id
                            .map(|id| ids.contains(&id))
                            .unwrap_or(false)
                })
                .cloned()
                .collect::<Vec<_>>();
            items.sort_by(|left, right| {
                right
                    .created_at
                    .cmp(&left.created_at)
                    .then(right.id.cmp(&left.id))
            });
            Ok(items)
        })
        .await
    }

    async fn delete_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
    ) -> Result<usize, RepositoryError> {
        let ids = protocol_message_ids
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        write_state(&self.storage, |state| {
            let before = state.messages.len();
            state.messages.retain(|_, message| {
                !(message.app_id == app_id
                    && message
                        .protocol_message_id
                        .map(|id| ids.contains(&id))
                        .unwrap_or(false))
            });
            Ok(before.saturating_sub(state.messages.len()))
        })
        .await
    }

    async fn delete_history(
        &self,
        scope: HistoryDeleteScope,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        write_state(&self.storage, |state| {
            let mut deleted = state
                .messages
                .values()
                .filter(|message| {
                    message.app_id == scope.app_id
                        && history_scope_matches(message, &scope)
                        && scope
                            .sender_id
                            .is_none_or(|sender_id| message.sender_id == sender_id)
                        && message
                            .protocol_message_id
                            .is_some_and(|id| id <= scope.max_protocol_message_id)
                        && scope
                            .min_timestamp
                            .is_none_or(|min| message.created_at.timestamp() >= min)
                        && scope
                            .max_timestamp
                            .is_none_or(|max| message.created_at.timestamp() <= max)
                })
                .cloned()
                .collect::<Vec<_>>();
            deleted.sort_by(|left, right| {
                right
                    .created_at
                    .cmp(&left.created_at)
                    .then(right.id.cmp(&left.id))
            });
            for message in &deleted {
                state.messages.remove(&message.id);
            }
            Ok(deleted)
        })
        .await
    }

    async fn merge_metadata_by_protocol_message_id(
        &self,
        app_id: i64,
        protocol_message_id: i32,
        metadata_patch: serde_json::Value,
    ) -> Result<usize, RepositoryError> {
        if protocol_message_id <= 0 {
            return Ok(0);
        }
        write_state(&self.storage, |state| {
            let mut updated = 0usize;
            for message in state.messages.values_mut() {
                if message.app_id == app_id
                    && message.protocol_message_id == Some(protocol_message_id)
                {
                    message.metadata = Some(
                        merge_message_metadata(message.metadata.take(), metadata_patch.clone())
                            .map_err(RepositoryError::Validation)?,
                    );
                    updated += 1;
                }
            }
            Ok(updated)
        })
        .await
    }

    async fn mark_contents_read_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
        user_id: i64,
        read_at: i64,
    ) -> Result<usize, RepositoryError> {
        let mut updated = 0usize;
        for protocol_message_id in protocol_message_ids.iter().copied().filter(|id| *id > 0) {
            updated += self
                .merge_metadata_by_protocol_message_id(
                    app_id,
                    protocol_message_id,
                    message_content_read_metadata_patch(user_id, read_at),
                )
                .await?;
        }
        Ok(updated)
    }

    async fn store_offline_message(&self, message: &OfflineMessage) -> Result<(), RepositoryError> {
        write_state(&self.storage, |state| {
            state.offline_messages.insert(message.id, message.clone());
            Ok(())
        })
        .await
    }

    async fn update_offline_message(
        &self,
        message: &OfflineMessage,
    ) -> Result<(), RepositoryError> {
        write_state(&self.storage, |state| {
            state.offline_messages.insert(message.id, message.clone());
            Ok(())
        })
        .await
    }

    async fn delete_offline_message(&self, message_id: Uuid) -> Result<(), RepositoryError> {
        write_state(&self.storage, |state| {
            state.offline_messages.remove(&message_id);
            Ok(())
        })
        .await
    }

    async fn load_all_offline_messages(&self) -> Result<Vec<OfflineMessage>, RepositoryError> {
        read_state(&self.storage, |state| {
            let mut messages: Vec<_> = state.offline_messages.values().cloned().collect();
            messages.sort_by(|left, right| left.queued_at.cmp(&right.queued_at));
            Ok(messages)
        })
        .await
    }

    async fn load_user_offline_messages(
        &self,
        user_id: i64,
    ) -> Result<Vec<OfflineMessage>, RepositoryError> {
        read_state(&self.storage, |state| {
            let mut messages: Vec<_> = state
                .offline_messages
                .values()
                .filter(|message| message.target_user_id == user_id)
                .cloned()
                .collect();
            messages.sort_by(|left, right| left.queued_at.cmp(&right.queued_at));
            Ok(messages)
        })
        .await
    }
}

fn history_scope_matches(message: &MessageEntity, scope: &HistoryDeleteScope) -> bool {
    if !message.target_type.eq_ignore_ascii_case(&scope.target_type) {
        return false;
    }
    if !scope.target_type.eq_ignore_ascii_case("user") {
        return message.target_id.as_deref() == Some(scope.target_id.as_str());
    }
    let Some(participant_id) = scope.participant_user_id else {
        return false;
    };
    let Ok(peer_id) = scope.target_id.parse::<i64>() else {
        return false;
    };
    (message.sender_id == participant_id
        && message.target_id.as_deref() == Some(scope.target_id.as_str()))
        || (message.sender_id == peer_id
            && message.target_id.as_deref() == Some(participant_id.to_string().as_str()))
}

#[async_trait]
impl<S: ChatChannelStateStorage + 'static> AdminLogRepository for StateBackedAdminLogRepository<S> {
    async fn create(
        &self,
        event: NewAdminLogEventEntity,
    ) -> Result<AdminLogEventEntity, RepositoryError> {
        write_state(&self.storage, |state| {
            let now = Utc::now();
            let id = state.alloc_admin_log_id();
            let created = AdminLogEventEntity {
                id,
                peer_id: event.peer_id,
                peer_type: event.peer_type,
                admin_id: event.admin_id,
                action: event.action,
                action_data: event.action_data,
                created_at: now,
            };
            state.admin_logs.insert(id, created.clone());
            Ok(created)
        })
        .await
    }

    async fn list_by_peer(
        &self,
        peer_id: i64,
        peer_type: &str,
        pagination: Pagination,
    ) -> Result<PagedResult<AdminLogEventEntity>, RepositoryError> {
        read_state(&self.storage, |state| {
            let mut items: Vec<_> = state
                .admin_logs
                .values()
                .filter(|log| log.peer_id == peer_id && log.peer_type == peer_type)
                .cloned()
                .collect();

            items.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));

            Ok(paginate_vec(items, pagination))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::RwLock;

    struct InMemoryStateStorage {
        state: RwLock<PersistedChatChannelState>,
    }

    impl InMemoryStateStorage {
        fn new() -> Self {
            Self {
                state: RwLock::new(PersistedChatChannelState::default()),
            }
        }
    }

    #[async_trait]
    impl ChatChannelStateStorage for InMemoryStateStorage {
        async fn load_state(&self) -> Result<PersistedChatChannelState, RepositoryError> {
            Ok(self.state.read().await.clone())
        }

        async fn save_state(
            &self,
            state: &PersistedChatChannelState,
        ) -> Result<(), RepositoryError> {
            *self.state.write().await = state.clone();
            Ok(())
        }
    }

    #[tokio::test]
    async fn state_backed_message_repository_supports_create_and_find_by_user() {
        let storage = Arc::new(InMemoryStateStorage::new());
        let repo = StateBackedMessageRepository::new(storage);

        let app_id = 1_i64;
        let user_a = 1001i64;
        let user_b = 1002i64;

        let message_a = NewMessageEntity {
            id: Uuid::new_v4(),
            app_id,
            protocol_message_id: None,
            sender_id: user_a,
            message_type: "notification".to_string(),
            target_type: "user".to_string(),
            target_id: Some(user_b.to_string()),
            content: "msg-a".to_string(),
            metadata: None,
        };
        let created_a = repo.create(message_a).await.expect("create message_a");

        tokio::time::sleep(Duration::from_millis(2)).await;

        let message_b = NewMessageEntity {
            id: Uuid::new_v4(),
            app_id,
            protocol_message_id: None,
            sender_id: user_b,
            message_type: "notification".to_string(),
            target_type: "user".to_string(),
            target_id: Some(user_a.to_string()),
            content: "msg-b".to_string(),
            metadata: None,
        };
        let created_b = repo.create(message_b).await.expect("create message_b");

        let by_id = repo
            .find_by_id(created_a.id)
            .await
            .expect("find by id")
            .expect("message exists");
        assert_eq!(by_id.id, created_a.id);
        assert_eq!(by_id.content, "msg-a");

        let page = repo
            .find_by_user(user_a, Pagination::new(1, 20))
            .await
            .expect("find by user");
        assert_eq!(page.total, 2);
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].id, created_b.id);
        assert_eq!(page.items[1].id, created_a.id);
    }

    #[tokio::test]
    async fn state_backed_message_repository_supports_offline_crud() {
        let storage = Arc::new(InMemoryStateStorage::new());
        let repo = StateBackedMessageRepository::new(storage);

        let target_user = 1003i64;

        let mut offline_a = OfflineMessage::new(
            crate::messaging::models::Message {
                id: Uuid::new_v4(),
                message_type: crate::messaging::models::MessageType::Notification,
                sender: None,
                target: crate::messaging::models::MessageTarget::User(target_user),
                content: "offline-a".to_string(),
                timestamp: Utc::now(),
                required_permissions: Vec::new(),
            },
            target_user,
        );
        offline_a.metadata.insert("k".to_string(), "v1".to_string());
        repo.store_offline_message(&offline_a)
            .await
            .expect("store offline_a");

        tokio::time::sleep(Duration::from_millis(2)).await;

        let offline_b = OfflineMessage::new(
            crate::messaging::models::Message {
                id: Uuid::new_v4(),
                message_type: crate::messaging::models::MessageType::Notification,
                sender: None,
                target: crate::messaging::models::MessageTarget::User(target_user),
                content: "offline-b".to_string(),
                timestamp: Utc::now(),
                required_permissions: Vec::new(),
            },
            target_user,
        );
        repo.store_offline_message(&offline_b)
            .await
            .expect("store offline_b");

        offline_a.metadata.insert("k".to_string(), "v2".to_string());
        repo.update_offline_message(&offline_a)
            .await
            .expect("update offline_a");

        let user_messages = repo
            .load_user_offline_messages(target_user)
            .await
            .expect("load user messages");
        assert_eq!(user_messages.len(), 2);
        assert_eq!(
            user_messages[0].metadata.get("k").map(String::as_str),
            Some("v2")
        );

        repo.delete_offline_message(offline_b.id)
            .await
            .expect("delete offline_b");

        let all = repo
            .load_all_offline_messages()
            .await
            .expect("load all offline messages");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, offline_a.id);
    }

    #[tokio::test]
    async fn state_backed_matchmaking_template_repository_supports_crud() {
        let storage = Arc::new(InMemoryStateStorage::new());
        let repo = StateBackedMatchmakingTemplateRepository::new(storage);

        let created = repo
            .create(NewMatchmakingTemplateEntity {
                title: "Ranked 5v5".to_string(),
                game: "MOBA".to_string(),
                mode: Some("5v5".to_string()),
                rank: Some("diamond".to_string()),
                total_seats: 10,
                enabled: true,
                source_matchmaking_id: Some(42),
                metadata: Some(serde_json::json!({ "region": "asia" })),
            })
            .await
            .expect("create template");
        assert_eq!(created.title, "Ranked 5v5");
        assert_eq!(created.total_seats, 10);
        assert_eq!(created.source_matchmaking_id, Some(42));

        let updated = repo
            .update(
                created.id,
                UpdateMatchmakingTemplateEntity {
                    title: Some("Ranked 3v3".to_string()),
                    game: Some("Arena".to_string()),
                    mode: Some("3v3".to_string()),
                    rank: Some("master".to_string()),
                    total_seats: Some(6),
                    enabled: Some(false),
                    source_matchmaking_id: Some(None),
                    metadata: Some(Some(serde_json::json!({ "region": "eu" }))),
                },
            )
            .await
            .expect("update template");
        assert_eq!(updated.title, "Ranked 3v3");
        assert_eq!(updated.game, "Arena");
        assert_eq!(updated.total_seats, 6);
        assert!(!updated.enabled);
        assert!(updated.source_matchmaking_id.is_none());

        let listed = repo
            .list(Pagination::new(1, 20))
            .await
            .expect("list templates");
        assert_eq!(listed.total, 1);
        assert_eq!(listed.items[0].id, created.id);

        repo.delete(created.id).await.expect("delete template");
        let listed_after_delete = repo
            .list(Pagination::new(1, 20))
            .await
            .expect("list templates after delete");
        assert_eq!(listed_after_delete.total, 0);
    }

    #[tokio::test]
    async fn state_backed_matchmaking_template_repository_validates_payload() {
        let storage = Arc::new(InMemoryStateStorage::new());
        let repo = StateBackedMatchmakingTemplateRepository::new(storage);

        let invalid = repo
            .create(NewMatchmakingTemplateEntity {
                title: " ".to_string(),
                game: " ".to_string(),
                mode: None,
                rank: None,
                total_seats: 0,
                enabled: true,
                source_matchmaking_id: None,
                metadata: None,
            })
            .await;
        assert!(matches!(invalid, Err(RepositoryError::Validation(_))));
    }

    #[tokio::test]
    async fn state_backed_report_repository_supports_create_and_search_by_tenant() {
        let storage = Arc::new(InMemoryStateStorage::new());
        let repo = StateBackedReportRepository::new(storage);

        let tenant_a = Uuid::new_v4();
        let tenant_b = Uuid::new_v4();

        let report_a = repo
            .create(NewReportEntity {
                tenant_id: tenant_a,
                app_id: 1,
                reporter_user_id: Some(1001),
                idempotency_key: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    .to_string(),
                target_type: "Message".to_string(),
                target_id: Some("msg-1".to_string()),
                reason: Some("spam".to_string()),
                details: Some(serde_json::json!({ "severity": "high" })),
            })
            .await
            .expect("create report_a");

        tokio::time::sleep(Duration::from_millis(2)).await;

        let report_b = repo
            .create(NewReportEntity {
                tenant_id: tenant_a,
                app_id: 1,
                reporter_user_id: Some(1002),
                idempotency_key: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                    .to_string(),
                target_type: "channel".to_string(),
                target_id: Some("chan-1".to_string()),
                reason: Some("abuse".to_string()),
                details: None,
            })
            .await
            .expect("create report_b");

        repo.create(NewReportEntity {
            tenant_id: tenant_b,
            app_id: 1,
            reporter_user_id: Some(2001),
            idempotency_key: "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
                .to_string(),
            target_type: "message".to_string(),
            target_id: Some("msg-2".to_string()),
            reason: Some("other-tenant".to_string()),
            details: None,
        })
        .await
        .expect("create report for tenant_b");

        let tenant_a_page = repo
            .search(tenant_a, ReportFilter::default(), Pagination::new(1, 20))
            .await
            .expect("search tenant_a");
        assert_eq!(tenant_a_page.total, 2);
        assert_eq!(tenant_a_page.items.len(), 2);
        assert_eq!(tenant_a_page.items[0].id, report_b.id);
        assert_eq!(tenant_a_page.items[1].id, report_a.id);

        let target_filtered = repo
            .search(
                tenant_a,
                ReportFilter {
                    target_type: Some("message".to_string()),
                    ..Default::default()
                },
                Pagination::new(1, 20),
            )
            .await
            .expect("search by target_type");
        assert_eq!(target_filtered.total, 1);
        assert_eq!(target_filtered.items[0].id, report_a.id);

        let reporter_filtered = repo
            .search(
                tenant_a,
                ReportFilter {
                    reporter_user_id: Some(1002),
                    ..Default::default()
                },
                Pagination::new(1, 20),
            )
            .await
            .expect("search by reporter_user_id");
        assert_eq!(reporter_filtered.total, 1);
        assert_eq!(reporter_filtered.items[0].id, report_b.id);
    }

    #[tokio::test]
    async fn state_backed_report_repository_supports_status_updates() {
        let storage = Arc::new(InMemoryStateStorage::new());
        let repo = StateBackedReportRepository::new(storage);

        let tenant_id = Uuid::new_v4();
        let other_tenant_id = Uuid::new_v4();

        let created = repo
            .create(NewReportEntity {
                tenant_id,
                app_id: 1,
                reporter_user_id: Some(3001),
                idempotency_key: "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"
                    .to_string(),
                target_type: "message".to_string(),
                target_id: Some("msg-9".to_string()),
                reason: Some("contains abuse".to_string()),
                details: None,
            })
            .await
            .expect("create report");

        let resolved = repo
            .update_status(
                tenant_id,
                1,
                created.id,
                ReportStatus::Resolved,
                Some("admin-user".to_string()),
                Some("verified".to_string()),
            )
            .await
            .expect("resolve report");
        assert_eq!(resolved.status, ReportStatus::Resolved);
        assert_eq!(resolved.reviewed_by.as_deref(), Some("admin-user"));
        assert_eq!(resolved.review_reason.as_deref(), Some("verified"));
        assert!(resolved.reviewed_at.is_some());

        let status_filtered = repo
            .search(
                tenant_id,
                ReportFilter {
                    status: Some(ReportStatus::Resolved),
                    ..Default::default()
                },
                Pagination::new(1, 20),
            )
            .await
            .expect("search resolved");
        assert_eq!(status_filtered.total, 1);
        assert_eq!(status_filtered.items[0].id, created.id);

        let found = repo
            .find_by_id(tenant_id, 1, created.id)
            .await
            .expect("find report by id")
            .expect("report should exist");
        assert_eq!(found.status, ReportStatus::Resolved);

        let wrong_tenant_result = repo
            .update_status(
                other_tenant_id,
                1,
                created.id,
                ReportStatus::Rejected,
                Some("other-admin".to_string()),
                Some("wrong-tenant".to_string()),
            )
            .await;
        assert!(matches!(
            wrong_tenant_result,
            Err(RepositoryError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn state_backed_report_repository_deduplicates_only_within_verified_scope() {
        let storage = Arc::new(InMemoryStateStorage::new());
        let repo = StateBackedReportRepository::new(storage);
        let tenant_id = Uuid::new_v4();

        let make = |app_id| NewReportEntity {
            tenant_id,
            app_id,
            reporter_user_id: Some(77),
            idempotency_key: "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"
                .to_string(),
            target_type: "user".to_string(),
            target_id: Some("88".to_string()),
            reason: Some("spam".to_string()),
            details: None,
        };

        let (first, first_created) = repo.create_or_get(make(10)).await.expect("first report");
        let (replayed, replay_created) =
            repo.create_or_get(make(10)).await.expect("replayed report");
        let (other_app, other_app_created) = repo
            .create_or_get(make(11))
            .await
            .expect("other app report");

        assert!(first_created);
        assert!(!replay_created);
        assert_eq!(first.id, replayed.id);
        assert!(other_app_created);
        assert_ne!(first.id, other_app.id);
        assert_eq!(other_app.app_id, 11);
    }

    #[tokio::test]
    async fn state_backed_moderation_keyword_repository_supports_crud() {
        let storage = Arc::new(InMemoryStateStorage::new());
        let repo = StateBackedModerationKeywordRepository::new(storage);

        let tenant_id = Uuid::new_v4();

        let created = repo
            .create(NewModerationKeywordEntity {
                tenant_id,
                keyword: " SpamWord ".to_string(),
            })
            .await
            .expect("create moderation keyword");
        assert_eq!(created.keyword, "spamword");
        assert!(created.enabled);
        assert_eq!(created.version, 1);

        let updated = repo
            .update(
                tenant_id,
                created.id,
                UpdateModerationKeywordEntity {
                    keyword: Some("spam-word-2".to_string()),
                    enabled: Some(false),
                },
            )
            .await
            .expect("update moderation keyword");
        assert_eq!(updated.keyword, "spam-word-2");
        assert!(!updated.enabled);
        assert_eq!(updated.version, 2);

        let listed = repo
            .list_by_tenant(tenant_id)
            .await
            .expect("list moderation keywords");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, created.id);

        repo.delete(tenant_id, created.id)
            .await
            .expect("delete moderation keyword");
        let listed_after_delete = repo
            .list_by_tenant(tenant_id)
            .await
            .expect("list moderation keywords after delete");
        assert!(listed_after_delete.is_empty());
    }

    #[tokio::test]
    async fn state_backed_moderation_keyword_repository_rejects_duplicates() {
        let storage = Arc::new(InMemoryStateStorage::new());
        let repo = StateBackedModerationKeywordRepository::new(storage);
        let tenant_id = Uuid::new_v4();

        repo.create(NewModerationKeywordEntity {
            tenant_id,
            keyword: "abuse".to_string(),
        })
        .await
        .expect("create keyword");

        let duplicate = repo
            .create(NewModerationKeywordEntity {
                tenant_id,
                keyword: " ABUSE ".to_string(),
            })
            .await;
        assert!(matches!(duplicate, Err(RepositoryError::AlreadyExists(_))));
    }
}
