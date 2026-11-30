//! Message models shared by the IM delivery components.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Maps an internal admin request to the existing socket control message.
pub const ADMIN_DISCONNECT_COMMAND: &str = "__admin_disconnect_connection__";

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Message {
    pub id: Uuid,                          // 消息唯一标识
    pub message_type: MessageType,         // 消息类型
    pub sender: Option<i64>,               // 发送者协议用户ID（系统消息为None）
    pub target: MessageTarget,             // 消息目标
    pub content: String,                   // 消息内容
    pub timestamp: DateTime<Utc>,          // 时间戳
    pub required_permissions: Vec<String>, // 所需权限列表
}

#[cfg(feature = "websocket")]
impl actix::Message for Message {
    type Result = ();
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Hash)]
pub enum MessageType {
    Notification, // 系统通知
    Alert,        // 警报消息
    StatusUpdate, // 状态更新
    Command,      // 控制命令
}

#[derive(Debug, Serialize, Deserialize, Clone, Hash)]
pub enum MessageTarget {
    User(i64),     // 特定用户（协议 user_id）
    Role(String),  // 特定角色
    Group(String), // 用户组
    Broadcast,     // 广播所有用户
}

/// Detects the existing admin disconnect message without changing its wire shape.
pub fn is_admin_disconnect_command(message: &Message) -> bool {
    message.message_type == MessageType::Command && message.content == ADMIN_DISCONNECT_COMMAND
}
