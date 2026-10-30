//! Message Builder Module (Shared)
//!
//! This module provides builder patterns for constructing protocol messages
//! and updates. It is shared across all features (client, server, and shared components).
//!
//! # Components
//!
//! - `MessageBuilder`: Builder for constructing protocol messages (Ping, Pong, RPC requests, etc.)
//! - `UpdateBuilder`: Builder for constructing update messages (new messages, acks, status updates)
//! - `update_ids`: Constants for update type IDs

use crate::constants::{api, heartbeat, update};
use crate::error::ProtocolResult;
use crate::protocol;

/// Update type ID constants
/// These identify different types of updates sent from server to client
pub mod update_ids {
    pub const NEW_MESSAGE: i32 = 100;
    pub const EDIT_MESSAGE: i32 = 101;
    pub const DELETE_MESSAGES: i32 = 102;
    pub const MESSAGE_ACK: i32 = 200;
    pub const MESSAGE_READ: i32 = 201;
    pub const MESSAGE_REACTION: i32 = 202;
    pub const USER_STATUS: i32 = 300;
    pub const TYPING_STATUS: i32 = 301;
    pub const PRESENCE_UPDATE: i32 = 302;
    pub const SYNC_NEEDED: i32 = 400;
    pub const GAP_UPDATE: i32 = 401;
}

/// 消息生成器 - 简化消息构造
pub struct MessageBuilder {
    message_id: i64,
    session_id: i64,
    timestamp: i64,
}

impl MessageBuilder {
    pub fn new(message_id: i64, session_id: i64) -> Self {
        Self {
            message_id,
            session_id,
            timestamp: crate::time::SystemTime::now()
                .duration_since(crate::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64,
        }
    }

    pub fn build_ping(self, ping_id: i64) -> ProtocolResult<protocol::Message> {
        let ping = protocol::Ping {
            ping_id,
            timestamp: self.timestamp,
        };

        Ok(protocol::Message {
            message_id: self.message_id,
            session_id: self.session_id,
            constructor_id: heartbeat::PING,
            timestamp: self.timestamp,
            device_id: 0, // 0 means not authenticated or needs re-establishment
            payload: Some(protocol::message::Payload::Ping(ping)),
        })
    }

    pub fn build_pong(self, ping_id: i64) -> ProtocolResult<protocol::Message> {
        let pong = protocol::Pong {
            ping_id,
            timestamp: self.timestamp,
        };

        Ok(protocol::Message {
            message_id: self.message_id,
            session_id: self.session_id,
            constructor_id: heartbeat::PONG,
            timestamp: self.timestamp,
            device_id: 0, // 0 means not authenticated or needs re-establishment
            payload: Some(protocol::message::Payload::Pong(pong)),
        })
    }

    pub fn build_rpc_request(
        self,
        method_id: i32,
        params: Vec<u8>,
        timeout: i32,
    ) -> ProtocolResult<protocol::Message> {
        let request_time = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        let api_request = protocol::ApiRequest {
            request_id: self.message_id,
            method: format!("method_{}", method_id),
            method_id,
            params,
            request_time,
            timeout,
            app_id: 0,
            invoke_mode: protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        Ok(protocol::Message {
            message_id: self.message_id,
            session_id: self.session_id,
            constructor_id: api::API_REQUEST,
            timestamp: self.timestamp,
            device_id: 0, // 0 means not authenticated or needs re-establishment
            payload: Some(protocol::message::Payload::ApiRequest(api_request)),
        })
    }

    pub fn build_update_list(
        self,
        updates: protocol::UkUpdates,
    ) -> ProtocolResult<protocol::Message> {
        Ok(protocol::Message {
            message_id: self.message_id,
            session_id: self.session_id,
            constructor_id: update::UPDATE_LIST,
            timestamp: self.timestamp,
            device_id: 0, // 0 means not authenticated or needs re-establishment
            payload: Some(protocol::message::Payload::UkUpdates(updates)),
        })
    }
}

/// Update生成器
pub struct UpdateBuilder {
    pts: i32,
    pts_count: i32,
}

impl UpdateBuilder {
    pub fn new(_update_id: i64, pts: i64, pts_count: i64) -> Self {
        Self {
            pts: pts as i32,
            pts_count: pts_count as i32,
        }
    }

    pub fn build_new_message(
        self,
        message_id: i64,
        sender_id: i64,
        _chat_id: i64,
        text: String,
    ) -> ProtocolResult<protocol::UkUpdates> {
        let timestamp = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        let update = protocol::UpdateShortMessageCtor {
            out: None,
            mentioned: None,
            media_unread: None,
            silent: None,
            id: message_id as i32,
            user_id: sender_id,
            message: text,
            pts: self.pts,
            pts_count: self.pts_count,
            date: timestamp as i32,
            fwd_from: None,
            via_bot_id: None,
            reply_to: None,
            entities: vec![],
            ttl_period: None,
        };

        Ok(protocol::UkUpdates {
            kind: Some(protocol::uk_updates::Kind::UpdateShortMessage(update)),
        })
    }

    pub fn build_message_ack(
        self,
        _message_ids: Vec<i64>,
        _ack_type: i32,
    ) -> ProtocolResult<protocol::UkUpdates> {
        Err(crate::error::ProtocolError::UpdateProcessingError(
            "UK updates do not support MessageAck in this builder".to_string(),
        ))
    }

    pub fn build_user_status(
        self,
        user_id: i64,
        status: i32,
    ) -> ProtocolResult<protocol::UkUpdates> {
        let timestamp = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        let uk_status = if status == 0 {
            protocol::UserStatus {
                kind: Some(protocol::user_status::Kind::UserStatusOffline(
                    protocol::UserStatusOfflineCtor {
                        was_online: timestamp as i32,
                    },
                )),
            }
        } else {
            protocol::UserStatus {
                kind: Some(protocol::user_status::Kind::UserStatusOnline(
                    protocol::UserStatusOnlineCtor {
                        expires: (timestamp + 60) as i32,
                    },
                )),
            }
        };

        let update = protocol::UpdateUserStatusCtor {
            user_id,
            status: Some(uk_status),
        };

        let uk_update = protocol::UkUpdate {
            kind: Some(protocol::uk_update::Kind::UpdateUserStatus(update)),
        };

        let short = protocol::UpdateShortCtor {
            update: Some(uk_update),
            date: timestamp as i32,
        };

        Ok(protocol::UkUpdates {
            kind: Some(protocol::uk_updates::Kind::UpdateShort(short)),
        })
    }
}

// PeerFactory已移除 - 新的protocol v3层架构不再使用Peer类型
// 请参考UpdateBuilder中的新消息构建方法

// 注意：由于protocol重构，message.rs的测试需要更新以使用新的消息类型
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_message_builder_creation() {
        let builder = MessageBuilder::new(1, 100);
        assert_eq!(builder.message_id, 1);
        assert_eq!(builder.session_id, 100);
    }

    #[test]
    fn test_message_builder_ping() {
        let msg = MessageBuilder::new(1, 1)
            .build_ping(999)
            .expect("should build ping");

        assert_eq!(msg.message_id, 1);
        assert_eq!(msg.session_id, 1);
        assert_eq!(msg.constructor_id, heartbeat::PING);
        assert!(msg.payload.is_some());
    }

    #[test]
    fn test_update_builder_new_message() {
        // 新的API：build_new_message(message_id, sender_id, chat_id, text)
        let update = UpdateBuilder::new(1, 100, 1)
            .build_new_message(1001, 101, 201, "Hello World".to_string())
            .expect("should build new message update");
        assert!(update.kind.is_some());
    }

    #[test]
    fn test_update_builder_message_ack() {
        let err = UpdateBuilder::new(2, 101, 1).build_message_ack(vec![1001], 1);
        assert!(err.is_err());
    }

    #[test]
    fn test_message_builder_pong() {
        let msg = MessageBuilder::new(2, 1)
            .build_pong(999)
            .expect("should build pong");

        assert_eq!(msg.message_id, 2);
        assert_eq!(msg.constructor_id, heartbeat::PONG);
    }

    #[test]
    fn test_message_builder_update_list() {
        let msg = MessageBuilder::new(3, 1)
            .build_update_list(protocol::UkUpdates { kind: None })
            .expect("should build update list");

        assert_eq!(msg.message_id, 3);
        assert_eq!(msg.constructor_id, update::UPDATE_LIST);
    }
}
