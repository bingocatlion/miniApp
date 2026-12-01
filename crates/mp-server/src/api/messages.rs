use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::models::{Message, MessageTarget, MessageType};
use crate::middleware::auth::AuthenticatedSession;
use crate::services::message_auth::MessageAuthService;
use actix_web::{post, web, Error, HttpResponse};
use chrono::Utc;
use mp_im::routing::authorization::{scoped_channel_target, ScopedChannelError};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Deserialize)]
pub struct SendMessageRequest {
    pub message_type: MessageType,
    pub target: MessageTarget,
    pub content: String,
    pub required_permissions: Vec<String>,
}

#[derive(Serialize)]
pub struct MessageSendResponse {
    pub message_id: Uuid,
    pub status: String,
}

#[post("/messages/send")]
pub async fn send_message(
    message_request: web::Json<SendMessageRequest>,
    connection_manager: web::Data<Arc<ConnectionManager>>,
    auth_service: web::Data<Arc<MessageAuthService>>,
    authenticated_session: AuthenticatedSession,
) -> Result<HttpResponse, Error> {
    let sender_user_id = connection_manager
        .get_protocol_user_id(&authenticated_session.user_id)
        .unwrap_or(authenticated_session.user_id);

    match scoped_channel_target(authenticated_session.app_id, &message_request.target) {
        Ok(_) => {}
        Err(ScopedChannelError::InvalidTopic) => {
            return Ok(HttpResponse::BadRequest().json("invalid channel topic"));
        }
        Err(ScopedChannelError::OtherApplication) => {
            return Ok(HttpResponse::Forbidden().json("channel topic belongs to another app"));
        }
        Err(ScopedChannelError::InvalidApplication) => {
            return Ok(HttpResponse::Forbidden().json("无权向该目标发送消息"));
        }
    }

    // 验证发送权限
    if !auth_service
        .can_send_to_target_for_app(
            sender_user_id,
            authenticated_session.app_id,
            &message_request.target,
        )
        .await
    {
        return Ok(HttpResponse::Forbidden().json("无权向该目标发送消息"));
    }

    let message = Message {
        id: Uuid::new_v4(),
        message_type: message_request.message_type.clone(),
        sender: Some(sender_user_id),
        target: message_request.target.clone(),
        content: message_request.content.clone(),
        timestamp: Utc::now(),
        required_permissions: message_request.required_permissions.clone(),
    };

    // 根据目标类型发送消息
    match &message.target {
        MessageTarget::User(user_id) => {
            connection_manager
                .send_to_protocol_user(*user_id, message.clone())
                .await
                .map_err(|e| {
                    log::error!("消息发送失败: {}", e);
                    actix_web::error::ErrorBadRequest("目标用户未在线或不存在")
                })?;
        }
        MessageTarget::Role(role) => {
            connection_manager
                .broadcast_to_role(role, message.clone())
                .await;
        }
        MessageTarget::Group(group) => {
            connection_manager
                .broadcast_to_topic(group, message.clone())
                .await;
        }
        MessageTarget::Broadcast => {
            connection_manager.broadcast_to_all(message.clone()).await;
        }
    }

    Ok(HttpResponse::Ok().json(MessageSendResponse {
        message_id: message.id,
        status: "sent".to_string(),
    }))
}
