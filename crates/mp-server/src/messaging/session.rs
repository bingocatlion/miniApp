#![allow(dead_code)]

use std::time::Instant;
use uuid::Uuid;

pub struct WsSession {
    pub user_id: Uuid,                  // 关联用户ID
    pub connection_id: Uuid,            // 连接唯一标识
    pub last_activity: Instant,         // 最后活动时间
    pub user_roles: Vec<String>,        // 用户角色列表
    pub subscribed_topics: Vec<String>, // 订阅的主题
}
