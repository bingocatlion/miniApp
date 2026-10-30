//! 租户模型

use chrono::{DateTime, Utc};
#[cfg(feature = "diesel-backend")]
use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[cfg(feature = "diesel-backend")]
use crate::schema::tenants;

/// 租户实体
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "diesel-backend", derive(Queryable, Selectable))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = tenants))]
pub struct Tenant {
    pub id: Uuid,
    pub name: String,
    pub domain: String,
    pub config: Option<serde_json::Value>,
    pub status: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建租户
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "diesel-backend", derive(Insertable))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = tenants))]
pub struct NewTenant {
    pub name: String,
    pub domain: String,
    #[serde(default)]
    pub config: Option<serde_json::Value>,
    #[serde(default = "default_status")]
    pub status: Option<String>,
}

fn default_status() -> Option<String> {
    Some("active".to_string())
}

/// 更新租户
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "diesel-backend", derive(AsChangeset))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = tenants))]
pub struct UpdateTenant {
    pub name: Option<String>,
    pub domain: Option<String>,
    pub config: Option<serde_json::Value>,
    pub status: Option<String>,
}

/// 租户查询参数
#[derive(Debug, Clone, Deserialize)]
pub struct TenantQuery {
    pub page: Option<i32>,
    pub page_size: Option<i32>,
    pub status: Option<String>,
    pub search: Option<String>,
}

impl Default for TenantQuery {
    fn default() -> Self {
        Self {
            page: Some(1),
            page_size: Some(20),
            status: None,
            search: None,
        }
    }
}

/// API响应用的租户信息
#[derive(Debug, Clone, Serialize)]
pub struct TenantResponse {
    pub id: Uuid,
    pub name: String,
    pub domain: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

impl From<Tenant> for TenantResponse {
    fn from(t: Tenant) -> Self {
        Self {
            id: t.id,
            name: t.name,
            domain: t.domain,
            status: t.status.unwrap_or_else(|| "active".to_string()),
            created_at: t.created_at,
        }
    }
}
