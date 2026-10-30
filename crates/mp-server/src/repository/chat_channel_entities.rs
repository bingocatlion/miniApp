#![allow(dead_code)]

//! Chat/Channel/组局 实体定义
//!
//! 对应设计文档 §5-§8 的数据库无关实体

use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use uuid::Uuid;

use super::error::RepositoryError;

// ============================================================================
// Contact Privacy / Blocklist Entities
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyRuleEntity {
    pub variant: String,
    #[serde(default)]
    pub user_ids: Vec<i64>,
    #[serde(default)]
    pub chat_ids: Vec<i64>,
}

// ============================================================================
// Chat Entity (≤200 人群组，写扩散)
// ============================================================================

/// 群聊类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatType {
    /// 私密群聊
    Private,
    /// 公开群聊
    Public,
}

impl std::fmt::Display for ChatType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChatType::Private => write!(f, "private"),
            ChatType::Public => write!(f, "public"),
        }
    }
}

/// 群聊实体
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatEntity {
    pub id: i64,
    pub title: String,
    pub chat_type: ChatType,
    pub photo_id: Option<String>,
    pub about: Option<String>,
    pub creator_id: i64,
    pub participant_count: i32,
    pub max_participants: i32,
    pub admin_rights_default: i64,
    pub banned_rights_default: i64,
    /// PTS for updates.getDifference
    pub pts: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
}

/// 新建群聊
#[derive(Debug, Clone)]
pub struct NewChatEntity {
    pub title: String,
    pub chat_type: ChatType,
    pub creator_id: i64,
    pub max_participants: i32,
    pub about: Option<String>,
}

impl NewChatEntity {
    pub fn new(title: String, creator_id: i64) -> Self {
        Self {
            title,
            chat_type: ChatType::Private,
            creator_id,
            max_participants: 200,
            about: None,
        }
    }
}

/// 更新群聊
#[derive(Debug, Clone, Default)]
pub struct UpdateChatEntity {
    pub title: Option<String>,
    pub photo_id: Option<String>,
    pub about: Option<String>,
    pub admin_rights_default: Option<i64>,
    pub banned_rights_default: Option<i64>,
}

// ============================================================================
// Chat Participant Entity
// ============================================================================

/// 群成员角色
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParticipantRole {
    Member,
    Admin,
    Creator,
}

/// 群成员实体
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatParticipantEntity {
    pub chat_id: i64,
    pub user_id: i64,
    pub role: ParticipantRole,
    pub admin_rights: i64,
    pub banned_rights: i64,
    pub inviter_id: Option<i64>,
    pub joined_at: DateTime<Utc>,
}

/// 添加群成员
#[derive(Debug, Clone)]
pub struct NewChatParticipantEntity {
    pub chat_id: i64,
    pub user_id: i64,
    pub role: ParticipantRole,
    pub inviter_id: Option<i64>,
}

// ============================================================================
// Channel Entity (频道/超大群，读扩散)
// ============================================================================

/// 频道类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelType {
    /// 广播频道（单向发布）
    Broadcast,
    /// 超级群（megagroup）
    Megagroup,
}

impl std::fmt::Display for ChannelType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChannelType::Broadcast => write!(f, "broadcast"),
            ChannelType::Megagroup => write!(f, "megagroup"),
        }
    }
}

/// 频道实体
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelEntity {
    pub id: i64,
    pub title: String,
    pub channel_type: ChannelType,
    pub username: Option<String>,
    pub photo_id: Option<String>,
    pub about: Option<String>,
    pub creator_id: i64,
    pub participant_count: i32,
    /// 频道 pts，用于 updates.getChannelDifference
    pub pts: i64,
    /// 慢速模式间隔（秒），0=关闭
    pub slowmode_seconds: i32,
    /// 是否启用论坛话题
    pub forum_enabled: bool,
    /// 是否启用反垃圾
    pub antispam_enabled: bool,
    /// 是否需要申请加入
    pub join_request_required: bool,
    /// 加入链接
    pub invite_link: Option<String>,
    pub admin_rights_default: i64,
    pub banned_rights_default: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
}

/// 新建频道
#[derive(Debug, Clone)]
pub struct NewChannelEntity {
    pub title: String,
    pub channel_type: ChannelType,
    pub creator_id: i64,
    pub username: Option<String>,
    pub about: Option<String>,
}

impl NewChannelEntity {
    pub fn new_broadcast(title: String, creator_id: i64) -> Self {
        Self {
            title,
            channel_type: ChannelType::Broadcast,
            creator_id,
            username: None,
            about: None,
        }
    }

    pub fn new_megagroup(title: String, creator_id: i64) -> Self {
        Self {
            title,
            channel_type: ChannelType::Megagroup,
            creator_id,
            username: None,
            about: None,
        }
    }
}

/// 更新频道
#[derive(Debug, Clone, Default)]
pub struct UpdateChannelEntity {
    pub title: Option<String>,
    pub creator_id: Option<i64>,
    pub channel_type: Option<ChannelType>,
    pub username: Option<String>,
    pub clear_username: Option<bool>,
    pub photo_id: Option<String>,
    pub about: Option<String>,
    pub slowmode_seconds: Option<i32>,
    pub forum_enabled: Option<bool>,
    pub antispam_enabled: Option<bool>,
    pub join_request_required: Option<bool>,
    pub admin_rights_default: Option<i64>,
    pub banned_rights_default: Option<i64>,
}

// ============================================================================
// Channel Participant Entity
// ============================================================================

/// 频道成员角色
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelParticipantRole {
    Subscriber,
    Admin,
    Creator,
    Banned,
}

/// 频道成员实体
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelParticipantEntity {
    pub channel_id: i64,
    pub user_id: i64,
    pub role: ChannelParticipantRole,
    pub admin_rights: i64,
    pub banned_rights: i64,
    pub inviter_id: Option<i64>,
    pub joined_at: DateTime<Utc>,
    pub banned_until: Option<DateTime<Utc>>,
}

/// 添加频道成员
#[derive(Debug, Clone)]
pub struct NewChannelParticipantEntity {
    pub channel_id: i64,
    pub user_id: i64,
    pub role: ChannelParticipantRole,
    pub inviter_id: Option<i64>,
}

// ============================================================================
// Channel Join Request Entity
// ============================================================================

/// 频道入群申请实体
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinRequestEntity {
    pub channel_id: i64,
    pub user_id: i64,
    pub requested_at: DateTime<Utc>,
}

// ============================================================================
// Forum Topic Entity (论坛话题)
// ============================================================================

/// 论坛话题实体
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForumTopicEntity {
    pub id: i64,
    pub channel_id: i64,
    pub title: String,
    pub icon_color: Option<i32>,
    pub icon_emoji_id: Option<i64>,
    pub creator_id: i64,
    pub pinned: bool,
    pub closed: bool,
    pub message_count: i64,
    pub last_message_id: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建论坛话题
#[derive(Debug, Clone)]
pub struct NewForumTopicEntity {
    pub channel_id: i64,
    pub title: String,
    pub creator_id: i64,
    pub icon_color: Option<i32>,
    pub icon_emoji_id: Option<i64>,
}

/// 更新论坛话题
#[derive(Debug, Clone, Default)]
pub struct UpdateForumTopicEntity {
    pub title: Option<String>,
    pub icon_color: Option<i32>,
    pub icon_emoji_id: Option<i64>,
    pub pinned: Option<bool>,
    pub closed: Option<bool>,
}

// ============================================================================
// Report Entity (举报审核)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportStatus {
    Open,
    Resolved,
    Rejected,
}

impl std::fmt::Display for ReportStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReportStatus::Open => write!(f, "open"),
            ReportStatus::Resolved => write!(f, "resolved"),
            ReportStatus::Rejected => write!(f, "rejected"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportEntity {
    pub id: i64,
    pub tenant_id: Uuid,
    /// Server-verified tenant application scope; never reconstructed from details.
    pub app_id: i64,
    pub reporter_user_id: Option<i64>,
    /// Opaque, deterministic idempotency discriminator for a report request.
    pub idempotency_key: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub reason: Option<String>,
    pub details: Option<serde_json::Value>,
    pub status: ReportStatus,
    pub reviewed_by: Option<String>,
    pub review_reason: Option<String>,
    pub reviewed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct NewReportEntity {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub reporter_user_id: Option<i64>,
    pub idempotency_key: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub reason: Option<String>,
    pub details: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default)]
pub struct ReportFilter {
    pub app_id: Option<i64>,
    pub status: Option<ReportStatus>,
    pub target_type: Option<String>,
    pub reporter_user_id: Option<i64>,
}

/// Validate the server-verified fields that define a report's durable scope.
pub(crate) fn validate_new_report(entity: &NewReportEntity) -> Result<(), RepositoryError> {
    if entity.app_id <= 0 || entity.reporter_user_id.filter(|id| *id > 0).is_none() {
        return Err(RepositoryError::Validation(
            "report scope must be positive".to_string(),
        ));
    }
    if entity.idempotency_key.len() != 64
        || !entity
            .idempotency_key
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(RepositoryError::Validation(
            "invalid report idempotency key".to_string(),
        ));
    }
    if entity.target_type.trim().is_empty() {
        return Err(RepositoryError::Validation(
            "target_type cannot be empty".to_string(),
        ));
    }
    Ok(())
}

/// Derive an opaque report idempotency key from server-validated business
/// fields. Callers must omit credentials, E2EE material and protocol routing
/// IDs from `parts`.
pub fn derive_report_idempotency_key(parts: &[&str]) -> Result<String, RepositoryError> {
    let secret = std::env::var("REPORT_IDEMPOTENCY_HMAC_SECRET")
        .ok()
        .filter(|secret| secret.len() >= 32)
        .or_else(|| {
            cfg!(test).then(|| "test-only-report-idempotency-secret-do-not-use".to_string())
        })
        .ok_or_else(|| {
            RepositoryError::Configuration(
                "REPORT_IDEMPOTENCY_HMAC_SECRET must contain at least 32 bytes".to_string(),
            )
        })?;
    let mut hasher = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(|error| {
        RepositoryError::Configuration(format!("invalid report idempotency HMAC key: {error}"))
    })?;
    hasher.update(b"uak.report.idempotency.v1");
    for part in parts {
        hasher.update(&(part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    Ok(hex::encode(hasher.finalize().into_bytes()))
}

// ============================================================================
// Moderation Keyword Entity (敏感词管理)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModerationKeywordEntity {
    pub id: i64,
    pub tenant_id: Uuid,
    pub keyword: String,
    pub enabled: bool,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct NewModerationKeywordEntity {
    pub tenant_id: Uuid,
    pub keyword: String,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateModerationKeywordEntity {
    pub keyword: Option<String>,
    pub enabled: Option<bool>,
}

// ============================================================================
// 组局 Entity (Game Session / Matchmaking)
// ============================================================================

/// 组局状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchmakingStatus {
    /// 等待中，可加入
    Waiting,
    /// 进行中
    InProgress,
    /// 已完成
    Finished,
    /// 已取消
    Cancelled,
}

impl std::fmt::Display for MatchmakingStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MatchmakingStatus::Waiting => write!(f, "waiting"),
            MatchmakingStatus::InProgress => write!(f, "in_progress"),
            MatchmakingStatus::Finished => write!(f, "finished"),
            MatchmakingStatus::Cancelled => write!(f, "cancelled"),
        }
    }
}

/// 组局索引表（设计文档 §6）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchmakingEntity {
    pub id: i64,
    pub title: String,
    pub game: String,
    pub mode: Option<String>,
    pub rank: Option<String>,
    /// 预定开始时间
    pub start_time: Option<DateTime<Utc>>,
    /// 总席位数
    pub total_seats: i32,
    /// 已占席位数
    pub filled_seats: i32,
    /// 关联群 chat_id
    pub chat_id: i64,
    /// 关联置顶卡片 message_id
    pub message_id: i64,
    pub status: MatchmakingStatus,
    pub creator_id: i64,
    /// 模板 ID（可选，复用创建）
    pub template_id: Option<i64>,
    /// 自定义 metadata（JSON）
    pub metadata: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建组局索引
#[derive(Debug, Clone)]
pub struct NewMatchmakingEntity {
    pub title: String,
    pub game: String,
    pub mode: Option<String>,
    pub rank: Option<String>,
    pub start_time: Option<DateTime<Utc>>,
    pub total_seats: i32,
    pub chat_id: i64,
    pub message_id: i64,
    pub creator_id: i64,
    pub template_id: Option<i64>,
    pub metadata: Option<serde_json::Value>,
}

/// 更新组局索引
#[derive(Debug, Clone, Default)]
pub struct UpdateMatchmakingEntity {
    pub title: Option<String>,
    pub filled_seats: Option<i32>,
    pub status: Option<MatchmakingStatus>,
    pub start_time: Option<DateTime<Utc>>,
    pub metadata: Option<serde_json::Value>,
}

/// 组局查询过滤器
#[derive(Debug, Clone, Default)]
pub struct MatchmakingFilter {
    pub game: Option<String>,
    pub mode: Option<String>,
    pub status: Option<MatchmakingStatus>,
    pub creator_id: Option<i64>,
    /// 开始时间范围
    pub start_time_after: Option<DateTime<Utc>>,
    pub start_time_before: Option<DateTime<Utc>>,
    /// 仍有空位
    pub has_open_seats: Option<bool>,
}

// ============================================================================
// Matchmaking Template Entity (组局模板)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchmakingTemplateEntity {
    pub id: i64,
    pub title: String,
    pub game: String,
    pub mode: Option<String>,
    pub rank: Option<String>,
    pub total_seats: i32,
    pub enabled: bool,
    /// 来源组局（历史迁移或人工关联）
    pub source_matchmaking_id: Option<i64>,
    pub metadata: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct NewMatchmakingTemplateEntity {
    pub title: String,
    pub game: String,
    pub mode: Option<String>,
    pub rank: Option<String>,
    pub total_seats: i32,
    pub enabled: bool,
    pub source_matchmaking_id: Option<i64>,
    pub metadata: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateMatchmakingTemplateEntity {
    pub title: Option<String>,
    pub game: Option<String>,
    pub mode: Option<String>,
    pub rank: Option<String>,
    pub total_seats: Option<i32>,
    pub enabled: Option<bool>,
    pub source_matchmaking_id: Option<Option<i64>>,
    pub metadata: Option<Option<serde_json::Value>>,
}

// ============================================================================
// Admin Log Event Entity
// ============================================================================

/// 管理操作日志实体
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminLogEventEntity {
    pub id: i64,
    /// 频道或群 ID
    pub peer_id: i64,
    pub peer_type: String, // "chat" | "channel"
    pub admin_id: i64,
    pub action: String,
    pub action_data: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

/// 新建管理操作日志
#[derive(Debug, Clone)]
pub struct NewAdminLogEventEntity {
    pub peer_id: i64,
    pub peer_type: String,
    pub admin_id: i64,
    pub action: String,
    pub action_data: Option<serde_json::Value>,
}

// ============================================================================
// Feed Interaction Entity (资讯流互动，基于 feed_id 聚合)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedPostInteractionEntity {
    pub feed_id: String,
    pub favorited: bool,
    pub favorite_count: i64,
    pub share_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedShareEntity {
    pub share_id: i64,
    pub feed_id: String,
    pub user_id: i64,
    pub target: Option<String>,
    pub favorited: bool,
    pub favorite_count: i64,
    pub share_count: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedMessageRefEntity {
    pub channel_id: i64,
    pub message_id: i64,
    pub feed_id: String,
    pub source_channel_id: Option<i64>,
    pub source_message_id: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedAuthorFollowStateEntity {
    pub author_id: i64,
    pub followed: bool,
    pub follower_count: i64,
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new_chat_entity() {
        let chat = NewChatEntity::new("Test Group".to_string(), 42);
        assert_eq!(chat.title, "Test Group");
        assert_eq!(chat.creator_id, 42);
        assert_eq!(chat.max_participants, 200);
        assert_eq!(chat.chat_type, ChatType::Private);
    }

    #[test]
    fn test_new_channel_broadcast() {
        let ch = NewChannelEntity::new_broadcast("News".to_string(), 1);
        assert_eq!(ch.channel_type, ChannelType::Broadcast);
    }

    #[test]
    fn test_new_channel_megagroup() {
        let ch = NewChannelEntity::new_megagroup("Big Group".to_string(), 1);
        assert_eq!(ch.channel_type, ChannelType::Megagroup);
    }

    #[test]
    fn test_matchmaking_status_display() {
        assert_eq!(MatchmakingStatus::Waiting.to_string(), "waiting");
        assert_eq!(MatchmakingStatus::InProgress.to_string(), "in_progress");
        assert_eq!(MatchmakingStatus::Finished.to_string(), "finished");
        assert_eq!(MatchmakingStatus::Cancelled.to_string(), "cancelled");
    }

    #[test]
    fn test_channel_type_display() {
        assert_eq!(ChannelType::Broadcast.to_string(), "broadcast");
        assert_eq!(ChannelType::Megagroup.to_string(), "megagroup");
    }

    #[test]
    fn test_report_status_display() {
        assert_eq!(ReportStatus::Open.to_string(), "open");
        assert_eq!(ReportStatus::Resolved.to_string(), "resolved");
        assert_eq!(ReportStatus::Rejected.to_string(), "rejected");
    }

    #[test]
    fn test_update_moderation_keyword_default() {
        let update = UpdateModerationKeywordEntity::default();
        assert!(update.keyword.is_none());
        assert!(update.enabled.is_none());
    }
}
