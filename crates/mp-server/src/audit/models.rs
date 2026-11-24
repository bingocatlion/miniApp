#![allow(dead_code)]

//! 审计日志数据模型

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 审计操作类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditAction {
    /// 用户登录
    Login,
    /// 用户登出
    Logout,
    /// 用户注册
    Register,
    /// 创建资源
    Create,
    /// 读取资源
    Read,
    /// 更新资源
    Update,
    /// 删除资源
    Delete,
    /// 权限变更
    PermissionChange,
    /// 配置变更
    ConfigChange,
    /// 导出数据
    Export,
    /// 导入数据
    Import,
    /// API 调用
    ApiCall,
    /// 其他操作
    Other,
}

impl AuditAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Logout => "logout",
            Self::Register => "register",
            Self::Create => "create",
            Self::Read => "read",
            Self::Update => "update",
            Self::Delete => "delete",
            Self::PermissionChange => "permission_change",
            Self::ConfigChange => "config_change",
            Self::Export => "export",
            Self::Import => "import",
            Self::ApiCall => "api_call",
            Self::Other => "other",
        }
    }
}

/// 审计日志记录
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditLog {
    /// 日志 ID
    pub id: Uuid,

    /// 租户 ID
    pub tenant_id: Uuid,

    /// 平台号 ID (用于区分不同平台/应用)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform_id: Option<String>,

    /// 用户 ID
    pub user_id: i64,

    /// 操作类型
    pub action: AuditAction,

    /// 资源类型 (user, tenant, menu, etc.)
    pub resource_type: String,

    /// 资源 ID
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_id: Option<String>,

    /// 操作是否成功
    pub success: bool,

    /// 客户端 IP 地址
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip_address: Option<String>,

    /// User Agent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,

    /// 操作详情 (JSON)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,

    /// 错误信息
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,

    /// 创建时间
    pub created_at: DateTime<Utc>,
}

impl AuditLog {
    /// Prepares a copy safe to serialize or persist in an audit backend.
    pub(super) fn redacted(&self) -> Self {
        use mp_observability::scrub::{redact_audit_json, redact_audit_text};

        let mut log = self.clone();
        redact_audit_text(&mut log.resource_type);
        for text in [
            &mut log.platform_id,
            &mut log.resource_id,
            &mut log.ip_address,
            &mut log.user_agent,
            &mut log.error_message,
        ]
        .into_iter()
        .flatten()
        {
            redact_audit_text(text);
        }
        if let Some(details) = &mut log.details {
            redact_audit_json(details);
        }
        log
    }

    pub fn new(
        tenant_id: Uuid,
        user_id: i64,
        action: AuditAction,
        resource_type: String,
        resource_id: Option<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            tenant_id,
            platform_id: None,
            user_id,
            action,
            resource_type,
            resource_id,
            success: true,
            ip_address: None,
            user_agent: None,
            details: None,
            error_message: None,
            created_at: Utc::now(),
        }
    }

    pub fn with_platform_id(mut self, platform_id: Option<String>) -> Self {
        self.platform_id = platform_id;
        self
    }

    pub fn with_ip_address(mut self, ip_address: Option<String>) -> Self {
        self.ip_address = ip_address;
        self
    }

    pub fn with_user_agent(mut self, user_agent: Option<String>) -> Self {
        self.user_agent = user_agent;
        self
    }

    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn with_success(mut self, success: bool) -> Self {
        self.success = success;
        self
    }

    pub fn with_error(mut self, error: String) -> Self {
        self.success = false;
        self.error_message = Some(error);
        self
    }
}

/// 审计日志查询参数
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AuditLogQuery {
    pub tenant_id: Option<Uuid>,
    pub platform_id: Option<String>,
    pub user_id: Option<i64>,
    pub action: Option<AuditAction>,
    pub resource_type: Option<String>,
    pub resource_id: Option<String>,
    pub success: Option<bool>,
    pub start_time: Option<DateTime<Utc>>,
    pub end_time: Option<DateTime<Utc>>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

/// 审计日志错误
#[derive(Debug, thiserror::Error)]
pub enum AuditLogError {
    #[error("Configuration error: {0}")]
    Configuration(String),

    #[error("Connection error: {0}")]
    Connection(String),

    #[error("Write error: {0}")]
    Write(String),

    #[error("Query error: {0}")]
    Query(String),

    #[error("Serialization error: {0}")]
    Serialization(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_audit_action_as_str() {
        assert_eq!(AuditAction::Login.as_str(), "login");
        assert_eq!(AuditAction::Logout.as_str(), "logout");
        assert_eq!(AuditAction::Register.as_str(), "register");
        assert_eq!(AuditAction::Create.as_str(), "create");
        assert_eq!(AuditAction::Read.as_str(), "read");
        assert_eq!(AuditAction::Update.as_str(), "update");
        assert_eq!(AuditAction::Delete.as_str(), "delete");
        assert_eq!(AuditAction::PermissionChange.as_str(), "permission_change");
        assert_eq!(AuditAction::ConfigChange.as_str(), "config_change");
        assert_eq!(AuditAction::Export.as_str(), "export");
        assert_eq!(AuditAction::Import.as_str(), "import");
        assert_eq!(AuditAction::ApiCall.as_str(), "api_call");
        assert_eq!(AuditAction::Other.as_str(), "other");
    }

    #[test]
    fn test_audit_action_serialization() {
        let action = AuditAction::Login;
        let json = serde_json::to_string(&action).unwrap();
        assert_eq!(json, r#""login""#);

        let deserialized: AuditAction = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, AuditAction::Login);
    }

    #[test]
    fn test_audit_log_new() {
        let tenant_id = Uuid::new_v4();
        let user_id = 1001_i64;

        let log = AuditLog::new(
            tenant_id,
            user_id,
            AuditAction::Login,
            "auth".to_string(),
            None,
        );

        assert_eq!(log.tenant_id, tenant_id);
        assert_eq!(log.user_id, user_id);
        assert_eq!(log.action, AuditAction::Login);
        assert_eq!(log.resource_type, "auth");
        assert!(log.resource_id.is_none());
        assert!(log.success);
        assert!(log.platform_id.is_none());
        assert!(log.ip_address.is_none());
        assert!(log.user_agent.is_none());
        assert!(log.details.is_none());
        assert!(log.error_message.is_none());
    }

    #[test]
    fn test_audit_log_builder_pattern() {
        let tenant_id = Uuid::new_v4();
        let user_id = 1002_i64;

        let log = AuditLog::new(
            tenant_id,
            user_id,
            AuditAction::Create,
            "user".to_string(),
            Some("user-123".to_string()),
        )
        .with_platform_id(Some("web".to_string()))
        .with_ip_address(Some("192.168.1.1".to_string()))
        .with_user_agent(Some("Mozilla/5.0".to_string()))
        .with_details(serde_json::json!({"key": "value"}))
        .with_success(true);

        assert_eq!(log.platform_id, Some("web".to_string()));
        assert_eq!(log.ip_address, Some("192.168.1.1".to_string()));
        assert_eq!(log.user_agent, Some("Mozilla/5.0".to_string()));
        assert!(log.details.is_some());
        assert!(log.success);
    }

    #[test]
    fn test_audit_log_with_error() {
        let tenant_id = Uuid::new_v4();
        let user_id = 1003_i64;

        let log = AuditLog::new(
            tenant_id,
            user_id,
            AuditAction::Login,
            "auth".to_string(),
            None,
        )
        .with_error("Invalid password".to_string());

        assert!(!log.success);
        assert_eq!(log.error_message, Some("Invalid password".to_string()));
    }

    #[test]
    fn test_audit_log_serialization() {
        let tenant_id = Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap();
        let user_id = 1004_i64;

        let log = AuditLog::new(
            tenant_id,
            user_id,
            AuditAction::Login,
            "auth".to_string(),
            None,
        );

        let json = serde_json::to_string(&log).unwrap();
        assert!(json.contains("\"action\":\"login\""));
        assert!(json.contains("\"resource_type\":\"auth\""));
        assert!(json.contains("\"success\":true"));
    }

    #[test]
    fn test_audit_log_query_default() {
        let query = AuditLogQuery::default();

        assert!(query.tenant_id.is_none());
        assert!(query.platform_id.is_none());
        assert!(query.user_id.is_none());
        assert!(query.action.is_none());
        assert!(query.resource_type.is_none());
        assert!(query.success.is_none());
        assert!(query.page.is_none());
        assert!(query.page_size.is_none());
    }

    #[test]
    fn test_audit_log_error_display() {
        let err = AuditLogError::Configuration("Missing URL".to_string());
        assert_eq!(err.to_string(), "Configuration error: Missing URL");

        let err = AuditLogError::Write("Connection refused".to_string());
        assert_eq!(err.to_string(), "Write error: Connection refused");
    }
}
