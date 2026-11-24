#![allow(dead_code)]

//! 分析数据模型

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 分析事件类型
// Variant names are public library API (the lint only fires in the binary's private re-compile).
#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone)]
pub enum AnalyticsEvent {
    /// 用户活跃（登录、访问）
    UserActivity {
        tenant_id: Uuid,
        platform_id: Option<String>,
        user_id: i64,
        timestamp: DateTime<Utc>,
    },
    /// 用户注册
    UserRegistration {
        tenant_id: Uuid,
        platform_id: Option<String>,
        user_id: i64,
        timestamp: DateTime<Utc>,
    },
    /// 用户登录
    UserLogin {
        tenant_id: Uuid,
        platform_id: Option<String>,
        user_id: i64,
        timestamp: DateTime<Utc>,
    },
}

impl AnalyticsEvent {
    pub fn tenant_id(&self) -> Uuid {
        match self {
            Self::UserActivity { tenant_id, .. } => *tenant_id,
            Self::UserRegistration { tenant_id, .. } => *tenant_id,
            Self::UserLogin { tenant_id, .. } => *tenant_id,
        }
    }

    pub fn platform_id(&self) -> Option<&str> {
        match self {
            Self::UserActivity { platform_id, .. } => platform_id.as_deref(),
            Self::UserRegistration { platform_id, .. } => platform_id.as_deref(),
            Self::UserLogin { platform_id, .. } => platform_id.as_deref(),
        }
    }

    pub fn user_id(&self) -> i64 {
        match self {
            Self::UserActivity { user_id, .. } => *user_id,
            Self::UserRegistration { user_id, .. } => *user_id,
            Self::UserLogin { user_id, .. } => *user_id,
        }
    }

    pub fn timestamp(&self) -> DateTime<Utc> {
        match self {
            Self::UserActivity { timestamp, .. } => *timestamp,
            Self::UserRegistration { timestamp, .. } => *timestamp,
            Self::UserLogin { timestamp, .. } => *timestamp,
        }
    }

    pub fn event_type(&self) -> &'static str {
        match self {
            Self::UserActivity { .. } => "activity",
            Self::UserRegistration { .. } => "registration",
            Self::UserLogin { .. } => "login",
        }
    }
}

/// 日活跃用户统计
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyActiveStats {
    /// 日期
    pub date: NaiveDate,
    /// 租户 ID
    pub tenant_id: Uuid,
    /// 平台号 ID
    pub platform_id: Option<String>,
    /// 活跃用户数
    pub active_users: u64,
    /// 新增用户数
    pub new_users: u64,
    /// 登录次数
    pub login_count: u64,
}

/// 月活跃用户统计
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonthlyActiveStats {
    /// 年份
    pub year: i32,
    /// 月份
    pub month: u32,
    /// 租户 ID
    pub tenant_id: Uuid,
    /// 平台号 ID
    pub platform_id: Option<String>,
    /// 活跃用户数
    pub active_users: u64,
    /// 新增用户数
    pub new_users: u64,
}

/// 注册统计
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistrationStats {
    /// 日期
    pub date: NaiveDate,
    /// 租户 ID
    pub tenant_id: Uuid,
    /// 平台号 ID
    pub platform_id: Option<String>,
    /// 注册用户数
    pub registrations: u64,
}

/// 用户留存统计
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionStats {
    /// 注册日期
    pub cohort_date: NaiveDate,
    /// 天数 (1 = 次日, 7 = 7日, 30 = 30日)
    pub days: u32,
    /// 租户 ID
    pub tenant_id: Uuid,
    /// 平台号 ID
    pub platform_id: Option<String>,
    /// 注册用户数 (分母)
    pub cohort_size: u64,
    /// 留存用户数 (分子)
    pub retained_users: u64,
    /// 留存率
    pub retention_rate: f64,
}

/// 分析查询参数
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AnalyticsQuery {
    /// 租户 ID
    pub tenant_id: Option<Uuid>,
    /// 平台号 ID
    pub platform_id: Option<String>,
    /// 开始日期
    pub start_date: Option<NaiveDate>,
    /// 结束日期
    pub end_date: Option<NaiveDate>,
    /// 分组方式: day, week, month
    pub group_by: Option<String>,
}

/// 分析错误
#[derive(Debug, thiserror::Error)]
pub enum AnalyticsError {
    #[error("Configuration error: {0}")]
    Configuration(String),

    #[error("Connection error: {0}")]
    Connection(String),

    #[error("Write error: {0}")]
    Write(String),

    #[error("Query error: {0}")]
    Query(String),

    #[error("Invalid analytics query: {0}")]
    InvalidParams(&'static str),
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn test_analytics_event_user_activity() {
        let tenant_id = Uuid::new_v4();
        let user_id = 1001_i64;
        let timestamp = Utc::now();

        let event = AnalyticsEvent::UserActivity {
            tenant_id,
            platform_id: Some("web".to_string()),
            user_id,
            timestamp,
        };

        assert_eq!(event.tenant_id(), tenant_id);
        assert_eq!(event.user_id(), user_id);
        assert_eq!(event.platform_id(), Some("web"));
        assert_eq!(event.event_type(), "activity");
        assert_eq!(event.timestamp(), timestamp);
    }

    #[test]
    fn test_analytics_event_user_registration() {
        let tenant_id = Uuid::new_v4();
        let user_id = 1002_i64;
        let timestamp = Utc::now();

        let event = AnalyticsEvent::UserRegistration {
            tenant_id,
            platform_id: None,
            user_id,
            timestamp,
        };

        assert_eq!(event.tenant_id(), tenant_id);
        assert_eq!(event.user_id(), user_id);
        assert!(event.platform_id().is_none());
        assert_eq!(event.event_type(), "registration");
    }

    #[test]
    fn test_analytics_event_user_login() {
        let tenant_id = Uuid::new_v4();
        let user_id = 1003_i64;
        let timestamp = Utc::now();

        let event = AnalyticsEvent::UserLogin {
            tenant_id,
            platform_id: Some("mobile".to_string()),
            user_id,
            timestamp,
        };

        assert_eq!(event.tenant_id(), tenant_id);
        assert_eq!(event.user_id(), user_id);
        assert_eq!(event.platform_id(), Some("mobile"));
        assert_eq!(event.event_type(), "login");
    }

    #[test]
    fn test_daily_active_stats() {
        let tenant_id = Uuid::new_v4();
        let date = NaiveDate::from_ymd_opt(2025, 12, 23).unwrap();

        let stats = DailyActiveStats {
            date,
            tenant_id,
            platform_id: Some("web".to_string()),
            active_users: 1000,
            new_users: 50,
            login_count: 2500,
        };

        assert_eq!(stats.date, date);
        assert_eq!(stats.tenant_id, tenant_id);
        assert_eq!(stats.active_users, 1000);
        assert_eq!(stats.new_users, 50);
        assert_eq!(stats.login_count, 2500);
    }

    #[test]
    fn test_daily_active_stats_serialization() {
        let tenant_id = Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap();
        let date = NaiveDate::from_ymd_opt(2025, 12, 23).unwrap();

        let stats = DailyActiveStats {
            date,
            tenant_id,
            platform_id: None,
            active_users: 100,
            new_users: 10,
            login_count: 200,
        };

        let json = serde_json::to_string(&stats).unwrap();
        assert!(json.contains("\"date\":\"2025-12-23\""));
        assert!(json.contains("\"active_users\":100"));
        assert!(json.contains("\"new_users\":10"));
        assert!(json.contains("\"login_count\":200"));

        let deserialized: DailyActiveStats = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.active_users, 100);
    }

    #[test]
    fn test_monthly_active_stats() {
        let tenant_id = Uuid::new_v4();

        let stats = MonthlyActiveStats {
            year: 2025,
            month: 12,
            tenant_id,
            platform_id: Some("app".to_string()),
            active_users: 5000,
            new_users: 500,
        };

        assert_eq!(stats.year, 2025);
        assert_eq!(stats.month, 12);
        assert_eq!(stats.active_users, 5000);
        assert_eq!(stats.new_users, 500);
    }

    #[test]
    fn test_registration_stats() {
        let tenant_id = Uuid::new_v4();
        let date = NaiveDate::from_ymd_opt(2025, 12, 23).unwrap();

        let stats = RegistrationStats {
            date,
            tenant_id,
            platform_id: Some("web".to_string()),
            registrations: 100,
        };

        assert_eq!(stats.date, date);
        assert_eq!(stats.registrations, 100);
    }

    #[test]
    fn test_retention_stats() {
        let tenant_id = Uuid::new_v4();
        let cohort_date = NaiveDate::from_ymd_opt(2025, 12, 1).unwrap();

        let stats = RetentionStats {
            cohort_date,
            days: 7,
            tenant_id,
            platform_id: None,
            cohort_size: 1000,
            retained_users: 400,
            retention_rate: 0.4,
        };

        assert_eq!(stats.days, 7);
        assert_eq!(stats.cohort_size, 1000);
        assert_eq!(stats.retained_users, 400);
        assert!((stats.retention_rate - 0.4).abs() < 0.001);
    }

    #[test]
    fn test_analytics_query_default() {
        let query = AnalyticsQuery::default();

        assert!(query.tenant_id.is_none());
        assert!(query.platform_id.is_none());
        assert!(query.start_date.is_none());
        assert!(query.end_date.is_none());
        assert!(query.group_by.is_none());
    }

    #[test]
    fn test_analytics_error_display() {
        let err = AnalyticsError::Configuration("Missing database".to_string());
        assert_eq!(err.to_string(), "Configuration error: Missing database");

        let err = AnalyticsError::Query("Syntax error".to_string());
        assert_eq!(err.to_string(), "Query error: Syntax error");

        let err = AnalyticsError::Write("Timeout".to_string());
        assert_eq!(err.to_string(), "Write error: Timeout");

        let err = AnalyticsError::Connection("Refused".to_string());
        assert_eq!(err.to_string(), "Connection error: Refused");
    }
}
