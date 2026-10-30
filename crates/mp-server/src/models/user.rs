//! 用户模型 (迁移自 gf-vben entity/user.go)

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

#[cfg(feature = "diesel-backend")]
use crate::schema::users;
#[cfg(feature = "diesel-backend")]
use diesel::prelude::*;

/// 用户实体
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "diesel-backend", derive(Queryable, Selectable))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = users))]
pub struct User {
    pub id: i64,
    pub tenant_id: Uuid,
    pub username: String,
    pub email: String,
    #[cfg_attr(not(feature = "diesel-backend"), allow(dead_code))]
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

/// 新建用户
#[derive(Debug, Clone)]
#[cfg(feature = "diesel-backend")]
#[cfg_attr(feature = "diesel-backend", derive(Insertable))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = users))]
pub struct NewUser {
    pub id: i64,
    pub tenant_id: Uuid,
    pub username: String,
    pub email: String,
    pub password_hash: String,
    pub real_name: Option<String>,
    pub avatar: Option<String>,
    pub phone: Option<String>,
    pub is_active: bool,
    /// Core identity subject of the account (ab_im.users.subject_id, S4-C04). Until Core identity mapping
    /// provisions accounts, each new IM account gets its own subject (UUIDv7) that Core adopts on first mapping.
    pub subject_id: Uuid,
}

#[cfg(feature = "diesel-backend")]
impl NewUser {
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
            subject_id: Uuid::now_v7(),
        }
    }
}

/// 更新用户
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "diesel-backend", derive(AsChangeset))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = users))]
pub struct UpdateUser {
    pub email: Option<String>,
    pub real_name: Option<String>,
    pub avatar: Option<String>,
    pub phone: Option<String>,
    pub is_active: Option<bool>,
    #[cfg_attr(not(feature = "diesel-backend"), allow(dead_code))]
    pub updated_at: Option<DateTime<Utc>>,
}

/// 用户注册请求
#[derive(Debug, Clone, Deserialize, Validate)]
pub struct RegisterRequest {
    #[validate(length(min = 3, max = 50, message = "用户名长度必须在3-50字符之间"))]
    pub username: String,
    #[validate(email(message = "邮箱格式不正确"))]
    pub email: String,
    #[validate(length(min = 6, message = "密码长度不能少于6位"))]
    pub password: String,
    pub password_confirm: String,
}

/// 用户登录请求
#[derive(Debug, Clone, Deserialize, Validate)]
pub struct LoginRequest {
    #[validate(length(min = 1, message = "用户名不能为空"))]
    pub username: String,
    #[validate(length(min = 1, message = "密码不能为空"))]
    pub password: String,
}

/// 用户登录响应
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: i64,
    pub user: UserInfo,
}

/// 用户信息 (API响应) - 匹配前端 BasicUserInfo + UserInfo 结构
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInfo {
    /// 用户id (前端期望 userId)
    #[serde(rename = "userId")]
    pub id: i64,
    pub username: String,
    pub email: String,
    pub real_name: Option<String>,
    pub avatar: Option<String>,
    pub tenant_id: Uuid,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    /// 用户角色列表
    #[serde(default)]
    pub roles: Vec<String>,
    /// 用户描述
    #[serde(default)]
    pub desc: String,
    /// 用户主页路径
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home_path: Option<String>,
}

impl From<User> for UserInfo {
    fn from(u: User) -> Self {
        Self {
            id: u.id,
            username: u.username,
            email: u.email,
            real_name: u.real_name,
            avatar: u.avatar,
            tenant_id: u.tenant_id,
            is_active: u.is_active,
            created_at: u.created_at,
            roles: vec![],
            desc: String::new(),
            home_path: None,
        }
    }
}

/// 用户查询参数
#[derive(Debug, Clone, Deserialize)]
pub struct UserQuery {
    pub page: Option<i32>,
    pub page_size: Option<i32>,
    pub is_active: Option<bool>,
    pub search: Option<String>,
    /// 租户ID（系统管理员可用于跨租户查询）
    pub tenant_id: Option<Uuid>,
}

impl Default for UserQuery {
    fn default() -> Self {
        Self {
            page: Some(1),
            page_size: Some(20),
            is_active: None,
            search: None,
            tenant_id: None,
        }
    }
}

/// 用户权限码响应
#[derive(Debug, Clone, Serialize)]
pub struct AccessCodesResponse {
    pub codes: Vec<String>,
    pub uid: i64,
}

/// Token刷新请求
#[derive(Debug, Clone, Deserialize)]
pub struct RefreshTokenRequest {
    pub refresh_token: String,
}

/// Token刷新响应
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshTokenResponse {
    pub access_token: String,
    pub expires_in: i64,
}
