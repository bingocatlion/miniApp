#![allow(dead_code)]

//! 数据库无关的实体定义
//!
//! 这些实体不依赖任何特定数据库，用于 Repository 接口

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// ============================================================================
// User Entity
// ============================================================================

/// 用户实体 (数据库无关)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserEntity {
    pub id: i64,
    pub tenant_id: Uuid,
    pub username: String,
    pub email: String,
    #[serde(skip_serializing)]
    pub password_hash: String,
    pub real_name: Option<String>,
    pub avatar: Option<String>,
    pub phone: Option<String>,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
}

/// Display fields read from an active platform user within a verified IM application.
#[cfg(feature = "im")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformImUserProfile {
    pub nickname: Option<String>,
}

/// 新建用户实体
#[derive(Debug, Clone)]
pub struct NewUserEntity {
    pub id: i64,
    pub tenant_id: Uuid,
    pub username: String,
    pub email: String,
    pub password_hash: String,
    pub real_name: Option<String>,
    pub avatar: Option<String>,
    pub phone: Option<String>,
    pub is_active: bool,
}

impl NewUserEntity {
    pub fn new(
        id: i64,
        tenant_id: Uuid,
        username: String,
        email: String,
        password_hash: String,
    ) -> Self {
        Self {
            id,
            tenant_id,
            username,
            email,
            password_hash,
            real_name: None,
            avatar: None,
            phone: None,
            is_active: true,
        }
    }
}

/// 更新用户实体
#[derive(Debug, Clone, Default)]
pub struct UpdateUserEntity {
    pub email: Option<String>,
    pub real_name: Option<String>,
    pub avatar: Option<String>,
    pub phone: Option<String>,
    pub is_active: Option<bool>,
    pub password_hash: Option<String>,
}

// ============================================================================
// Tenant Entity
// ============================================================================

/// 租户实体 (数据库无关)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TenantEntity {
    pub id: Uuid,
    pub name: String,
    pub domain: String,
    pub config: Option<serde_json::Value>,
    pub status: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建租户实体
#[derive(Debug, Clone)]
pub struct NewTenantEntity {
    pub id: Uuid,
    pub name: String,
    pub domain: String,
    pub config: Option<serde_json::Value>,
    pub status: Option<String>,
}

impl NewTenantEntity {
    pub fn new(name: String, domain: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            name,
            domain,
            config: None,
            status: Some("active".to_string()),
        }
    }
}

/// 更新租户实体
#[derive(Debug, Clone, Default)]
pub struct UpdateTenantEntity {
    pub name: Option<String>,
    pub domain: Option<String>,
    pub config: Option<serde_json::Value>,
    pub status: Option<String>,
}

/// 租户 app 映射实体。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TenantAppMappingEntity {
    pub tenant_id: Uuid,
    pub tenant_name: String,
    pub tenant_domain: String,
    pub tenant_status: String,
    pub app_id: i64,
    pub label: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 租户 app 映射查询过滤器。
#[derive(Debug, Clone, Default)]
pub struct TenantAppMappingFilter {
    pub tenant_id: Option<Uuid>,
    pub app_id: Option<i64>,
    pub search: Option<String>,
}

// ============================================================================
// Admin Bot Account Entity
// ============================================================================

/// 管理后台机器人账号实体，供 SQL 与非 SQL 后端共享。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminBotAccountEntity {
    pub id: i64,
    pub tenant_id: Uuid,
    pub username: String,
    pub display_name: Option<String>,
    pub active: bool,
    pub capabilities: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 管理后台机器人账号查询过滤器。
#[derive(Debug, Clone, Default)]
pub struct AdminBotAccountFilter {
    pub tenant_id: Option<Uuid>,
    pub keyword: Option<String>,
    pub active: Option<bool>,
}

// ============================================================================
// Auth Refresh Session Entity
// ============================================================================

/// Authentication refresh token session entity shared by SQL and non-SQL backends.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthRefreshSessionEntity {
    pub tenant_id: Uuid,
    /// Tenant-local application domain. This is never inferred from a client payload.
    pub app_id: i64,
    pub user_id: i64,
    /// Registered device that owns this authorization session.
    pub device_id: i64,
    /// Transport session bound during the trusted login handshake.
    pub protocol_session_id: i64,
    /// Server-issued, stable authorization session identifier (JWT JTI).
    pub auth_session_id: Uuid,
    pub token_hash: String,
    pub token_prefix: String,
    pub user_agent: Option<String>,
    pub platform_id: Option<String>,
    pub ip: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

/// New or updated refresh token session entity.
#[derive(Debug, Clone)]
pub struct NewAuthRefreshSessionEntity {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub protocol_session_id: i64,
    pub auth_session_id: Uuid,
    pub token_hash: String,
    pub token_prefix: String,
    pub user_agent: Option<String>,
    pub platform_id: Option<String>,
    pub ip: Option<String>,
    pub expires_at: DateTime<Utc>,
}

/// Admin refresh token session query filter.
#[derive(Debug, Clone, Default)]
pub struct AuthRefreshSessionFilter {
    pub tenant_id: Option<Uuid>,
    pub app_id: Option<i64>,
    pub user_id: Option<i64>,
    pub device_id: Option<i64>,
    pub revoked: Option<bool>,
    pub active: Option<bool>,
}

/// Exact, server-verified identity of a revocable authorization session.
///
/// ApiMethodId deliberately does not appear here: it is a fixed wire routing
/// discriminator, not authentication state and must never be persisted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthSessionScope {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub protocol_session_id: i64,
    pub auth_session_id: Uuid,
}

impl AuthSessionScope {
    /// Reject invalid scopes before they reach a storage backend.
    pub fn validate(&self) -> Result<(), String> {
        if self.app_id <= 0 {
            return Err("app_id must be positive".to_string());
        }
        if self.user_id <= 0 {
            return Err("user_id must be positive".to_string());
        }
        if self.device_id <= 0 {
            return Err("device_id must be positive".to_string());
        }
        if self.protocol_session_id <= 0 {
            return Err("protocol_session_id must be positive".to_string());
        }
        if self.auth_session_id.is_nil() {
            return Err("auth_session_id must not be nil".to_string());
        }
        Ok(())
    }
}

// ============================================================================
// Authorization Policy Entity
// ============================================================================

/// Tenant-and-application scoped authorization lifetime policy identity.
///
/// A policy is intentionally broader than one authorization session. Exact
/// session identifiers are only used when an expired policy requires a scoped
/// revocation. `ApiMethodId` is routing metadata and never persisted here.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AuthorizationPolicyScope {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub user_id: i64,
}

impl AuthorizationPolicyScope {
    /// Reject incomplete server-verified ownership scopes before persistence.
    pub fn validate(&self) -> Result<(), String> {
        if self.tenant_id.is_nil() {
            return Err("tenant_id must not be nil".to_string());
        }
        if self.app_id <= 0 {
            return Err("app_id must be positive".to_string());
        }
        if self.user_id <= 0 {
            return Err("user_id must be positive".to_string());
        }
        Ok(())
    }
}

/// Durable authorization lifetime policy with an optimistic-concurrency version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizationPolicyEntity {
    pub scope: AuthorizationPolicyScope,
    pub authorization_ttl_days: i32,
    pub version: i64,
    pub updated_at: DateTime<Utc>,
    pub updated_by_session_id: Uuid,
}

impl AuthorizationPolicyEntity {
    /// Construct one already-validated policy update at the current UTC time.
    pub fn new(
        scope: AuthorizationPolicyScope,
        authorization_ttl_days: i32,
        version: i64,
        updated_by_session_id: Uuid,
    ) -> Self {
        Self {
            scope,
            authorization_ttl_days,
            version,
            updated_at: Utc::now(),
            updated_by_session_id,
        }
    }
}

/// Result of one atomic authorization policy update.
///
/// Every listed session was revoked in the same durable transaction as the
/// policy, audit record, and its two outbox delivery intents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizationPolicyUpdateOutcome {
    pub policy: AuthorizationPolicyEntity,
    pub revoked_sessions: Vec<AuthSessionScope>,
}

// ============================================================================
// Device Push Token Entity
// ============================================================================

/// Server-verified ownership scope for one device push token.
///
/// ApiMethodId is intentionally absent: it only identifies the wire request
/// type and must never become persisted authorization or token state.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DevicePushTokenScope {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
}

impl DevicePushTokenScope {
    /// Reject invalid identity before dispatching a repository request.
    pub fn validate(&self) -> Result<(), String> {
        if self.tenant_id.is_nil() {
            return Err("tenant_id must not be nil".to_string());
        }
        if self.app_id <= 0 {
            return Err("app_id must be positive".to_string());
        }
        if self.user_id <= 0 {
            return Err("user_id must be positive".to_string());
        }
        if self.device_id <= 0 {
            return Err("device_id must be positive".to_string());
        }
        Ok(())
    }
}

/// Server-verified ownership scope for all of one user's device tokens.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DevicePushTokenUserScope {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub user_id: i64,
}

impl DevicePushTokenUserScope {
    /// Reject invalid identity before listing or deleting user-scoped tokens.
    pub fn validate(&self) -> Result<(), String> {
        if self.tenant_id.is_nil() {
            return Err("tenant_id must not be nil".to_string());
        }
        if self.app_id <= 0 {
            return Err("app_id must be positive".to_string());
        }
        if self.user_id <= 0 {
            return Err("user_id must be positive".to_string());
        }
        Ok(())
    }
}

/// External push provider selected by an explicitly configured mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevicePushProvider {
    Fcm,
    Apns,
    Harmony,
}

impl DevicePushProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fcm => "fcm",
            Self::Apns => "apns",
            Self::Harmony => "harmony",
        }
    }
}

/// Persisted push token record. Token access is restricted to the delivery boundary.
#[derive(Debug, Clone)]
pub struct DevicePushTokenEntity {
    pub scope: DevicePushTokenScope,
    pub provider: DevicePushProvider,
    pub token: String,
    pub token_hash: String,
    pub registered_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Input for a token registration or idempotent replacement.
#[derive(Debug, Clone)]
pub struct NewDevicePushTokenEntity {
    pub scope: DevicePushTokenScope,
    pub provider: DevicePushProvider,
    pub token: String,
    pub token_hash: String,
}

impl NewDevicePushTokenEntity {
    /// Validate data that is safe to hand to every native backend.
    pub fn validate(&self) -> Result<(), String> {
        self.scope.validate()?;
        if self.token.trim().is_empty() {
            return Err("token must not be empty".to_string());
        }
        if self.token_hash.trim().is_empty() {
            return Err("token_hash must not be empty".to_string());
        }
        Ok(())
    }
}

/// Complete server-verified scope for one device profile.
///
/// Client supplied InitConnection fields must never select this scope.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeviceProfileScope {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
}

impl DeviceProfileScope {
    /// Validate the immutable storage scope before reaching a backend.
    pub fn validate(&self) -> Result<(), String> {
        if self.tenant_id.is_nil() {
            return Err("tenant_id must not be nil".to_string());
        }
        if self.app_id <= 0 {
            return Err("app_id must be positive".to_string());
        }
        if self.user_id <= 0 {
            return Err("user_id must be positive".to_string());
        }
        if self.device_id <= 0 {
            return Err("device_id must be positive".to_string());
        }
        Ok(())
    }
}

/// Bounded, non-sensitive metadata reported during a connection bootstrap.
#[derive(Debug, Clone)]
pub struct NewDeviceProfileEntity {
    pub scope: DeviceProfileScope,
    pub platform: String,
    pub device_model: String,
    pub system_version: String,
    pub app_version: String,
    pub locale: String,
    pub capabilities: Vec<String>,
}

impl NewDeviceProfileEntity {
    /// Validate only data that every native backend can safely persist.
    pub fn validate(&self) -> Result<(), String> {
        self.scope.validate()?;
        for (field, value, maximum) in [
            ("platform", &self.platform, 64),
            ("device_model", &self.device_model, 256),
            ("system_version", &self.system_version, 128),
            ("app_version", &self.app_version, 128),
            ("locale", &self.locale, 64),
        ] {
            if value.trim().is_empty() || value.len() > maximum {
                return Err(format!(
                    "{field} must be non-empty and at most {maximum} bytes"
                ));
            }
        }
        if self.capabilities.len() > 32
            || self
                .capabilities
                .iter()
                .any(|capability| capability.trim().is_empty() || capability.len() > 64)
        {
            return Err(
                "capabilities must contain at most 32 non-empty values of at most 64 bytes"
                    .to_string(),
            );
        }
        Ok(())
    }
}

/// Persisted, server-scoped device profile metadata.
#[derive(Debug, Clone)]
pub struct DeviceProfileEntity {
    pub scope: DeviceProfileScope,
    pub platform: String,
    pub device_model: String,
    pub system_version: String,
    pub app_version: String,
    pub locale: String,
    pub capabilities: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub version: i64,
}

// ============================================================================
// Menu Entity
// ============================================================================

/// 菜单实体 (数据库无关)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MenuEntity {
    pub id: i32,
    pub tenant_id: Option<Uuid>,
    pub parent_id: i32,
    pub path: String,
    pub name: String,
    pub component: Option<String>,
    pub redirect: Option<String>,
    pub title: String,
    pub icon: Option<String>,
    pub order_no: i32,
    pub status: i32,
    pub hide_menu: bool,
    pub hide_breadcrumb: bool,
    pub hide_children_in_menu: bool,
    pub affix: bool,
    pub frame_src: Option<String>,
    pub permission_code: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
}

/// 新建菜单实体
#[derive(Debug, Clone)]
pub struct NewMenuEntity {
    pub tenant_id: Option<Uuid>,
    pub parent_id: i32,
    pub path: String,
    pub name: String,
    pub component: Option<String>,
    pub redirect: Option<String>,
    pub title: String,
    pub icon: Option<String>,
    pub order_no: i32,
    pub status: i32,
    pub hide_menu: bool,
    pub hide_breadcrumb: bool,
    pub hide_children_in_menu: bool,
    pub affix: bool,
    pub frame_src: Option<String>,
    pub permission_code: Option<String>,
}

impl NewMenuEntity {
    pub fn new(tenant_id: Uuid, path: String, name: String) -> Self {
        Self {
            tenant_id: Some(tenant_id),
            parent_id: 0,
            path,
            name: name.clone(),
            component: None,
            redirect: None,
            title: name,
            icon: None,
            order_no: 0,
            status: 1,
            hide_menu: false,
            hide_breadcrumb: false,
            hide_children_in_menu: false,
            affix: false,
            frame_src: None,
            permission_code: None,
        }
    }
}

/// 更新菜单实体
#[derive(Debug, Clone, Default)]
pub struct UpdateMenuEntity {
    pub parent_id: Option<i32>,
    pub path: Option<String>,
    pub name: Option<String>,
    pub component: Option<String>,
    pub redirect: Option<String>,
    pub title: Option<String>,
    pub icon: Option<String>,
    pub order_no: Option<i32>,
    pub status: Option<i32>,
    pub hide_menu: Option<bool>,
    pub hide_breadcrumb: Option<bool>,
    pub hide_children_in_menu: Option<bool>,
    pub affix: Option<bool>,
    pub frame_src: Option<String>,
    pub permission_code: Option<String>,
}

// ============================================================================
// Message Entity
// ============================================================================

/// 消息实体 (数据库无关)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageEntity {
    pub id: Uuid,
    pub app_id: i64,
    pub protocol_message_id: Option<i32>,
    pub sender_id: i64,
    pub message_type: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub content: String,
    pub metadata: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

/// A page of visible protocol messages in one authorized private dialog.
#[derive(Debug, Clone, Copy)]
pub struct PrivateHistoryQuery {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub caller_id: i64,
    pub peer_id: i64,
    pub before_id: Option<i32>,
    pub after_id: i32,
    pub skip: u32,
    pub limit: u32,
}

/// The position of one canonical conversation page, using full-width sequence numbers.
#[cfg(feature = "im")]
#[derive(Debug, Clone, Copy)]
pub enum EnvelopeHistoryPosition {
    Latest,
    Before(i64),
    After(i64),
    Around(i64),
}

/// A validated history query for one private peer in the authenticated host.
#[cfg(feature = "im")]
#[derive(Debug, Clone)]
pub struct EnvelopeHistoryQuery {
    pub scope: AuthSessionScope,
    pub peer_id: i64,
    pub position: EnvelopeHistoryPosition,
    pub limit: i64,
}

/// The canonical messages and conversation head captured in one read snapshot.
#[cfg(feature = "im")]
#[derive(Debug, Default)]
pub struct EnvelopeHistoryPage {
    pub top_conv_seq: i64,
    pub messages: Vec<im_protocol::protocol::StoredMessage>,
}

/// Immutable native storage boundary for deleting one peer's message history.
///
/// `ApiMethodId` deliberately does not appear here: it identifies a wire
/// request type, while this scope identifies persisted message records.
#[derive(Debug, Clone)]
pub struct HistoryDeleteScope {
    pub app_id: i64,
    pub target_type: String,
    pub target_id: String,
    /// Required only for a private `user` history. It constrains the sender
    /// side so one user cannot delete another user's unrelated outbound rows.
    pub participant_user_id: Option<i64>,
    /// Restricts a member to revoking only their own group messages.
    pub sender_id: Option<i64>,
    pub max_protocol_message_id: i32,
    pub min_timestamp: Option<i64>,
    pub max_timestamp: Option<i64>,
}

impl HistoryDeleteScope {
    pub fn new(
        app_id: i64,
        target_type: impl Into<String>,
        target_id: impl Into<String>,
        max_protocol_message_id: i32,
    ) -> Self {
        Self {
            app_id,
            target_type: target_type.into(),
            target_id: target_id.into(),
            participant_user_id: None,
            sender_id: None,
            max_protocol_message_id,
            min_timestamp: None,
            max_timestamp: None,
        }
    }

    pub fn for_private_participant(mut self, participant_user_id: i64) -> Self {
        self.participant_user_id = Some(participant_user_id);
        self
    }

    pub fn for_sender(mut self, sender_id: i64) -> Self {
        self.sender_id = Some(sender_id);
        self
    }

    pub fn with_timestamp_range(
        mut self,
        min_timestamp: Option<i64>,
        max_timestamp: Option<i64>,
    ) -> Self {
        self.min_timestamp = min_timestamp;
        self.max_timestamp = max_timestamp;
        self
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.app_id <= 0 {
            return Err("history delete app_id must be positive".to_string());
        }
        if self.target_type.trim().is_empty() || self.target_id.trim().is_empty() {
            return Err("history delete target must be non-empty".to_string());
        }
        if self.target_type.eq_ignore_ascii_case("user")
            && self.participant_user_id.is_none_or(|value| value <= 0)
        {
            return Err("private history delete participant_user_id must be positive".to_string());
        }
        if self.sender_id.is_some_and(|value| value <= 0) {
            return Err("history delete sender_id must be positive".to_string());
        }
        if self.max_protocol_message_id <= 0 {
            return Err("history delete max_protocol_message_id must be positive".to_string());
        }
        if self.min_timestamp.is_some_and(|value| value < 0)
            || self.max_timestamp.is_some_and(|value| value < 0)
        {
            return Err("history delete timestamps must be non-negative".to_string());
        }
        if self
            .min_timestamp
            .zip(self.max_timestamp)
            .is_some_and(|(min, max)| min > max)
        {
            return Err("history delete min_timestamp must not exceed max_timestamp".to_string());
        }
        Ok(())
    }
}

/// 新建消息实体
#[derive(Debug, Clone)]
pub struct NewMessageEntity {
    pub id: Uuid,
    pub app_id: i64,
    pub protocol_message_id: Option<i32>,
    pub sender_id: i64,
    pub message_type: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub content: String,
    pub metadata: Option<serde_json::Value>,
}

impl NewMessageEntity {
    pub fn new(
        app_id: i64,
        sender_id: i64,
        message_type: String,
        target_type: String,
        content: String,
    ) -> Self {
        Self {
            // msg_uid is time-ordered (UUIDv7, ADR-0016; S4-C05).
            id: Uuid::now_v7(),
            app_id,
            protocol_message_id: None,
            sender_id,
            message_type,
            target_type,
            target_id: None,
            content,
            metadata: None,
        }
    }

    /// 从 metadata 提取并规范化协议消息 ID，用于所有存储后端的原生索引字段。
    pub fn protocol_message_id_from_metadata(metadata: Option<&serde_json::Value>) -> Option<i32> {
        metadata
            .and_then(|raw| raw.get("protocol_message_id"))
            .and_then(|value| {
                value
                    .as_i64()
                    .or_else(|| value.as_u64().map(|v| v as i64))
                    .or_else(|| value.as_str().and_then(|v| v.parse::<i64>().ok()))
            })
            .and_then(|value| i32::try_from(value).ok())
            .filter(|value| *value > 0)
    }

    /// 返回显式字段优先、metadata 兜底的规范协议消息 ID。
    pub fn normalized_protocol_message_id(&self) -> Option<i32> {
        self.protocol_message_id
            .filter(|value| *value > 0)
            .or_else(|| Self::protocol_message_id_from_metadata(self.metadata.as_ref()))
    }
}

/// 合并消息 metadata 对象，保留旧字段并用补丁字段覆盖同名键。
pub fn merge_message_metadata(
    current: Option<serde_json::Value>,
    patch: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let mut current_object = match current {
        Some(serde_json::Value::Object(object)) => object,
        Some(_) | None => serde_json::Map::new(),
    };
    let serde_json::Value::Object(patch_object) = patch else {
        return Err("metadata patch must be a JSON object".to_string());
    };
    for (key, value) in patch_object {
        current_object.insert(key, value);
    }
    Ok(serde_json::Value::Object(current_object))
}

/// 构建调用者已读消息内容的 metadata 补丁。
pub fn message_content_read_metadata_patch(user_id: i64, read_at: i64) -> serde_json::Value {
    let mut patch = serde_json::Map::new();
    patch.insert(
        format!("content_read_by_user_{user_id}"),
        serde_json::json!(true),
    );
    patch.insert(
        format!("content_read_at_by_user_{user_id}"),
        serde_json::json!(read_at),
    );
    serde_json::Value::Object(patch)
}

// ============================================================================
// Conversion from Database Models
// ============================================================================

#[cfg(feature = "diesel-backend")]
impl From<crate::models::User> for UserEntity {
    fn from(u: crate::models::User) -> Self {
        Self {
            id: u.id,
            tenant_id: u.tenant_id,
            username: u.username,
            email: u.email,
            password_hash: u.password_hash,
            real_name: u.real_name,
            avatar: u.avatar,
            phone: u.phone,
            is_active: u.is_active,
            created_at: u.created_at,
            updated_at: u.updated_at,
            deleted_at: u.deleted_at,
        }
    }
}

#[cfg(feature = "diesel-backend")]
impl From<crate::models::Tenant> for TenantEntity {
    fn from(t: crate::models::Tenant) -> Self {
        Self {
            id: t.id,
            name: t.name,
            domain: t.domain,
            config: t.config,
            status: t.status,
            created_at: t.created_at,
            updated_at: t.updated_at,
        }
    }
}

#[cfg(feature = "diesel-backend")]
impl From<crate::models::Router> for MenuEntity {
    fn from(r: crate::models::Router) -> Self {
        Self {
            id: r.id,
            tenant_id: r.tenant_id,
            parent_id: r.parent_id,
            path: r.path,
            name: r.name,
            component: r.component,
            redirect: r.redirect,
            title: r.title,
            icon: r.icon,
            order_no: r.order_no,
            status: r.status,
            hide_menu: r.hide_menu,
            hide_breadcrumb: r.hide_breadcrumb,
            hide_children_in_menu: r.hide_children_in_menu,
            affix: r.affix,
            frame_src: r.frame_src,
            permission_code: r.permission_code,
            created_at: r.created_at,
            updated_at: r.updated_at,
            deleted_at: r.deleted_at,
        }
    }
}

// ============================================================================
// File Entity
// ============================================================================

/// 附件加密类型 (数据库无关)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum AttachmentEncryptType {
    #[default]
    None,
    AesCbc,
    AesGcm,
    ChaCha20,
}

impl AttachmentEncryptType {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::None,
            1 => Self::AesCbc,
            2 => Self::AesGcm,
            3 => Self::ChaCha20,
            _ => Self::None,
        }
    }

    pub fn as_u8(&self) -> u8 {
        match self {
            Self::None => 0,
            Self::AesCbc => 1,
            Self::AesGcm => 2,
            Self::ChaCha20 => 3,
        }
    }
}

/// 文件内容类型 (数据库无关)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum FileContentType {
    #[default]
    Unknown,
    Image,
    Video,
    Audio,
    Document,
    Archive,
    Text,
    Gif,
    Other,
}

impl FileContentType {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Unknown,
            1 => Self::Image,
            2 => Self::Video,
            3 => Self::Audio,
            4 => Self::Document,
            5 => Self::Archive,
            6 => Self::Text,
            7 => Self::Gif,
            8 => Self::Other,
            _ => Self::Unknown,
        }
    }

    pub fn as_u8(&self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::Image => 1,
            Self::Video => 2,
            Self::Audio => 3,
            Self::Document => 4,
            Self::Archive => 5,
            Self::Text => 6,
            Self::Gif => 7,
            Self::Other => 8,
        }
    }
}

/// 上传状态 (数据库无关)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum UploadStatus {
    #[default]
    Pending,
    Uploading,
    Completed,
    Failed,
}

impl UploadStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Uploading => "uploading",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

/// 存储模式 (数据库无关)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum StorageMode {
    #[default]
    Local,
    ProxyS3,
    DirectS3,
}

/// 文件实体 (数据库无关)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntity {
    pub id: Uuid,
    /// 文件所属租户（隔离键，`files.tenant_id`）。
    pub tenant_id: Uuid,
    pub uploader_id: i64,
    pub file_id: String,
    pub original_name: String,
    pub file_size: i64,
    pub md5_hash: String,
    pub mime_type: Option<String>,
    pub encrypt_type: AttachmentEncryptType,
    pub content_type: FileContentType,
    pub storage_mode: StorageMode,
    pub bucket: String,
    pub storage_path: String,
    pub is_multipart: Option<bool>,
    pub multipart_upload_id: Option<String>,
    pub total_parts: Option<i32>,
    pub uploaded_parts: Option<i32>,
    pub upload_status: UploadStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub encryption_key: Option<String>,
    pub media_role: Option<String>,
    pub relation_flags: Option<i32>,
    pub variant_type: Option<String>,
    pub variant_param_hash: Option<i64>,
    pub source_uuid: Option<String>,
    pub source_file_id: Option<String>,
    pub cover_file_id: Option<String>,
    pub cover_params_json: Option<String>,
    pub media_metadata_json: Option<String>,
    pub processing_status: Option<String>,
    pub processing_error_json: Option<String>,
}

/// 新建文件实体
#[derive(Debug, Clone)]
pub struct NewFileEntity {
    pub id: Uuid,
    /// 文件所属租户（隔离键）。
    pub tenant_id: Uuid,
    pub uploader_id: i64,
    pub file_id: String,
    pub original_name: String,
    pub file_size: i64,
    pub md5_hash: String,
    pub mime_type: Option<String>,
    pub encrypt_type: AttachmentEncryptType,
    pub content_type: FileContentType,
    pub storage_mode: StorageMode,
    pub bucket: String,
    pub storage_path: String,
    pub is_multipart: Option<bool>,
    pub multipart_upload_id: Option<String>,
    pub total_parts: Option<i32>,
    pub uploaded_parts: Option<i32>,
    pub upload_status: UploadStatus,
    pub encryption_key: Option<String>,
    pub media_role: Option<String>,
    pub relation_flags: Option<i32>,
    pub variant_type: Option<String>,
    pub variant_param_hash: Option<i64>,
    pub source_uuid: Option<String>,
    pub source_file_id: Option<String>,
    pub cover_file_id: Option<String>,
    pub cover_params_json: Option<String>,
    pub media_metadata_json: Option<String>,
    pub processing_status: Option<String>,
    pub processing_error_json: Option<String>,
}

impl NewFileEntity {
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        tenant_id: Uuid,
        uploader_id: i64,
        file_id: String,
        original_name: String,
        file_size: i64,
        md5_hash: String,
        bucket: String,
        storage_path: String,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            tenant_id,
            uploader_id,
            file_id,
            original_name,
            file_size,
            md5_hash,
            mime_type: None,
            encrypt_type: AttachmentEncryptType::None,
            content_type: FileContentType::Unknown,
            storage_mode: StorageMode::Local,
            bucket,
            storage_path,
            is_multipart: None,
            multipart_upload_id: None,
            total_parts: None,
            uploaded_parts: None,
            upload_status: UploadStatus::Pending,
            encryption_key: None,
            media_role: None,
            relation_flags: None,
            variant_type: None,
            variant_param_hash: None,
            source_uuid: None,
            source_file_id: None,
            cover_file_id: None,
            cover_params_json: None,
            media_metadata_json: None,
            processing_status: None,
            processing_error_json: None,
        }
    }
}

/// 更新文件实体
#[derive(Debug, Clone, Default)]
pub struct UpdateFileEntity {
    pub storage_path: Option<String>,
    pub uploaded_parts: Option<i32>,
    pub upload_status: Option<UploadStatus>,
    pub completed_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub media_role: Option<String>,
    pub relation_flags: Option<i32>,
    pub variant_type: Option<String>,
    pub variant_param_hash: Option<i64>,
    pub source_uuid: Option<String>,
    pub source_file_id: Option<String>,
    pub cover_file_id: Option<String>,
    pub cover_params_json: Option<String>,
    pub media_metadata_json: Option<String>,
    pub processing_status: Option<String>,
    pub processing_error_json: Option<String>,
}

/// 文件媒体关系更新实体。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FileMediaRelationEntity {
    pub relation_flags: Option<i32>,
    pub source_file_id: Option<String>,
    pub cover_file_id: Option<String>,
    pub cover_params_json: Option<String>,
    pub media_metadata_json: Option<String>,
    pub processing_status: Option<String>,
    pub processing_error_json: Option<String>,
}

#[cfg(feature = "diesel-backend")]
impl From<crate::models::file::FileEntity> for FileEntity {
    fn from(f: crate::models::file::FileEntity) -> Self {
        Self {
            id: f.id,
            tenant_id: f.tenant_id,
            uploader_id: f.uploader_id,
            file_id: f.file_id,
            original_name: f.original_name,
            file_size: f.file_size,
            md5_hash: f.md5_hash,
            mime_type: f.mime_type,
            encrypt_type: match f.encrypt_type {
                crate::models::file::AttachmentEncryptType::None => AttachmentEncryptType::None,
                crate::models::file::AttachmentEncryptType::AesCbc => AttachmentEncryptType::AesCbc,
                crate::models::file::AttachmentEncryptType::AesGcm => AttachmentEncryptType::AesGcm,
                crate::models::file::AttachmentEncryptType::ChaCha20 => {
                    AttachmentEncryptType::ChaCha20
                }
            },
            content_type: match f.content_type {
                crate::models::file::FileContentType::Unknown => FileContentType::Unknown,
                crate::models::file::FileContentType::Image => FileContentType::Image,
                crate::models::file::FileContentType::Video => FileContentType::Video,
                crate::models::file::FileContentType::Audio => FileContentType::Audio,
                crate::models::file::FileContentType::Document => FileContentType::Document,
                crate::models::file::FileContentType::Archive => FileContentType::Archive,
                crate::models::file::FileContentType::Text => FileContentType::Text,
                crate::models::file::FileContentType::Gif => FileContentType::Gif,
                crate::models::file::FileContentType::Other => FileContentType::Other,
            },
            storage_mode: match f.storage_mode {
                crate::models::file::StorageMode::Local => StorageMode::Local,
                crate::models::file::StorageMode::ProxyS3 => StorageMode::ProxyS3,
                crate::models::file::StorageMode::DirectS3 => StorageMode::DirectS3,
            },
            bucket: f.bucket,
            storage_path: f.storage_path,
            is_multipart: f.is_multipart,
            multipart_upload_id: f.multipart_upload_id,
            total_parts: f.total_parts,
            uploaded_parts: f.uploaded_parts,
            upload_status: match f.upload_status {
                crate::models::file::UploadStatus::Pending => UploadStatus::Pending,
                crate::models::file::UploadStatus::Uploading => UploadStatus::Uploading,
                crate::models::file::UploadStatus::Completed => UploadStatus::Completed,
                crate::models::file::UploadStatus::Failed => UploadStatus::Failed,
            },
            created_at: f.created_at,
            updated_at: f.updated_at,
            completed_at: f.completed_at,
            deleted_at: f.deleted_at,
            encryption_key: f.encryption_key,
            media_role: f.media_role,
            relation_flags: f.relation_flags,
            variant_type: f.variant_type,
            variant_param_hash: f.variant_param_hash,
            source_uuid: f.source_uuid,
            source_file_id: f.source_file_id,
            cover_file_id: f.cover_file_id,
            cover_params_json: f.cover_params_json,
            media_metadata_json: f.media_metadata_json,
            processing_status: f.processing_status,
            processing_error_json: f.processing_error_json,
        }
    }
}

// ============================================================================
// Document Entity
// ============================================================================

/// 文档类型 (数据库无关)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum DocumentType {
    Image,
    Video,
    Audio,
    Gif,
    Pdf,
    Word,
    Excel,
    Powerpoint,
    Text,
    Archive,
    #[default]
    Other,
}

/// 文档元数据实体 (数据库无关)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentEntity {
    pub id: Uuid,
    pub app_id: i64,
    pub document_id: String,
    pub file_id: Uuid,
    pub decrypt_key: Option<String>,
    pub doc_type: DocumentType,
    pub creator_id: i64,
    pub metadata: Option<serde_json::Value>,
    pub description: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
}

/// 新建文档实体
#[derive(Debug, Clone)]
pub struct NewDocumentEntity {
    pub id: Uuid,
    pub app_id: i64,
    pub document_id: String,
    pub file_id: Uuid,
    pub decrypt_key: Option<String>,
    pub doc_type: DocumentType,
    pub creator_id: i64,
    pub metadata: Option<serde_json::Value>,
    pub description: Option<String>,
}

impl NewDocumentEntity {
    pub fn new(
        app_id: i64,
        document_id: String,
        file_id: Uuid,
        doc_type: DocumentType,
        creator_id: i64,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            app_id,
            document_id,
            file_id,
            decrypt_key: None,
            doc_type,
            creator_id,
            metadata: None,
            description: None,
        }
    }
}

/// 更新文档实体
#[derive(Debug, Clone, Default)]
pub struct UpdateDocumentEntity {
    pub decrypt_key: Option<String>,
    pub metadata: Option<serde_json::Value>,
    pub description: Option<String>,
    pub deleted_at: Option<DateTime<Utc>>,
}

#[cfg(feature = "diesel-backend")]
#[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
impl From<crate::models::document::DocumentEntity> for DocumentEntity {
    fn from(d: crate::models::document::DocumentEntity) -> Self {
        Self {
            id: d.id,
            app_id: d.app_id,
            document_id: d.document_id,
            file_id: d.file_id,
            decrypt_key: d.decrypt_key,
            doc_type: match d.doc_type {
                crate::models::document::DocumentType::Image => DocumentType::Image,
                crate::models::document::DocumentType::Video => DocumentType::Video,
                crate::models::document::DocumentType::Audio => DocumentType::Audio,
                crate::models::document::DocumentType::Gif => DocumentType::Gif,
                crate::models::document::DocumentType::Pdf => DocumentType::Pdf,
                crate::models::document::DocumentType::Word => DocumentType::Word,
                crate::models::document::DocumentType::Excel => DocumentType::Excel,
                crate::models::document::DocumentType::Powerpoint => DocumentType::Powerpoint,
                crate::models::document::DocumentType::Text => DocumentType::Text,
                crate::models::document::DocumentType::Archive => DocumentType::Archive,
                crate::models::document::DocumentType::Other => DocumentType::Other,
            },
            creator_id: d.creator_id,
            metadata: d.metadata,
            description: d.description,
            created_at: d.created_at,
            updated_at: d.updated_at,
            deleted_at: d.deleted_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    // ========================================================================
    // User Entity Tests
    // ========================================================================

    #[test]
    fn test_new_user_entity() {
        let tenant_id = Uuid::new_v4();
        let user = NewUserEntity::new(
            1,
            tenant_id,
            "testuser".to_string(),
            "test@example.com".to_string(),
            "hashed_password".to_string(),
        );

        assert_eq!(user.tenant_id, tenant_id);
        assert_eq!(user.username, "testuser");
        assert_eq!(user.email, "test@example.com");
        assert_eq!(user.password_hash, "hashed_password");
        assert!(user.real_name.is_none());
        assert!(user.avatar.is_none());
        assert!(user.phone.is_none());
        assert!(user.is_active);
    }

    #[test]
    fn test_user_entity_serialization() {
        let user = UserEntity {
            id: 1,
            tenant_id: Uuid::parse_str("00000000-0000-0000-0000-000000000002").unwrap(),
            username: "testuser".to_string(),
            email: "test@example.com".to_string(),
            password_hash: "secret_hash".to_string(),
            real_name: Some("Test User".to_string()),
            avatar: None,
            phone: Some("1234567890".to_string()),
            is_active: true,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            deleted_at: None,
        };

        let json = serde_json::to_string(&user).unwrap();
        // password_hash should be skipped in serialization
        assert!(!json.contains("secret_hash"));
        assert!(json.contains("testuser"));
        assert!(json.contains("test@example.com"));
    }

    #[test]
    fn test_update_user_entity_default() {
        let update = UpdateUserEntity::default();

        assert!(update.email.is_none());
        assert!(update.real_name.is_none());
        assert!(update.avatar.is_none());
        assert!(update.phone.is_none());
        assert!(update.is_active.is_none());
        assert!(update.password_hash.is_none());
    }

    // ========================================================================
    // Tenant Entity Tests
    // ========================================================================

    #[test]
    fn test_new_tenant_entity() {
        let tenant =
            NewTenantEntity::new("Test Tenant".to_string(), "test.example.com".to_string());

        assert_eq!(tenant.name, "Test Tenant");
        assert_eq!(tenant.domain, "test.example.com");
        assert!(tenant.config.is_none());
        assert_eq!(tenant.status, Some("active".to_string()));
    }

    #[test]
    fn test_tenant_entity_serialization() {
        let tenant = TenantEntity {
            id: Uuid::new_v4(),
            name: "My Tenant".to_string(),
            domain: "my.example.com".to_string(),
            config: Some(serde_json::json!({"theme": "dark"})),
            status: Some("active".to_string()),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        let json = serde_json::to_string(&tenant).unwrap();
        assert!(json.contains("My Tenant"));
        assert!(json.contains("my.example.com"));
        assert!(json.contains("active"));
    }

    #[test]
    fn test_update_tenant_entity_default() {
        let update = UpdateTenantEntity::default();

        assert!(update.name.is_none());
        assert!(update.domain.is_none());
        assert!(update.config.is_none());
        assert!(update.status.is_none());
    }

    // ========================================================================
    // Menu Entity Tests
    // ========================================================================

    #[test]
    fn test_new_menu_entity() {
        let tenant_id = Uuid::new_v4();
        let menu = NewMenuEntity::new(tenant_id, "/dashboard".to_string(), "Dashboard".to_string());

        assert_eq!(menu.tenant_id, Some(tenant_id));
        assert_eq!(menu.path, "/dashboard");
        assert_eq!(menu.name, "Dashboard");
        assert_eq!(menu.parent_id, 0);
        assert!(menu.component.is_none());
        assert_eq!(menu.order_no, 0);
        assert!(!menu.hide_menu);
    }

    #[test]
    fn test_menu_entity_serialization() {
        let menu = MenuEntity {
            id: 1,
            tenant_id: Some(Uuid::new_v4()),
            parent_id: 0,
            path: "/users".to_string(),
            name: "Users".to_string(),
            component: Some("views/users/index".to_string()),
            redirect: None,
            title: "User Management".to_string(),
            icon: Some("user".to_string()),
            order_no: 10,
            status: 1,
            hide_menu: false,
            hide_breadcrumb: false,
            hide_children_in_menu: false,
            affix: false,
            frame_src: None,
            permission_code: Some("user:list".to_string()),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            deleted_at: None,
        };

        let json = serde_json::to_string(&menu).unwrap();
        assert!(json.contains("/users"));
        assert!(json.contains("Users"));
        assert!(json.contains("user:list"));
    }

    #[test]
    fn test_update_menu_entity_default() {
        let update = UpdateMenuEntity::default();

        assert!(update.path.is_none());
        assert!(update.name.is_none());
        assert!(update.component.is_none());
        assert!(update.order_no.is_none());
        assert!(update.status.is_none());
    }

    // ========================================================================
    // Message Entity Tests
    // ========================================================================

    #[test]
    fn test_new_message_entity() {
        let sender_id = 10001_i64;

        let message = NewMessageEntity::new(
            0,
            sender_id,
            "text".to_string(),
            "user".to_string(),
            "Hello, World!".to_string(),
        );

        assert_eq!(message.sender_id, sender_id);
        assert_eq!(message.content, "Hello, World!");
        assert_eq!(message.message_type, "text");
        assert_eq!(message.target_type, "user");
        assert!(message.target_id.is_none());
        assert!(message.metadata.is_none());
    }

    #[test]
    fn test_message_entity_serialization() {
        let message = MessageEntity {
            id: Uuid::new_v4(),
            app_id: 0,
            protocol_message_id: Some(12345),
            sender_id: 10002_i64,
            message_type: "text".to_string(),
            target_type: "user".to_string(),
            target_id: Some("user-123".to_string()),
            content: "Test message".to_string(),
            metadata: Some(serde_json::json!({"priority": "high"})),
            created_at: Utc::now(),
        };

        let json = serde_json::to_string(&message).unwrap();
        assert!(json.contains("Test message"));
        assert!(json.contains("text"));
        assert!(json.contains("high"));
    }

    #[test]
    fn device_push_token_scope_rejects_missing_tenant_or_nonpositive_identity() {
        let scope = DevicePushTokenScope {
            tenant_id: Uuid::nil(),
            app_id: 0,
            user_id: 1,
            device_id: 1,
        };

        assert!(scope.validate().is_err());
    }

    #[test]
    fn new_device_push_token_rejects_empty_token_or_hash() {
        let entity = NewDevicePushTokenEntity {
            scope: DevicePushTokenScope {
                tenant_id: Uuid::new_v4(),
                app_id: 1,
                user_id: 2,
                device_id: 3,
            },
            provider: DevicePushProvider::Fcm,
            token: " ".to_string(),
            token_hash: "".to_string(),
        };

        assert!(entity.validate().is_err());
    }
}
