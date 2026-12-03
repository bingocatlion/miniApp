#![allow(dead_code)]

//! Casbin 权限管理服务
//!
//! 提供统一的权限管理业务逻辑，封装 Casbin Enforcer 和 Repository。
//! 支持策略管理、角色管理、权限验证等功能。

use casbin::{CoreApi, Enforcer, MgmtApi, RbacApi};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::errors::ErrorCode;
use crate::repository::casbin_catalog;
use crate::repository::{
    casbin_domain_matches, CasbinFilter, CasbinRepository, CasbinRule, DatabaseBackend,
};

/// Casbin 服务
pub struct CasbinService<R: CasbinRepository + 'static> {
    enforcer: Arc<RwLock<Enforcer>>,
    repository: Arc<R>,
    use_uuid_domains: bool,
}

impl<R: CasbinRepository + 'static> Clone for CasbinService<R> {
    fn clone(&self) -> Self {
        Self {
            enforcer: self.enforcer.clone(),
            repository: self.repository.clone(),
            use_uuid_domains: self.use_uuid_domains,
        }
    }
}

// ============================================================================
// Request/Response 结构体
// ============================================================================

/// 添加策略请求
#[derive(Debug, Clone, Deserialize)]
pub struct AddPolicyRequest {
    /// 主体 (角色名)
    pub subject: String,
    /// 域 (租户ID)
    pub domain: String,
    /// 资源路径 (支持通配符)
    pub object: String,
    /// 操作 (read, write, delete, manage, *)
    pub action: String,
}

/// 删除策略请求
#[derive(Debug, Clone, Deserialize)]
pub struct RemovePolicyRequest {
    pub subject: String,
    pub domain: String,
    pub object: String,
    pub action: String,
}

/// 角色分配请求
#[derive(Debug, Clone, Deserialize)]
pub struct RoleAssignmentRequest {
    /// 用户 ID
    pub user_id: i64,
    /// 角色名
    pub role: String,
    /// 域 (租户ID)
    pub domain: String,
}

/// 创建角色请求
#[derive(Debug, Clone, Deserialize)]
pub struct CreateRoleRequest {
    /// 角色名
    pub role: String,
    /// 域
    pub domain: String,
    /// 显示标题
    pub title: Option<String>,
}

/// 更新角色启用状态请求
#[derive(Debug, Clone, Deserialize)]
pub struct UpdateRoleStatusRequest {
    /// 角色名
    pub role: String,
    /// 域
    pub domain: String,
    /// true=禁用, false=启用
    pub disabled: bool,
}

/// 角色继承请求
#[derive(Debug, Clone, Deserialize)]
pub struct RoleInheritanceRequest {
    /// 子角色
    pub child_role: String,
    /// 父角色
    pub parent_role: String,
    /// 域
    pub domain: String,
}

/// 权限检查请求
#[derive(Debug, Clone, Deserialize)]
pub struct PermissionCheckRequest {
    /// 主体 (用户ID)
    pub subject: String,
    /// 域 (租户ID)
    pub domain: String,
    /// 资源路径
    pub object: String,
    /// 操作
    pub action: String,
}

/// 策略列表响应
#[derive(Debug, Clone, Serialize)]
pub struct PolicyListResponse {
    pub policies: Vec<PolicyItem>,
    pub total: usize,
}

/// 策略项
#[derive(Debug, Clone, Serialize)]
pub struct PolicyItem {
    pub ptype: String,
    pub subject: String,
    pub domain: String,
    pub object: String,
    pub action: String,
    pub v4: String,
    pub v5: String,
}

impl From<CasbinRule> for PolicyItem {
    fn from(rule: CasbinRule) -> Self {
        Self {
            ptype: rule.ptype,
            subject: rule.v0,
            domain: rule.v1,
            object: rule.v2,
            action: rule.v3,
            v4: rule.v4,
            v5: rule.v5,
        }
    }
}

/// 角色列表响应
#[derive(Debug, Clone, Serialize)]
pub struct RoleListResponse {
    pub roles: Vec<RoleItem>,
}

/// 角色项
#[derive(Debug, Clone, Serialize)]
pub struct RoleItem {
    pub name: String,
    pub title: String,
    pub domain: String,
    pub disabled: bool,
    pub user_count: usize,
    pub permissions: Vec<PolicyItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DomainItem {
    pub domain: String,
    pub title: String,
}

const ROLE_META_DEFINED_SUBJECT: &str = "__meta_role_defined__";
const ROLE_META_DISABLED_SUBJECT: &str = "__meta_role_disabled__";
const META_PTYPE: &str = "meta";
const META_DOMAIN_TITLE_KIND: &str = "domain_title";
const META_ROLE_TITLE_KIND: &str = "role_title";
const DEFAULT_CRON_AUTH_USER_ID: &str = "192";
const DEFAULT_ADMIN_USER_ID: i64 = 1;
const DEFAULT_CRON_CASBIN_DOMAIN: &str = "*";
const DEFAULT_CRON_CASBIN_ACTION: &str = "manage";
const CRON_AUTH_TOKEN_ENV: &str = "CRON_AUTH_TOKEN";
const CRON_AUTH_USER_ID_ENV: &str = "CRON_AUTH_USER_ID";
const CRON_CASBIN_DOMAIN_ENV: &str = "CRON_CASBIN_DOMAIN";
const CRON_CASBIN_ACTION_ENV: &str = "CRON_CASBIN_ACTION";
const CRON_CASBIN_OBJECTS_ENV: &str = "CRON_CASBIN_OBJECTS";

fn env_non_empty_value(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn cron_auth_enabled() -> bool {
    env_non_empty_value(CRON_AUTH_TOKEN_ENV).is_some()
}

fn default_cron_auth_user_id_i64() -> i64 {
    DEFAULT_CRON_AUTH_USER_ID
        .parse::<i64>()
        .expect("valid default cron auth user id")
}

fn cron_auth_user_id_i64() -> i64 {
    env_non_empty_value(CRON_AUTH_USER_ID_ENV)
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or_else(default_cron_auth_user_id_i64)
}

fn cron_auth_user_id() -> String {
    cron_auth_user_id_i64().to_string()
}

fn cron_casbin_domain() -> String {
    env_non_empty_value(CRON_CASBIN_DOMAIN_ENV)
        .unwrap_or_else(|| DEFAULT_CRON_CASBIN_DOMAIN.to_string())
}

fn cron_casbin_action() -> String {
    env_non_empty_value(CRON_CASBIN_ACTION_ENV)
        .unwrap_or_else(|| DEFAULT_CRON_CASBIN_ACTION.to_string())
}

/// Casbin objects granted to the cron service account, from `CRON_CASBIN_OBJECTS` (comma separated).
///
/// There is no implicit default object: the only upstream default was the removed cross-server health
/// route (user decision 2026-10-27), so an unset or blank value grants nothing (fail-closed).
fn cron_casbin_objects() -> Vec<String> {
    env_non_empty_value(CRON_CASBIN_OBJECTS_ENV)
        .unwrap_or_default()
        .split(',')
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
}

fn build_cron_default_policies() -> Vec<AddPolicyRequest> {
    if !cron_auth_enabled() {
        return Vec::new();
    }

    let subject = cron_auth_user_id();
    let domain = cron_casbin_domain();
    let action = cron_casbin_action();
    cron_casbin_objects()
        .into_iter()
        .map(|object| AddPolicyRequest {
            subject: subject.clone(),
            domain: domain.clone(),
            object,
            action: action.clone(),
        })
        .collect::<Vec<_>>()
}

fn build_cron_role_assignment() -> Option<RoleAssignmentRequest> {
    if !cron_auth_enabled() {
        return None;
    }

    // 当前模型以角色为权限主体（p.sub），因此 cron 服务账号需要显式绑定同名角色。
    Some(RoleAssignmentRequest {
        user_id: cron_auth_user_id_i64(),
        role: cron_auth_user_id(),
        domain: cron_casbin_domain(),
    })
}

fn build_analytics_default_policies(domain: &str) -> Vec<AddPolicyRequest> {
    vec![
        AddPolicyRequest {
            subject: "admin".to_string(),
            domain: domain.to_string(),
            object: "/api/v1/admin/analytics/**".to_string(),
            action: "read".to_string(),
        },
        AddPolicyRequest {
            subject: "admin".to_string(),
            domain: domain.to_string(),
            object: "/api/v1/admin/analytics/export".to_string(),
            action: "read".to_string(),
        },
    ]
}

fn build_super_admin_default_policies() -> Vec<AddPolicyRequest> {
    vec![
        AddPolicyRequest {
            subject: "super_admin".to_string(),
            domain: "*".to_string(),
            object: "/**".to_string(),
            action: "*".to_string(),
        },
        // 兼容历史的非路径资源标识（例如 websocket/connect）
        AddPolicyRequest {
            subject: "super_admin".to_string(),
            domain: "*".to_string(),
            object: "websocket".to_string(),
            action: "connect".to_string(),
        },
        AddPolicyRequest {
            subject: "super_admin".to_string(),
            domain: "*".to_string(),
            object: "/api/v1/admin/analytics/platform/**".to_string(),
            action: "read".to_string(),
        },
    ]
}

fn is_role_meta_subject(subject: &str) -> bool {
    let normalized = subject.trim();
    normalized == ROLE_META_DEFINED_SUBJECT || normalized == ROLE_META_DISABLED_SUBJECT
}

fn role_meta_defined_rule(role: &str, domain: &str) -> CasbinRule {
    CasbinRule::new_role_assignment(ROLE_META_DEFINED_SUBJECT, role, domain)
}

fn role_meta_disabled_rule(role: &str, domain: &str) -> CasbinRule {
    CasbinRule::new_role_assignment(ROLE_META_DISABLED_SUBJECT, role, domain)
}

fn normalize_role_domain(role: &str, domain: &str) -> Result<(String, String), ErrorCode> {
    let normalized_role = role.trim();
    let normalized_domain = domain.trim();
    if normalized_role.is_empty() || normalized_domain.is_empty() {
        return Err(ErrorCode::InvalidParams);
    }
    if is_role_meta_subject(normalized_role) {
        return Err(ErrorCode::InvalidParams);
    }
    Ok((normalized_role.to_string(), normalized_domain.to_string()))
}

fn normalize_title_input(title: &str) -> String {
    title.trim().to_string()
}

fn default_title_for_name(name: &str) -> String {
    let normalized = name.trim();
    if normalized.is_empty() {
        String::new()
    } else {
        normalized.to_string()
    }
}

fn domain_title_meta_rule(domain: &str, title: &str) -> CasbinRule {
    CasbinRule {
        ptype: META_PTYPE.to_string(),
        v0: META_DOMAIN_TITLE_KIND.to_string(),
        v1: domain.to_string(),
        v2: title.to_string(),
        v3: String::new(),
        v4: String::new(),
        v5: String::new(),
    }
}

fn role_title_meta_rule(domain: &str, role: &str, title: &str) -> CasbinRule {
    CasbinRule {
        ptype: META_PTYPE.to_string(),
        v0: META_ROLE_TITLE_KIND.to_string(),
        v1: domain.to_string(),
        v2: role.to_string(),
        v3: title.to_string(),
        v4: String::new(),
        v5: String::new(),
    }
}

/// 用户角色响应
#[derive(Debug, Clone, Serialize)]
pub struct UserRolesResponse {
    pub user_id: i64,
    pub domain: String,
    pub roles: Vec<String>,
    pub permissions: Vec<PolicyItem>,
}

impl<R: CasbinRepository + 'static> CasbinService<R> {
    /// 创建新的 Casbin 服务
    pub fn new(enforcer: Arc<RwLock<Enforcer>>, repository: Arc<R>) -> Self {
        Self {
            enforcer,
            repository,
            use_uuid_domains: false,
        }
    }

    /// Applies the domain format of the configured policy store to service writes.
    pub fn with_backend(mut self, backend: DatabaseBackend) -> Self {
        self.use_uuid_domains = backend == DatabaseBackend::Diesel;
        self
    }

    /// Validates domain values before changing the enforcer or database.
    fn validate_domain(&self, domain: &str) -> Result<(), ErrorCode> {
        if self.use_uuid_domains
            && domain != "*"
            && !uuid::Uuid::parse_str(domain).is_ok_and(|uuid| uuid.to_string() == domain)
        {
            return Err(ErrorCode::InvalidParams);
        }
        Ok(())
    }

    /// 获取 Enforcer 的只读引用
    pub fn enforcer(&self) -> Arc<RwLock<Enforcer>> {
        self.enforcer.clone()
    }

    async fn role_sets_for_domain(
        &self,
        domain: &str,
    ) -> Result<(BTreeSet<String>, BTreeSet<String>), ErrorCode> {
        let rules = self.repository.load_policies().await.map_err(|e| {
            log::error!("Failed to load policies for role domain set: {:?}", e);
            ErrorCode::General
        })?;

        let mut role_names = BTreeSet::new();
        let mut disabled_roles = BTreeSet::new();

        for rule in rules {
            match rule.ptype.as_str() {
                "p" if casbin_domain_matches(&rule.v1, domain) => {
                    let name = rule.v0.trim();
                    if !name.is_empty() && !is_role_meta_subject(name) {
                        role_names.insert(name.to_string());
                    }
                }
                "g" if casbin_domain_matches(&rule.v2, domain) => {
                    let role_name = rule.v1.trim();
                    if role_name.is_empty() {
                        continue;
                    }
                    if rule.v0.trim() == ROLE_META_DISABLED_SUBJECT {
                        role_names.insert(role_name.to_string());
                        disabled_roles.insert(role_name.to_string());
                        continue;
                    }
                    role_names.insert(role_name.to_string());
                }
                "g2" if casbin_domain_matches(&rule.v2, domain) => {
                    let child = rule.v0.trim();
                    let parent = rule.v1.trim();
                    if !child.is_empty() {
                        role_names.insert(child.to_string());
                    }
                    if !parent.is_empty() {
                        role_names.insert(parent.to_string());
                    }
                }
                _ => {}
            }
        }

        Ok((role_names, disabled_roles))
    }

    async fn users_assigned_role_in_exact_domain(
        &self,
        role: &str,
        domain: &str,
    ) -> Result<Vec<String>, ErrorCode> {
        let rules = self.repository.load_policies().await.map_err(|e| {
            log::error!("Failed to load policies for role assignments: {:?}", e);
            ErrorCode::General
        })?;
        let users = rules
            .into_iter()
            .filter(|rule| {
                rule.ptype == "g"
                    && rule.v1.trim() == role
                    && rule.v2.trim() == domain
                    && !is_role_meta_subject(&rule.v0)
                    && (!self.use_uuid_domains || rule.v0.starts_with("u:"))
            })
            .map(|rule| rule.v0.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        Ok(users)
    }

    async fn list_domain_titles(
        &self,
    ) -> Result<std::collections::HashMap<String, String>, ErrorCode> {
        let filter = CasbinFilter {
            ptype: Some(META_PTYPE.to_string()),
            subject: Some(META_DOMAIN_TITLE_KIND.to_string()),
            ..Default::default()
        };
        let rules = self.repository.find_policies(filter).await.map_err(|e| {
            log::error!("Failed to load domain title metadata: {:?}", e);
            ErrorCode::General
        })?;

        let mut titles = std::collections::HashMap::new();
        for rule in rules {
            let domain = rule.v1.trim();
            if domain.is_empty() || domain == "*" {
                continue;
            }
            let title = normalize_title_input(&rule.v2);
            if title.is_empty() {
                continue;
            }
            titles.insert(domain.to_string(), title);
        }
        Ok(titles)
    }

    async fn list_role_titles_for_domain(
        &self,
        domain: &str,
    ) -> Result<std::collections::HashMap<String, String>, ErrorCode> {
        let filter = CasbinFilter {
            ptype: Some(META_PTYPE.to_string()),
            subject: Some(META_ROLE_TITLE_KIND.to_string()),
            domain: Some(domain.to_string()),
            ..Default::default()
        };
        let rules = self.repository.find_policies(filter).await.map_err(|e| {
            log::error!("Failed to load role title metadata: {:?}", e);
            ErrorCode::General
        })?;

        let mut titles = std::collections::HashMap::new();
        for rule in rules {
            let role = rule.v2.trim();
            if role.is_empty() {
                continue;
            }
            let title = normalize_title_input(&rule.v3);
            if title.is_empty() {
                continue;
            }
            titles.insert(role.to_string(), title);
        }
        Ok(titles)
    }

    async fn upsert_domain_title(&self, domain: &str, title: &str) -> Result<(), ErrorCode> {
        let normalized_domain = domain.trim();
        let normalized_title = normalize_title_input(title);
        if normalized_domain.is_empty() || normalized_domain == "*" || normalized_title.is_empty() {
            return Err(ErrorCode::InvalidParams);
        }

        let filter = CasbinFilter {
            ptype: Some(META_PTYPE.to_string()),
            subject: Some(META_DOMAIN_TITLE_KIND.to_string()),
            domain: Some(normalized_domain.to_string()),
            ..Default::default()
        };
        let existing = self.repository.find_policies(filter).await.map_err(|e| {
            log::error!("Failed to query existing domain title metadata: {:?}", e);
            ErrorCode::General
        })?;

        for item in existing {
            self.repository.remove_policy(item).await.map_err(|e| {
                log::error!("Failed to remove old domain title metadata: {:?}", e);
                ErrorCode::General
            })?;
        }

        self.repository
            .save_policy(domain_title_meta_rule(normalized_domain, &normalized_title))
            .await
            .map_err(|e| {
                log::error!("Failed to save domain title metadata: {:?}", e);
                ErrorCode::General
            })?;
        Ok(())
    }

    async fn upsert_role_title(
        &self,
        domain: &str,
        role: &str,
        title: &str,
    ) -> Result<(), ErrorCode> {
        let (normalized_role, normalized_domain) = normalize_role_domain(role, domain)?;
        let normalized_title = normalize_title_input(title);
        if normalized_title.is_empty() {
            return Err(ErrorCode::InvalidParams);
        }

        let filter = CasbinFilter {
            ptype: Some(META_PTYPE.to_string()),
            subject: Some(META_ROLE_TITLE_KIND.to_string()),
            domain: Some(normalized_domain.clone()),
            object: Some(normalized_role.clone()),
            ..Default::default()
        };
        let existing = self.repository.find_policies(filter).await.map_err(|e| {
            log::error!("Failed to query existing role title metadata: {:?}", e);
            ErrorCode::General
        })?;

        for item in existing {
            self.repository.remove_policy(item).await.map_err(|e| {
                log::error!("Failed to remove old role title metadata: {:?}", e);
                ErrorCode::General
            })?;
        }

        self.repository
            .save_policy(role_title_meta_rule(
                &normalized_domain,
                &normalized_role,
                &normalized_title,
            ))
            .await
            .map_err(|e| {
                log::error!("Failed to save role title metadata: {:?}", e);
                ErrorCode::General
            })?;
        Ok(())
    }

    // ========================================================================
    // 权限验证
    // ========================================================================

    /// 检查用户是否有权限访问资源
    pub async fn check_permission(
        &self,
        user_id: &str,
        domain: &str,
        object: &str,
        action: &str,
    ) -> Result<bool, ErrorCode> {
        let enforcer = self.enforcer.read().await;
        let result = enforcer
            .enforce((user_id, domain, object, action))
            .map_err(|e| {
                log::error!("Casbin enforce error: {}", e);
                ErrorCode::PermissionDenied
            })?;
        Ok(result)
    }

    /// 批量检查权限
    pub async fn check_permissions(
        &self,
        checks: Vec<PermissionCheckRequest>,
    ) -> Result<Vec<bool>, ErrorCode> {
        let enforcer = self.enforcer.read().await;
        let mut results = Vec::with_capacity(checks.len());

        for check in checks {
            let result = enforcer
                .enforce((&check.subject, &check.domain, &check.object, &check.action))
                .unwrap_or(false);
            results.push(result);
        }

        Ok(results)
    }

    // ========================================================================
    // 策略管理
    // ========================================================================

    /// 添加权限策略
    pub async fn add_policy(&self, req: AddPolicyRequest) -> Result<bool, ErrorCode> {
        self.validate_domain(&req.domain)?;
        // 先添加到 Enforcer
        let mut enforcer = self.enforcer.write().await;
        let added = enforcer
            .add_policy(vec![
                req.subject.clone(),
                req.domain.clone(),
                req.object.clone(),
                req.action.clone(),
            ])
            .await
            .map_err(|e| {
                log::error!("Failed to add policy to enforcer: {}", e);
                ErrorCode::General
            })?;

        if added {
            // 同步到数据库
            let rule = CasbinRule::new_policy(&req.subject, &req.domain, &req.object, &req.action);
            self.repository.save_policy(rule).await.map_err(|e| {
                log::error!("Failed to save policy to database: {:?}", e);
                ErrorCode::General
            })?;
        }

        Ok(added)
    }

    /// 批量添加策略
    pub async fn add_policies(&self, policies: Vec<AddPolicyRequest>) -> Result<bool, ErrorCode> {
        for policy in &policies {
            self.validate_domain(&policy.domain)?;
        }
        let rules: Vec<Vec<String>> = policies
            .iter()
            .map(|p| {
                vec![
                    p.subject.clone(),
                    p.domain.clone(),
                    p.object.clone(),
                    p.action.clone(),
                ]
            })
            .collect();

        let mut enforcer = self.enforcer.write().await;
        let added = enforcer.add_policies(rules).await.map_err(|e| {
            log::error!("Failed to add policies: {}", e);
            ErrorCode::General
        })?;

        if added {
            let casbin_rules: Vec<CasbinRule> = policies
                .iter()
                .map(|p| CasbinRule::new_policy(&p.subject, &p.domain, &p.object, &p.action))
                .collect();

            self.repository
                .save_policies(casbin_rules)
                .await
                .map_err(|e| {
                    log::error!("Failed to save policies to database: {:?}", e);
                    ErrorCode::General
                })?;
        }

        Ok(added)
    }

    /// 删除权限策略
    pub async fn remove_policy(&self, req: RemovePolicyRequest) -> Result<bool, ErrorCode> {
        let mut enforcer = self.enforcer.write().await;
        let removed = enforcer
            .remove_policy(vec![
                req.subject.clone(),
                req.domain.clone(),
                req.object.clone(),
                req.action.clone(),
            ])
            .await
            .map_err(|e| {
                log::error!("Failed to remove policy: {}", e);
                ErrorCode::General
            })?;

        if removed {
            let rule = CasbinRule::new_policy(&req.subject, &req.domain, &req.object, &req.action);
            self.repository.remove_policy(rule).await.map_err(|e| {
                log::error!("Failed to remove policy from database: {:?}", e);
                ErrorCode::General
            })?;
        }

        Ok(removed)
    }

    /// 获取所有策略
    pub async fn list_policies(
        &self,
        filter: Option<CasbinFilter>,
    ) -> Result<PolicyListResponse, ErrorCode> {
        let policies = if let Some(filter) = filter {
            self.repository.find_policies(filter).await
        } else {
            self.repository.load_policies().await
        }
        .map_err(|e| {
            log::error!("Failed to load policies: {:?}", e);
            ErrorCode::General
        })?;

        let items: Vec<PolicyItem> = policies.into_iter().map(PolicyItem::from).collect();
        let total = items.len();

        Ok(PolicyListResponse {
            policies: items,
            total,
        })
    }

    /// 获取域内的所有策略
    pub async fn get_policies_for_domain(
        &self,
        domain: &str,
    ) -> Result<PolicyListResponse, ErrorCode> {
        let filter = CasbinFilter {
            ptype: Some("p".to_string()),
            domain: Some(domain.to_string()),
            ..Default::default()
        };
        self.list_policies(Some(filter)).await
    }

    /// 获取已存在的权限域列表（含展示标题）
    pub async fn list_domain_items(&self) -> Result<Vec<DomainItem>, ErrorCode> {
        let rules = self.repository.load_policies().await.map_err(|e| {
            log::error!("Failed to load policies for domains: {:?}", e);
            ErrorCode::General
        })?;

        let mut domains = BTreeSet::new();
        if !self.use_uuid_domains {
            domains.insert("default".to_string());
        }

        for rule in rules {
            let raw_domain = match rule.ptype.as_str() {
                "p" => rule.v1.as_str(),
                "g" | "g2" => rule.v2.as_str(),
                META_PTYPE
                    if self.use_uuid_domains
                        && matches!(
                            rule.v0.as_str(),
                            META_DOMAIN_TITLE_KIND | META_ROLE_TITLE_KIND
                        ) =>
                {
                    rule.v1.as_str()
                }
                _ => "",
            };
            let domain = raw_domain.trim();
            if !domain.is_empty() && domain != "*" {
                self.validate_domain(domain)?;
                domains.insert(domain.to_string());
            }
        }

        let titles = self.list_domain_titles().await?;
        let mut items: Vec<DomainItem> = domains
            .into_iter()
            .map(|domain| DomainItem {
                title: titles
                    .get(&domain)
                    .cloned()
                    .unwrap_or_else(|| default_title_for_name(&domain)),
                domain,
            })
            .collect();
        items.sort_by(|left, right| left.domain.cmp(&right.domain));
        Ok(items)
    }

    /// 获取已存在的权限域名列表（兼容旧调用）
    pub async fn list_domains(&self) -> Result<Vec<String>, ErrorCode> {
        Ok(self
            .list_domain_items()
            .await?
            .into_iter()
            .map(|item| item.domain)
            .collect())
    }

    /// 新增权限域并初始化默认策略
    pub async fn create_domain(
        &self,
        domain: &str,
        title: Option<&str>,
    ) -> Result<bool, ErrorCode> {
        let normalized = domain.trim();
        if normalized.is_empty() || normalized == "*" {
            return Err(ErrorCode::InvalidParams);
        }
        self.validate_domain(normalized)?;

        let existing = self.list_domains().await?;
        if existing.iter().any(|item| item == normalized) {
            if let Some(custom_title) = title {
                let custom_title = normalize_title_input(custom_title);
                if !custom_title.is_empty() {
                    self.upsert_domain_title(normalized, &custom_title).await?;
                }
            }
            return Ok(false);
        }

        self.init_default_policies(normalized).await?;
        let normalized_title = title
            .map(normalize_title_input)
            .unwrap_or_else(|| default_title_for_name(normalized));
        self.upsert_domain_title(normalized, &normalized_title)
            .await?;
        Ok(true)
    }

    pub async fn update_domain_title(&self, domain: &str, title: &str) -> Result<bool, ErrorCode> {
        let normalized_domain = domain.trim();
        if normalized_domain.is_empty() || normalized_domain == "*" {
            return Err(ErrorCode::InvalidParams);
        }
        self.validate_domain(normalized_domain)?;

        let domains = self.list_domains().await?;
        if !domains.iter().any(|item| item == normalized_domain) {
            return Err(ErrorCode::InvalidParams);
        }

        self.upsert_domain_title(normalized_domain, title).await?;
        Ok(true)
    }

    // ========================================================================
    // 角色管理
    // ========================================================================

    /// 为用户分配角色
    pub async fn assign_role(&self, req: RoleAssignmentRequest) -> Result<bool, ErrorCode> {
        let (role, domain) = normalize_role_domain(&req.role, &req.domain)?;
        self.validate_domain(&domain)?;
        let (_, disabled_roles) = self.role_sets_for_domain(&domain).await?;
        if disabled_roles.contains(&role) {
            return Err(ErrorCode::InvalidParams);
        }
        let user_id = casbin_catalog::account_subject(req.user_id, self.use_uuid_domains);

        let mut enforcer = self.enforcer.write().await;
        let added = enforcer
            .add_role_for_user(&user_id, &role, Some(domain.as_str()))
            .await
            .map_err(|e| {
                log::error!("Failed to assign role: {}", e);
                ErrorCode::General
            })?;

        if added {
            self.repository
                .add_role_for_user(&user_id, &role, &domain)
                .await
                .map_err(|e| {
                    log::error!("Failed to save role assignment: {:?}", e);
                    ErrorCode::General
                })?;
        }

        Ok(added)
    }

    /// 移除用户角色
    pub async fn remove_role(&self, req: RoleAssignmentRequest) -> Result<bool, ErrorCode> {
        let (role, domain) = normalize_role_domain(&req.role, &req.domain)?;
        let user_id = casbin_catalog::account_subject(req.user_id, self.use_uuid_domains);

        let mut enforcer = self.enforcer.write().await;
        let removed = enforcer
            .delete_role_for_user(&user_id, &role, Some(domain.as_str()))
            .await
            .map_err(|e| {
                log::error!("Failed to remove role: {}", e);
                ErrorCode::General
            })?;

        if removed {
            self.repository
                .remove_role_for_user(&user_id, &role, &domain)
                .await
                .map_err(|e| {
                    log::error!("Failed to remove role from database: {:?}", e);
                    ErrorCode::General
                })?;
        }

        Ok(removed)
    }

    /// 创建角色（仅创建角色定义，不自动赋权）
    pub async fn create_role(&self, req: CreateRoleRequest) -> Result<bool, ErrorCode> {
        let (role, domain) = normalize_role_domain(&req.role, &req.domain)?;
        self.validate_domain(&domain)?;
        let role_title = req
            .title
            .as_deref()
            .map(normalize_title_input)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| default_title_for_name(&role));
        let (role_names, _) = self.role_sets_for_domain(&domain).await?;
        if role_names.contains(&role) {
            self.upsert_role_title(&domain, &role, &role_title).await?;
            return Ok(false);
        }

        let rule = role_meta_defined_rule(&role, &domain);
        let exists = self.repository.has_policy(&rule).await.map_err(|e| {
            log::error!("Failed to check role definition marker: {:?}", e);
            ErrorCode::General
        })?;
        if exists {
            return Ok(false);
        }

        self.repository
            .save_policy(rule.clone())
            .await
            .map_err(|e| {
                log::error!("Failed to save role definition marker: {:?}", e);
                ErrorCode::General
            })?;

        let mut enforcer = self.enforcer.write().await;
        let _ = enforcer
            .add_role_for_user(ROLE_META_DEFINED_SUBJECT, &role, Some(domain.as_str()))
            .await
            .map_err(|e| {
                log::error!("Failed to add role definition marker to enforcer: {}", e);
                ErrorCode::General
            })?;
        self.upsert_role_title(&domain, &role, &role_title).await?;
        Ok(true)
    }

    pub async fn update_role_title(
        &self,
        role: &str,
        domain: &str,
        title: &str,
    ) -> Result<bool, ErrorCode> {
        let (normalized_role, normalized_domain) = normalize_role_domain(role, domain)?;
        self.validate_domain(&normalized_domain)?;
        let (role_names, _) = self.role_sets_for_domain(&normalized_domain).await?;
        if !role_names.contains(&normalized_role) {
            return Err(ErrorCode::InvalidParams);
        }
        self.upsert_role_title(&normalized_domain, &normalized_role, title)
            .await?;
        Ok(true)
    }

    /// 更新角色禁用状态
    pub async fn update_role_status(
        &self,
        req: UpdateRoleStatusRequest,
    ) -> Result<bool, ErrorCode> {
        let (role, domain) = normalize_role_domain(&req.role, &req.domain)?;
        self.validate_domain(&domain)?;
        let (role_names, disabled_roles) = self.role_sets_for_domain(&domain).await?;
        if !role_names.contains(&role) {
            return Err(ErrorCode::InvalidParams);
        }

        if req.disabled {
            if disabled_roles.contains(&role) {
                return Ok(false);
            }

            let mut changed = false;
            let disabled_rule = role_meta_disabled_rule(&role, &domain);
            let exists = self
                .repository
                .has_policy(&disabled_rule)
                .await
                .map_err(|e| {
                    log::error!("Failed to check role disabled marker: {:?}", e);
                    ErrorCode::General
                })?;
            if !exists {
                self.repository
                    .save_policy(disabled_rule.clone())
                    .await
                    .map_err(|e| {
                        log::error!("Failed to save role disabled marker: {:?}", e);
                        ErrorCode::General
                    })?;
                changed = true;
            }

            let users = self
                .users_assigned_role_in_exact_domain(&role, &domain)
                .await?;
            let mut enforcer = self.enforcer.write().await;
            let marker_added = enforcer
                .add_role_for_user(ROLE_META_DISABLED_SUBJECT, &role, Some(domain.as_str()))
                .await
                .map_err(|e| {
                    log::error!("Failed to add role disabled marker to enforcer: {}", e);
                    ErrorCode::General
                })?;
            changed |= marker_added;

            for user_id in users {
                let removed = enforcer
                    .delete_role_for_user(&user_id, &role, Some(domain.as_str()))
                    .await
                    .map_err(|e| {
                        log::error!(
                            "Failed to remove role assignment in enforcer while disabling role: {}",
                            e
                        );
                        ErrorCode::General
                    })?;
                if removed {
                    changed = true;
                }
                self.repository
                    .remove_role_for_user(&user_id, &role, &domain)
                    .await
                    .map_err(|e| {
                        log::error!(
                            "Failed to remove role assignment in repository while disabling role: {:?}",
                            e
                        );
                        ErrorCode::General
                    })?;
            }

            return Ok(changed);
        }

        if !disabled_roles.contains(&role) {
            return Ok(false);
        }

        let disabled_rule = role_meta_disabled_rule(&role, &domain);
        let exists = self
            .repository
            .has_policy(&disabled_rule)
            .await
            .map_err(|e| {
                log::error!(
                    "Failed to check role disabled marker before enable: {:?}",
                    e
                );
                ErrorCode::General
            })?;
        if !exists {
            return Ok(false);
        }

        self.repository
            .remove_policy(disabled_rule)
            .await
            .map_err(|e| {
                log::error!("Failed to remove role disabled marker: {:?}", e);
                ErrorCode::General
            })?;

        let mut enforcer = self.enforcer.write().await;
        let _ = enforcer
            .delete_role_for_user(ROLE_META_DISABLED_SUBJECT, &role, Some(domain.as_str()))
            .await
            .map_err(|e| {
                log::error!(
                    "Failed to remove role disabled marker from enforcer while enabling role: {}",
                    e
                );
                ErrorCode::General
            })?;
        Ok(true)
    }

    /// 获取用户的所有角色
    pub async fn get_user_roles(
        &self,
        user_id: i64,
        domain: &str,
    ) -> Result<UserRolesResponse, ErrorCode> {
        let user_id_str = casbin_catalog::account_subject(user_id, self.use_uuid_domains);

        let roles = self
            .repository
            .get_roles_for_user(&user_id_str, domain)
            .await
            .map_err(|e| {
                log::error!("Failed to get user roles: {:?}", e);
                ErrorCode::General
            })?;

        // 获取用户隐式权限（包含通过角色继承得到的权限）
        let mut enforcer = self.enforcer.write().await;
        let permissions = enforcer.get_implicit_permissions_for_user(&user_id_str, Some(domain));

        let permission_items: Vec<PolicyItem> = permissions
            .iter()
            .map(|p| PolicyItem {
                ptype: "p".to_string(),
                subject: p.first().cloned().unwrap_or_default(),
                domain: p.get(1).cloned().unwrap_or_default(),
                object: p.get(2).cloned().unwrap_or_default(),
                action: p.get(3).cloned().unwrap_or_default(),
                v4: p.get(4).cloned().unwrap_or_default(),
                v5: p.get(5).cloned().unwrap_or_default(),
            })
            .collect();

        Ok(UserRolesResponse {
            user_id,
            domain: domain.to_string(),
            roles,
            permissions: permission_items,
        })
    }

    /// 获取域内的所有角色
    pub async fn list_roles(&self, domain: &str) -> Result<RoleListResponse, ErrorCode> {
        let (role_names, disabled_roles) = self.role_sets_for_domain(domain).await?;
        let role_titles = self.list_role_titles_for_domain(domain).await?;

        let mut roles = Vec::new();

        for name in role_names {
            let users = self
                .repository
                .get_users_for_role(&name, domain)
                .await
                .unwrap_or_default();
            let active_users = users
                .into_iter()
                .filter(|user_id| {
                    !is_role_meta_subject(user_id)
                        && (!self.use_uuid_domains || user_id.starts_with("u:"))
                })
                .collect::<Vec<_>>();

            let policies = self
                .repository
                .get_policies_for_role(&name, domain)
                .await
                .unwrap_or_default();

            let permissions: Vec<PolicyItem> = policies.into_iter().map(PolicyItem::from).collect();

            let role_title = role_titles
                .get(&name)
                .cloned()
                .unwrap_or_else(|| default_title_for_name(&name));
            roles.push(RoleItem {
                disabled: disabled_roles.contains(&name),
                name,
                title: role_title,
                domain: domain.to_string(),
                user_count: active_users.len(),
                permissions,
            });
        }

        Ok(RoleListResponse { roles })
    }

    /// 添加角色继承关系
    pub async fn add_role_inheritance(
        &self,
        req: RoleInheritanceRequest,
    ) -> Result<bool, ErrorCode> {
        self.validate_domain(&req.domain)?;
        // 使用 g2 类型保存角色继承
        let rule = CasbinRule::new_role_inheritance(&req.child_role, &req.parent_role, &req.domain);

        self.repository.save_policy(rule).await.map_err(|e| {
            log::error!("Failed to save role inheritance: {:?}", e);
            ErrorCode::General
        })?;

        // 重新加载策略以更新 Enforcer
        self.reload_policies().await?;

        Ok(true)
    }

    /// 移除角色继承关系
    pub async fn remove_role_inheritance(
        &self,
        req: RoleInheritanceRequest,
    ) -> Result<bool, ErrorCode> {
        let rule = CasbinRule::new_role_inheritance(&req.child_role, &req.parent_role, &req.domain);

        self.repository.remove_policy(rule).await.map_err(|e| {
            log::error!("Failed to remove role inheritance: {:?}", e);
            ErrorCode::General
        })?;

        // 重新加载策略
        self.reload_policies().await?;

        Ok(true)
    }

    // ========================================================================
    // 策略同步
    // ========================================================================

    /// 从数据库重新加载所有策略
    pub async fn reload_policies(&self) -> Result<(), ErrorCode> {
        let mut enforcer = self.enforcer.write().await;
        enforcer.load_policy().await.map_err(|e| {
            log::error!("Failed to reload policies: {}", e);
            ErrorCode::General
        })?;
        log::info!("Casbin policies reloaded from database");
        Ok(())
    }

    /// 清除所有策略 (危险操作!)
    pub async fn clear_all_policies(&self) -> Result<(), ErrorCode> {
        self.repository.clear_policies().await.map_err(|e| {
            log::error!("Failed to clear policies: {:?}", e);
            ErrorCode::General
        })?;

        let mut enforcer = self.enforcer.write().await;
        enforcer.clear_policy().await.map_err(|e| {
            log::error!("Failed to clear enforcer policies: {}", e);
            ErrorCode::General
        })?;

        log::warn!("All Casbin policies cleared!");
        Ok(())
    }

    // ========================================================================
    // 初始化默认策略
    // ========================================================================

    /// Initializes the global defaults without creating a synthetic tenant domain.
    pub async fn init_platform_policies(&self) -> Result<(), ErrorCode> {
        let cron_role = build_cron_role_assignment();
        if let Some(role) = &cron_role {
            self.validate_domain(&role.domain)?;
        }
        for policy in build_super_admin_default_policies() {
            self.add_policy(policy).await?;
        }
        for policy in build_cron_default_policies() {
            self.add_policy(policy).await?;
        }
        if let Some(role) = cron_role {
            self.assign_role(role).await?;
        }
        self.assign_role(RoleAssignmentRequest {
            user_id: DEFAULT_ADMIN_USER_ID,
            role: "super_admin".to_string(),
            domain: "*".to_string(),
        })
        .await?;
        if self.use_uuid_domains {
            self.sync_catalog("*").await?;
        }
        Ok(())
    }

    /// Writes a complete domain baseline before making it visible to the enforcer.
    async fn sync_catalog(&self, domain: &str) -> Result<(), ErrorCode> {
        self.repository
            .save_policies(casbin_catalog::rules(domain))
            .await
            .map_err(|error| {
                tracing::error!(%domain, %error, "Casbin catalog policy load failed");
                ErrorCode::General
            })?;
        self.reload_policies().await
    }

    /// Seeds existing PostgreSQL tenants in bounded batches and reloads the enforcer once.
    pub async fn init_catalog_for_tenants(&self, tenants: &[Uuid]) -> Result<(), ErrorCode> {
        for batch in tenants.chunks(16) {
            let rules = batch
                .iter()
                .flat_map(|tenant| casbin_catalog::rules(&tenant.to_string()))
                .collect();
            self.repository
                .save_policies(rules)
                .await
                .map_err(|error| {
                    tracing::error!(%error, "Casbin tenant catalog initialization failed");
                    ErrorCode::General
                })?;
        }
        self.reload_policies().await
    }

    /// Ensures the platform defaults and the legacy baseline for one tenant.
    pub async fn init_default_policies(&self, domain: &str) -> Result<(), ErrorCode> {
        self.validate_domain(domain)?;
        if self.use_uuid_domains {
            return self.sync_catalog(domain).await;
        }
        let existing = self.repository.load_policies().await.map_err(|e| {
            log::error!("Failed to load policies: {:?}", e);
            ErrorCode::General
        })?;

        if existing.is_empty() {
            log::info!("Initializing default policies for domain: {}", domain);
        } else {
            log::info!(
                "Policies already exist ({} rules), ensuring admin baseline policies for domain: {}",
                existing.len(),
                domain
            );
        }

        self.init_platform_policies().await?;

        // 租户管理员策略
        // 这里显式包含 /api/v1/**，用于兼容历史库中仅有旧路径策略的场景。
        let admin_policies = vec![
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/policies".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/policies/reload".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/roles".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/roles/assign".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/roles/inherit".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/roles/user/*".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/permissions/check".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/permissions/batch-check".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/permissions/resources".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/domains".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/**".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/**".to_string(),
                action: "read".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/system/**".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/admin/**".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/users/**".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/roles/**".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/permissions/**".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/policies/**".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/menu/**".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "admin".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/dashboard/**".to_string(),
                action: "manage".to_string(),
            },
        ];

        // 普通用户策略
        let user_policies = vec![
            AddPolicyRequest {
                subject: "user".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/dashboard/**".to_string(),
                action: "read".to_string(),
            },
            AddPolicyRequest {
                subject: "user".to_string(),
                domain: domain.to_string(),
                object: "/dashboard/**".to_string(),
                action: "read".to_string(),
            },
            AddPolicyRequest {
                subject: "user".to_string(),
                domain: domain.to_string(),
                object: "/api/v1/profile/**".to_string(),
                action: "manage".to_string(),
            },
            AddPolicyRequest {
                subject: "user".to_string(),
                domain: domain.to_string(),
                object: "websocket".to_string(),
                action: "connect".to_string(),
            },
        ];

        // 添加所有策略
        let mut all_policies = admin_policies;
        all_policies.extend(user_policies);
        all_policies.extend(build_analytics_default_policies(domain));

        for policy in all_policies {
            self.add_policy(policy).await?;
        }

        // 确保默认 admin 用户有 admin 角色（兼容历史数据缺失 g 规则的场景）
        self.assign_role(RoleAssignmentRequest {
            user_id: DEFAULT_ADMIN_USER_ID,
            role: "admin".to_string(),
            domain: domain.to_string(),
        })
        .await?;

        // 添加角色继承关系
        if existing.is_empty() {
            self.add_role_inheritance(RoleInheritanceRequest {
                child_role: "admin".to_string(),
                parent_role: "user".to_string(),
                domain: domain.to_string(),
            })
            .await?;
        }

        log::info!("Default policies ensured successfully");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    fn cron_env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    fn with_cron_env_overrides<R>(
        overrides: &[(&str, Option<&str>)],
        run: impl FnOnce() -> R,
    ) -> R {
        let _guard = cron_env_lock()
            .lock()
            .expect("cron env lock should not be poisoned");

        let keys = [
            CRON_AUTH_TOKEN_ENV,
            CRON_AUTH_USER_ID_ENV,
            CRON_CASBIN_DOMAIN_ENV,
            CRON_CASBIN_ACTION_ENV,
            CRON_CASBIN_OBJECTS_ENV,
        ];
        let snapshot = keys
            .iter()
            .map(|key| ((*key).to_string(), std::env::var(key).ok()))
            .collect::<Vec<_>>();

        for key in &keys {
            std::env::remove_var(key);
        }
        for (key, value) in overrides {
            if let Some(value) = value {
                std::env::set_var(key, value);
            }
        }

        let output = run();

        for key in &keys {
            std::env::remove_var(key);
        }
        for (key, value) in snapshot {
            if let Some(value) = value {
                std::env::set_var(key, value);
            }
        }

        output
    }

    #[test]
    fn test_policy_item_from_casbin_rule() {
        let rule = CasbinRule::new_policy("admin", "default", "/api/users/*", "read");
        let item = PolicyItem::from(rule);

        assert_eq!(item.ptype, "p");
        assert_eq!(item.subject, "admin");
        assert_eq!(item.domain, "default");
        assert_eq!(item.object, "/api/users/*");
        assert_eq!(item.action, "read");
    }

    #[test]
    fn cron_default_policies_disabled_without_auth_token() {
        with_cron_env_overrides(
            &[
                (CRON_AUTH_TOKEN_ENV, None),
                (CRON_CASBIN_DOMAIN_ENV, Some("ops")),
                (CRON_CASBIN_ACTION_ENV, Some("read")),
                (CRON_CASBIN_OBJECTS_ENV, Some("/api/v1/admin/cluster/nodes")),
            ],
            || {
                assert!(build_cron_default_policies().is_empty());
                assert!(build_cron_role_assignment().is_none());
            },
        );
    }

    #[test]
    fn cron_default_policies_and_role_binding_use_i64_fallback() {
        with_cron_env_overrides(
            &[
                (CRON_AUTH_TOKEN_ENV, Some("cron-secret")),
                (CRON_AUTH_USER_ID_ENV, Some("invalid-user-id")),
                (CRON_CASBIN_DOMAIN_ENV, Some("ops-domain")),
                (CRON_CASBIN_ACTION_ENV, Some("manage")),
                (
                    CRON_CASBIN_OBJECTS_ENV,
                    Some("/api/v1/admin/cluster/nodes,/api/v1/admin/event-bus/dlq"),
                ),
            ],
            || {
                let expected_user_id = default_cron_auth_user_id_i64();
                let expected_subject = expected_user_id.to_string();

                let policies = build_cron_default_policies();
                assert_eq!(policies.len(), 2);
                assert!(policies.iter().all(|policy| {
                    policy.subject == expected_subject
                        && policy.domain == "ops-domain"
                        && policy.action == "manage"
                }));
                assert!(policies
                    .iter()
                    .any(|policy| policy.object == "/api/v1/admin/cluster/nodes"));
                assert!(policies
                    .iter()
                    .any(|policy| policy.object == "/api/v1/admin/event-bus/dlq"));

                let assignment =
                    build_cron_role_assignment().expect("cron role assignment should exist");
                assert_eq!(assignment.user_id, expected_user_id);
                assert_eq!(assignment.role, expected_subject);
                assert_eq!(assignment.domain, "ops-domain");
            },
        );
    }

    #[test]
    fn cron_default_policies_grant_nothing_when_objects_blank() {
        with_cron_env_overrides(
            &[
                (CRON_AUTH_TOKEN_ENV, Some("cron-secret")),
                (CRON_CASBIN_OBJECTS_ENV, Some(" ,  ")),
            ],
            || {
                assert!(build_cron_default_policies().is_empty());
            },
        );
    }

    #[test]
    fn cron_default_policies_grant_nothing_when_objects_unset() {
        with_cron_env_overrides(
            &[
                (CRON_AUTH_TOKEN_ENV, Some("cron-secret")),
                (CRON_CASBIN_OBJECTS_ENV, None),
            ],
            || {
                assert!(build_cron_default_policies().is_empty());
                assert!(build_cron_role_assignment().is_some());
            },
        );
    }

    #[test]
    fn super_admin_default_policies_cover_path_and_websocket_resources() {
        let policies = build_super_admin_default_policies();
        assert!(policies.iter().any(|policy| {
            policy.subject == "super_admin"
                && policy.domain == "*"
                && policy.object == "/**"
                && policy.action == "*"
        }));
        assert!(policies.iter().any(|policy| {
            policy.subject == "super_admin"
                && policy.domain == "*"
                && policy.object == "websocket"
                && policy.action == "connect"
        }));
    }
}
