//! Example usage of PermissionIntegrator
//!
//! This module demonstrates how to integrate the PermissionIntegrator
//! with the existing messaging system and policy compatibility checks.

use chrono::Utc;
use std::sync::Arc;
use uuid::Uuid;

use crate::messaging::{
    models::{Message, MessageTarget, MessageType},
    permission_integrator::{PermissionIntegrator, PermissionIntegratorConfig},
};
use crate::services::message_auth::MessageAuthService;

/// Example integration of PermissionIntegrator with the messaging system
pub struct MessagingPermissionExample {
    permission_integrator: Arc<PermissionIntegrator>,
}

impl MessagingPermissionExample {
    /// Creates a new example with the given MessageAuthService
    pub async fn new(
        message_auth_service: Arc<MessageAuthService>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let config = PermissionIntegratorConfig {
            strict_mode: true,
            allow_system_bypass: true,
            debug_logging: true,
            default_user_permissions: vec![
                "message:send:user".to_string(),
                "message:receive:notification".to_string(),
                "message:receive:statusupdate".to_string(),
            ],
            room_access_timeout_ms: 5000,
        };

        let permission_integrator =
            Arc::new(PermissionIntegrator::new(config, message_auth_service).await?);

        Ok(Self {
            permission_integrator,
        })
    }

    /// Example: Validate a user message before routing
    pub async fn validate_user_message(
        &self,
        sender_id: i64,
        target_user_id: i64,
        content: &str,
    ) -> Result<bool, Box<dyn std::error::Error>> {
        let message = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: Some(sender_id),
            target: MessageTarget::User(target_user_id),
            content: content.to_string(),
            timestamp: Utc::now(),
            required_permissions: vec![],
        };

        let result = self
            .permission_integrator
            .validate_message_permissions(&message)
            .await?;

        if result.allowed {
            println!(
                "✅ Message permission granted for user {} -> {}",
                sender_id, target_user_id
            );
            Ok(true)
        } else {
            println!("❌ Message permission denied: {:?}", result.denial_reason);
            println!("   Required permissions: {:?}", result.required_permissions);
            Ok(false)
        }
    }

    /// Example: Validate a broadcast message
    pub async fn validate_broadcast_message(
        &self,
        sender_id: i64,
        content: &str,
    ) -> Result<bool, Box<dyn std::error::Error>> {
        let message = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Alert,
            sender: Some(sender_id),
            target: MessageTarget::Broadcast,
            content: content.to_string(),
            timestamp: Utc::now(),
            required_permissions: vec!["admin:broadcast".to_string()],
        };

        let result = self
            .permission_integrator
            .validate_message_permissions(&message)
            .await?;

        if result.allowed {
            println!("✅ Broadcast permission granted for user {}", sender_id);
            Ok(true)
        } else {
            println!("❌ Broadcast permission denied: {:?}", result.denial_reason);
            println!("   Required permissions: {:?}", result.required_permissions);
            Ok(false)
        }
    }

    /// Example: Validate room access
    pub async fn validate_room_message(
        &self,
        sender_id: i64,
        room_id: &str,
        content: &str,
    ) -> Result<bool, Box<dyn std::error::Error>> {
        let message = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: Some(sender_id),
            target: MessageTarget::Group(room_id.to_string()),
            content: content.to_string(),
            timestamp: Utc::now(),
            required_permissions: vec![],
        };

        let result = self
            .permission_integrator
            .validate_message_permissions(&message)
            .await?;

        if result.allowed {
            println!(
                "✅ Room message permission granted for user {} in room {}",
                sender_id, room_id
            );
            Ok(true)
        } else {
            println!(
                "❌ Room message permission denied: {:?}",
                result.denial_reason
            );
            println!("   Room: {}", room_id);
            Ok(false)
        }
    }

    /// Example: Handle system message (should bypass permissions)
    pub async fn validate_system_message(
        &self,
        content: &str,
    ) -> Result<bool, Box<dyn std::error::Error>> {
        let message = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Alert,
            sender: None, // System message
            target: MessageTarget::Broadcast,
            content: content.to_string(),
            timestamp: Utc::now(),
            required_permissions: vec![],
        };

        let result = self
            .permission_integrator
            .validate_message_permissions(&message)
            .await?;

        if result.allowed {
            println!("✅ System message allowed: {}", content);
            println!(
                "   Bypass reason: {:?}",
                result.context.get("bypass_reason")
            );
            Ok(true)
        } else {
            println!("❌ System message denied: {:?}", result.denial_reason);
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use casbin::CoreApi;

    async fn create_test_example() -> Result<MessagingPermissionExample, Box<dyn std::error::Error>>
    {
        // Create a test Casbin enforcer
        let model_text = r#"
            [request_definition]
            r = sub, obj, act
            
            [policy_definition]
            p = sub, obj, act
            
            [policy_effect]
            e = some(where (p.eft == allow))
            
            [matchers]
            m = r.sub == p.sub && r.obj == p.obj && r.act == p.act
        "#;

        let model = casbin::DefaultModel::from_str(model_text).await?;
        let enforcer =
            Arc::new(casbin::Enforcer::new(model, casbin::MemoryAdapter::default()).await?);
        let message_auth_service = Arc::new(MessageAuthService::new(enforcer));

        MessagingPermissionExample::new(message_auth_service).await
    }

    #[tokio::test]
    async fn test_system_message_example() {
        let example = create_test_example().await.unwrap();

        let result = example
            .validate_system_message("System maintenance in progress")
            .await
            .unwrap();
        assert!(result, "System message should be allowed");
    }

    #[tokio::test]
    async fn test_user_message_example() {
        let example = create_test_example().await.unwrap();
        let sender_id = 1001i64;
        let target_id = 1002i64;

        // This will fail because no permissions are set up, but demonstrates the flow
        let result = example
            .validate_user_message(sender_id, target_id, "Hello!")
            .await
            .unwrap();
        // In a real system with proper permissions, this would succeed
        println!("User message validation result: {}", result);
    }

    #[tokio::test]
    async fn test_broadcast_message_example() {
        let example = create_test_example().await.unwrap();
        let sender_id = 1003i64;

        // This will fail because no permissions are set up, but demonstrates the flow
        let result = example
            .validate_broadcast_message(sender_id, "Important announcement")
            .await
            .unwrap();
        // In a real system with proper permissions, this would succeed for admin users
        println!("Broadcast message validation result: {}", result);
    }

    #[tokio::test]
    async fn test_room_message_example() {
        let example = create_test_example().await.unwrap();
        let sender_id = 1004i64;

        // This will fail because no permissions are set up, but demonstrates the flow
        let result = example
            .validate_room_message(sender_id, "general", "Hello everyone!")
            .await
            .unwrap();
        // In a real system with proper permissions, this would succeed for room members
        println!("Room message validation result: {}", result);
    }
}
