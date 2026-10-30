#![allow(dead_code)]

//! 消息服务模块

use std::sync::Arc;

use uuid::Uuid;

use crate::errors::ErrorCode;
use crate::messaging::connection_manager::ConnectionManager;
use crate::models::{MessageTarget, MessageType, SendMessageRequest, SendMessageResponse};
use crate::repository::{
    MessageEntity, MessageRepository, NewMessageEntity, Pagination, RepositoryError, UserFilter,
    UserRepository,
};

/// 消息服务
#[derive(Clone)]
pub struct MessageService {
    connection_manager: Arc<ConnectionManager>,
    message_repository: Arc<dyn MessageRepository>,
    user_repository: Arc<dyn UserRepository>,
}

impl MessageService {
    pub fn new(
        connection_manager: Arc<ConnectionManager>,
        message_repository: Arc<dyn MessageRepository>,
        user_repository: Arc<dyn UserRepository>,
    ) -> Self {
        Self {
            connection_manager,
            message_repository,
            user_repository,
        }
    }

    fn map_repository_error(err: RepositoryError) -> ErrorCode {
        match err {
            RepositoryError::Validation(_) => ErrorCode::InvalidParams,
            RepositoryError::NotFound(_) => ErrorCode::ResourceNotFound,
            _ => ErrorCode::MessageSendFailed,
        }
    }

    fn build_new_message(
        app_id: i64,
        sender_id: i64,
        message_type: MessageType,
        target: MessageTarget,
        content: String,
        metadata: Option<serde_json::Value>,
    ) -> NewMessageEntity {
        let (target_type, target_id) = match target {
            MessageTarget::User(id) => ("user".to_string(), Some(id.to_string())),
            MessageTarget::Role(role) => ("role".to_string(), Some(role)),
            MessageTarget::Tenant(id) => ("tenant".to_string(), Some(id.to_string())),
            MessageTarget::All => ("all".to_string(), None),
        };

        NewMessageEntity {
            id: Uuid::now_v7(), // msg_uid UUIDv7 (S4-C05)
            app_id,
            protocol_message_id: NewMessageEntity::protocol_message_id_from_metadata(
                metadata.as_ref(),
            ),
            sender_id,
            message_type: message_type.to_string(),
            target_type,
            target_id,
            content,
            metadata,
        }
    }

    async fn persist_message(
        &self,
        new_message: NewMessageEntity,
    ) -> Result<MessageEntity, ErrorCode> {
        self.message_repository
            .create(new_message)
            .await
            .map_err(Self::map_repository_error)
    }

    async fn list_active_tenant_user_ids(&self, tenant_id: Uuid) -> Result<Vec<i64>, ErrorCode> {
        let mut page = 1u32;
        let page_size = 200u32;
        let mut users = Vec::new();

        loop {
            let result = self
                .user_repository
                .list(
                    UserFilter {
                        tenant_id: Some(tenant_id),
                        username: None,
                        email: None,
                        search: None,
                        is_active: Some(true),
                    },
                    Pagination::new(page, page_size),
                )
                .await
                .map_err(Self::map_repository_error)?;

            if result.items.is_empty() {
                break;
            }

            users.extend(result.items.into_iter().map(|user| user.id));

            if users.len() as i64 >= result.total {
                break;
            }
            page += 1;
        }

        Ok(users)
    }

    /// 发送消息给用户
    pub async fn send_to_user(
        &self,
        app_id: i64,
        sender_id: i64,
        target_user_id: i64,
        content: String,
        message_type: MessageType,
        metadata: Option<serde_json::Value>,
    ) -> Result<SendMessageResponse, ErrorCode> {
        let message = self
            .persist_message(Self::build_new_message(
                app_id,
                sender_id,
                message_type,
                MessageTarget::User(target_user_id),
                content.clone(),
                metadata,
            ))
            .await?;

        let ws_message = crate::messaging::models::Message {
            id: message.id,
            sender: Some(sender_id),
            message_type: crate::messaging::models::MessageType::Notification,
            target: crate::messaging::models::MessageTarget::User(target_user_id),
            content,
            timestamp: message.created_at,
            required_permissions: Vec::new(),
        };

        let _ = self
            .connection_manager
            .send_to_protocol_user(target_user_id, ws_message)
            .await;

        Ok(SendMessageResponse {
            message_id: message.id,
            status: "sent".to_string(),
        })
    }

    /// 广播消息给租户内所有用户
    pub async fn broadcast_to_tenant(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        sender_id: i64,
        content: String,
        metadata: Option<serde_json::Value>,
    ) -> Result<SendMessageResponse, ErrorCode> {
        let message = self
            .persist_message(Self::build_new_message(
                app_id,
                sender_id,
                MessageType::Broadcast,
                MessageTarget::Tenant(tenant_id),
                content.clone(),
                metadata,
            ))
            .await?;

        let target_user_ids = self.list_active_tenant_user_ids(tenant_id).await?;
        for user_id in target_user_ids {
            let Some(protocol_user_id) = self.connection_manager.get_protocol_user_id(&user_id)
            else {
                continue;
            };
            let ws_message = crate::messaging::models::Message {
                id: message.id,
                sender: Some(sender_id),
                message_type: crate::messaging::models::MessageType::Notification,
                target: crate::messaging::models::MessageTarget::User(protocol_user_id),
                content: content.clone(),
                timestamp: message.created_at,
                required_permissions: Vec::new(),
            };

            let _ = self
                .connection_manager
                .send_to_protocol_user(protocol_user_id, ws_message)
                .await;
        }

        Ok(SendMessageResponse {
            message_id: message.id,
            status: "broadcast".to_string(),
        })
    }

    /// 发送消息给指定角色的所有用户
    pub async fn broadcast_to_role(
        &self,
        app_id: i64,
        sender_id: i64,
        role: String,
        content: String,
        metadata: Option<serde_json::Value>,
    ) -> Result<SendMessageResponse, ErrorCode> {
        let message = self
            .persist_message(Self::build_new_message(
                app_id,
                sender_id,
                MessageType::Notification,
                MessageTarget::Role(role.clone()),
                content.clone(),
                metadata,
            ))
            .await?;

        let ws_message = crate::messaging::models::Message {
            id: message.id,
            sender: Some(sender_id),
            message_type: crate::messaging::models::MessageType::Notification,
            target: crate::messaging::models::MessageTarget::Role(role.clone()),
            content,
            timestamp: message.created_at,
            required_permissions: Vec::new(),
        };

        self.connection_manager
            .broadcast_to_role(&role, ws_message)
            .await;

        Ok(SendMessageResponse {
            message_id: message.id,
            status: "sent_to_role".to_string(),
        })
    }

    /// 标记消息为已投递（当前仓储层未区分投递态，保持兼容 no-op）
    pub async fn mark_delivered(&self, _message_id: Uuid, _user_id: i64) -> Result<(), ErrorCode> {
        Ok(())
    }

    /// 标记消息为已读
    pub async fn mark_read(&self, message_id: Uuid, user_id: i64) -> Result<(), ErrorCode> {
        self.message_repository
            .mark_as_read(message_id, user_id)
            .await
            .map_err(Self::map_repository_error)
    }

    /// 处理发送消息请求
    pub async fn send_message(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        sender_id: i64,
        req: SendMessageRequest,
    ) -> Result<SendMessageResponse, ErrorCode> {
        match req.target {
            MessageTarget::User(user_id) => {
                self.send_to_user(
                    app_id,
                    sender_id,
                    user_id,
                    req.content,
                    req.message_type,
                    req.metadata,
                )
                .await
            }
            MessageTarget::Tenant(tid) => {
                self.broadcast_to_tenant(tid, app_id, sender_id, req.content, req.metadata)
                    .await
            }
            MessageTarget::Role(role) => {
                self.broadcast_to_role(app_id, sender_id, role, req.content, req.metadata)
                    .await
            }
            MessageTarget::All => {
                self.broadcast_to_tenant(tenant_id, app_id, sender_id, req.content, req.metadata)
                    .await
            }
        }
    }
}
