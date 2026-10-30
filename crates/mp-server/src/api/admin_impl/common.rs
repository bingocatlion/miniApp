/// 管理后台 API
///
/// 提供频道/组局等管理端接口（默认仅骨架）
use actix_web::http::StatusCode;
use actix_web::{delete, get, post, put, web, HttpRequest, HttpResponse};
use chrono::{Datelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering as AtomicOrdering};
use std::sync::Arc;

use crate::analytics::AnalyticsQueryService;
#[cfg(feature = "im")]
use crate::api::assistant::{
    assistant_command_catalog, assistant_runtime_config, update_assistant_runtime_config,
    AssistantRuntimeConfigUpdate,
};
#[cfg(feature = "diesel-backend")]
use crate::audit::AuditLogger;
#[cfg(feature = "diesel-backend")]
use crate::audit::DatabaseAuditLogger;
use crate::audit::{AuditAction, AuditLog, AuditLogManager, AuditLogQuery};
#[cfg(feature = "im")]
use crate::cluster::{
    ClusterNodeInfo, ClusterRegistry, ClusterRuntime, FailoverCoordinator, FailoverStrategy,
    NodeStatus, SharedClusterRegistry,
};
#[cfg(feature = "diesel-backend")]
use crate::db::DbPool;
use crate::errors::{ErrorCode, ErrorResponse, PagedResponse, SuccessResponse};
use crate::i18n::I18n;
#[cfg(feature = "im")]
use crate::messaging::integration::IntegratedMessagingService;
#[cfg(feature = "im")]
use crate::messaging::matchmaking_discovery_config::{
    get_matchmaking_discovery_config, update_matchmaking_discovery_config,
    MatchmakingDiscoveryConfigUpdate,
};
#[cfg(feature = "im")]
use crate::messaging::matchmaking_query_codec::{
    parse_matchmaking_sort_query, parse_preferred_creator_ids_query, resolve_search_sort,
};
use crate::middleware::i18n::get_locale;
use crate::middleware::{AuthenticatedUser, Permission};
use crate::monitoring::SystemMetrics;
#[cfg(feature = "im")]
use crate::repository::chat_channel_entities::{
    ChannelEntity, ChannelParticipantRole, ChannelType, ChatEntity, ChatParticipantEntity,
    ChatType, MatchmakingEntity, MatchmakingStatus, MatchmakingTemplateEntity, NewChannelEntity,
    NewChannelParticipantEntity, NewChatEntity, NewChatParticipantEntity,
    NewMatchmakingTemplateEntity, NewModerationKeywordEntity, NewReportEntity, ParticipantRole,
    PrivacyRuleEntity, ReportStatus, UpdateChannelEntity, UpdateChatEntity,
    UpdateMatchmakingTemplateEntity, UpdateModerationKeywordEntity,
};
#[cfg(feature = "im")]
use crate::repository::chat_channel_traits::{ChannelFilter, ChatFilter, ContactRepository};
use crate::repository::traits::{Pagination, UserFilter};
use crate::repository::{
    AdminBotAccountEntity, MessageEntity, NewUserEntity, RepositoryError, TenantAppMappingEntity,
    TenantAppMappingFilter, UpdateUserEntity, UserEntity,
};
use crate::services::auth::AuthService;
#[cfg(feature = "im")]
use crate::updates::manager::UpdatesManager;

#[cfg(feature = "im")]
struct FeedCompatMetricsRuntime {
    send_calls: AtomicU64,
    forward_calls: AtomicU64,
    updated_at_unix: AtomicI64,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
struct FeedCompatMetricsSnapshot {
    feed_compat_send_calls: u64,
    feed_compat_forward_calls: u64,
    feed_compat_total_calls: u64,
    updated_at_unix: i64,
}

#[cfg(feature = "im")]
impl FeedCompatMetricsRuntime {
    const fn new() -> Self {
        Self {
            send_calls: AtomicU64::new(0),
            forward_calls: AtomicU64::new(0),
            updated_at_unix: AtomicI64::new(0),
        }
    }

    fn snapshot(&self) -> FeedCompatMetricsSnapshot {
        let send = self.send_calls.load(AtomicOrdering::Relaxed);
        let forward = self.forward_calls.load(AtomicOrdering::Relaxed);
        FeedCompatMetricsSnapshot {
            feed_compat_send_calls: send,
            feed_compat_forward_calls: forward,
            feed_compat_total_calls: send.saturating_add(forward),
            updated_at_unix: self.updated_at_unix.load(AtomicOrdering::Relaxed),
        }
    }

    fn set_absolute(&self, send_calls: u64, forward_calls: u64) -> FeedCompatMetricsSnapshot {
        self.send_calls.store(send_calls, AtomicOrdering::Relaxed);
        self.forward_calls
            .store(forward_calls, AtomicOrdering::Relaxed);
        self.updated_at_unix
            .store(Utc::now().timestamp(), AtomicOrdering::Relaxed);
        self.snapshot()
    }

    fn add_delta(&self, send_delta: u64, forward_delta: u64) -> FeedCompatMetricsSnapshot {
        self.send_calls
            .fetch_add(send_delta, AtomicOrdering::Relaxed);
        self.forward_calls
            .fetch_add(forward_delta, AtomicOrdering::Relaxed);
        self.updated_at_unix
            .store(Utc::now().timestamp(), AtomicOrdering::Relaxed);
        self.snapshot()
    }

    fn reset(&self) -> FeedCompatMetricsSnapshot {
        self.set_absolute(0, 0)
    }
}

#[cfg(feature = "im")]
static FEED_COMPAT_METRICS_RUNTIME: FeedCompatMetricsRuntime = FeedCompatMetricsRuntime::new();

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminChannelQuery {
    pub q: Option<String>,
    pub channel_type: Option<ChannelType>,
    pub username: Option<String>,
    pub creator_id: Option<i64>,
    pub forum_enabled: Option<bool>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminChatQuery {
    pub q: Option<String>,
    pub chat_type: Option<ChatType>,
    pub creator_id: Option<i64>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminChatItem {
    #[serde(flatten)]
    pub chat: ChatEntity,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminChatParticipantItem {
    #[serde(flatten)]
    pub participant: ChatParticipantEntity,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminChatCreateBody {
    pub title: String,
    pub creator_id: i64,
    pub chat_type: Option<ChatType>,
    pub about: Option<String>,
    pub max_participants: Option<i32>,
    pub member_ids: Option<Vec<i64>>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminChatUpdateBody {
    pub title: Option<String>,
    pub photo_id: Option<String>,
    pub about: Option<String>,
    pub admin_rights_default: Option<i64>,
    pub banned_rights_default: Option<i64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminChannelItem {
    #[serde(flatten)]
    pub channel: ChannelEntity,
    pub access_hash: i64,
}

#[cfg(feature = "im")]
#[derive(Debug, Default, Deserialize)]
pub struct AdminUserQuery {
    pub q: Option<String>,
    pub username: Option<String>,
    pub email: Option<String>,
    pub is_active: Option<String>,
    pub page: Option<String>,
    pub page_size: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminUserProfileItem {
    pub id: i64,
    pub tenant_id: uuid::Uuid,
    pub username: String,
    pub email: String,
    pub nickname: Option<String>,
    pub avatar: Option<String>,
    pub gender: Option<String>,
    pub age: Option<i32>,
    pub region: Option<String>,
    pub phone: Option<String>,
    pub is_active: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminUserSessionQuery {
    pub q: Option<String>,
    pub user_id: Option<String>,
    pub is_active: Option<String>,
    pub page: Option<String>,
    pub page_size: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminUserSessionItem {
    pub session_id: String,
    pub user_id: i64,
    pub tenant_id: uuid::Uuid,
    pub username: String,
    pub email: String,
    pub status: String,
    pub token_scope: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub last_seen_at: chrono::DateTime<chrono::Utc>,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub source: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminUserSessionRevokeResult {
    pub audit_logged: bool,
    pub revoked: bool,
    pub session_id: String,
    pub source: String,
    pub user_id: i64,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminUserSessionsRevokeResult {
    pub audit_logged: bool,
    pub revoked_count: usize,
    pub source: String,
    pub user_id: i64,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminUserConnectionsDisconnectResult {
    pub audit_logged: bool,
    pub cluster_delivery_mode: String,
    pub cluster_event_published: bool,
    pub disconnected_count: usize,
    pub origin_node_id: Option<String>,
    pub remote_ack_status: String,
    pub request_id: String,
    pub source: String,
    pub user_id: i64,
}

#[cfg(feature = "im")]
#[derive(Debug)]
pub struct AdminRefreshSessionRow {
    pub token_hash: String,
    pub tenant_id: uuid::Uuid,
    pub user_id: i64,
    pub username: String,
    pub email: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub last_seen_at: chrono::DateTime<chrono::Utc>,
    pub expires_at: chrono::DateTime<chrono::Utc>,
    pub revoked_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminUserDeviceQuery {
    pub app_id: Option<String>,
    pub q: Option<String>,
    pub user_id: Option<String>,
    pub page: Option<String>,
    pub page_size: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminUserDeviceItem {
    pub app_id: Option<i64>,
    pub user_id: i64,
    pub tenant_id: uuid::Uuid,
    pub username: String,
    pub device_id: Option<i64>,
    pub device_model: Option<String>,
    pub system_version: Option<String>,
    pub app_version: Option<String>,
    pub platform: String,
    pub status: String,
    pub first_seen_at: Option<chrono::DateTime<chrono::Utc>>,
    pub last_ip: Option<String>,
    pub profile_source: String,
    pub push_registered: bool,
    pub revoked_at: Option<chrono::DateTime<chrono::Utc>>,
    pub token_registered_at: Option<i64>,
    pub user_agent: Option<String>,
    pub last_seen_at: chrono::DateTime<chrono::Utc>,
    pub source: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminUserDeviceRevokeResult {
    pub app_id: i64,
    pub audit_logged: bool,
    pub deleted: bool,
    pub device_id: i64,
    pub source: String,
    pub user_id: i64,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminMessageSearchQuery {
    pub app_id: Option<i64>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub q: Option<String>,
    pub sender_id: Option<i64>,
    pub target_id: Option<String>,
    pub target_type: Option<String>,
    pub message_type: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminMessageSearchItem {
    pub id: uuid::Uuid,
    pub app_id: i64,
    pub sender_id: i64,
    pub message_type: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub content: String,
    pub metadata: Option<serde_json::Value>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub source: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminMessageHistoryQuery {
    pub app_id: Option<i64>,
    pub before_created_at: Option<chrono::DateTime<chrono::Utc>>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub q: Option<String>,
    pub target_id: Option<String>,
    pub target_type: Option<String>,
    pub message_type: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminMessageModerationBody {
    pub action: String,
    pub app_id: Option<i64>,
    pub reason: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminMessageModerationResult {
    pub action: String,
    pub audit_logged: bool,
    pub message_id: uuid::Uuid,
    pub report_id: Option<i64>,
    pub status: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminMessageDeliveryQuery {
    pub app_id: Option<i64>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub status: Option<String>,
    pub target_user_id: Option<i64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminMessageDeliveryItem {
    pub id: uuid::Uuid,
    pub message_id: uuid::Uuid,
    pub app_id: Option<i64>,
    pub target_user_id: i64,
    pub sender_id: Option<i64>,
    pub target: String,
    pub message_type: String,
    pub content: String,
    pub attempts: u32,
    pub max_attempts: u32,
    pub priority: u8,
    pub requires_confirmation: bool,
    pub status: String,
    pub queued_at_unix: i64,
    pub last_attempt_unix: Option<i64>,
    pub next_retry_unix: i64,
    pub age_seconds: u64,
    pub retry_ready: bool,
    pub metadata: std::collections::HashMap<String, String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminMessageDeliverySummary {
    pub total: i64,
    pub pending: i64,
    pub retry_waiting: i64,
    pub retry_ready: i64,
    pub failed: i64,
    pub expired: i64,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminMessageDeliveryPagination {
    pub page: i32,
    pub page_size: i32,
    pub total: i64,
    pub total_pages: i32,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminMessageDeliveryResponse {
    pub items: Vec<AdminMessageDeliveryItem>,
    pub pagination: AdminMessageDeliveryPagination,
    pub summary: AdminMessageDeliverySummary,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminFeedReferenceQuery {
    pub channel_id: Option<i64>,
    pub message_id: Option<i64>,
    pub feed_id: Option<String>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminFeedReferenceBindBody {
    pub channel_id: i64,
    pub message_id: i64,
    pub feed_id: String,
    pub source_channel_id: Option<i64>,
    pub source_message_id: Option<i64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminFeedReferenceItem {
    pub channel_id: i64,
    pub message_id: i64,
    pub feed_id: String,
    pub source_channel_id: Option<i64>,
    pub source_message_id: Option<i64>,
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
    pub source: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminFeedPostQuery {
    pub app_id: Option<i64>,
    pub author_id: Option<i64>,
    pub feed_id: Option<String>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub q: Option<String>,
    pub status: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminFeedPostItem {
    pub app_id: Option<i64>,
    pub author_id: Option<i64>,
    pub channel_id: Option<i64>,
    pub content_source: String,
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
    pub feed_id: String,
    pub message_id: Option<i64>,
    pub message_uuid: Option<uuid::Uuid>,
    pub review_reason: Option<String>,
    pub reviewed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub reviewed_by: Option<i64>,
    pub source: String,
    pub status: String,
    pub text: Option<String>,
    pub title: Option<String>,
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
    pub visibility: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminFeedPostUpsertBody {
    pub app_id: i64,
    pub author_id: i64,
    pub feed_id: Option<String>,
    pub status: Option<String>,
    pub text: String,
    pub title: Option<String>,
    pub visibility: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminFeedPostBulkActionBody {
    pub action: String,
    pub app_id: Option<i64>,
    pub feed_ids: Vec<String>,
    pub reason: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminFeedPostBulkActionItem {
    pub action: String,
    pub changed: bool,
    pub error: Option<String>,
    pub feed_id: String,
    pub status: String,
}

#[cfg(feature = "im")]
#[cfg_attr(feature = "diesel-backend", derive(diesel::QueryableByName))]
#[derive(Debug)]
pub struct AdminFeedManagedPostRow {
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub feed_id: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub tenant_id: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::BigInt))]
    pub app_id: i64,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::BigInt))]
    pub author_id: i64,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>))]
    pub title: Option<String>,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub text: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub visibility: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub status: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub created_at: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub updated_at: String,
}

#[cfg(feature = "im")]
#[cfg_attr(feature = "diesel-backend", derive(diesel::QueryableByName))]
#[derive(Debug)]
pub struct AdminFeedPostStateRow {
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub feed_id: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub tenant_id: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub status: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>))]
    pub reason: Option<String>,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::BigInt))]
    pub reviewer_id: i64,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub created_at: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub updated_at: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminFeedReviewBody {
    pub reason: Option<String>,
    pub status: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminFeedCommentQuery {
    pub app_id: Option<i64>,
    pub author_id: Option<i64>,
    pub feed_id: Option<String>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub q: Option<String>,
    pub status: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminFeedCommentItem {
    pub app_id: i64,
    pub author_id: i64,
    pub comment_id: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub feed_id: String,
    pub message_uuid: uuid::Uuid,
    pub moderated_at: Option<chrono::DateTime<chrono::Utc>>,
    pub moderated_by: Option<i64>,
    pub moderation_reason: Option<String>,
    pub source: String,
    pub status: String,
    pub text: String,
}

#[cfg(feature = "im")]
#[cfg_attr(feature = "diesel-backend", derive(diesel::QueryableByName))]
#[derive(Debug)]
pub struct AdminFeedCommentStateRow {
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub comment_id: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub feed_id: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub tenant_id: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub status: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>))]
    pub reason: Option<String>,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::BigInt))]
    pub moderator_id: i64,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub created_at: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    pub updated_at: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminFeedCommentModerationBody {
    pub feed_id: String,
    pub reason: Option<String>,
    pub status: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminFeedInteractionQuery {
    pub feed_id: Option<String>,
    pub author_id: Option<i64>,
    pub user_id: Option<i64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminFeedInteractionStatsItem {
    pub feed_id: Option<String>,
    pub author_id: Option<i64>,
    pub user_id: Option<i64>,
    pub favorite_count: Option<i64>,
    pub share_count: Option<i64>,
    pub favorited: Option<bool>,
    pub follower_count: Option<i64>,
    pub followed: Option<bool>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminProtocolMethodQuery {
    pub domain: Option<String>,
    pub q: Option<String>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize, Clone)]
pub struct AdminProtocolMethodItem {
    pub domain: String,
    pub method_id: i32,
    pub name: String,
    pub request_type: Option<String>,
    pub response_type: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminProtocolMethodDomain {
    pub count: usize,
    pub name: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminProtocolMethodCatalog {
    pub domains: Vec<AdminProtocolMethodDomain>,
    pub methods: Vec<AdminProtocolMethodItem>,
    pub total: usize,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminUpdatesDiagnosticQuery {
    pub app_id: Option<i64>,
    pub user_id: Option<i64>,
    pub device_id: Option<i64>,
    pub pts: Option<i32>,
    pub qts: Option<i32>,
    pub date: Option<i32>,
    pub pts_limit: Option<i32>,
    pub qts_limit: Option<i32>,
    pub cleanup_limit: Option<usize>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminUpdatesBackendDiagnostic {
    pub storage: String,
    pub event_bus: String,
    pub counter_mode: String,
    pub counter_runtime: String,
    pub seq_queue_runtime: String,
    pub redis_seq_queue_enabled: bool,
    pub async_write_enabled: bool,
    pub memory_storage_instantiated: bool,
    pub basu_instantiated: bool,
    pub basu_pending_events: usize,
    pub mq_backlog: Option<AdminUpdatesMqBacklogDiagnostic>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminUpdatesMqPartitionBacklogDiagnostic {
    pub partition_id: u32,
    pub beginning_offset: Option<u64>,
    pub end_offset: Option<u64>,
    pub committed_offset: Option<u64>,
    pub lag: Option<u64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminUpdatesMqBacklogDiagnostic {
    pub backend: String,
    pub topic: String,
    pub consumer_group: Option<String>,
    pub supported: bool,
    pub backlog: Option<u64>,
    pub lag: Option<u64>,
    pub message_count: Option<u64>,
    pub partitions: Vec<AdminUpdatesMqPartitionBacklogDiagnostic>,
    pub sampled_at_ms: i64,
    pub error: Option<String>,
}

#[cfg(feature = "im")]
impl From<crate::updates::backlog::MqBacklogSnapshot> for AdminUpdatesMqBacklogDiagnostic {
    fn from(snapshot: crate::updates::backlog::MqBacklogSnapshot) -> Self {
        Self {
            backend: snapshot.backend.to_string(),
            topic: snapshot.topic,
            consumer_group: snapshot.consumer_group,
            supported: snapshot.supported,
            backlog: snapshot.backlog,
            lag: snapshot.lag,
            message_count: snapshot.message_count,
            partitions: snapshot
                .partitions
                .into_iter()
                .map(|partition| AdminUpdatesMqPartitionBacklogDiagnostic {
                    partition_id: partition.partition_id,
                    beginning_offset: partition.beginning_offset,
                    end_offset: partition.end_offset,
                    committed_offset: partition.committed_offset,
                    lag: partition.lag,
                })
                .collect(),
            sampled_at_ms: snapshot.sampled_at_ms,
            error: snapshot.error,
        }
    }
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminUpdatesStateDiagnostic {
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub pts: i64,
    pub qts: i64,
    pub seq: i64,
    pub date: i64,
    pub confirmed_qts: i64,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminUpdatesDifferenceDiagnostic {
    pub kind: String,
    pub requested_pts: i32,
    pub requested_qts: i32,
    pub requested_date: i32,
    pub pts_limit: Option<i32>,
    pub qts_limit: Option<i32>,
    pub updates_count: usize,
    pub users_count: usize,
    pub chats_count: usize,
    pub has_gap_or_too_long: bool,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminUpdatesCleanupTaskDiagnostic {
    pub id: String,
    pub partition: String,
    pub task_type: String,
    pub status: String,
    pub shard_id: i32,
    pub retry_count: i32,
    pub created_at: i64,
    pub scheduled_at: i64,
    pub started_at: Option<i64>,
    pub completed_at: Option<i64>,
    pub error_message: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminUpdatesDiagnosticState {
    pub app_id: Option<i64>,
    pub user_id: Option<i64>,
    pub device_id: Option<i64>,
    pub state: Option<AdminUpdatesStateDiagnostic>,
    pub backend: AdminUpdatesBackendDiagnostic,
    pub difference: Option<AdminUpdatesDifferenceDiagnostic>,
    pub pending_queue: Vec<AdminUpdatesCleanupTaskDiagnostic>,
    pub gaps: Vec<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminTenantAppMappingQuery {
    pub app_id: Option<i64>,
    pub tenant_id: Option<uuid::Uuid>,
    pub q: Option<String>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminTenantAppMappingBody {
    pub tenant_id: uuid::Uuid,
    pub app_id: i64,
    pub label: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminTenantAppMappingDeleteQuery {
    pub tenant_id: Option<uuid::Uuid>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminTenantAppMappingItem {
    pub tenant_id: uuid::Uuid,
    pub tenant_name: String,
    pub tenant_domain: String,
    pub tenant_status: String,
    pub app_id: i64,
    pub label: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminUserProfileUpdateBody {
    pub email: Option<String>,
    pub nickname: Option<String>,
    pub avatar: Option<String>,
    pub gender: Option<String>,
    pub age: Option<i32>,
    pub region: Option<String>,
    pub phone: Option<String>,
    pub is_active: Option<bool>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminUserCreateBody {
    pub tenant_id: Option<uuid::Uuid>,
    pub username: String,
    pub email: String,
    pub password: String,
    pub nickname: Option<String>,
    pub avatar: Option<String>,
    pub gender: Option<String>,
    pub age: Option<i32>,
    pub region: Option<String>,
    pub phone: Option<String>,
    pub is_active: Option<bool>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminChannelCreateBody {
    pub title: String,
    pub channel_type: ChannelType,
    pub creator_id: i64,
    pub username: Option<String>,
    pub about: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminChannelUpdateBody {
    pub title: Option<String>,
    pub username: Option<String>,
    pub photo_id: Option<String>,
    pub about: Option<String>,
    pub slowmode_seconds: Option<i32>,
    pub forum_enabled: Option<bool>,
    pub antispam_enabled: Option<bool>,
    pub join_request_required: Option<bool>,
    pub admin_rights_default: Option<i64>,
    pub banned_rights_default: Option<i64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminChannelMemberQuery {
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminChannelMemberBody {
    pub user_id: i64,
    pub role: Option<ChannelParticipantRole>,
    pub inviter_id: Option<i64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminChannelMemberUpdateBody {
    pub user_id: i64,
    pub admin_rights: Option<i64>,
    pub banned_rights: Option<i64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminChannelSlowmodeBody {
    pub slowmode_seconds: i32,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminChannelForumToggleBody {
    pub enabled: bool,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminJoinRequestQuery {
    pub channel_id: Option<i64>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminJoinRequestActionBody {
    pub user_id: i64,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminJoinRequestBatchBody {
    pub user_ids: Vec<i64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminMatchmakingQuery {
    pub game: Option<String>,
    pub mode: Option<String>,
    pub status: Option<MatchmakingStatus>,
    pub sort: Option<String>,
    pub preferred_creator_ids: Option<String>,
    pub creator_id: Option<i64>,
    pub start_time_after: Option<chrono::DateTime<chrono::Utc>>,
    pub start_time_before: Option<chrono::DateTime<chrono::Utc>>,
    pub has_open_seats: Option<bool>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminMatchmakingResponse {
    pub matchmaking: AdminMatchmakingItem,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminMatchmakingItem {
    #[serde(flatten)]
    pub matchmaking: MatchmakingEntity,
    pub chat_access_hash: Option<i64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminMatchmakingDiscoveryConfigUpdateBody {
    pub default_page_size: Option<u32>,
    pub max_page_size: Option<u32>,
    pub default_status: Option<Option<MatchmakingStatus>>,
    pub default_has_open_seats: Option<Option<bool>>,
    pub default_sort: Option<String>,
    pub recommend_enabled: Option<bool>,
    pub open_seats_weight: Option<f32>,
    pub start_time_weight: Option<f32>,
    pub waiting_status_weight: Option<f32>,
    pub preferred_creator_weight: Option<f32>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminJoinRequestBatchResult {
    pub approved: Vec<i64>,
    pub not_found: Vec<i64>,
    pub failed: Vec<i64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminJoinRequestBatchRejectResult {
    pub rejected: Vec<i64>,
    pub not_found: Vec<i64>,
    pub failed: Vec<i64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminReportQuery {
    pub app_id: Option<i64>,
    pub status: Option<ReportStatus>,
    pub target_type: Option<String>,
    pub reporter_user_id: Option<i64>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminReportItem {
    pub id: i64,
    pub status: String,
    pub resource_id: Option<String>,
    pub details: Option<serde_json::Value>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminReportActionBody {
    pub app_id: i64,
    pub reason: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminModerationKeywordCreateBody {
    pub keyword: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminModerationKeywordUpdateBody {
    pub keyword: Option<String>,
    pub enabled: Option<bool>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminModerationKeywordBatchUpdateBody {
    pub ids: Vec<i64>,
    pub enabled: bool,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminModerationKeywordBatchDeleteBody {
    pub ids: Vec<i64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminModerationKeywordBatchFailureDetail {
    pub id: i64,
    pub reason: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminModerationKeywordBatchResult {
    pub updated: Vec<i64>,
    pub not_found: Vec<i64>,
    pub failed: Vec<i64>,
    pub failed_details: Vec<AdminModerationKeywordBatchFailureDetail>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminMatchmakingTemplateCreateBody {
    pub title: String,
    pub game: String,
    pub mode: Option<String>,
    pub rank: Option<String>,
    pub total_seats: i32,
    pub enabled: Option<bool>,
    pub source_matchmaking_id: Option<i64>,
    pub metadata: Option<serde_json::Value>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminMatchmakingTemplateUpdateBody {
    pub title: Option<String>,
    pub game: Option<String>,
    pub mode: Option<String>,
    pub rank: Option<String>,
    pub total_seats: Option<i32>,
    pub enabled: Option<bool>,
    pub source_matchmaking_id: Option<Option<i64>>,
    pub metadata: Option<Option<serde_json::Value>>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminMatchmakingTemplateBatchUpdateBody {
    pub ids: Vec<i64>,
    pub enabled: Option<bool>,
    pub total_seats: Option<i32>,
    pub operation_note: Option<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminMatchmakingTemplateBatchDeleteBody {
    pub ids: Vec<i64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminMatchmakingTemplateBatchFailureDetail {
    pub id: i64,
    pub reason: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminAssistantRateLimit {
    pub max_per_minute: usize,
    pub window_seconds: u64,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminAssistantCommandItem {
    pub command: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    pub supports_argument: bool,
    pub enabled: bool,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminAssistantCommandsConfig {
    pub rate_limit: AdminAssistantRateLimit,
    pub max_argument_length: usize,
    pub commands: Vec<AdminAssistantCommandItem>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminBotListQuery {
    pub q: Option<String>,
    pub active: Option<bool>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminBotAccountUpsertBody {
    pub username: String,
    pub display_name: Option<String>,
    pub tenant_id: Option<uuid::Uuid>,
    pub active: Option<bool>,
    pub capabilities: Option<Vec<String>>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminBotAccountStatusBody {
    pub active: bool,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminBotCapabilityItem {
    pub key: String,
    pub title: String,
    pub status: String,
    pub protocol_methods: Vec<String>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminBotListItem {
    pub id: i64,
    pub username: String,
    pub display_name: Option<String>,
    pub tenant_id: uuid::Uuid,
    pub active: bool,
    pub source: String,
    pub capabilities: Vec<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminBotCatalog {
    pub items: Vec<AdminBotListItem>,
    pub capabilities: Vec<AdminBotCapabilityItem>,
    pub source: String,
    pub total: usize,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminAssistantCommandsConfigUpdateBody {
    pub enabled_commands: Option<Vec<String>>,
    pub max_argument_length: Option<usize>,
    pub rate_limit_max_per_minute: Option<usize>,
    pub rate_limit_window_seconds: Option<u64>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminMatchmakingTemplateBatchResult {
    pub updated: Vec<i64>,
    pub not_found: Vec<i64>,
    pub failed: Vec<i64>,
    pub failed_details: Vec<AdminMatchmakingTemplateBatchFailureDetail>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(not(feature = "diesel-backend"), allow(dead_code))]
pub struct AdminAuditQuery {
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub user_id: Option<i64>,
    pub action: Option<AuditAction>,
    pub resource_type: Option<String>,
    pub resource_id: Option<String>,
    pub success: Option<bool>,
    pub start_time: Option<chrono::DateTime<chrono::Utc>>,
    pub end_time: Option<chrono::DateTime<chrono::Utc>>,
}

/// CSV field escaping shared by audit export (core) and report export (im).
fn csv_escape_field(value: &str) -> String {
    if value.contains(',') || value.contains('\n') || value.contains('\r') || value.contains('"') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn normalize_pagination(page: Option<u32>, page_size: Option<u32>) -> Pagination {
    let page = page.unwrap_or(1).max(1);
    let page_size = page_size.unwrap_or(50).clamp(1, 200);
    Pagination::new(page, page_size)
}

fn parse_optional_bool(value: &Option<String>) -> Option<bool> {
    value.as_ref().and_then(|raw| {
        let normalized = raw.trim().to_lowercase();
        match normalized.as_str() {
            "1" | "true" => Some(true),
            "0" | "false" => Some(false),
            _ => None,
        }
    })
}

fn parse_optional_u32(value: &Option<String>) -> Option<u32> {
    value
        .as_ref()
        .and_then(|raw| raw.trim().parse::<u32>().ok())
}

#[cfg(feature = "im")]
fn derive_channel_access_hash(channel_id: i64) -> i64 {
    let seed = channel_id as u64;
    let mixed = seed.wrapping_mul(0x9E37_79B1_85EB_CA87).rotate_left(17) ^ 0xC2B2_AE3D_27D4_EB4F;
    let access_hash = (mixed & i64::MAX as u64) as i64;
    if access_hash == 0 {
        1
    } else {
        access_hash
    }
}

#[cfg(feature = "im")]
fn map_admin_chat(chat: ChatEntity) -> AdminChatItem {
    AdminChatItem { chat }
}

#[cfg(feature = "im")]
fn map_admin_chat_participant(participant: ChatParticipantEntity) -> AdminChatParticipantItem {
    AdminChatParticipantItem { participant }
}

#[cfg(feature = "im")]
fn map_admin_channel(channel: ChannelEntity) -> AdminChannelItem {
    AdminChannelItem {
        access_hash: derive_channel_access_hash(channel.id),
        channel,
    }
}

#[cfg(feature = "im")]
fn map_admin_message_search_item(
    message: MessageEntity,
    source: &'static str,
) -> AdminMessageSearchItem {
    AdminMessageSearchItem {
        id: message.id,
        app_id: message.app_id,
        sender_id: message.sender_id,
        message_type: message.message_type,
        target_type: message.target_type,
        target_id: message.target_id,
        content: message.content,
        metadata: message.metadata,
        created_at: message.created_at,
        source: source.to_string(),
    }
}

#[cfg(feature = "im")]
fn map_admin_matchmaking(matchmaking: MatchmakingEntity) -> AdminMatchmakingItem {
    let chat_access_hash = if matchmaking.chat_id > 0 {
        Some(derive_channel_access_hash(matchmaking.chat_id))
    } else {
        None
    };
    AdminMatchmakingItem {
        chat_access_hash,
        matchmaking,
    }
}

fn repository_error_response(i18n: &I18n, locale: &str, err: RepositoryError) -> HttpResponse {
    let code: ErrorCode = err.into();
    let msg = i18n.error(locale, code.i18n_key());
    ErrorResponse::new(code, msg).to_response(code.http_status())
}

#[cfg(feature = "im")]
async fn approve_join_request(
    messaging_service: &IntegratedMessagingService,
    channel_id: i64,
    user_id: i64,
) -> Result<(bool, bool), RepositoryError> {
    let join_repo = messaging_service
        .repository_manager()
        .database_manager()
        .join_request_repository();
    let participant_repo = messaging_service
        .repository_manager()
        .database_manager()
        .channel_participant_repository();
    let channel_repo = messaging_service
        .repository_manager()
        .database_manager()
        .channel_repository();

    let request_exists = join_repo.exists(channel_id, user_id).await?;
    if !request_exists {
        return Ok((false, false));
    }

    let participant = NewChannelParticipantEntity {
        channel_id,
        user_id,
        role: ChannelParticipantRole::Subscriber,
        inviter_id: None,
    };

    let mut participant_added = false;
    match participant_repo.add(participant).await {
        Ok(_) => {
            participant_added = true;
            if let Err(err) = channel_repo.update_participant_count(channel_id, 1).await {
                let _ = participant_repo.remove(channel_id, user_id).await;
                return Err(err);
            }
        }
        Err(RepositoryError::AlreadyExists(_)) => {}
        Err(err) => return Err(err),
    }

    let request_removed = join_repo.remove(channel_id, user_id).await?;
    Ok((request_removed, participant_added))
}

fn analytics_configuration_error_response(i18n: &I18n, locale: &str, detail: &str) -> HttpResponse {
    let code = ErrorCode::General;
    let msg = i18n.error(locale, code.i18n_key());
    ErrorResponse::new(code, msg)
        .with_details(json!({ "detail": detail }))
        .to_response(StatusCode::SERVICE_UNAVAILABLE)
}

#[cfg(feature = "im")]
fn map_admin_report_item(
    report: crate::repository::chat_channel_entities::ReportEntity,
) -> AdminReportItem {
    AdminReportItem {
        id: report.id,
        status: report.status.to_string(),
        resource_id: report.target_id,
        details: report.details,
        created_at: report.created_at,
    }
}

#[cfg(feature = "im")]
const ACCOUNT_PROFILE_METADATA_KEY: &str = "__account_profile_metadata";
#[cfg(feature = "im")]
const ACCOUNT_PROFILE_METADATA_TYPE: &str = "apm";
#[cfg(feature = "im")]
const ACCOUNT_PROFILE_METADATA_TYPE_LEGACY: &str = "account_profile_metadata";

#[cfg(feature = "im")]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StoredProfileMetadata {
    about: Option<String>,
    gender: Option<String>,
    age: Option<i32>,
    region: Option<String>,
}

#[cfg(feature = "im")]
fn storage_rules_to_json_payload(
    rules: &[PrivacyRuleEntity],
    expected_type: &str,
) -> Option<String> {
    let prefix = format!("{}:", expected_type);
    for rule in rules {
        if let Some(payload) = rule.variant.strip_prefix(&prefix) {
            return Some(payload.to_string());
        }
    }
    None
}

#[cfg(feature = "im")]
fn json_payload_to_storage_rules(payload_type: &str, payload: &str) -> Vec<PrivacyRuleEntity> {
    vec![PrivacyRuleEntity {
        variant: format!("{}:{}", payload_type, payload),
        user_ids: vec![],
        chat_ids: vec![],
    }]
}

#[cfg(feature = "im")]
async fn resolve_profile_protocol_user_id(
    _messaging_service: &IntegratedMessagingService,
    user_id: i64,
) -> Result<i64, RepositoryError> {
    Ok(user_id.max(1))
}

#[cfg(feature = "im")]
async fn load_profile_metadata(
    contact_repo: &dyn ContactRepository,
    protocol_user_id: i64,
) -> Result<StoredProfileMetadata, RepositoryError> {
    let rules = contact_repo
        .get_privacy_rules(protocol_user_id, ACCOUNT_PROFILE_METADATA_KEY)
        .await?;
    let payload = storage_rules_to_json_payload(&rules, ACCOUNT_PROFILE_METADATA_TYPE)
        .or_else(|| storage_rules_to_json_payload(&rules, ACCOUNT_PROFILE_METADATA_TYPE_LEGACY));
    match payload {
        Some(value) => {
            Ok(serde_json::from_str::<StoredProfileMetadata>(&value).unwrap_or_default())
        }
        None => Ok(StoredProfileMetadata::default()),
    }
}

#[cfg(feature = "im")]
async fn save_profile_metadata(
    contact_repo: &dyn ContactRepository,
    protocol_user_id: i64,
    metadata: &StoredProfileMetadata,
) -> Result<(), RepositoryError> {
    let payload = serde_json::to_string(metadata).map_err(|err| {
        RepositoryError::Internal(format!("serialize profile metadata failed: {err}"))
    })?;
    contact_repo
        .set_privacy_rules(
            protocol_user_id,
            ACCOUNT_PROFILE_METADATA_KEY.to_string(),
            json_payload_to_storage_rules(ACCOUNT_PROFILE_METADATA_TYPE, &payload),
        )
        .await
}

fn normalize_optional_text(value: Option<String>) -> Option<String> {
    value.and_then(|raw| {
        let normalized = raw.trim();
        if normalized.is_empty() {
            None
        } else {
            Some(normalized.to_string())
        }
    })
}

#[cfg(feature = "im")]
fn map_admin_user_profile(
    user: UserEntity,
    metadata: StoredProfileMetadata,
) -> AdminUserProfileItem {
    AdminUserProfileItem {
        id: user.id,
        tenant_id: user.tenant_id,
        username: user.username,
        email: user.email,
        nickname: user.real_name,
        avatar: user.avatar,
        gender: metadata.gender,
        age: metadata.age,
        region: metadata.region,
        phone: user.phone,
        is_active: user.is_active,
        created_at: user.created_at,
        updated_at: user.updated_at,
    }
}

#[cfg(feature = "im")]
pub(super) fn map_admin_user_session_item(user: UserEntity) -> AdminUserSessionItem {
    AdminUserSessionItem {
        session_id: format!("account-session:{}", user.id),
        user_id: user.id,
        tenant_id: user.tenant_id,
        username: user.username,
        email: user.email,
        status: if user.is_active {
            "active".to_string()
        } else {
            "disabled".to_string()
        },
        token_scope: "account".to_string(),
        created_at: user.created_at,
        last_seen_at: user.updated_at,
        expires_at: None,
        source: "user_repository".to_string(),
    }
}

#[cfg(feature = "im")]
pub(super) fn map_admin_refresh_session_item(row: AdminRefreshSessionRow) -> AdminUserSessionItem {
    let now = chrono::Utc::now();
    let status = if row.revoked_at.is_some() {
        "revoked"
    } else if row.expires_at <= now {
        "expired"
    } else {
        "active"
    };
    AdminUserSessionItem {
        session_id: format!(
            "refresh:{}",
            &row.token_hash[..row.token_hash.len().min(12)]
        ),
        user_id: row.user_id,
        tenant_id: row.tenant_id,
        username: row.username,
        email: row.email,
        status: status.to_string(),
        token_scope: "refresh".to_string(),
        created_at: row.created_at,
        last_seen_at: row.last_seen_at,
        expires_at: Some(row.expires_at),
        source: "auth_refresh_sessions".to_string(),
    }
}

#[cfg(feature = "im")]
pub(super) fn map_admin_user_device_baseline_item(user: UserEntity) -> AdminUserDeviceItem {
    AdminUserDeviceItem {
        app_id: None,
        user_id: user.id,
        tenant_id: user.tenant_id,
        username: user.username,
        device_id: None,
        device_model: None,
        system_version: None,
        app_version: None,
        platform: "unknown".to_string(),
        status: if user.is_active {
            "account_active".to_string()
        } else {
            "account_disabled".to_string()
        },
        first_seen_at: Some(user.created_at),
        last_ip: None,
        profile_source: "user_repository".to_string(),
        push_registered: false,
        revoked_at: None,
        token_registered_at: None,
        user_agent: None,
        last_seen_at: user.updated_at,
        source: "user_repository".to_string(),
    }
}

#[cfg(feature = "im")]
#[derive(Debug, Clone)]
pub(super) struct AdminUserDeviceProfileRow {
    pub app_id: i64,
    pub user_id: i64,
    pub tenant_id: uuid::Uuid,
    pub username: String,
    pub device_id: i64,
    pub device_model: Option<String>,
    pub system_version: Option<String>,
    pub app_version: Option<String>,
    pub platform: String,
    pub status: String,
    pub first_seen_at: chrono::DateTime<chrono::Utc>,
    pub last_seen_at: chrono::DateTime<chrono::Utc>,
    pub last_ip: Option<String>,
    pub user_agent: Option<String>,
    pub revoked_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[cfg(feature = "im")]
/// Push-registered devices of `user` that have no device profile row.
///
/// S4-C08 (P2-IM): the plaintext per-user push token store is retired; push endpoints live only in the
/// sealed `device_token_endpoints`, which are owned per (user, device) and are reported through the device
/// profiles (`query_device_push_token_map`). There is no user-level token listing any more.
pub(super) async fn query_device_push_tokens(
    messaging_service: &IntegratedMessagingService,
    user: &UserEntity,
    app_id_filter: Option<i64>,
) -> Result<Vec<AdminUserDeviceItem>, RepositoryError> {
    let _ = (messaging_service, user, app_id_filter);
    Ok(Vec::new())
}

#[cfg(feature = "im")]
/// Owner scope of one device profile in `device_token_endpoints`.
fn endpoint_owner_scope(tenant_id: uuid::Uuid, app_id: i64, user_id: i64, device_id: i64) -> crate::repository::DeviceTokenEndpointOwnerScope {
    crate::repository::DeviceTokenEndpointOwnerScope {
        tenant_id,
        app_id,
        owner: crate::repository::DeviceTokenOwnerRelation { user_id, device_id },
    }
}

#[cfg(feature = "im")]
/// Push registration time per device profile, read from the sealed endpoints (S4-C08).
pub(super) async fn query_device_push_token_map(
    messaging_service: &IntegratedMessagingService,
    profiles: &[AdminUserDeviceProfileRow],
) -> Result<std::collections::HashMap<(i64, i64, i64), i64>, RepositoryError> {
    let repository = messaging_service
        .repository_manager()
        .database_manager()
        .device_token_endpoint_repository()?;
    let mut tokens = std::collections::HashMap::new();
    for profile in profiles {
        let scope = endpoint_owner_scope(profile.tenant_id, profile.app_id, profile.user_id, profile.device_id);
        let endpoints = repository.list_for_owner(&scope).await?;
        if let Some(registered_at) = endpoints.iter().map(|endpoint| endpoint.created_at.timestamp()).min() {
            tokens.insert((profile.app_id, profile.user_id, profile.device_id), registered_at);
        }
    }
    Ok(tokens)
}

#[cfg(feature = "im")]
/// Removes the device's owner relation from every push endpoint it holds (S4-C08: sealed endpoints only).
/// Returns true when at least one relation was removed.
pub(super) async fn delete_device_push_token(
    messaging_service: &IntegratedMessagingService,
    tenant_id: uuid::Uuid,
    app_id: i64,
    user_id: i64,
    device_id: i64,
) -> Result<bool, String> {
    let repository = messaging_service
        .repository_manager()
        .database_manager()
        .device_token_endpoint_repository()
        .map_err(|error| error.to_string())?;
    let scope = endpoint_owner_scope(tenant_id, app_id, user_id, device_id);
    let endpoints = repository.list_for_owner(&scope).await.map_err(|error| error.to_string())?;
    let mut removed = false;
    for endpoint in endpoints {
        removed |= repository
            .unregister(&endpoint.key, scope.owner, endpoint.owner_snapshot.clone(), Some(endpoint.version))
            .await
            .map_err(|error| error.to_string())?;
    }
    Ok(removed)
}

#[cfg(feature = "im")]
fn map_matchmaking_template_item(template: MatchmakingTemplateEntity) -> serde_json::Value {
    json!({
        "id": template.id,
        "title": template.title,
        "game": template.game,
        "mode": template.mode,
        "rank": template.rank,
        "total_seats": template.total_seats,
        "enabled": template.enabled,
        "created_from_matchmaking_id": template.source_matchmaking_id,
        "metadata": template.metadata,
        "created_at": template.created_at,
        "updated_at": template.updated_at,
    })
}

#[cfg(feature = "im")]
fn build_admin_assistant_commands_config() -> AdminAssistantCommandsConfig {
    let runtime = assistant_runtime_config();
    let enabled_commands: HashSet<&str> = runtime
        .enabled_commands
        .iter()
        .map(String::as_str)
        .collect();
    let commands = assistant_command_catalog()
        .into_iter()
        .map(|item| AdminAssistantCommandItem {
            command: item.command.to_string(),
            description: item.description.to_string(),
            action: item.action.map(|value| value.to_string()),
            supports_argument: item.supports_argument,
            enabled: enabled_commands.contains(item.command),
        })
        .collect();

    AdminAssistantCommandsConfig {
        rate_limit: AdminAssistantRateLimit {
            max_per_minute: runtime.rate_limit_max_per_minute,
            window_seconds: runtime.rate_limit_window_seconds,
        },
        max_argument_length: runtime.max_argument_length,
        commands,
    }
}

#[cfg(feature = "im")]
fn admin_bot_capabilities() -> Vec<AdminBotCapabilityItem> {
    vec![
        AdminBotCapabilityItem {
            key: "info".to_string(),
            title: "Bot 资料".to_string(),
            status: "available".to_string(),
            protocol_methods: vec![
                "bots.getBotInfo".to_string(),
                "bots.setBotInfo".to_string(),
                "bots.getPopularAppBots".to_string(),
                "bots.getBotRecommendations".to_string(),
            ],
        },
        AdminBotCapabilityItem {
            key: "commands".to_string(),
            title: "命令与菜单".to_string(),
            status: "available".to_string(),
            protocol_methods: vec![
                "bots.setBotCommands".to_string(),
                "bots.resetBotCommands".to_string(),
                "bots.getBotMenuButton".to_string(),
                "bots.setBotMenuButton".to_string(),
            ],
        },
        AdminBotCapabilityItem {
            key: "webview".to_string(),
            title: "WebView 与回调".to_string(),
            status: "available".to_string(),
            protocol_methods: vec![
                "bots.invokeWebViewCustomMethod".to_string(),
                "bots.answerWebhookJSONQuery".to_string(),
                "messages.getBotCallbackAnswer".to_string(),
            ],
        },
        AdminBotCapabilityItem {
            key: "preview_media".to_string(),
            title: "预览媒体".to_string(),
            status: "available".to_string(),
            protocol_methods: vec![
                "bots.getPreviewInfo".to_string(),
                "bots.getPreviewMedias".to_string(),
                "bots.addPreviewMedia".to_string(),
                "bots.editPreviewMedia".to_string(),
                "bots.deletePreviewMedia".to_string(),
            ],
        },
    ]
}

#[cfg(feature = "im")]
fn admin_bot_known_capability_keys() -> HashSet<String> {
    admin_bot_capabilities()
        .into_iter()
        .map(|item| item.key)
        .collect()
}

#[cfg(feature = "im")]
fn normalize_admin_bot_capabilities(input: Option<Vec<String>>) -> Result<Vec<String>, String> {
    let known = admin_bot_known_capability_keys();
    let mut result = Vec::new();
    let raw = input.unwrap_or_else(|| known.iter().cloned().collect());
    for item in raw {
        let key = item.trim().to_string();
        if key.is_empty() || result.iter().any(|existing| existing == &key) {
            continue;
        }
        if !known.contains(&key) {
            return Err(format!("unsupported bot capability: {}", key));
        }
        result.push(key);
    }
    if result.is_empty() {
        return Err("at least one capability is required".to_string());
    }
    result.sort();
    Ok(result)
}

#[cfg(feature = "im")]
fn admin_bot_item_from_entity(entity: AdminBotAccountEntity) -> AdminBotListItem {
    AdminBotListItem {
        id: entity.id,
        username: entity.username,
        display_name: entity.display_name,
        tenant_id: entity.tenant_id,
        active: entity.active,
        source: "admin_bot_accounts".to_string(),
        capabilities: entity.capabilities,
        created_at: entity.created_at,
        updated_at: entity.updated_at,
    }
}

#[cfg(feature = "im")]
fn to_matchmaking_template_create(
    body: AdminMatchmakingTemplateCreateBody,
) -> NewMatchmakingTemplateEntity {
    NewMatchmakingTemplateEntity {
        title: body.title,
        game: body.game,
        mode: body.mode,
        rank: body.rank,
        total_seats: body.total_seats,
        enabled: body.enabled.unwrap_or(true),
        source_matchmaking_id: body.source_matchmaking_id,
        metadata: body.metadata,
    }
}

#[cfg(feature = "im")]
fn to_matchmaking_template_update(
    body: AdminMatchmakingTemplateUpdateBody,
) -> UpdateMatchmakingTemplateEntity {
    UpdateMatchmakingTemplateEntity {
        title: body.title,
        game: body.game,
        mode: body.mode,
        rank: body.rank,
        total_seats: body.total_seats,
        enabled: body.enabled,
        source_matchmaking_id: body.source_matchmaking_id,
        metadata: body.metadata,
    }
}

#[cfg(feature = "im")]
fn normalize_positive_ids(ids: Vec<i64>) -> Vec<i64> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for id in ids {
        if id <= 0 {
            continue;
        }
        if seen.insert(id) {
            result.push(id);
        }
    }
    result
}
