#![allow(dead_code)]

//! Chat/Channel/组局 Repository Trait 定义
//!
//! 对应设计文档 §5-§8 的持久化抽象接口

use async_trait::async_trait;
use std::time::Duration;
use uuid::Uuid;

use super::chat_channel_entities::*;
use super::error::RepositoryError;
use super::traits::{PagedResult, Pagination};

// ============================================================================
// Chat Repository
// ============================================================================

const DEFAULT_CHAT_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured chat repository slow-query threshold.
///
/// `CHAT_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid values fall back
/// to the default so observability remains enabled.
pub(crate) fn chat_repository_slow_query_threshold() -> Option<Duration> {
    chat_repository_slow_query_threshold_from_env_value(
        std::env::var("CHAT_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn chat_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_CHAT_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn chat_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_chat_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !chat_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "chat";
    let elapsed_ms = elapsed.as_millis() as u64;
    let threshold_ms = threshold.unwrap_or_default().as_millis() as u64;
    tracing::warn!(
        target: "repository_slow_query",
        backend,
        repository,
        op_name,
        elapsed_ms,
        threshold_ms,
        "repository slow query"
    );
}

/// 群聊查询过滤器
#[derive(Debug, Clone, Default)]
pub struct ChatFilter {
    pub chat_type: Option<ChatType>,
    pub creator_id: Option<i64>,
}

/// 群聊 Repository Trait
#[async_trait]
pub trait ChatRepository: Send + Sync {
    /// 根据 ID 查找群聊
    async fn find_by_id(&self, id: i64) -> Result<Option<ChatEntity>, RepositoryError>;

    /// 创建群聊
    async fn create(&self, chat: NewChatEntity) -> Result<ChatEntity, RepositoryError>;

    /// 更新群聊
    async fn update(
        &self,
        id: i64,
        update: UpdateChatEntity,
    ) -> Result<ChatEntity, RepositoryError>;

    /// 软删除群聊
    async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError>;

    /// Finds an active chat within an explicit application scope.
    ///
    /// RPC paths must use this method rather than the legacy default-app
    /// lookup, otherwise a multi-tenant request can read another app's chat.
    async fn find_by_id_for_app(
        &self,
        _app_id: i64,
        _id: i64,
    ) -> Result<Option<ChatEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "chat repository does not support explicit app-scoped lookup".to_string(),
        ))
    }

    /// Creates a chat in an explicit application scope.
    async fn create_for_app(
        &self,
        _app_id: i64,
        _chat: NewChatEntity,
    ) -> Result<ChatEntity, RepositoryError> {
        Err(RepositoryError::Configuration(
            "chat repository does not support explicit app-scoped creation".to_string(),
        ))
    }

    /// Updates an active chat in an explicit application scope.
    async fn update_for_app(
        &self,
        _app_id: i64,
        _id: i64,
        _update: UpdateChatEntity,
    ) -> Result<ChatEntity, RepositoryError> {
        Err(RepositoryError::Configuration(
            "chat repository does not support explicit app-scoped updates".to_string(),
        ))
    }

    /// Soft-deletes an active chat in an explicit application scope.
    async fn soft_delete_for_app(&self, _app_id: i64, _id: i64) -> Result<(), RepositoryError> {
        Err(RepositoryError::Configuration(
            "chat repository does not support explicit app-scoped deletion".to_string(),
        ))
    }

    /// 获取用户参与的所有群聊
    async fn list_by_user(&self, user_id: i64) -> Result<Vec<ChatEntity>, RepositoryError>;

    /// 在指定 app 域内获取用户参与的所有群聊。
    ///
    /// RPC 入口必须使用此方法，避免 Repository 隐式回退到进程默认 app。
    /// 实现未提供原生 app scope 时显式失败，不能返回跨租户数据。
    async fn list_by_user_for_app(
        &self,
        _app_id: i64,
        _user_id: i64,
    ) -> Result<Vec<ChatEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "chat repository does not support explicit app-scoped member lookup".to_string(),
        ))
    }

    /// 搜索群聊（管理后台）
    async fn search(
        &self,
        query: &str,
        filter: ChatFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatEntity>, RepositoryError>;

    /// 递增群聊 pts 并返回新值
    async fn increment_pts(&self, chat_id: i64) -> Result<i64, RepositoryError>;

    /// 更新参与者计数
    async fn update_participant_count(
        &self,
        chat_id: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError>;

    /// Updates an active chat participant count in an explicit application scope.
    async fn update_participant_count_for_app(
        &self,
        _app_id: i64,
        _chat_id: i64,
        _delta: i32,
    ) -> Result<i32, RepositoryError> {
        Err(RepositoryError::Configuration(
            "chat repository does not support explicit app-scoped participant count updates"
                .to_string(),
        ))
    }
}

// ============================================================================
// Chat Participant Repository
// ============================================================================

const DEFAULT_CHAT_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured chat participant repository slow-query threshold.
///
/// `CHAT_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid
/// values fall back to the default so observability remains enabled.
pub(crate) fn chat_participant_repository_slow_query_threshold() -> Option<Duration> {
    chat_participant_repository_slow_query_threshold_from_env_value(
        std::env::var("CHAT_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn chat_participant_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_CHAT_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn chat_participant_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_chat_participant_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !chat_participant_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "chat_participant";
    let elapsed_ms = elapsed.as_millis() as u64;
    let threshold_ms = threshold.unwrap_or_default().as_millis() as u64;
    tracing::warn!(
        target: "repository_slow_query",
        backend,
        repository,
        op_name,
        elapsed_ms,
        threshold_ms,
        "repository slow query"
    );
}

/// 群成员 Repository Trait
#[async_trait]
pub trait ChatParticipantRepository: Send + Sync {
    /// 添加成员
    async fn add(
        &self,
        participant: NewChatParticipantEntity,
    ) -> Result<ChatParticipantEntity, RepositoryError>;

    /// Adds a member within an explicit application scope.
    ///
    /// New RPC paths must use this method instead of `add`; implementations
    /// that cannot prove the app boundary fail closed.
    async fn add_for_app(
        &self,
        _app_id: i64,
        _participant: NewChatParticipantEntity,
    ) -> Result<ChatParticipantEntity, RepositoryError> {
        Err(RepositoryError::Configuration(
            "chat participant repository does not support explicit app-scoped creation".to_string(),
        ))
    }

    /// 移除成员
    async fn remove(&self, chat_id: i64, user_id: i64) -> Result<(), RepositoryError>;

    /// Removes a member within an explicit application scope.
    async fn remove_for_app(
        &self,
        _app_id: i64,
        _chat_id: i64,
        _user_id: i64,
    ) -> Result<(), RepositoryError> {
        Err(RepositoryError::Configuration(
            "chat participant repository does not support explicit app-scoped removal".to_string(),
        ))
    }

    /// 查询群成员
    async fn get(
        &self,
        chat_id: i64,
        user_id: i64,
    ) -> Result<Option<ChatParticipantEntity>, RepositoryError>;

    /// Retrieves a member within an explicit application scope.
    async fn get_for_app(
        &self,
        _app_id: i64,
        _chat_id: i64,
        _user_id: i64,
    ) -> Result<Option<ChatParticipantEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "chat participant repository does not support explicit app-scoped lookup".to_string(),
        ))
    }

    /// 列出群所有成员
    async fn list_by_chat(
        &self,
        chat_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatParticipantEntity>, RepositoryError>;

    /// 在指定 app 域内列出群成员。
    ///
    /// 需要从 RPC context 传入 app_id 的读取必须使用此接口，避免隐式
    /// 默认 app 读取泄漏其他租户成员关系。
    async fn list_by_chat_for_app(
        &self,
        _app_id: i64,
        _chat_id: i64,
        _pagination: Pagination,
    ) -> Result<PagedResult<ChatParticipantEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "chat participant repository does not support explicit app-scoped lookup".to_string(),
        ))
    }

    /// 获取群成员总数
    async fn count(&self, chat_id: i64) -> Result<i64, RepositoryError>;

    /// 更新成员角色/权限
    async fn update_role(
        &self,
        chat_id: i64,
        user_id: i64,
        role: ParticipantRole,
        admin_rights: i64,
    ) -> Result<(), RepositoryError>;

    /// Updates a member role within an explicit application scope.
    async fn update_role_for_app(
        &self,
        _app_id: i64,
        _chat_id: i64,
        _user_id: i64,
        _role: ParticipantRole,
        _admin_rights: i64,
    ) -> Result<(), RepositoryError> {
        Err(RepositoryError::Configuration(
            "chat participant repository does not support explicit app-scoped role updates"
                .to_string(),
        ))
    }

    /// 检查用户是否为群成员
    async fn is_member(&self, chat_id: i64, user_id: i64) -> Result<bool, RepositoryError>;

    /// Checks membership within an explicit application scope.
    async fn is_member_for_app(
        &self,
        _app_id: i64,
        _chat_id: i64,
        _user_id: i64,
    ) -> Result<bool, RepositoryError> {
        Err(RepositoryError::Configuration(
            "chat participant repository does not support explicit app-scoped membership checks"
                .to_string(),
        ))
    }
}

// ============================================================================
// Contact Repository
// ============================================================================

const DEFAULT_CONTACT_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured contact repository slow-query threshold.
///
/// `CONTACT_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid values fall
/// back to the default so contact-domain observability remains enabled.
pub(crate) fn contact_repository_slow_query_threshold() -> Option<Duration> {
    contact_repository_slow_query_threshold_from_env_value(
        std::env::var("CONTACT_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn contact_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_CONTACT_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn contact_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_contact_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !contact_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "contact";
    let elapsed_ms = elapsed.as_millis() as u64;
    let threshold_ms = threshold.unwrap_or_default().as_millis() as u64;
    tracing::warn!(
        target: "repository_slow_query",
        backend,
        repository,
        op_name,
        elapsed_ms,
        threshold_ms,
        "repository slow query"
    );
}

/// 联系人关系 Repository Trait
#[async_trait]
pub trait ContactRepository: Send + Sync {
    /// 批量导入联系人（幂等），返回成功写入/已存在的联系人 user_id（升序、去重）
    async fn add_contacts(
        &self,
        user_id: i64,
        contact_user_ids: Vec<i64>,
    ) -> Result<Vec<i64>, RepositoryError>;

    /// 获取用户联系人 user_id 列表（升序）
    async fn get_contacts(&self, user_id: i64) -> Result<Vec<i64>, RepositoryError>;

    /// 批量删除联系人（幂等）
    async fn remove_contacts(
        &self,
        user_id: i64,
        contact_user_ids: Vec<i64>,
    ) -> Result<(), RepositoryError>;

    /// 判断是否存在联系人关系
    async fn has_contact(
        &self,
        user_id: i64,
        contact_user_id: i64,
    ) -> Result<bool, RepositoryError>;

    /// 批量拉黑（幂等），返回成功写入/已存在的被拉黑 user_id（升序、去重）
    async fn block_users(
        &self,
        user_id: i64,
        blocked_user_ids: Vec<i64>,
    ) -> Result<Vec<i64>, RepositoryError>;

    /// 批量取消拉黑（幂等）
    async fn unblock_users(
        &self,
        user_id: i64,
        blocked_user_ids: Vec<i64>,
    ) -> Result<(), RepositoryError>;

    /// 获取用户拉黑列表 user_id（升序）
    async fn get_blocked_users(&self, user_id: i64) -> Result<Vec<i64>, RepositoryError>;

    /// 判断 user_id 是否拉黑 blocked_user_id
    async fn is_blocked(&self, user_id: i64, blocked_user_id: i64)
        -> Result<bool, RepositoryError>;

    /// 设置隐私规则（按 key 全量覆盖）
    async fn set_privacy_rules(
        &self,
        user_id: i64,
        privacy_key: String,
        rules: Vec<PrivacyRuleEntity>,
    ) -> Result<(), RepositoryError>;

    /// 读取隐私规则
    async fn get_privacy_rules(
        &self,
        user_id: i64,
        privacy_key: &str,
    ) -> Result<Vec<PrivacyRuleEntity>, RepositoryError>;
}

// ============================================================================
// Feed Interaction Repository
// ============================================================================

const DEFAULT_FEED_INTERACTION_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured feed interaction repository slow-query threshold.
///
/// `FEED_INTERACTION_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid
/// values fall back to the default so observability remains enabled.
pub(crate) fn feed_interaction_repository_slow_query_threshold() -> Option<Duration> {
    feed_interaction_repository_slow_query_threshold_from_env_value(
        std::env::var("FEED_INTERACTION_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn feed_interaction_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_FEED_INTERACTION_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn feed_interaction_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_feed_interaction_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !feed_interaction_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "feed_interaction";
    let elapsed_ms = elapsed.as_millis() as u64;
    let threshold_ms = threshold.unwrap_or_default().as_millis() as u64;
    tracing::warn!(
        backend,
        repository,
        op_name,
        elapsed_ms,
        threshold_ms,
        "repository slow query"
    );
}

/// 资讯流互动仓储（基于 feed_id 聚合，频道消息仅做引用映射）
#[async_trait]
pub trait FeedInteractionRepository: Send + Sync {
    /// 绑定频道消息到 feed_id（支持转发保留 source 引用）
    async fn bind_message_feed(
        &self,
        channel_id: i64,
        message_id: i64,
        feed_id: String,
        source_channel_id: Option<i64>,
        source_message_id: Option<i64>,
    ) -> Result<FeedMessageRefEntity, RepositoryError>;

    /// 查询频道消息对应的 feed 引用
    async fn get_message_feed(
        &self,
        channel_id: i64,
        message_id: i64,
    ) -> Result<Option<FeedMessageRefEntity>, RepositoryError>;

    /// 分页查询 Feed 消息引用索引，用于管理后台内容运营基线。
    async fn list_message_feeds(
        &self,
        feed_id: Option<String>,
        pagination: Pagination,
    ) -> Result<PagedResult<FeedMessageRefEntity>, RepositoryError>;

    /// 查询帖子互动状态（收藏/分享）
    async fn get_post_interaction(
        &self,
        feed_id: &str,
        user_id: Option<i64>,
    ) -> Result<FeedPostInteractionEntity, RepositoryError>;

    /// 设置帖子收藏状态（幂等）
    async fn set_post_favorite(
        &self,
        user_id: i64,
        feed_id: &str,
        favorited: bool,
    ) -> Result<FeedPostInteractionEntity, RepositoryError>;

    /// 创建帖子分享记录
    async fn create_post_share(
        &self,
        user_id: i64,
        feed_id: &str,
        target: Option<String>,
    ) -> Result<FeedShareEntity, RepositoryError>;

    /// 查询作者关注状态
    async fn get_author_follow_state(
        &self,
        author_id: i64,
        user_id: Option<i64>,
    ) -> Result<FeedAuthorFollowStateEntity, RepositoryError>;

    /// 设置作者关注状态（幂等）
    async fn set_author_follow(
        &self,
        user_id: i64,
        author_id: i64,
        followed: bool,
    ) -> Result<FeedAuthorFollowStateEntity, RepositoryError>;
}

// ============================================================================
// Channel Repository
// ============================================================================

const DEFAULT_CHANNEL_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured channel repository slow-query threshold.
///
/// `CHANNEL_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid values fall
/// back to the default so observability remains enabled.
pub(crate) fn channel_repository_slow_query_threshold() -> Option<Duration> {
    channel_repository_slow_query_threshold_from_env_value(
        std::env::var("CHANNEL_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn channel_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_CHANNEL_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn channel_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_channel_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !channel_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "channel";
    let elapsed_ms = elapsed.as_millis() as u64;
    let threshold_ms = threshold.unwrap_or_default().as_millis() as u64;
    tracing::warn!(
        target: "repository_slow_query",
        backend,
        repository,
        op_name,
        elapsed_ms,
        threshold_ms,
        "repository slow query"
    );
}

/// 频道/超大群 查询过滤器
#[derive(Debug, Clone, Default)]
pub struct ChannelFilter {
    pub channel_type: Option<ChannelType>,
    pub username: Option<String>,
    pub creator_id: Option<i64>,
    pub forum_enabled: Option<bool>,
}

/// 频道/超大群 Repository Trait
#[async_trait]
pub trait ChannelRepository: Send + Sync {
    /// 根据 ID 查找频道
    async fn find_by_id(&self, id: i64) -> Result<Option<ChannelEntity>, RepositoryError>;

    /// Finds a channel within an explicit application scope.
    ///
    /// RPC paths that carry an app ID must use this method instead of the
    /// legacy default-app lookup. Backends without a native scope predicate
    /// fail closed rather than authorizing a same-ID channel from another app.
    async fn find_by_id_for_app(
        &self,
        _app_id: i64,
        _id: i64,
    ) -> Result<Option<ChannelEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "channel repository does not support explicit app-scoped reads".to_string(),
        ))
    }

    /// Lists active channels within an explicit application scope.
    ///
    /// Results preserve the first occurrence order of `ids`. Implementations
    /// without a native app predicate must fail closed.
    async fn list_by_ids_for_app(
        &self,
        _app_id: i64,
        _ids: &[i64],
    ) -> Result<Vec<ChannelEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "channel repository does not support explicit app-scoped batch reads".to_string(),
        ))
    }

    /// Lists active channels created by one user within an application scope.
    ///
    /// Implementations that cannot prove the app boundary must fail closed.
    async fn list_by_creator_for_app(
        &self,
        _app_id: i64,
        _creator_id: i64,
        _pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "channel repository does not support explicit app-scoped creator listing".to_string(),
        ))
    }

    /// Lists active channels within an explicit application scope.
    ///
    /// This is intentionally separate from the legacy default-app `search`
    /// API. Implementations without a native app predicate must fail closed.
    async fn list_for_app(
        &self,
        _app_id: i64,
        _pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "channel repository does not support explicit app-scoped listing".to_string(),
        ))
    }

    /// 批量根据 ID 查找频道（返回存在且未删除的频道）
    async fn list_by_ids(&self, ids: &[i64]) -> Result<Vec<ChannelEntity>, RepositoryError>;

    /// 通过公开用户名查找频道
    async fn find_by_username(
        &self,
        username: &str,
    ) -> Result<Option<ChannelEntity>, RepositoryError>;

    /// 创建频道
    async fn create(&self, channel: NewChannelEntity) -> Result<ChannelEntity, RepositoryError>;

    /// 更新频道
    async fn update(
        &self,
        id: i64,
        update: UpdateChannelEntity,
    ) -> Result<ChannelEntity, RepositoryError>;

    /// 软删除频道
    async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError>;

    /// 检查公开用户名是否已被占用
    async fn username_exists(&self, username: &str) -> Result<bool, RepositoryError>;

    /// 递增频道 pts 并返回新值
    async fn increment_pts(&self, channel_id: i64) -> Result<i64, RepositoryError>;

    /// 更新参与者计数
    async fn update_participant_count(
        &self,
        channel_id: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError>;

    /// Updates a channel participant count within an explicit application scope.
    ///
    /// Multi-tenant RPC mutation paths must use this method. Backends that
    /// cannot prove the channel app boundary fail closed.
    async fn update_participant_count_for_app(
        &self,
        _app_id: i64,
        _channel_id: i64,
        _delta: i32,
    ) -> Result<i32, RepositoryError> {
        Err(RepositoryError::Configuration(
            "channel repository does not support explicit app-scoped participant count updates"
                .to_string(),
        ))
    }

    /// 搜索频道（发现/推荐占位）
    async fn search(
        &self,
        query: &str,
        filter: ChannelFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, RepositoryError>;
}

// ============================================================================
// Channel Participant Repository
// ============================================================================

const DEFAULT_CHANNEL_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured channel participant repository slow-query threshold.
///
/// `CHANNEL_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid
/// values fall back to the default so observability remains enabled.
pub(crate) fn channel_participant_repository_slow_query_threshold() -> Option<Duration> {
    channel_participant_repository_slow_query_threshold_from_env_value(
        std::env::var("CHANNEL_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn channel_participant_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_CHANNEL_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn channel_participant_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_channel_participant_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !channel_participant_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "channel_participant";
    let elapsed_ms = elapsed.as_millis() as u64;
    let threshold_ms = threshold.unwrap_or_default().as_millis() as u64;
    tracing::warn!(
        target: "repository_slow_query",
        backend,
        repository,
        op_name,
        elapsed_ms,
        threshold_ms,
        "repository slow query"
    );
}

/// 频道成员 Repository Trait
#[async_trait]
pub trait ChannelParticipantRepository: Send + Sync {
    /// 添加成员
    async fn add(
        &self,
        participant: NewChannelParticipantEntity,
    ) -> Result<ChannelParticipantEntity, RepositoryError>;

    /// Adds a participant within an explicit application scope.
    async fn add_for_app(
        &self,
        _app_id: i64,
        _participant: NewChannelParticipantEntity,
    ) -> Result<ChannelParticipantEntity, RepositoryError> {
        Err(RepositoryError::Configuration(
            "channel participant repository does not support explicit app-scoped writes"
                .to_string(),
        ))
    }

    /// 移除成员
    async fn remove(&self, channel_id: i64, user_id: i64) -> Result<(), RepositoryError>;

    /// Removes a participant within an explicit application scope.
    async fn remove_for_app(
        &self,
        _app_id: i64,
        _channel_id: i64,
        _user_id: i64,
    ) -> Result<(), RepositoryError> {
        Err(RepositoryError::Configuration(
            "channel participant repository does not support explicit app-scoped deletes"
                .to_string(),
        ))
    }

    /// 查询频道成员
    async fn get(
        &self,
        channel_id: i64,
        user_id: i64,
    ) -> Result<Option<ChannelParticipantEntity>, RepositoryError>;

    async fn get_for_app(
        &self,
        _app_id: i64,
        _channel_id: i64,
        _user_id: i64,
    ) -> Result<Option<ChannelParticipantEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "channel participant repository does not support explicit app-scoped reads".to_string(),
        ))
    }

    /// 列出频道成员
    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError>;

    /// Lists channel participants in an explicit application scope.
    async fn list_by_channel_for_app(
        &self,
        _app_id: i64,
        _channel_id: i64,
        _pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "channel participant repository does not support explicit app-scoped listing"
                .to_string(),
        ))
    }

    /// 列出用户加入的频道成员记录（不含 banned）
    async fn list_by_user(
        &self,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError>;

    /// Lists a user's active channel memberships within one application scope.
    ///
    /// Implementations that cannot prove the app boundary must fail closed.
    async fn list_by_user_for_app(
        &self,
        _app_id: i64,
        _user_id: i64,
        _pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "channel participant repository does not support explicit app-scoped user listing"
                .to_string(),
        ))
    }

    /// 获取频道成员总数
    async fn count(&self, channel_id: i64) -> Result<i64, RepositoryError>;

    /// Counts active channel participants in an explicit application scope.
    async fn count_for_app(&self, _app_id: i64, _channel_id: i64) -> Result<i64, RepositoryError> {
        Err(RepositoryError::Configuration(
            "channel participant repository does not support explicit app-scoped counts"
                .to_string(),
        ))
    }

    /// 更新成员角色/权限
    async fn update_role(
        &self,
        channel_id: i64,
        user_id: i64,
        role: ChannelParticipantRole,
        admin_rights: i64,
        banned_rights: i64,
    ) -> Result<(), RepositoryError>;

    /// Updates a channel participant role within an explicit application scope.
    ///
    /// RPC mutation paths must use this method rather than the legacy
    /// default-app write so identical channel and user IDs in another tenant
    /// cannot be modified.
    async fn update_role_for_app(
        &self,
        _app_id: i64,
        _channel_id: i64,
        _user_id: i64,
        _role: ChannelParticipantRole,
        _admin_rights: i64,
        _banned_rights: i64,
    ) -> Result<(), RepositoryError> {
        Err(RepositoryError::Configuration(
            "channel participant repository does not support explicit app-scoped role updates"
                .to_string(),
        ))
    }

    /// 封禁/解封用户
    async fn set_banned(
        &self,
        channel_id: i64,
        user_id: i64,
        banned_rights: i64,
        banned_until: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<(), RepositoryError>;

    /// Bans or unbans a channel participant within an explicit application scope.
    async fn set_banned_for_app(
        &self,
        _app_id: i64,
        _channel_id: i64,
        _user_id: i64,
        _banned_rights: i64,
        _banned_until: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<(), RepositoryError> {
        Err(RepositoryError::Configuration(
            "channel participant repository does not support explicit app-scoped ban updates"
                .to_string(),
        ))
    }

    /// 检查用户是否为频道成员
    async fn is_member(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError>;

    /// Checks membership within an explicit application scope.
    ///
    /// RPC authorization must use this method rather than the legacy
    /// default-app lookup. Implementations that cannot prove the app boundary
    /// fail closed so a same-ID channel in another tenant cannot authorize.
    async fn is_member_for_app(
        &self,
        _app_id: i64,
        _channel_id: i64,
        _user_id: i64,
    ) -> Result<bool, RepositoryError> {
        Err(RepositoryError::Configuration(
            "channel participant repository does not support explicit app-scoped membership checks"
                .to_string(),
        ))
    }
}

// ============================================================================
// Channel Join Request Repository
// ============================================================================

/// 频道入群申请 Repository Trait
#[async_trait]
pub trait JoinRequestRepository: Send + Sync {
    /// 记录入群申请，返回是否新插入（重复申请返回 false）
    async fn add(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError>;

    /// Adds a join request within an explicit application scope.
    async fn add_for_app(
        &self,
        _app_id: i64,
        _channel_id: i64,
        _user_id: i64,
    ) -> Result<bool, RepositoryError> {
        Err(RepositoryError::Configuration(
            "join request repository does not support explicit app-scoped writes".to_string(),
        ))
    }

    /// 移除单条申请，返回是否存在并移除成功
    async fn remove(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError>;

    /// Removes a join request within an explicit application scope.
    async fn remove_for_app(
        &self,
        _app_id: i64,
        _channel_id: i64,
        _user_id: i64,
    ) -> Result<bool, RepositoryError> {
        Err(RepositoryError::Configuration(
            "join request repository does not support explicit app-scoped deletes".to_string(),
        ))
    }

    /// 列出某频道全部待审批申请
    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<JoinRequestEntity>, RepositoryError>;

    /// Lists join requests within an explicit application scope.
    async fn list_by_channel_for_app(
        &self,
        _app_id: i64,
        _channel_id: i64,
        _pagination: Pagination,
    ) -> Result<PagedResult<JoinRequestEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "join request repository does not support explicit app-scoped listing".to_string(),
        ))
    }

    /// 拉取并清空某频道全部待审批申请，按申请时间升序返回 user_id 列表
    /// 若申请时间相同，按 user_id 升序稳定排序
    async fn take_all(&self, channel_id: i64) -> Result<Vec<i64>, RepositoryError>;

    /// Takes all join requests within an explicit application scope.
    async fn take_all_for_app(
        &self,
        _app_id: i64,
        _channel_id: i64,
    ) -> Result<Vec<i64>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "join request repository does not support explicit app-scoped take-all".to_string(),
        ))
    }

    /// 判断指定申请是否存在
    async fn exists(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError>;

    /// Checks a join request within an explicit application scope.
    async fn exists_for_app(
        &self,
        _app_id: i64,
        _channel_id: i64,
        _user_id: i64,
    ) -> Result<bool, RepositoryError> {
        Err(RepositoryError::Configuration(
            "join request repository does not support explicit app-scoped reads".to_string(),
        ))
    }
}

// ============================================================================
// Forum Topic Repository
// ============================================================================

const DEFAULT_FORUM_TOPIC_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured forum topic repository slow-query threshold.
///
/// `FORUM_TOPIC_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid values
/// fall back to the default so observability remains enabled.
pub(crate) fn forum_topic_repository_slow_query_threshold() -> Option<Duration> {
    forum_topic_repository_slow_query_threshold_from_env_value(
        std::env::var("FORUM_TOPIC_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn forum_topic_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_FORUM_TOPIC_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn forum_topic_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_forum_topic_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !forum_topic_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "forum_topic";
    let elapsed_ms = elapsed.as_millis() as u64;
    let threshold_ms = threshold.unwrap_or_default().as_millis() as u64;
    tracing::warn!(
        target: "repository_slow_query",
        backend,
        repository,
        op_name,
        elapsed_ms,
        threshold_ms,
        "repository slow query"
    );
}

/// 论坛话题 Repository Trait
#[async_trait]
pub trait ForumTopicRepository: Send + Sync {
    /// 根据 ID 查找话题
    async fn find_by_id(&self, id: i64) -> Result<Option<ForumTopicEntity>, RepositoryError>;

    /// 创建话题
    async fn create(&self, topic: NewForumTopicEntity)
        -> Result<ForumTopicEntity, RepositoryError>;

    /// 更新话题
    async fn update(
        &self,
        id: i64,
        update: UpdateForumTopicEntity,
    ) -> Result<ForumTopicEntity, RepositoryError>;

    /// 删除话题
    async fn delete(&self, id: i64) -> Result<(), RepositoryError>;

    /// 列出频道的话题
    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ForumTopicEntity>, RepositoryError>;

    /// 获取频道话题数
    async fn count(&self, channel_id: i64) -> Result<i64, RepositoryError>;
}

// ============================================================================
// Matchmaking Repository (组局索引)
// ============================================================================

/// 组局索引 Repository Trait
#[async_trait]
pub trait MatchmakingRepository: Send + Sync {
    /// 根据 ID 查找组局
    async fn find_by_id(&self, id: i64) -> Result<Option<MatchmakingEntity>, RepositoryError>;

    /// 通过 chat_id + message_id 查找组局
    async fn find_by_chat_message(
        &self,
        chat_id: i64,
        message_id: i64,
    ) -> Result<Option<MatchmakingEntity>, RepositoryError>;

    /// 创建组局索引
    async fn create(
        &self,
        entity: NewMatchmakingEntity,
    ) -> Result<MatchmakingEntity, RepositoryError>;

    /// 更新组局索引
    async fn update(
        &self,
        id: i64,
        update: UpdateMatchmakingEntity,
    ) -> Result<MatchmakingEntity, RepositoryError>;

    /// 搜索/筛选组局
    async fn search(
        &self,
        filter: MatchmakingFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<MatchmakingEntity>, RepositoryError>;

    /// 递增已填充席位并检查上限
    /// 返回 Ok(filled_seats) 或 Err 如果已满
    async fn increment_seats(&self, id: i64) -> Result<i32, RepositoryError>;

    /// 递减已填充席位
    async fn decrement_seats(&self, id: i64) -> Result<i32, RepositoryError>;
}

// ============================================================================
// Matchmaking Template Repository (组局模板)
// ============================================================================

#[async_trait]
pub trait MatchmakingTemplateRepository: Send + Sync {
    async fn find_by_id(
        &self,
        id: i64,
    ) -> Result<Option<MatchmakingTemplateEntity>, RepositoryError>;

    async fn create(
        &self,
        entity: NewMatchmakingTemplateEntity,
    ) -> Result<MatchmakingTemplateEntity, RepositoryError>;

    async fn update(
        &self,
        id: i64,
        update: UpdateMatchmakingTemplateEntity,
    ) -> Result<MatchmakingTemplateEntity, RepositoryError>;

    async fn delete(&self, id: i64) -> Result<(), RepositoryError>;

    async fn list(
        &self,
        pagination: Pagination,
    ) -> Result<PagedResult<MatchmakingTemplateEntity>, RepositoryError>;
}

// ============================================================================
// Report Repository (举报审核)
// ============================================================================

#[async_trait]
pub trait ReportRepository: Send + Sync {
    async fn find_by_id(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        id: i64,
    ) -> Result<Option<ReportEntity>, RepositoryError>;

    async fn create(&self, entity: NewReportEntity) -> Result<ReportEntity, RepositoryError>;

    /// Atomically creates a report or returns the record created by an earlier
    /// equivalent request. The boolean is true only for the request that wrote
    /// the report and must gate future moderation outbox publication.
    async fn create_or_get(
        &self,
        entity: NewReportEntity,
    ) -> Result<(ReportEntity, bool), RepositoryError>;

    async fn search(
        &self,
        tenant_id: Uuid,
        filter: ReportFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ReportEntity>, RepositoryError>;

    async fn update_status(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        id: i64,
        status: ReportStatus,
        reviewed_by: Option<String>,
        review_reason: Option<String>,
    ) -> Result<ReportEntity, RepositoryError>;
}

// ============================================================================
// Moderation Keyword Repository (敏感词管理)
// ============================================================================

#[async_trait]
pub trait ModerationKeywordRepository: Send + Sync {
    async fn list_by_tenant(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<ModerationKeywordEntity>, RepositoryError>;

    async fn create(
        &self,
        entity: NewModerationKeywordEntity,
    ) -> Result<ModerationKeywordEntity, RepositoryError>;

    async fn update(
        &self,
        tenant_id: Uuid,
        id: i64,
        update: UpdateModerationKeywordEntity,
    ) -> Result<ModerationKeywordEntity, RepositoryError>;

    async fn delete(&self, tenant_id: Uuid, id: i64) -> Result<(), RepositoryError>;
}

// ============================================================================
// Admin Log Repository
// ============================================================================

const DEFAULT_ADMIN_LOG_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured admin log repository slow-query threshold.
///
/// `ADMIN_LOG_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid values fall
/// back to the default so observability is not silently disabled by bad config.
pub(crate) fn admin_log_repository_slow_query_threshold() -> Option<Duration> {
    admin_log_repository_slow_query_threshold_from_env_value(
        std::env::var("ADMIN_LOG_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn admin_log_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_ADMIN_LOG_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn admin_log_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_admin_log_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !admin_log_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "admin_log";
    let elapsed_ms = elapsed.as_millis() as u64;
    let threshold_ms = threshold.unwrap_or_default().as_millis() as u64;
    tracing::warn!(
        target: "repository_slow_query",
        backend,
        repository,
        op_name,
        elapsed_ms,
        threshold_ms,
        "repository slow query"
    );
}

/// 管理操作日志 Repository Trait
#[async_trait]
pub trait AdminLogRepository: Send + Sync {
    /// 写入管理操作日志
    async fn create(
        &self,
        event: NewAdminLogEventEntity,
    ) -> Result<AdminLogEventEntity, RepositoryError>;

    /// 查询管理操作日志
    async fn list_by_peer(
        &self,
        peer_id: i64,
        peer_type: &str,
        pagination: Pagination,
    ) -> Result<PagedResult<AdminLogEventEntity>, RepositoryError>;
}

#[cfg(test)]
mod chat_repository_slow_query_tests {
    use super::*;

    #[test]
    fn chat_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            chat_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(DEFAULT_CHAT_REPOSITORY_SLOW_QUERY_MS))
        );
        assert_eq!(
            chat_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            chat_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            chat_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(DEFAULT_CHAT_REPOSITORY_SLOW_QUERY_MS))
        );
    }

    #[test]
    fn chat_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!chat_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(chat_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!chat_repository_operation_is_slow(
            Duration::from_millis(10_000),
            None
        ));
    }
}

#[cfg(test)]
mod contact_repository_slow_query_tests {
    use super::*;

    #[test]
    fn contact_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            contact_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_CONTACT_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            contact_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            contact_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            contact_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_CONTACT_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn contact_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!contact_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(contact_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!contact_repository_operation_is_slow(
            Duration::from_millis(10_000),
            None
        ));
    }
}

#[cfg(test)]
mod chat_participant_repository_slow_query_tests {
    use super::*;

    #[test]
    fn chat_participant_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            chat_participant_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_CHAT_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            chat_participant_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            chat_participant_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            chat_participant_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_CHAT_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn chat_participant_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!chat_participant_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(chat_participant_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!chat_participant_repository_operation_is_slow(
            Duration::from_millis(10_000),
            None
        ));
    }
}

#[cfg(test)]
mod channel_repository_slow_query_tests {
    use super::*;

    #[test]
    fn channel_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            channel_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_CHANNEL_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            channel_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            channel_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            channel_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_CHANNEL_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn channel_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!channel_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(channel_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!channel_repository_operation_is_slow(
            Duration::from_millis(10_000),
            None
        ));
    }
}

#[cfg(test)]
mod channel_participant_repository_slow_query_tests {
    use super::*;

    #[test]
    fn channel_participant_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            channel_participant_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_CHANNEL_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            channel_participant_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            channel_participant_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            channel_participant_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_CHANNEL_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn channel_participant_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!channel_participant_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(channel_participant_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!channel_participant_repository_operation_is_slow(
            Duration::from_millis(10_000),
            None
        ));
    }
}

#[cfg(test)]
mod forum_topic_repository_slow_query_tests {
    use super::*;

    #[test]
    fn forum_topic_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            forum_topic_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_FORUM_TOPIC_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            forum_topic_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            forum_topic_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            forum_topic_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_FORUM_TOPIC_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn forum_topic_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!forum_topic_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(forum_topic_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!forum_topic_repository_operation_is_slow(
            Duration::from_millis(10_000),
            None
        ));
    }
}

#[cfg(test)]
mod admin_log_repository_slow_query_tests {
    use super::*;

    #[test]
    fn admin_log_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            admin_log_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_ADMIN_LOG_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            admin_log_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            admin_log_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            admin_log_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_ADMIN_LOG_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn admin_log_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!admin_log_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(admin_log_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!admin_log_repository_operation_is_slow(
            Duration::from_millis(10_000),
            None
        ));
    }
}

#[cfg(test)]
mod feed_interaction_repository_slow_query_tests {
    use super::*;

    #[test]
    fn feed_interaction_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            feed_interaction_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_FEED_INTERACTION_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            feed_interaction_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            feed_interaction_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            feed_interaction_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_FEED_INTERACTION_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn feed_interaction_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!feed_interaction_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(feed_interaction_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!feed_interaction_repository_operation_is_slow(
            Duration::from_millis(10_000),
            None
        ));
    }
}
