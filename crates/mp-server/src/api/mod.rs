//! API 模块

pub mod admin;
pub mod analytics;
// assistant / billing 仅供 IM 代码编译，不挂 HTTP 路由（backend-copy-plan §2.2，contacts 已删除）
#[cfg(feature = "im")]
pub mod assistant;
pub mod auth;
#[cfg(feature = "im")]
pub mod billing;
pub mod casbin;
pub mod file;
pub mod menu;
#[cfg(feature = "im")]
pub mod messages;
pub mod tenant;
pub mod user;

use actix_web::web;

/// 配置所有 API 路由
pub fn configure(cfg: &mut web::ServiceConfig) {
    // 注册所有 API 路由 - file 放在最前面（避免动态路由遮蔽静态路由）
    file::configure(cfg);
    admin::configure(cfg);
    auth::configure(cfg);
    user::configure(cfg);
    menu::configure(cfg);
    tenant::configure(cfg);
    casbin::configure(cfg);
    analytics::configure(cfg);
}
