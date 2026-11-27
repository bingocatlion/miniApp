#![allow(dead_code)]

//! Repository Trait 定义
//!
//! 定义所有数据库操作的抽象接口

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::time::Duration;
use uuid::Uuid;

use super::entities::*;
use super::error::RepositoryError;

/// 分页参数
#[derive(Debug, Clone, Default)]
pub struct Pagination {
    pub page: u32,
    pub page_size: u32,
}

impl Pagination {
    pub fn new(page: u32, page_size: u32) -> Self {
        Self { page, page_size }
    }

    pub fn offset(&self) -> u32 {
        (self.page.saturating_sub(1)) * self.page_size
    }
}

/// 分页结果
#[derive(Debug, Clone)]
pub struct PagedResult<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub page: u32,
    pub page_size: u32,
}

impl<T> PagedResult<T> {
    pub fn new(items: Vec<T>, total: i64, pagination: &Pagination) -> Self {
        Self {
            items,
            total,
            page: pagination.page,
            page_size: pagination.page_size,
        }
    }
}

// ============================================================================
// User Repository
// ============================================================================

/// 用户查询过滤器
#[derive(Debug, Clone, Default)]
pub struct UserFilter {
    pub tenant_id: Option<Uuid>,
    pub username: Option<String>,
    pub email: Option<String>,
    pub search: Option<String>,
    pub is_active: Option<bool>,
}

/// 用户 Repository Trait
#[async_trait]
pub trait UserRepository: Send + Sync {
    /// 根据 ID 查找用户
    async fn find_by_id(&self, id: i64) -> Result<Option<UserEntity>, RepositoryError>;

    /// Reads a platform display profile within the verified tenant and protocol application.
    #[cfg(feature = "im")]
    async fn find_platform_im_profile(
        &self,
        _tenant_id: Uuid,
        _app_id: i64,
        _user_id: i64,
    ) -> Result<Option<PlatformImUserProfile>, RepositoryError> {
        Ok(None)
    }

    /// 根据用户名查找用户（全局查找，主要用于登录）
    async fn find_by_username_global(
        &self,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError>;

    /// 根据用户名查找用户（租户内唯一）
    async fn find_by_username(
        &self,
        tenant_id: Uuid,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError>;

    /// 根据邮箱查找用户（租户内唯一）
    async fn find_by_email(
        &self,
        tenant_id: Uuid,
        email: &str,
    ) -> Result<Option<UserEntity>, RepositoryError>;

    /// 创建用户
    async fn create(&self, user: NewUserEntity) -> Result<UserEntity, RepositoryError>;

    /// 更新用户
    async fn update(
        &self,
        id: i64,
        update: UpdateUserEntity,
    ) -> Result<UserEntity, RepositoryError>;

    /// 更新用户名（全局唯一）
    async fn update_username(&self, id: i64, username: &str)
        -> Result<UserEntity, RepositoryError>;

    /// 软删除用户
    async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError>;

    /// 分页查询用户
    async fn list(
        &self,
        filter: UserFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<UserEntity>, RepositoryError>;

    /// 检查用户名是否存在
    async fn username_exists(
        &self,
        tenant_id: Uuid,
        username: &str,
    ) -> Result<bool, RepositoryError>;

    /// 检查邮箱是否存在
    async fn email_exists(&self, tenant_id: Uuid, email: &str) -> Result<bool, RepositoryError>;
}

const DEFAULT_USER_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured user repository slow-query threshold.
///
/// `USER_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid values fall
/// back to the default so observability remains enabled.
pub(crate) fn user_repository_slow_query_threshold() -> Option<Duration> {
    user_repository_slow_query_threshold_from_env_value(
        std::env::var("USER_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn user_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_USER_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn user_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_user_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !user_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "user";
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

// ============================================================================
// Tenant Repository
// ============================================================================

/// 租户查询过滤器
#[derive(Debug, Clone, Default)]
pub struct TenantFilter {
    pub name: Option<String>,
    pub domain: Option<String>,
    pub status: Option<String>,
    pub search: Option<String>,
}

/// 租户 Repository Trait
#[async_trait]
pub trait TenantRepository: Send + Sync {
    /// 根据 ID 查找租户
    async fn find_by_id(&self, id: Uuid) -> Result<Option<TenantEntity>, RepositoryError>;

    /// 根据域名查找租户
    async fn find_by_domain(&self, domain: &str) -> Result<Option<TenantEntity>, RepositoryError>;

    /// 创建租户
    async fn create(&self, tenant: NewTenantEntity) -> Result<TenantEntity, RepositoryError>;

    /// 更新租户
    async fn update(
        &self,
        id: Uuid,
        update: UpdateTenantEntity,
    ) -> Result<TenantEntity, RepositoryError>;

    /// 删除租户
    async fn delete(&self, id: Uuid) -> Result<(), RepositoryError>;

    /// 分页查询租户
    async fn list(
        &self,
        filter: TenantFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<TenantEntity>, RepositoryError>;
}

const DEFAULT_TENANT_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured tenant repository slow-query threshold.
///
/// `TENANT_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid values fall
/// back to the default so observability remains enabled.
pub(crate) fn tenant_repository_slow_query_threshold() -> Option<Duration> {
    tenant_repository_slow_query_threshold_from_env_value(
        std::env::var("TENANT_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn tenant_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_TENANT_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn tenant_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_tenant_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !tenant_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "tenant";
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

/// 租户 app 映射 Repository Trait
#[async_trait]
pub trait TenantAppMappingRepository: Send + Sync {
    /// 分页查询租户 app 映射。
    async fn list(
        &self,
        filter: TenantAppMappingFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<TenantAppMappingEntity>, RepositoryError>;

    /// Checks a verified tenant's exact protocol app binding.
    async fn is_bound_to_tenant(
        &self,
        tenant_id: Uuid,
        app_id: i64,
    ) -> Result<bool, RepositoryError> {
        let mappings = self
            .list(
                TenantAppMappingFilter {
                    tenant_id: Some(tenant_id),
                    app_id: Some(app_id),
                    search: None,
                },
                Pagination::new(1, 1),
            )
            .await?;
        Ok(!mappings.items.is_empty())
    }

    /// 创建或更新租户 app 映射。
    async fn upsert(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        label: Option<String>,
    ) -> Result<(), RepositoryError>;

    /// 删除租户 app 映射，返回受影响数量。
    async fn delete(&self, tenant_id: Uuid, app_id: i64) -> Result<usize, RepositoryError>;

    /// 枚举平台内租户本地负数 app_id。
    async fn list_negative_app_ids(&self) -> Result<Vec<i64>, RepositoryError>;
}

const DEFAULT_TENANT_APP_MAPPING_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured tenant app mapping repository slow-query threshold.
///
/// `TENANT_APP_MAPPING_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid
/// values fall back to the default so observability remains enabled.
pub(crate) fn tenant_app_mapping_repository_slow_query_threshold() -> Option<Duration> {
    tenant_app_mapping_repository_slow_query_threshold_from_env_value(
        std::env::var("TENANT_APP_MAPPING_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn tenant_app_mapping_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_TENANT_APP_MAPPING_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn tenant_app_mapping_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_tenant_app_mapping_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !tenant_app_mapping_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "tenant_app_mapping";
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

/// 管理后台机器人账号 Repository Trait。
#[async_trait]
pub trait AdminBotAccountRepository: Send + Sync {
    /// 分页查询机器人账号。
    async fn list(
        &self,
        filter: AdminBotAccountFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<AdminBotAccountEntity>, RepositoryError>;

    /// 创建或更新租户内唯一用户名的机器人账号。
    async fn upsert(
        &self,
        tenant_id: Uuid,
        username: String,
        display_name: Option<String>,
        active: bool,
        capabilities: Vec<String>,
    ) -> Result<AdminBotAccountEntity, RepositoryError>;

    /// 更新机器人启停状态。
    async fn update_status(
        &self,
        id: i64,
        tenant_id: Option<Uuid>,
        active: bool,
    ) -> Result<Option<AdminBotAccountEntity>, RepositoryError>;
}

const DEFAULT_ADMIN_BOT_ACCOUNT_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured admin bot account repository slow-query threshold.
///
/// `ADMIN_BOT_ACCOUNT_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid
/// values fall back to the default so observability remains enabled.
pub(crate) fn admin_bot_account_repository_slow_query_threshold() -> Option<Duration> {
    admin_bot_account_repository_slow_query_threshold_from_env_value(
        std::env::var("ADMIN_BOT_ACCOUNT_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn admin_bot_account_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_ADMIN_BOT_ACCOUNT_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn admin_bot_account_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_admin_bot_account_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !admin_bot_account_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "admin_bot_account";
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

/// Authentication refresh token session repository trait.
#[async_trait]
pub trait AuthRefreshSessionRepository: Send + Sync {
    /// Create or update a refresh token session.
    async fn upsert(
        &self,
        session: NewAuthRefreshSessionEntity,
    ) -> Result<AuthRefreshSessionEntity, RepositoryError>;

    /// Update the last-seen time; missing or revoked sessions return false.
    async fn touch(&self, token_hash: &str) -> Result<bool, RepositoryError>;

    /// Revoke a single session by token hash.
    async fn revoke_by_hash(&self, token_hash: &str) -> Result<bool, RepositoryError>;

    /// Revoke every active refresh session for a user.
    async fn revoke_for_user(&self, user_id: i64) -> Result<usize, RepositoryError>;

    /// Resolve one active session using its complete, server-verified scope.
    async fn find_active_by_scope(
        &self,
        scope: &AuthSessionScope,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError>;

    /// Return whether the exact authorization session remains active.
    async fn validate_active(&self, scope: &AuthSessionScope) -> Result<bool, RepositoryError>;

    /// Checks for any replacement login on the exact app, account and device.
    async fn has_active_device_owner(
        &self,
        _scope: &DevicePushTokenScope,
    ) -> Result<bool, RepositoryError> {
        Err(RepositoryError::Configuration(
            "scoped active device owner lookup is unavailable".into(),
        ))
    }

    /// Atomically revoke only the exact authorization session.
    ///
    /// A repeated call returns `false`; callers use that to suppress duplicate
    /// outbox, update, and connection-close side effects.
    async fn revoke_current_session(
        &self,
        scope: &AuthSessionScope,
        reason: &str,
    ) -> Result<bool, RepositoryError>;

    /// Resolve a single session by token prefix; ambiguous prefixes return an error.
    async fn get_by_token_prefix(
        &self,
        token_prefix: &str,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError>;

    /// List refresh sessions for admin surfaces.
    async fn list(
        &self,
        filter: AuthRefreshSessionFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<AuthRefreshSessionEntity>, RepositoryError>;
}

/// Native durable storage for a user's tenant/app authorization lifetime policy.
///
/// Implementations must use a storage-native compare-and-set. Backends add the
/// aggregate operation only after proving its complete atomic contract.
#[async_trait]
pub trait AuthorizationPolicyRepository: Send + Sync {
    /// Load the current policy for a complete server-verified scope.
    async fn get(
        &self,
        scope: &AuthorizationPolicyScope,
    ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError>;

    /// Persist a policy only if `expected_version` still matches.
    ///
    /// `None` is an optimistic-concurrency conflict, not a successful write.
    async fn compare_and_set(
        &self,
        scope: &AuthorizationPolicyScope,
        expected_version: Option<i64>,
        authorization_ttl_days: i32,
        actor_session_id: Uuid,
    ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError>;

    /// Atomically update a policy, audit the change, revoke newly expired exact
    /// sessions, and insert both durable delivery intents per revoked session.
    ///
    /// `None` means the expected version did not match and produces no side
    /// effects. A durable failure must roll back every part of the aggregate.
    async fn set_policy_and_revoke_expired_sessions(
        &self,
        _scope: &AuthorizationPolicyScope,
        _expected_version: Option<i64>,
        _authorization_ttl_days: i32,
        _actor_session_id: Uuid,
        _now: DateTime<Utc>,
    ) -> Result<Option<AuthorizationPolicyUpdateOutcome>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "authorization policy aggregate is unavailable for this database backend".to_string(),
        ))
    }
}

/// Explicit fail-closed policy repository for backends without the complete
/// policy/audit/session/outbox aggregate.
pub struct UnavailableAuthorizationPolicyRepository;

#[async_trait]
impl AuthorizationPolicyRepository for UnavailableAuthorizationPolicyRepository {
    async fn get(
        &self,
        _scope: &AuthorizationPolicyScope,
    ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "authorization policy repository is unavailable for this database backend".to_string(),
        ))
    }

    async fn compare_and_set(
        &self,
        _scope: &AuthorizationPolicyScope,
        _expected_version: Option<i64>,
        _authorization_ttl_days: i32,
        _actor_session_id: Uuid,
    ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "authorization policy repository is unavailable for this database backend".to_string(),
        ))
    }
}

/// Native persistent storage for bounded device profile metadata.
///
/// This is intentionally separate from push delivery tokens and admin device
/// projections. Implementations must preserve creation time and advance the
/// version on every successful same-scope update.
#[async_trait]
pub trait DeviceProfileRepository: Send + Sync {
    /// Create or replace a profile under its complete server-verified scope.
    async fn upsert(
        &self,
        profile: NewDeviceProfileEntity,
    ) -> Result<DeviceProfileEntity, RepositoryError>;

    /// Resolve one profile only with its complete server-verified scope.
    async fn find_exact(
        &self,
        scope: &DeviceProfileScope,
    ) -> Result<Option<DeviceProfileEntity>, RepositoryError>;
}

const DEFAULT_AUTH_REFRESH_SESSION_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured auth refresh session repository slow-query threshold.
///
/// `AUTH_REFRESH_SESSION_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid
/// values fall back to the default so observability remains enabled.
pub(crate) fn auth_refresh_session_repository_slow_query_threshold() -> Option<Duration> {
    auth_refresh_session_repository_slow_query_threshold_from_env_value(
        std::env::var("AUTH_REFRESH_SESSION_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn auth_refresh_session_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_AUTH_REFRESH_SESSION_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn auth_refresh_session_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_auth_refresh_session_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !auth_refresh_session_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "auth_refresh_session";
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

// ============================================================================
// Menu Repository
// ============================================================================

/// 菜单查询过滤器
#[derive(Debug, Clone, Default)]
pub struct MenuFilter {
    pub tenant_id: Option<Uuid>,
    pub parent_id: Option<i32>,
    pub status: Option<i32>,
}

/// 菜单 Repository Trait
#[async_trait]
pub trait MenuRepository: Send + Sync {
    /// 根据 ID 查找菜单
    async fn find_by_id(&self, id: i32) -> Result<Option<MenuEntity>, RepositoryError>;

    /// 获取租户的所有菜单
    async fn find_by_tenant(
        &self,
        tenant_id: Option<Uuid>,
    ) -> Result<Vec<MenuEntity>, RepositoryError>;

    /// 获取子菜单
    async fn find_children(&self, parent_id: i32) -> Result<Vec<MenuEntity>, RepositoryError>;

    /// 创建菜单
    async fn create(&self, menu: NewMenuEntity) -> Result<MenuEntity, RepositoryError>;

    /// 更新菜单
    async fn update(
        &self,
        id: i32,
        update: UpdateMenuEntity,
    ) -> Result<MenuEntity, RepositoryError>;

    /// 软删除菜单
    async fn soft_delete(&self, id: i32) -> Result<(), RepositoryError>;

    /// 分页查询菜单
    async fn list(
        &self,
        filter: MenuFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<MenuEntity>, RepositoryError>;
}

const DEFAULT_MENU_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured menu repository slow-query threshold.
///
/// `MENU_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid values fall
/// back to the default so observability remains enabled.
pub(crate) fn menu_repository_slow_query_threshold() -> Option<Duration> {
    menu_repository_slow_query_threshold_from_env_value(
        std::env::var("MENU_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn menu_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_MENU_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn menu_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_menu_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !menu_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "menu";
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

// ============================================================================
// Casbin Repository
// ============================================================================

/// Casbin 规则
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CasbinRule {
    pub ptype: String,
    pub v0: String,
    pub v1: String,
    pub v2: String,
    pub v3: String,
    pub v4: String,
    pub v5: String,
}

impl CasbinRule {
    /// 创建策略规则 (p, subject, domain, object, action)
    pub fn new_policy(subject: &str, domain: &str, object: &str, action: &str) -> Self {
        Self {
            ptype: "p".to_string(),
            v0: subject.to_string(),
            v1: domain.to_string(),
            v2: object.to_string(),
            v3: action.to_string(),
            v4: String::new(),
            v5: String::new(),
        }
    }

    /// 创建用户-角色关联规则 (g, user_id, role, domain)
    pub fn new_role_assignment(user_id: &str, role: &str, domain: &str) -> Self {
        Self {
            ptype: "g".to_string(),
            v0: user_id.to_string(),
            v1: role.to_string(),
            v2: domain.to_string(),
            v3: String::new(),
            v4: String::new(),
            v5: String::new(),
        }
    }

    /// 创建角色继承规则 (g2, child_role, parent_role, domain)
    pub fn new_role_inheritance(child_role: &str, parent_role: &str, domain: &str) -> Self {
        Self {
            ptype: "g2".to_string(),
            v0: child_role.to_string(),
            v1: parent_role.to_string(),
            v2: domain.to_string(),
            v3: String::new(),
            v4: String::new(),
            v5: String::new(),
        }
    }

    /// 转换为 Vec<String> 格式
    pub fn to_vec(&self) -> Vec<String> {
        let mut result = vec![self.v0.clone()];
        if !self.v1.is_empty() {
            result.push(self.v1.clone());
        }
        if !self.v2.is_empty() {
            result.push(self.v2.clone());
        }
        if !self.v3.is_empty() {
            result.push(self.v3.clone());
        }
        if !self.v4.is_empty() {
            result.push(self.v4.clone());
        }
        if !self.v5.is_empty() {
            result.push(self.v5.clone());
        }
        result
    }
}

/// Casbin 策略过滤器
#[derive(Debug, Clone, Default)]
pub struct CasbinFilter {
    /// 策略类型 (p, g, g2)
    pub ptype: Option<String>,
    /// 主体 (用户ID 或角色名)
    pub subject: Option<String>,
    /// 域 (租户ID)
    pub domain: Option<String>,
    /// 资源路径
    pub object: Option<String>,
    /// 操作
    pub action: Option<String>,
}

/// Casbin 域匹配候选：
/// - 目标域本身
/// - 空域（历史全局规则）
/// - `*`（显式通配域）
pub fn casbin_domain_candidates(domain: &str) -> Vec<String> {
    let mut candidates = Vec::with_capacity(3);
    candidates.push(domain.to_string());
    if domain != "*" {
        candidates.push("*".to_string());
    }
    if !domain.is_empty() {
        candidates.push(String::new());
    }
    candidates
}

/// 判断策略域是否匹配目标域（含空域与 `*` 通配回退）
pub fn casbin_domain_matches(policy_domain: &str, target_domain: &str) -> bool {
    casbin_domain_candidates(target_domain)
        .iter()
        .any(|candidate| candidate == policy_domain)
}

/// 按固定索引读取 Casbin 规则字段（0..=5 => v0..=v5）
pub fn casbin_rule_field(rule: &CasbinRule, index: usize) -> Option<&str> {
    match index {
        0 => Some(rule.v0.as_str()),
        1 => Some(rule.v1.as_str()),
        2 => Some(rule.v2.as_str()),
        3 => Some(rule.v3.as_str()),
        4 => Some(rule.v4.as_str()),
        5 => Some(rule.v5.as_str()),
        _ => None,
    }
}

/// Casbin 规则字段索引名称（0..=5 => v0..=v5）
pub fn casbin_rule_field_name(index: usize) -> Option<&'static str> {
    match index {
        0 => Some("v0"),
        1 => Some("v1"),
        2 => Some("v2"),
        3 => Some("v3"),
        4 => Some("v4"),
        5 => Some("v5"),
        _ => None,
    }
}

/// 校验 remove_filtered_policies 的字段索引合法性：
/// - 仅校验非空过滤值对应的目标索引
/// - 索引范围固定为 0..=5（v0..v5）
pub fn casbin_validate_filtered_fields(
    field_index: usize,
    field_values: &[String],
) -> Result<(), RepositoryError> {
    for (offset, value) in field_values.iter().enumerate() {
        if value.is_empty() {
            continue;
        }
        let idx = field_index + offset;
        if idx > 5 {
            return Err(RepositoryError::Validation(format!(
                "Invalid Casbin field index: {} (valid range: 0..=5)",
                idx
            )));
        }
    }
    Ok(())
}

/// 归一化 remove_filtered_policies 的过滤项：
/// - 返回非空过滤值对应的固定字段索引（v0..v5）
/// - 索引非法时返回 Validation 错误
pub fn casbin_non_empty_filtered_fields(
    field_index: usize,
    field_values: &[String],
) -> Result<Vec<(usize, String)>, RepositoryError> {
    casbin_validate_filtered_fields(field_index, field_values)?;

    let mut fields = Vec::new();
    for (offset, value) in field_values.iter().enumerate() {
        if value.is_empty() {
            continue;
        }
        fields.push((field_index + offset, value.clone()));
    }
    Ok(fields)
}

/// 按 `CasbinFilter` 固定语义匹配规则（v0=subject, v1=domain, v2=object, v3=action）
pub fn casbin_rule_matches_filter(rule: &CasbinRule, filter: &CasbinFilter) -> bool {
    filter
        .ptype
        .as_ref()
        .map(|value| rule.ptype == *value)
        .unwrap_or(true)
        && filter
            .subject
            .as_ref()
            .map(|value| rule.v0 == *value)
            .unwrap_or(true)
        && filter
            .domain
            .as_ref()
            .map(|value| rule.v1 == *value)
            .unwrap_or(true)
        && filter
            .object
            .as_ref()
            .map(|value| rule.v2 == *value)
            .unwrap_or(true)
        && filter
            .action
            .as_ref()
            .map(|value| rule.v3 == *value)
            .unwrap_or(true)
}

/// 判断规则是否命中 `remove_filtered_policies` 的统一过滤语义
pub fn casbin_rule_matches_filtered_policy(
    rule: &CasbinRule,
    ptype: &str,
    field_index: usize,
    field_values: &[String],
) -> Result<bool, RepositoryError> {
    if rule.ptype != ptype {
        return Ok(false);
    }

    for (idx, expected) in casbin_non_empty_filtered_fields(field_index, field_values)? {
        if casbin_rule_field(rule, idx) != Some(expected.as_str()) {
            return Ok(false);
        }
    }

    Ok(true)
}

/// 去重并按字典序稳定返回字符串集合（用于跨后端统一输出顺序）
pub fn casbin_dedup_sorted_strings(values: Vec<String>) -> Vec<String> {
    values
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// 去重并按固定字段序稳定返回 Casbin 规则集合（用于跨后端统一输出顺序）
pub fn casbin_dedup_sorted_rules(rules: Vec<CasbinRule>) -> Vec<CasbinRule> {
    let tuples = rules
        .into_iter()
        .map(|rule| {
            (
                rule.ptype, rule.v0, rule.v1, rule.v2, rule.v3, rule.v4, rule.v5,
            )
        })
        .collect::<BTreeSet<_>>();

    tuples
        .into_iter()
        .map(|(ptype, v0, v1, v2, v3, v4, v5)| CasbinRule {
            ptype,
            v0,
            v1,
            v2,
            v3,
            v4,
            v5,
        })
        .collect()
}

/// Casbin Repository Trait
#[async_trait]
pub trait CasbinRepository: Send + Sync {
    /// 获取用户角色
    async fn get_roles_for_user(
        &self,
        user_id: &str,
        domain: &str,
    ) -> Result<Vec<String>, RepositoryError>;

    /// 添加角色
    async fn add_role_for_user(
        &self,
        user_id: &str,
        role: &str,
        domain: &str,
    ) -> Result<(), RepositoryError>;

    /// 移除角色
    async fn remove_role_for_user(
        &self,
        user_id: &str,
        role: &str,
        domain: &str,
    ) -> Result<(), RepositoryError>;

    /// 加载所有策略
    async fn load_policies(&self) -> Result<Vec<CasbinRule>, RepositoryError>;

    /// 保存策略
    async fn save_policy(&self, rule: CasbinRule) -> Result<(), RepositoryError>;

    /// 批量保存策略
    async fn save_policies(&self, rules: Vec<CasbinRule>) -> Result<(), RepositoryError> {
        for rule in rules {
            self.save_policy(rule).await?;
        }
        Ok(())
    }

    /// 删除策略
    async fn remove_policy(&self, rule: CasbinRule) -> Result<(), RepositoryError>;

    /// 批量删除策略
    async fn remove_policies(&self, rules: Vec<CasbinRule>) -> Result<(), RepositoryError> {
        for rule in rules {
            self.remove_policy(rule).await?;
        }
        Ok(())
    }

    /// 清除所有策略
    async fn clear_policies(&self) -> Result<(), RepositoryError>;

    /// 根据条件删除策略
    async fn remove_filtered_policies(
        &self,
        ptype: &str,
        field_index: usize,
        field_values: Vec<String>,
    ) -> Result<(), RepositoryError>;

    /// 根据过滤条件查询策略
    async fn find_policies(&self, filter: CasbinFilter)
        -> Result<Vec<CasbinRule>, RepositoryError>;

    /// 获取域内的所有角色
    async fn get_roles_in_domain(&self, domain: &str) -> Result<Vec<String>, RepositoryError>;

    /// 获取域内拥有指定角色的所有用户
    async fn get_users_for_role(
        &self,
        role: &str,
        domain: &str,
    ) -> Result<Vec<String>, RepositoryError>;

    /// 检查策略是否存在
    async fn has_policy(&self, rule: &CasbinRule) -> Result<bool, RepositoryError>;

    /// 获取角色的权限策略
    async fn get_policies_for_role(
        &self,
        role: &str,
        domain: &str,
    ) -> Result<Vec<CasbinRule>, RepositoryError>;
}

const DEFAULT_CASBIN_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured Casbin repository slow-query threshold.
///
/// `CASBIN_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid values fall
/// back to the default so authorization-path observability remains enabled.
pub(crate) fn casbin_repository_slow_query_threshold() -> Option<Duration> {
    casbin_repository_slow_query_threshold_from_env_value(
        std::env::var("CASBIN_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn casbin_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_CASBIN_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn casbin_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_casbin_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !casbin_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "casbin";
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

// ============================================================================
// Message Repository
// ============================================================================

const DEFAULT_MESSAGE_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured message repository slow-query threshold.
///
/// `MESSAGE_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid values fall
/// back to the default so a bad deployment override does not silently remove
/// observability.
pub(crate) fn message_repository_slow_query_threshold() -> Option<Duration> {
    message_repository_slow_query_threshold_from_env_value(
        std::env::var("MESSAGE_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn message_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_MESSAGE_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn message_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_message_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !message_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "message";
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

const DEFAULT_FILE_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured file repository slow-query threshold.
///
/// `FILE_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid values fall
/// back to the default so file-metadata observability remains enabled.
pub(crate) fn file_repository_slow_query_threshold() -> Option<Duration> {
    file_repository_slow_query_threshold_from_env_value(
        std::env::var("FILE_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn file_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_FILE_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn file_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_file_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !file_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "file";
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

const DEFAULT_DOCUMENT_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured document repository slow-query threshold.
///
/// `DOCUMENT_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid values fall
/// back to the default so document-metadata observability remains enabled.
pub(crate) fn document_repository_slow_query_threshold() -> Option<Duration> {
    document_repository_slow_query_threshold_from_env_value(
        std::env::var("DOCUMENT_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn document_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_DOCUMENT_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn document_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_document_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !document_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "document";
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

#[cfg(test)]
mod message_repository_slow_query_tests {
    use super::*;
    use std::io::{self, Write};
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::fmt::MakeWriter;

    #[derive(Clone, Default)]
    struct CapturedLogs {
        bytes: Arc<Mutex<Vec<u8>>>,
    }

    impl CapturedLogs {
        fn text(&self) -> String {
            let bytes = self.bytes.lock().expect("captured logs mutex poisoned");
            String::from_utf8(bytes.clone()).expect("captured logs should be utf-8")
        }
    }

    struct CapturedLogWriter {
        bytes: Arc<Mutex<Vec<u8>>>,
    }

    impl Write for CapturedLogWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.bytes
                .lock()
                .expect("captured logs mutex poisoned")
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for CapturedLogs {
        type Writer = CapturedLogWriter;

        fn make_writer(&'a self) -> Self::Writer {
            CapturedLogWriter {
                bytes: Arc::clone(&self.bytes),
            }
        }
    }

    #[test]
    fn repository_slow_query_log_is_filterable_and_sanitized_json() {
        let captured = CapturedLogs::default();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .with_writer(captured.clone())
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            log_message_repository_slow_operation(
                "diesel",
                "message_repository.diesel.find_by_id",
                Duration::from_millis(5),
                Some(Duration::from_millis(1)),
            );
        });

        let output = captured.text();
        assert!(
            output.contains("\"target\":\"repository_slow_query\""),
            "slow-query logs must use a stable target for log routing: {output}"
        );
        assert!(output.contains("\"message\":\"repository slow query\""));
        assert!(output.contains("\"backend\":\"diesel\""));
        assert!(output.contains("\"repository\":\"message\""));
        assert!(output.contains("\"op_name\":\"message_repository.diesel.find_by_id\""));
        assert!(output.contains("\"elapsed_ms\":5"));
        assert!(output.contains("\"threshold_ms\":1"));
        assert!(
            !output.contains("select ")
                && !output.contains("insert ")
                && !output.contains("update ")
                && !output.contains("delete "),
            "slow-query logs must not include raw SQL or request parameters: {output}"
        );
    }

    #[test]
    fn repository_slow_query_logs_disable_when_threshold_is_zero() {
        let captured = CapturedLogs::default();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .with_writer(captured.clone())
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            log_user_repository_slow_operation(
                "sqlite",
                "user_repository.sqlite.list",
                Duration::from_millis(100),
                None,
            );
        });

        assert!(
            captured.text().trim().is_empty(),
            "disabled slow-query thresholds must not emit logs"
        );
    }

    #[test]
    fn tenant_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            tenant_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_TENANT_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            tenant_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            tenant_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            tenant_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_TENANT_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn tenant_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!tenant_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(tenant_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!tenant_repository_operation_is_slow(
            Duration::from_millis(100),
            None
        ));
    }

    #[test]
    fn menu_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            menu_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(DEFAULT_MENU_REPOSITORY_SLOW_QUERY_MS))
        );
        assert_eq!(
            menu_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            menu_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            menu_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(DEFAULT_MENU_REPOSITORY_SLOW_QUERY_MS))
        );
    }

    #[test]
    fn menu_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!menu_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(menu_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!menu_repository_operation_is_slow(
            Duration::from_millis(100),
            None
        ));
    }

    #[test]
    fn admin_bot_account_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            admin_bot_account_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_ADMIN_BOT_ACCOUNT_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            admin_bot_account_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            admin_bot_account_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            admin_bot_account_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_ADMIN_BOT_ACCOUNT_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn admin_bot_account_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!admin_bot_account_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(admin_bot_account_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!admin_bot_account_repository_operation_is_slow(
            Duration::from_millis(100),
            None
        ));
    }

    #[test]
    fn tenant_app_mapping_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            tenant_app_mapping_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_TENANT_APP_MAPPING_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            tenant_app_mapping_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            tenant_app_mapping_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            tenant_app_mapping_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_TENANT_APP_MAPPING_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn tenant_app_mapping_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!tenant_app_mapping_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(tenant_app_mapping_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!tenant_app_mapping_repository_operation_is_slow(
            Duration::from_millis(100),
            None
        ));
    }

    #[test]
    fn auth_refresh_session_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            auth_refresh_session_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_AUTH_REFRESH_SESSION_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            auth_refresh_session_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            auth_refresh_session_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            auth_refresh_session_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_AUTH_REFRESH_SESSION_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn auth_refresh_session_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!auth_refresh_session_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(auth_refresh_session_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!auth_refresh_session_repository_operation_is_slow(
            Duration::from_millis(100),
            None
        ));
    }

    #[test]
    fn user_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            user_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(DEFAULT_USER_REPOSITORY_SLOW_QUERY_MS))
        );
        assert_eq!(
            user_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            user_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            user_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(DEFAULT_USER_REPOSITORY_SLOW_QUERY_MS))
        );
    }

    #[test]
    fn user_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!user_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(user_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!user_repository_operation_is_slow(
            Duration::from_millis(100),
            None
        ));
    }

    #[test]
    fn message_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            message_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_MESSAGE_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            message_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            message_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            message_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_MESSAGE_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn message_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!message_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(message_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!message_repository_operation_is_slow(
            Duration::from_millis(10_000),
            None
        ));
    }

    #[test]
    fn file_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            file_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(DEFAULT_FILE_REPOSITORY_SLOW_QUERY_MS))
        );
        assert_eq!(
            file_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            file_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            file_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(DEFAULT_FILE_REPOSITORY_SLOW_QUERY_MS))
        );
    }

    #[test]
    fn file_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!file_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(file_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!file_repository_operation_is_slow(
            Duration::from_millis(10_000),
            None
        ));
    }

    #[test]
    fn document_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            document_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_DOCUMENT_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            document_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            document_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            document_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_DOCUMENT_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn document_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!document_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(document_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!document_repository_operation_is_slow(
            Duration::from_millis(10_000),
            None
        ));
    }

    #[test]
    fn casbin_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            casbin_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_CASBIN_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            casbin_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            casbin_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            casbin_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_CASBIN_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn casbin_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!casbin_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(casbin_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!casbin_repository_operation_is_slow(
            Duration::from_millis(10_000),
            None
        ));
    }
}

/// 消息 Repository Trait（feature `im`：离线消息签名依赖 messaging）
#[cfg(feature = "im")]
#[async_trait]
pub trait MessageRepository: Send + Sync {
    /// 根据 ID 查找消息
    async fn find_by_id(&self, id: Uuid) -> Result<Option<MessageEntity>, RepositoryError>;

    /// 创建消息
    async fn create(&self, message: NewMessageEntity) -> Result<MessageEntity, RepositoryError>;

    /// PostgreSQL pool of this repository when a message send can run in one transaction with its pts updates
    /// (Diesel); `None` for every other store (AB-H-23).
    #[cfg(feature = "diesel-backend")]
    fn transactional_pool(&self) -> Option<crate::db::DbPool> {
        None
    }

    /// 获取用户消息
    async fn find_by_user(
        &self,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<MessageEntity>, RepositoryError>;

    /// Reads an application's private messages involving the account, if scoped paging is supported.
    async fn find_private_by_user_for_app(
        &self,
        _app_id: i64,
        _user_id: i64,
        _pagination: Pagination,
    ) -> Result<Option<PagedResult<MessageEntity>>, RepositoryError> {
        Ok(None)
    }

    /// 按目标会话查询最近消息（按 created_at DESC）
    async fn find_latest_by_target(
        &self,
        target_type: &str,
        target_id: &str,
        limit: u32,
    ) -> Result<Vec<MessageEntity>, RepositoryError>;

    /// 按 app 与目标会话查询最近消息（按 created_at DESC）
    async fn find_latest_by_target_for_app(
        &self,
        app_id: i64,
        target_type: &str,
        target_id: &str,
        limit: u32,
    ) -> Result<Vec<MessageEntity>, RepositoryError>;

    /// Reads a page in descending protocol message ID order, scoped to both participants.
    /// Returns `None` when the repository lacks a native, scoped private query.
    async fn read_private_history(
        &self,
        _query: PrivateHistoryQuery,
    ) -> Result<Option<Vec<MessageEntity>>, RepositoryError> {
        Ok(None)
    }

    /// Reads a canonical PLAIN private conversation page when the backend supports Wire2.
    async fn read_envelope_history(
        &self,
        _query: EnvelopeHistoryQuery,
    ) -> Result<Option<EnvelopeHistoryPage>, RepositoryError> {
        Ok(None)
    }

    /// 按协议消息 ID 查询普通消息（按 created_at DESC）
    async fn find_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
    ) -> Result<Vec<MessageEntity>, RepositoryError>;

    /// 按协议消息 ID 批量删除普通消息，返回真实删除数量
    async fn delete_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
    ) -> Result<usize, RepositoryError>;

    /// Delete and return messages belonging to exactly one app/peer history.
    /// Implementations must enforce every field of `scope` natively.
    async fn delete_history(
        &self,
        scope: HistoryDeleteScope,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        let _ = scope;
        Err(RepositoryError::Configuration(
            "message history deletion is not implemented by this repository".to_string(),
        ))
    }

    /// 按协议消息 ID 合并消息 metadata，返回被更新的消息数量。
    async fn merge_metadata_by_protocol_message_id(
        &self,
        app_id: i64,
        protocol_message_id: i32,
        metadata_patch: serde_json::Value,
    ) -> Result<usize, RepositoryError>;

    /// 按协议消息 ID 标记调用者已读消息内容，返回被更新的消息数量。
    async fn mark_contents_read_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
        user_id: i64,
        read_at: i64,
    ) -> Result<usize, RepositoryError>;

    /// 标记消息已读
    async fn mark_as_read(&self, message_id: Uuid, user_id: i64) -> Result<(), RepositoryError>;

    // Offline message handling methods
    /// 存储离线消息
    /// 存储离线消息
    async fn store_offline_message(
        &self,
        message: &crate::messaging::offline_handler::OfflineMessage,
    ) -> Result<(), RepositoryError>;

    /// 更新离线消息
    async fn update_offline_message(
        &self,
        message: &crate::messaging::offline_handler::OfflineMessage,
    ) -> Result<(), RepositoryError>;

    /// 删除离线消息
    async fn delete_offline_message(&self, message_id: Uuid) -> Result<(), RepositoryError>;

    /// 加载所有离线消息
    async fn load_all_offline_messages(
        &self,
    ) -> Result<Vec<crate::messaging::offline_handler::OfflineMessage>, RepositoryError>;

    /// 加载用户的离线消息
    async fn load_user_offline_messages(
        &self,
        user_id: i64,
    ) -> Result<Vec<crate::messaging::offline_handler::OfflineMessage>, RepositoryError>;
}

// ============================================================================
// File Repository
// ============================================================================

/// 文件查询过滤器
#[derive(Debug, Clone, Default)]
pub struct FileFilter {
    /// 租户隔离键（`files.tenant_id`）。
    pub tenant_id: Option<Uuid>,
    pub uploader_id: Option<i64>,
    pub bucket: Option<String>,
    pub upload_status: Option<String>,
}

/// 文件 Repository Trait
#[async_trait]
pub trait FileRepository: Send + Sync {
    /// 根据 UUID 查找文件
    async fn find_by_id(&self, id: Uuid) -> Result<Option<FileEntity>, RepositoryError>;

    /// 根据文件ID查找文件
    async fn find_by_file_id(&self, file_id: &str) -> Result<Option<FileEntity>, RepositoryError>;

    /// 根据 MD5 查找文件（用于秒传）
    async fn find_by_md5(
        &self,
        tenant_id: Uuid,
        bucket: &str,
        md5: &str,
    ) -> Result<Option<FileEntity>, RepositoryError>;

    /// 创建文件记录
    async fn create(&self, file: NewFileEntity) -> Result<FileEntity, RepositoryError>;

    /// 更新文件记录
    async fn update(
        &self,
        id: Uuid,
        update: UpdateFileEntity,
    ) -> Result<FileEntity, RepositoryError>;

    /// 更新已上传分片数
    async fn update_uploaded_parts(&self, id: Uuid, count: i32) -> Result<(), RepositoryError>;

    /// 软删除文件
    async fn soft_delete(&self, id: Uuid) -> Result<(), RepositoryError>;

    /// 分页查询文件
    async fn list(
        &self,
        filter: FileFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<FileEntity>, RepositoryError>;

    /// 查询上传者的文件
    async fn list_by_uploader(
        &self,
        uploader_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<FileEntity>, RepositoryError>;

    /// 根据视频文件 ID 查找同租户下已经关联或可推导的封面文件。
    async fn find_cover_for_video(
        &self,
        tenant_id: Uuid,
        video_file_id: &str,
    ) -> Result<Option<FileEntity>, RepositoryError> {
        let Some(video) = self.find_by_file_id(video_file_id).await? else {
            return Ok(None);
        };
        if video.tenant_id != tenant_id {
            return Ok(None);
        }

        if let Some(ref cover_file_id) = video.cover_file_id {
            return match self.find_by_file_id(cover_file_id).await? {
                Some(cover) if cover.tenant_id == tenant_id && cover.deleted_at.is_none() => {
                    Ok(Some(cover))
                }
                _ => Ok(None),
            };
        }

        let Some(ref source_uuid) = video.source_uuid else {
            return Ok(None);
        };
        let variants = self.list_by_source_uuid(tenant_id, source_uuid).await?;
        Ok(variants.into_iter().find(|file| {
            file.deleted_at.is_none()
                && file.media_role.as_deref() == Some("cover")
                && (file.source_file_id.as_deref() == Some(video_file_id)
                    || file.content_type == FileContentType::Image)
        }))
    }

    /// 列出同一原始媒体资源 UUID 下的所有文件变体。
    async fn list_by_source_uuid(
        &self,
        tenant_id: Uuid,
        source_uuid: &str,
    ) -> Result<Vec<FileEntity>, RepositoryError> {
        let page = self
            .list(
                FileFilter {
                    tenant_id: Some(tenant_id),
                    ..Default::default()
                },
                Pagination::new(1, 10_000),
            )
            .await?;
        Ok(page
            .items
            .into_iter()
            .filter(|file| {
                file.deleted_at.is_none() && file.source_uuid.as_deref() == Some(source_uuid)
            })
            .collect())
    }

    /// 更新文件媒体关系字段。
    async fn update_media_relation(
        &self,
        file_id: &str,
        relation: FileMediaRelationEntity,
    ) -> Result<FileEntity, RepositoryError> {
        let file = self
            .find_by_file_id(file_id)
            .await?
            .ok_or_else(|| RepositoryError::NotFound(format!("File {} not found", file_id)))?;
        self.update(
            file.id,
            UpdateFileEntity {
                relation_flags: relation.relation_flags,
                source_file_id: relation.source_file_id,
                cover_file_id: relation.cover_file_id,
                cover_params_json: relation.cover_params_json,
                media_metadata_json: relation.media_metadata_json,
                processing_status: relation.processing_status,
                processing_error_json: relation.processing_error_json,
                ..Default::default()
            },
        )
        .await
    }
}

// ============================================================================
// Document Repository
// ============================================================================

/// 文档查询过滤器
#[derive(Debug, Clone, Default)]
pub struct DocumentFilter {
    pub app_id: Option<i64>,
    pub creator_id: Option<i64>,
    pub file_id: Option<Uuid>,
    pub doc_type: Option<String>,
}

/// 文档 Repository Trait
#[async_trait]
pub trait DocumentRepository: Send + Sync {
    /// 根据 UUID 查找文档
    async fn find_by_id(&self, id: Uuid) -> Result<Option<DocumentEntity>, RepositoryError>;

    /// 根据文档ID查找文档
    async fn find_by_document_id(
        &self,
        document_id: &str,
    ) -> Result<Option<DocumentEntity>, RepositoryError>;

    /// 根据文件ID查找所有关联的文档
    async fn find_by_file_id(&self, file_id: Uuid) -> Result<Vec<DocumentEntity>, RepositoryError>;

    /// 创建文档记录
    async fn create(&self, document: NewDocumentEntity) -> Result<DocumentEntity, RepositoryError>;

    /// 更新文档记录
    async fn update(
        &self,
        id: Uuid,
        update: UpdateDocumentEntity,
    ) -> Result<DocumentEntity, RepositoryError>;

    /// 软删除文档
    async fn soft_delete(&self, id: Uuid) -> Result<(), RepositoryError>;

    /// 分页查询文档
    async fn list(
        &self,
        filter: DocumentFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<DocumentEntity>, RepositoryError>;

    /// 查询创建者的文档
    async fn list_by_creator(
        &self,
        creator_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<DocumentEntity>, RepositoryError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    // S4-C08 (P2-IM): the in-memory DeviceTokenRepository contract test was removed with the retired plaintext
    // push token store; push endpoint contracts live in repository/device_token_endpoint.rs.

    // ========================================================================
    // Pagination Tests
    // ========================================================================

    #[test]
    fn test_pagination_new() {
        let pagination = Pagination::new(1, 10);
        assert_eq!(pagination.page, 1);
        assert_eq!(pagination.page_size, 10);
    }

    #[test]
    fn test_pagination_offset() {
        // Page 1, size 10 -> offset 0
        let pagination = Pagination::new(1, 10);
        assert_eq!(pagination.offset(), 0);

        // Page 2, size 10 -> offset 10
        let pagination = Pagination::new(2, 10);
        assert_eq!(pagination.offset(), 10);

        // Page 3, size 20 -> offset 40
        let pagination = Pagination::new(3, 20);
        assert_eq!(pagination.offset(), 40);

        // Page 0 (edge case) -> offset 0 (saturating_sub)
        let pagination = Pagination::new(0, 10);
        assert_eq!(pagination.offset(), 0);
    }

    #[test]
    fn test_pagination_default() {
        let pagination = Pagination::default();
        assert_eq!(pagination.page, 0);
        assert_eq!(pagination.page_size, 0);
    }

    // ========================================================================
    // PagedResult Tests
    // ========================================================================

    #[test]
    fn test_paged_result_new() {
        let items = vec![1, 2, 3, 4, 5];
        let pagination = Pagination::new(1, 10);
        let result = PagedResult::new(items.clone(), 100, &pagination);

        assert_eq!(result.items, items);
        assert_eq!(result.total, 100);
        assert_eq!(result.page, 1);
        assert_eq!(result.page_size, 10);
    }

    #[test]
    fn test_paged_result_empty() {
        let items: Vec<String> = vec![];
        let pagination = Pagination::new(1, 20);
        let result = PagedResult::new(items, 0, &pagination);

        assert!(result.items.is_empty());
        assert_eq!(result.total, 0);
        assert_eq!(result.page, 1);
        assert_eq!(result.page_size, 20);
    }

    // ========================================================================
    // UserFilter Tests
    // ========================================================================

    #[test]
    fn test_user_filter_default() {
        let filter = UserFilter::default();

        assert!(filter.tenant_id.is_none());
        assert!(filter.username.is_none());
        assert!(filter.email.is_none());
        assert!(filter.search.is_none());
        assert!(filter.is_active.is_none());
    }

    #[test]
    fn test_user_filter_with_values() {
        let tenant_id = Uuid::new_v4();
        let filter = UserFilter {
            tenant_id: Some(tenant_id),
            username: Some("testuser".to_string()),
            email: Some("test@example.com".to_string()),
            search: Some("test".to_string()),
            is_active: Some(true),
        };

        assert_eq!(filter.tenant_id, Some(tenant_id));
        assert_eq!(filter.username, Some("testuser".to_string()));
        assert_eq!(filter.email, Some("test@example.com".to_string()));
        assert_eq!(filter.search, Some("test".to_string()));
        assert_eq!(filter.is_active, Some(true));
    }

    // ========================================================================
    // TenantFilter Tests
    // ========================================================================

    #[test]
    fn test_tenant_filter_default() {
        let filter = TenantFilter::default();

        assert!(filter.name.is_none());
        assert!(filter.domain.is_none());
        assert!(filter.status.is_none());
        assert!(filter.search.is_none());
    }

    #[test]
    fn test_tenant_filter_with_values() {
        let filter = TenantFilter {
            name: Some("Test Tenant".to_string()),
            domain: Some("test.example.com".to_string()),
            status: Some("active".to_string()),
            search: Some("test".to_string()),
        };

        assert_eq!(filter.name, Some("Test Tenant".to_string()));
        assert_eq!(filter.domain, Some("test.example.com".to_string()));
        assert_eq!(filter.status, Some("active".to_string()));
        assert_eq!(filter.search, Some("test".to_string()));
    }

    // ========================================================================
    // MenuFilter Tests
    // ========================================================================

    #[test]
    fn test_menu_filter_default() {
        let filter = MenuFilter::default();

        assert!(filter.tenant_id.is_none());
        assert!(filter.parent_id.is_none());
        assert!(filter.status.is_none());
    }

    #[test]
    fn test_menu_filter_with_values() {
        let tenant_id = Uuid::new_v4();
        let filter = MenuFilter {
            tenant_id: Some(tenant_id),
            parent_id: Some(1),
            status: Some(1),
        };

        assert_eq!(filter.tenant_id, Some(tenant_id));
        assert_eq!(filter.parent_id, Some(1));
        assert_eq!(filter.status, Some(1));
    }

    // ========================================================================
    // CasbinRule Tests
    // ========================================================================

    #[test]
    fn test_casbin_rule() {
        let rule = CasbinRule {
            ptype: "p".to_string(),
            v0: "admin".to_string(),
            v1: "data1".to_string(),
            v2: "read".to_string(),
            v3: String::new(),
            v4: String::new(),
            v5: String::new(),
        };

        assert_eq!(rule.ptype, "p");
        assert_eq!(rule.v0, "admin");
        assert_eq!(rule.v1, "data1");
        assert_eq!(rule.v2, "read");
    }

    #[test]
    fn test_casbin_role_rule() {
        // Grouping rule (g, user, role, domain)
        let rule = CasbinRule {
            ptype: "g".to_string(),
            v0: "alice".to_string(),
            v1: "admin".to_string(),
            v2: "domain1".to_string(),
            v3: String::new(),
            v4: String::new(),
            v5: String::new(),
        };

        assert_eq!(rule.ptype, "g");
        assert_eq!(rule.v0, "alice");
        assert_eq!(rule.v1, "admin");
        assert_eq!(rule.v2, "domain1");
    }

    #[test]
    fn test_casbin_domain_candidates_contains_domain_empty_and_wildcard() {
        let values = casbin_domain_candidates("default");
        assert!(values.contains(&"default".to_string()));
        assert!(values.contains(&"*".to_string()));
        assert!(values.contains(&"".to_string()));
    }

    #[test]
    fn test_casbin_domain_matches_supports_global_fallback() {
        assert!(casbin_domain_matches("default", "default"));
        assert!(casbin_domain_matches("", "default"));
        assert!(casbin_domain_matches("*", "default"));
        assert!(!casbin_domain_matches("other", "default"));
    }

    #[test]
    fn test_casbin_rule_field_returns_fixed_index_mapping() {
        let rule = CasbinRule {
            ptype: "p".to_string(),
            v0: "subject".to_string(),
            v1: "domain".to_string(),
            v2: "object".to_string(),
            v3: "".to_string(),
            v4: "ext".to_string(),
            v5: "more".to_string(),
        };

        assert_eq!(casbin_rule_field(&rule, 0), Some("subject"));
        assert_eq!(casbin_rule_field(&rule, 3), Some(""));
        assert_eq!(casbin_rule_field(&rule, 4), Some("ext"));
        assert_eq!(casbin_rule_field(&rule, 6), None);
    }

    #[test]
    fn test_casbin_rule_field_name_returns_fixed_mapping() {
        assert_eq!(casbin_rule_field_name(0), Some("v0"));
        assert_eq!(casbin_rule_field_name(5), Some("v5"));
        assert_eq!(casbin_rule_field_name(6), None);
    }

    #[test]
    fn test_casbin_validate_filtered_fields_rejects_out_of_range_non_empty() {
        let err = casbin_validate_filtered_fields(6, &[String::from("value")]).unwrap_err();
        assert!(matches!(err, RepositoryError::Validation(_)));
    }

    #[test]
    fn test_casbin_validate_filtered_fields_allows_out_of_range_empty() {
        let result = casbin_validate_filtered_fields(6, &[String::new()]);
        assert!(result.is_ok());
    }

    #[test]
    fn test_casbin_non_empty_filtered_fields_keeps_sequential_indices() {
        let fields = casbin_non_empty_filtered_fields(
            1,
            &["default".to_string(), "".to_string(), "read".to_string()],
        )
        .expect("field mapping should succeed");

        assert_eq!(
            fields,
            vec![(1, "default".to_string()), (3, "read".to_string())]
        );
    }

    #[test]
    fn test_casbin_non_empty_filtered_fields_rejects_invalid_index() {
        let result = casbin_non_empty_filtered_fields(5, &["".to_string(), "x".to_string()]);
        assert!(matches!(result, Err(RepositoryError::Validation(_))));
    }

    #[test]
    fn test_casbin_rule_matches_filter_uses_v0_v3_semantics() {
        let rule = CasbinRule::new_policy("admin", "default", "/api/v1/users", "read");

        let matched = casbin_rule_matches_filter(
            &rule,
            &CasbinFilter {
                ptype: Some("p".to_string()),
                subject: Some("admin".to_string()),
                domain: Some("default".to_string()),
                object: Some("/api/v1/users".to_string()),
                action: Some("read".to_string()),
            },
        );
        assert!(matched);

        let not_matched = casbin_rule_matches_filter(
            &rule,
            &CasbinFilter {
                action: Some("write".to_string()),
                ..CasbinFilter::default()
            },
        );
        assert!(!not_matched);
    }

    #[test]
    fn test_casbin_rule_matches_filtered_policy_contract() {
        let rule = CasbinRule::new_policy("admin", "default", "/api/v1/users", "read");

        let matches = casbin_rule_matches_filtered_policy(
            &rule,
            "p",
            1,
            &["default".to_string(), "".to_string(), "read".to_string()],
        )
        .expect("should match");
        assert!(matches);

        let mismatch_ptype = casbin_rule_matches_filtered_policy(&rule, "g", 0, &[])
            .expect("ptype mismatch should not error");
        assert!(!mismatch_ptype);

        let mismatch_field =
            casbin_rule_matches_filtered_policy(&rule, "p", 2, &["/api/v2/users".to_string()])
                .expect("field mismatch should not error");
        assert!(!mismatch_field);
    }

    #[test]
    fn test_casbin_dedup_sorted_strings() {
        let values = vec![
            "b".to_string(),
            "a".to_string(),
            "b".to_string(),
            "c".to_string(),
        ];
        let result = casbin_dedup_sorted_strings(values);
        assert_eq!(
            result,
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
    }

    #[test]
    fn test_casbin_dedup_sorted_rules() {
        let rules = vec![
            CasbinRule::new_policy("role_b", "default", "/b", "read"),
            CasbinRule::new_policy("role_a", "default", "/a", "read"),
            CasbinRule::new_policy("role_b", "default", "/b", "read"),
        ];
        let result = casbin_dedup_sorted_rules(rules);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].v0, "role_a");
        assert_eq!(result[1].v0, "role_b");
    }
}
