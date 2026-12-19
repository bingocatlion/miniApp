//! 菜单/路由模型 (迁移自 gf-vben entity/router.go)

use chrono::{DateTime, Utc};
#[cfg(feature = "diesel-backend")]
use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[cfg(feature = "diesel-backend")]
use crate::schema::routers;

/// 路由/菜单实体
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "diesel-backend", derive(Queryable, Selectable))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = routers))]
pub struct Router {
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

/// 新建路由/菜单
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "diesel-backend", derive(Insertable))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = routers))]
pub struct NewRouter {
    pub tenant_id: Option<Uuid>,
    pub parent_id: i32,
    pub path: String,
    pub name: String,
    pub component: Option<String>,
    pub redirect: Option<String>,
    pub title: String,
    pub icon: Option<String>,
    #[serde(default)]
    pub order_no: i32,
    #[serde(default = "default_status")]
    pub status: i32,
    #[serde(default)]
    pub hide_menu: bool,
    #[serde(default)]
    pub hide_breadcrumb: bool,
    #[serde(default)]
    pub hide_children_in_menu: bool,
    #[serde(default)]
    pub affix: bool,
    pub frame_src: Option<String>,
    pub permission_code: Option<String>,
}

fn default_status() -> i32 {
    1
}

/// 更新路由/菜单
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "diesel-backend", derive(AsChangeset))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = routers))]
pub struct UpdateRouter {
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
    #[cfg_attr(not(feature = "diesel-backend"), allow(dead_code))]
    pub updated_at: Option<DateTime<Utc>>,
}

/// 菜单元数据 (用于前端)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MenuMeta {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_menu: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_breadcrumb: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_children_in_menu: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub affix: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_src: Option<String>,
}

/// 菜单树节点 (用于前端展示)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MenuTreeNode {
    pub id: i32,
    pub path: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redirect: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_code: Option<String>,
    pub meta: MenuMeta,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<MenuTreeNode>,
}

impl MenuTreeNode {
    /// 从 Router 实体创建 MenuTreeNode
    pub fn from_router(router: &Router) -> Self {
        Self {
            id: router.id,
            path: router.path.clone(),
            name: router.name.clone(),
            component: router.component.clone(),
            redirect: router.redirect.clone(),
            permission_code: router.permission_code.clone(),
            meta: MenuMeta {
                title: router.title.clone(),
                icon: router.icon.clone(),
                hide_menu: router.hide_menu,
                hide_breadcrumb: router.hide_breadcrumb,
                hide_children_in_menu: router.hide_children_in_menu,
                affix: router.affix,
                frame_src: router.frame_src.clone(),
            },
            children: Vec::new(),
        }
    }
}

/// 菜单查询参数
#[derive(Debug, Clone, Deserialize)]
pub struct RouterQuery {
    pub page: Option<i32>,
    pub page_size: Option<i32>,
    pub status: Option<i32>,
    pub parent_id: Option<i32>,
    /// 租户ID（系统管理员可用于跨租户查询）
    pub tenant_id: Option<Uuid>,
}

impl Default for RouterQuery {
    fn default() -> Self {
        Self {
            page: Some(1),
            page_size: Some(100),
            status: Some(1),
            parent_id: None,
            tenant_id: None,
        }
    }
}

/// 菜单列表响应
#[derive(Debug, Clone, Serialize)]
pub struct RouterListResponse {
    pub id: i32,
    pub parent_id: i32,
    pub path: String,
    pub name: String,
    pub title: String,
    pub icon: Option<String>,
    pub order_no: i32,
    pub status: i32,
    pub permission_code: Option<String>,
}

impl From<Router> for RouterListResponse {
    fn from(r: Router) -> Self {
        Self {
            id: r.id,
            parent_id: r.parent_id,
            path: r.path,
            name: r.name,
            title: r.title,
            icon: r.icon,
            order_no: r.order_no,
            status: r.status,
            permission_code: r.permission_code,
        }
    }
}
