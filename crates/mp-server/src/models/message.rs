#![allow(dead_code)]

//! 消息模型（REST/service DTOs）。
//!
//! S4-C11: the legacy `messages`/`message_deliveries` tables are dropped; these types are no longer diesel rows
//! (messages persist in ab_im.protocol_messages through MessageRepository).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 消息实体
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: Uuid,
    pub app_id: i64,
    pub sender_id: i64,
    pub message_type: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub content: String,
    pub metadata: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

/// 新建消息
#[derive(Debug, Clone)]
pub struct NewMessage {
    pub id: Uuid,
    pub app_id: i64,
    pub sender_id: i64,
    pub message_type: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub content: String,
    pub metadata: Option<serde_json::Value>,
}

impl NewMessage {
    pub fn new(
        app_id: i64,
        sender_id: i64,
        message_type: MessageType,
        target: MessageTarget,
        content: String,
    ) -> Self {
        let (target_type, target_id) = match target {
            MessageTarget::User(id) => ("User".to_string(), Some(id.to_string())),
            MessageTarget::Role(role) => ("Role".to_string(), Some(role)),
            MessageTarget::Tenant(id) => ("Tenant".to_string(), Some(id.to_string())),
            MessageTarget::All => ("All".to_string(), None),
        };

        Self {
            id: Uuid::new_v4(),
            app_id,
            sender_id,
            message_type: message_type.to_string(),
            target_type,
            target_id,
            content,
            metadata: Some(serde_json::json!({})),
        }
    }
}

/// 消息投递记录
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageDelivery {
    pub id: Uuid,
    pub message_id: Uuid,
    pub user_id: i64,
    pub status: String,
    pub delivered_at: Option<DateTime<Utc>>,
    pub read_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// 新建消息投递记录
#[derive(Debug, Clone)]
pub struct NewMessageDelivery {
    pub id: Uuid,
    pub message_id: Uuid,
    pub user_id: i64,
    pub status: String,
}

impl NewMessageDelivery {
    pub fn new(message_id: Uuid, user_id: i64) -> Self {
        Self {
            id: Uuid::new_v4(),
            message_id,
            user_id,
            status: "pending".to_string(),
        }
    }
}

/// 更新消息投递状态
#[derive(Debug, Clone)]
pub struct UpdateMessageDelivery {
    pub status: Option<String>,
    pub delivered_at: Option<DateTime<Utc>>,
    pub read_at: Option<DateTime<Utc>>,
}

/// 消息类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageType {
    Notification,
    Chat,
    System,
    Broadcast,
}

impl std::fmt::Display for MessageType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            MessageType::Notification => "Notification",
            MessageType::Chat => "Chat",
            MessageType::System => "System",
            MessageType::Broadcast => "Broadcast",
        })
    }
}

impl std::str::FromStr for MessageType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "Notification" => Ok(MessageType::Notification),
            "Chat" => Ok(MessageType::Chat),
            "System" => Ok(MessageType::System),
            "Broadcast" => Ok(MessageType::Broadcast),
            _ => Err(format!("Unknown message type: {}", s)),
        }
    }
}

/// 消息目标
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "id")]
pub enum MessageTarget {
    User(i64),
    Role(String),
    Tenant(Uuid),
    All,
}

/// 发送消息请求
#[derive(Debug, Clone, Deserialize)]
pub struct SendMessageRequest {
    pub message_type: MessageType,
    pub target: MessageTarget,
    pub content: String,
    #[serde(default)]
    pub metadata: Option<serde_json::Value>,
}

/// 发送消息响应
#[derive(Debug, Clone, Serialize)]
pub struct SendMessageResponse {
    pub message_id: Uuid,
    pub status: String,
}

/// 消息投递状态
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryStatus {
    Pending,
    Delivered,
    Read,
    Failed,
}

impl DeliveryStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            DeliveryStatus::Pending => "pending",
            DeliveryStatus::Delivered => "delivered",
            DeliveryStatus::Read => "read",
            DeliveryStatus::Failed => "failed",
        }
    }
}
