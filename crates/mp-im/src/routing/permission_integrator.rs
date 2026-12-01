//! Permission Integrator for Legacy Policy Compatibility
//!
//! This module implements the PermissionIntegrator that validates message permissions
//! while maintaining compatibility with existing policy models. It provides
//! comprehensive permission checking for message operations including user access,
//! room access, and message type validation.
//!
//! Requirements:
//! - 1.2: Client authentication using im-protocol's authentication mechanisms
//! - Integration with existing policy compatibility layer
//! - User and room access validation
//! - Compatibility with existing permission models

use async_trait::async_trait;
use im_protocol::ProtocolError;
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{debug, info, warn};
#[cfg(test)]
use uuid::Uuid;

use super::models::{Message, MessageTarget, MessageType};

/// Configuration for the PermissionIntegrator
#[derive(Debug, Clone)]
pub struct PermissionIntegratorConfig {
    /// Enable strict permission checking (default: true)
    pub strict_mode: bool,

    /// Allow system messages to bypass permission checks (default: true)
    pub allow_system_bypass: bool,

    /// Enable debug logging for permission operations
    pub debug_logging: bool,

    /// Default permissions for new users
    pub default_user_permissions: Vec<String>,

    /// Room access validation timeout in milliseconds
    pub room_access_timeout_ms: u64,
}

impl Default for PermissionIntegratorConfig {
    fn default() -> Self {
        Self {
            strict_mode: true,
            allow_system_bypass: true,
            debug_logging: false,
            default_user_permissions: vec![
                "message:send:user".to_string(),
                "message:receive:notification".to_string(),
                "message:receive:statusupdate".to_string(),
            ],
            room_access_timeout_ms: 5000, // 5 seconds
        }
    }
}

/// Permission validation result with detailed information
#[derive(Debug, Clone)]
pub struct PermissionValidationResult {
    /// Whether the permission check passed
    pub allowed: bool,

    /// Reason for denial (if any)
    pub denial_reason: Option<String>,

    /// Required permissions that were checked
    pub required_permissions: Vec<String>,

    /// User's actual permissions (for debugging)
    pub user_permissions: Vec<String>,

    /// Additional context information
    pub context: std::collections::HashMap<String, String>,
}

impl PermissionValidationResult {
    /// Creates a successful validation result
    pub fn allowed() -> Self {
        Self {
            allowed: true,
            denial_reason: None,
            required_permissions: vec![],
            user_permissions: vec![],
            context: std::collections::HashMap::new(),
        }
    }

    /// Creates a denied validation result with reason
    pub fn denied(reason: impl Into<String>) -> Self {
        Self {
            allowed: false,
            denial_reason: Some(reason.into()),
            required_permissions: vec![],
            user_permissions: vec![],
            context: std::collections::HashMap::new(),
        }
    }

    /// Adds required permissions to the result
    pub fn with_required_permissions(mut self, permissions: Vec<String>) -> Self {
        self.required_permissions = permissions;
        self
    }

    /// Adds user permissions to the result
    pub fn with_user_permissions(mut self, permissions: Vec<String>) -> Self {
        self.user_permissions = permissions;
        self
    }

    /// Adds context information
    pub fn with_context(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.context.insert(key.into(), value.into());
        self
    }
}

/// Room access information for validation
#[derive(Debug, Clone)]
pub struct RoomAccessInfo {
    /// Room identifier
    pub room_id: String,

    /// Room type (e.g., "public", "private", "group")
    pub room_type: String,

    /// Room owner user ID (if applicable)
    pub owner_id: Option<i64>,

    /// List of room members
    pub members: Vec<i64>,

    /// Room-specific permissions
    pub room_permissions: Vec<String>,
}

/// Host-supplied authorization for a sender and the requested target.
#[async_trait]
pub trait LegacySenderAuthorization: Send + Sync {
    /// Returns whether the host permits sending to this target.
    async fn can_send_to_target(&self, sender_id: i64, target: &MessageTarget) -> bool;
}

/// Identity of a compatibility policy, with independent resource and action fields.
#[derive(Debug, PartialEq, Eq, Hash)]
struct PolicyKey {
    user_id: i64,
    resource: String,
    action: String,
}

/// Validates legacy message policies with an optional grant from the host authorizer.
///
/// The integrator owns the compatibility policy store and can be shared across
/// handlers through an `Arc`.
pub struct PermissionIntegrator<A: LegacySenderAuthorization + ?Sized> {
    config: PermissionIntegratorConfig,
    sender_authorization: Arc<A>,
    policy_store: RwLock<HashSet<PolicyKey>>,
}

impl<A: LegacySenderAuthorization + ?Sized> PermissionIntegrator<A> {
    /// Creates an integrator with an empty compatibility policy store.
    pub async fn new(
        config: PermissionIntegratorConfig,
        sender_authorization: Arc<A>,
    ) -> Result<Self, ProtocolError> {
        info!("Creating PermissionIntegrator with config: {:?}", config);

        Ok(Self {
            config,
            sender_authorization,
            policy_store: RwLock::new(HashSet::new()),
        })
    }

    /// Validates message permissions comprehensively
    ///
    /// This method performs complete permission validation:
    /// 1. Validates sender permissions via the host authorizer and the compatibility policy store
    /// 2. Validates message type permissions
    /// 3. Validates target-specific permissions (user, room, broadcast)
    /// 4. Checks required permissions specified in the message
    /// 5. Provides detailed validation results
    ///
    /// # Arguments
    /// * `message` - The message to validate permissions for
    ///
    /// # Returns
    /// * `Ok(PermissionValidationResult)` - Validation result with details
    /// * `Err(ProtocolError)` - Validation error
    ///
    /// # Requirements
    /// Validates: Requirements 1.2
    pub async fn validate_message_permissions(
        &self,
        message: &Message,
    ) -> Result<PermissionValidationResult, ProtocolError> {
        if self.config.debug_logging {
            debug!("Validating permissions for message: {:?}", message.id);
        }

        // Step 1: Handle system messages
        if message.sender.is_none() && self.config.allow_system_bypass {
            debug!("Allowing system message to bypass permission checks");
            return Ok(PermissionValidationResult::allowed()
                .with_context("bypass_reason", "system_message"));
        }

        let sender_id = match message.sender {
            Some(id) => id,
            None => {
                return Ok(PermissionValidationResult::denied(
                    "No sender specified for non-system message",
                ));
            }
        };

        // Step 2: Validate sender permissions using the host authorizer and local policies
        let can_send = self
            .sender_authorization
            .can_send_to_target(sender_id, &message.target)
            .await
            || self
                .fallback_sender_permission(sender_id, &message.target)
                .await?;

        if !can_send {
            warn!(
                "Sender {} denied permission to send to target {:?}",
                sender_id, message.target
            );
            return Ok(
                PermissionValidationResult::denied("Sender lacks permission for target")
                    .with_context("sender_id", sender_id.to_string())
                    .with_context("target", format!("{:?}", message.target)),
            );
        }

        // Step 3: Validate message type permissions
        let message_type_result = self
            .validate_message_type_permissions(sender_id, &message.message_type)
            .await?;
        if !message_type_result.allowed {
            return Ok(message_type_result);
        }

        // Step 4: Validate target-specific permissions
        let target_result = self
            .validate_target_permissions(sender_id, &message.target)
            .await?;
        if !target_result.allowed {
            return Ok(target_result);
        }

        // Step 5: Validate required permissions specified in message
        if !message.required_permissions.is_empty() {
            let required_result = self
                .validate_required_permissions(sender_id, &message.required_permissions)
                .await?;
            if !required_result.allowed {
                return Ok(required_result);
            }
        }

        // Step 6: Perform additional validation in strict mode
        if self.config.strict_mode {
            let strict_result = self.validate_strict_permissions(sender_id, message).await?;
            if !strict_result.allowed {
                return Ok(strict_result);
            }
        }

        info!(
            "Message permission validation successful for sender {}",
            sender_id
        );
        Ok(PermissionValidationResult::allowed()
            .with_context("sender_id", sender_id.to_string())
            .with_context(
                "validation_mode",
                if self.config.strict_mode {
                    "strict"
                } else {
                    "normal"
                },
            ))
    }

    /// Validates message type permissions
    async fn validate_message_type_permissions(
        &self,
        user_id: i64,
        message_type: &MessageType,
    ) -> Result<PermissionValidationResult, ProtocolError> {
        let permission = format!("message:send:{:?}", message_type).to_lowercase();

        let allowed = self
            .enforce_check((user_id, permission.clone(), "send".to_string()))
            .await?;

        if allowed {
            Ok(PermissionValidationResult::allowed().with_required_permissions(vec![permission]))
        } else {
            Ok(
                PermissionValidationResult::denied("Insufficient permissions for message type")
                    .with_required_permissions(vec![permission])
                    .with_context("message_type", format!("{:?}", message_type)),
            )
        }
    }

    /// Validates target-specific permissions
    async fn validate_target_permissions(
        &self,
        user_id: i64,
        target: &MessageTarget,
    ) -> Result<PermissionValidationResult, ProtocolError> {
        match target {
            MessageTarget::User(target_user_id) => {
                self.validate_user_access(user_id, *target_user_id).await
            }
            MessageTarget::Role(role) => self.validate_role_access(user_id, role).await,
            MessageTarget::Group(group) => self.validate_room_access(user_id, group).await,
            MessageTarget::Broadcast => self.validate_broadcast_access(user_id).await,
        }
    }

    /// Validates user access for direct messages
    ///
    /// # Arguments
    /// * `sender_id` - ID of the message sender
    /// * `target_user_id` - ID of the target user
    ///
    /// # Returns
    /// * `Ok(PermissionValidationResult)` - Validation result
    /// * `Err(ProtocolError)` - Validation error
    ///
    /// # Requirements
    /// Validates: Requirements 1.2 (User access validation)
    pub async fn validate_user_access(
        &self,
        sender_id: i64,
        target_user_id: i64,
    ) -> Result<PermissionValidationResult, ProtocolError> {
        debug!(
            "Validating user access: {} -> {}",
            sender_id, target_user_id
        );

        // Check if sender can send direct messages
        let can_send_direct = self
            .enforce_check((sender_id, "message:direct".to_string(), "send".to_string()))
            .await?;

        if !can_send_direct {
            return Ok(
                PermissionValidationResult::denied("No permission to send direct messages")
                    .with_required_permissions(vec!["message:direct:send".to_string()]),
            );
        }

        // Check if target user can receive direct messages
        let can_receive_direct = self
            .enforce_check((
                target_user_id,
                "message:direct".to_string(),
                "receive".to_string(),
            ))
            .await?;

        if !can_receive_direct {
            return Ok(PermissionValidationResult::denied(
                "Target user cannot receive direct messages",
            )
            .with_context("target_user_id", target_user_id.to_string()));
        }

        // Additional checks: blocked users, privacy settings, etc.
        let is_blocked = self.check_user_blocked(sender_id, target_user_id).await?;
        if is_blocked {
            return Ok(PermissionValidationResult::denied("User is blocked")
                .with_context("blocked_by", target_user_id.to_string()));
        }

        debug!(
            "User access validation successful: {} -> {}",
            sender_id, target_user_id
        );
        Ok(PermissionValidationResult::allowed()
            .with_required_permissions(vec!["message:direct:send".to_string()])
            .with_context("target_user_id", target_user_id.to_string()))
    }

    /// Validates room access for group messages
    ///
    /// # Arguments
    /// * `user_id` - ID of the user requesting access
    /// * `room_id` - ID of the room/group
    ///
    /// # Returns
    /// * `Ok(PermissionValidationResult)` - Validation result
    /// * `Err(ProtocolError)` - Validation error
    ///
    /// # Requirements
    /// Validates: Requirements 1.2 (Room access validation)
    pub async fn validate_room_access(
        &self,
        user_id: i64,
        room_id: &str,
    ) -> Result<PermissionValidationResult, ProtocolError> {
        debug!(
            "Validating room access: user {} -> room {}",
            user_id, room_id
        );

        // Get room information
        let room_info = self.get_room_access_info(room_id).await?;

        // Check if user is a member of the room
        if !room_info.members.contains(&user_id) {
            return Ok(
                PermissionValidationResult::denied("User is not a member of the room")
                    .with_context("room_id", room_id.to_string())
                    .with_context("room_type", room_info.room_type.clone()),
            );
        }

        // Check room-specific permissions
        let room_permission = format!("room:{}:send", room_id);
        let can_send_to_room = self
            .enforce_check((user_id, room_permission.clone(), "send".to_string()))
            .await?;

        if !can_send_to_room {
            // Check general room send permission
            let can_send_general = self
                .enforce_check((user_id, "room:general".to_string(), "send".to_string()))
                .await?;

            if !can_send_general {
                return Ok(PermissionValidationResult::denied(
                    "No permission to send messages to rooms",
                )
                .with_required_permissions(vec![
                    room_permission,
                    "room:general:send".to_string(),
                ]));
            }
        }

        // Check room type specific permissions
        let room_type_permission = format!("room:type:{}:send", room_info.room_type);
        let can_send_to_type = self
            .enforce_check((user_id, room_type_permission.clone(), "send".to_string()))
            .await?;

        if !can_send_to_type {
            return Ok(PermissionValidationResult::denied(
                "No permission to send to this room type",
            )
            .with_required_permissions(vec![room_type_permission])
            .with_context("room_type", room_info.room_type.clone()));
        }

        debug!(
            "Room access validation successful: user {} -> room {}",
            user_id, room_id
        );
        Ok(PermissionValidationResult::allowed()
            .with_required_permissions(vec![room_permission])
            .with_context("room_id", room_id.to_string())
            .with_context("room_type", room_info.room_type))
    }

    /// Validates role access permissions
    async fn validate_role_access(
        &self,
        user_id: i64,
        role: &str,
    ) -> Result<PermissionValidationResult, ProtocolError> {
        debug!("Validating role access: user {} -> role {}", user_id, role);

        let role_permission = format!("message:role:{}:send", role);
        let can_send_to_role = self
            .enforce_check((user_id, role_permission.clone(), "send".to_string()))
            .await?;

        if can_send_to_role {
            Ok(PermissionValidationResult::allowed()
                .with_required_permissions(vec![role_permission]))
        } else {
            Ok(
                PermissionValidationResult::denied("No permission to send to role")
                    .with_required_permissions(vec![role_permission])
                    .with_context("role", role.to_string()),
            )
        }
    }

    /// Validates broadcast access permissions
    async fn validate_broadcast_access(
        &self,
        user_id: i64,
    ) -> Result<PermissionValidationResult, ProtocolError> {
        debug!("Validating broadcast access for user {}", user_id);

        let broadcast_resource = "message:broadcast";
        let can_broadcast = self
            .enforce_check((user_id, broadcast_resource.to_string(), "send".to_string()))
            .await?;

        if can_broadcast {
            Ok(PermissionValidationResult::allowed()
                .with_required_permissions(vec![format!("{}:send", broadcast_resource)]))
        } else {
            Ok(
                PermissionValidationResult::denied("No permission to broadcast messages")
                    .with_required_permissions(vec![format!("{}:send", broadcast_resource)]),
            )
        }
    }

    /// Validates required permissions specified in the message
    async fn validate_required_permissions(
        &self,
        user_id: i64,
        required_permissions: &[String],
    ) -> Result<PermissionValidationResult, ProtocolError> {
        debug!(
            "Validating required permissions for user {}: {:?}",
            user_id, required_permissions
        );

        let mut missing_permissions = Vec::new();

        for permission in required_permissions {
            let has_permission = self
                .enforce_check((user_id, permission.clone(), "access".to_string()))
                .await?;

            if !has_permission {
                missing_permissions.push(permission.clone());
            }
        }

        if missing_permissions.is_empty() {
            Ok(PermissionValidationResult::allowed()
                .with_required_permissions(required_permissions.to_vec()))
        } else {
            Ok(
                PermissionValidationResult::denied("Missing required permissions")
                    .with_required_permissions(required_permissions.to_vec())
                    .with_context("missing_permissions", missing_permissions.join(", ")),
            )
        }
    }

    /// Validates permissions in strict mode (additional checks)
    async fn validate_strict_permissions(
        &self,
        user_id: i64,
        message: &Message,
    ) -> Result<PermissionValidationResult, ProtocolError> {
        debug!(
            "Performing strict permission validation for user {}",
            user_id
        );

        // In strict mode, perform additional validation:
        // 1. Check user account status
        // 2. Validate message content restrictions
        // 3. Check rate limiting permissions
        // 4. Validate time-based restrictions

        // Check if user account is active
        let account_active = self
            .enforce_check((user_id, "account:active".to_string(), "status".to_string()))
            .await?;

        if !account_active {
            return Ok(
                PermissionValidationResult::denied("User account is not active")
                    .with_context("account_status", "inactive"),
            );
        }

        // Check message size restrictions
        if message.content.len() > 10000 {
            // 10KB limit
            let can_send_large = self
                .enforce_check((user_id, "message:large".to_string(), "send".to_string()))
                .await?;

            if !can_send_large {
                return Ok(PermissionValidationResult::denied(
                    "Message too large and no large message permission",
                )
                .with_required_permissions(vec!["message:large:send".to_string()])
                .with_context("message_size", message.content.len().to_string()));
            }
        }

        Ok(PermissionValidationResult::allowed().with_context("strict_mode", "passed"))
    }

    /// Checks if a user is blocked by another user
    async fn check_user_blocked(
        &self,
        sender_id: i64,
        target_user_id: i64,
    ) -> Result<bool, ProtocolError> {
        // In a real implementation, this would check a database or cache
        // For now, we'll simulate by checking if there's a block policy
        let is_blocked = self
            .enforce_check((
                target_user_id,
                format!("user:{}:blocked", sender_id),
                "status".to_string(),
            ))
            .await?;

        Ok(is_blocked)
    }

    /// Gets room access information
    async fn get_room_access_info(&self, room_id: &str) -> Result<RoomAccessInfo, ProtocolError> {
        // In a real implementation, this would fetch from database
        // For now, we'll create a mock room info
        Ok(RoomAccessInfo {
            room_id: room_id.to_string(),
            room_type: "group".to_string(), // Default to group type
            owner_id: None,
            members: vec![], // Would be populated from database
            room_permissions: vec![
                format!("room:{}:send", room_id),
                format!("room:{}:receive", room_id),
            ],
        })
    }

    /// Gets user permissions for debugging/auditing
    pub async fn get_user_permissions(&self, user_id: i64) -> Result<Vec<String>, ProtocolError> {
        let policies = self.policy_store.read().await;
        let permissions: Vec<String> = policies
            .iter()
            .filter(|entry| entry.user_id == user_id)
            .map(|entry| format!("{}:{}:{}", entry.user_id, entry.resource, entry.action))
            .collect();

        Ok(permissions)
    }

    /// Adds a permission policy (for testing/setup)
    pub async fn add_permission_policy(
        &self,
        user_id: i64,
        resource: &str,
        action: &str,
    ) -> Result<bool, ProtocolError> {
        let key = PolicyKey {
            user_id,
            resource: resource.to_owned(),
            action: action.to_owned(),
        };
        let mut policies = self.policy_store.write().await;
        Ok(policies.insert(key))
    }

    /// Removes a permission policy
    pub async fn remove_permission_policy(
        &self,
        user_id: i64,
        resource: &str,
        action: &str,
    ) -> Result<bool, ProtocolError> {
        let key = PolicyKey {
            user_id,
            resource: resource.to_owned(),
            action: action.to_owned(),
        };
        let mut policies = self.policy_store.write().await;
        Ok(policies.remove(&key))
    }

    /// Gets the configuration
    pub fn config(&self) -> &PermissionIntegratorConfig {
        &self.config
    }

    async fn fallback_sender_permission(
        &self,
        user_id: i64,
        target: &MessageTarget,
    ) -> Result<bool, ProtocolError> {
        let permission = super::authorization::send_permission(target);
        self.enforce_check((user_id, permission.to_string(), "send".to_string()))
            .await
    }

    /// Checks the three policy fields independently.
    async fn enforce_check(
        &self,
        (user_id, resource, action): (i64, String, String),
    ) -> Result<bool, ProtocolError> {
        let key = PolicyKey {
            user_id,
            resource,
            action,
        };
        let policies = self.policy_store.read().await;
        Ok(policies.contains(&key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    struct LocalOnlySenderAuthorization;

    #[async_trait]
    impl LegacySenderAuthorization for LocalOnlySenderAuthorization {
        /// Leaves all sender authorization to the compatibility policies under test.
        async fn can_send_to_target(&self, _sender_id: i64, _target: &MessageTarget) -> bool {
            false
        }
    }

    /// Builds an integrator with no host-side sender grants.
    async fn create_test_integrator(
    ) -> Result<PermissionIntegrator<LocalOnlySenderAuthorization>, ProtocolError> {
        PermissionIntegrator::new(
            PermissionIntegratorConfig::default(),
            Arc::new(LocalOnlySenderAuthorization),
        )
        .await
    }

    struct DirectSenderAuthorization;

    #[async_trait]
    impl LegacySenderAuthorization for DirectSenderAuthorization {
        /// Grants precisely one sender and target combination for the host adapter test.
        async fn can_send_to_target(&self, sender_id: i64, target: &MessageTarget) -> bool {
            sender_id == 42 && matches!(target, MessageTarget::User(43))
        }
    }

    /// Applies an injected sender grant while still enforcing target and account policies.
    #[tokio::test]
    async fn should_apply_host_sender_grant_alongside_local_policies() {
        let integrator = PermissionIntegrator::new(
            PermissionIntegratorConfig::default(),
            Arc::new(DirectSenderAuthorization),
        )
        .await
        .unwrap();
        let mut message = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: Some(42),
            target: MessageTarget::User(43),
            content: "Test notification".to_owned(),
            timestamp: Utc::now(),
            required_permissions: vec![],
        };
        for (user, resource, action) in [
            (42, "message:send:notification", "send"),
            (42, "message:direct", "send"),
            (42, "account:active", "status"),
            (43, "message:direct", "receive"),
            (44, "message:direct", "receive"),
        ] {
            assert!(integrator
                .add_permission_policy(user, resource, action)
                .await
                .unwrap());
        }

        assert!(
            integrator
                .validate_message_permissions(&message)
                .await
                .unwrap()
                .allowed
        );
        message.target = MessageTarget::User(44);
        assert!(
            !integrator
                .validate_message_permissions(&message)
                .await
                .unwrap()
                .allowed
        );

        message.target = MessageTarget::User(43);
        assert!(integrator
            .remove_permission_policy(43, "message:direct", "receive")
            .await
            .unwrap());
        assert!(
            !integrator
                .validate_message_permissions(&message)
                .await
                .unwrap()
                .allowed
        );
    }

    #[tokio::test]
    async fn test_permission_integrator_creation() {
        let integrator = create_test_integrator().await;
        assert!(integrator.is_ok());
    }

    #[tokio::test]
    async fn test_system_message_bypass() {
        let integrator = create_test_integrator().await.unwrap();

        let system_message = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: None, // System message
            target: MessageTarget::Broadcast,
            content: "System notification".to_string(),
            timestamp: Utc::now(),
            required_permissions: vec![],
        };

        let result = integrator
            .validate_message_permissions(&system_message)
            .await
            .unwrap();
        assert!(result.allowed);
        assert_eq!(
            result.context.get("bypass_reason"),
            Some(&"system_message".to_string())
        );
    }

    #[tokio::test]
    async fn test_user_access_validation() {
        let integrator = create_test_integrator().await.unwrap();
        let sender_id = 1001i64;
        let target_id = 1002i64;

        // Add necessary permissions
        integrator
            .add_permission_policy(sender_id, "message:direct", "send")
            .await
            .unwrap();
        integrator
            .add_permission_policy(target_id, "message:direct", "receive")
            .await
            .unwrap();

        let result = integrator
            .validate_user_access(sender_id, target_id)
            .await
            .unwrap();
        assert!(result.allowed);
        assert!(result
            .required_permissions
            .contains(&"message:direct:send".to_string()));
    }

    #[tokio::test]
    async fn test_room_access_validation() {
        let integrator = create_test_integrator().await.unwrap();
        let user_id = 1003i64;
        let room_id = "test_room";

        // Add necessary permissions
        integrator
            .add_permission_policy(user_id, "room:general", "send")
            .await
            .unwrap();
        integrator
            .add_permission_policy(user_id, "room:type:group", "send")
            .await
            .unwrap();

        let result = integrator
            .validate_room_access(user_id, room_id)
            .await
            .unwrap();
        // Note: This will fail because user is not a member, but tests the permission logic
        assert!(!result.allowed);
        assert_eq!(
            result.denial_reason,
            Some("User is not a member of the room".to_string())
        );
    }

    #[tokio::test]
    async fn test_broadcast_access_validation() {
        let integrator = create_test_integrator().await.unwrap();
        let user_id = 1004i64;

        // Test without permission
        let result = integrator.validate_broadcast_access(user_id).await.unwrap();
        assert!(!result.allowed);

        // Add permission and test again
        integrator
            .add_permission_policy(user_id, "message:broadcast", "send")
            .await
            .unwrap();
        let result = integrator.validate_broadcast_access(user_id).await.unwrap();
        assert!(result.allowed);
    }

    #[tokio::test]
    async fn test_required_permissions_validation() {
        let integrator = create_test_integrator().await.unwrap();
        let user_id = 1005i64;
        let required_permissions =
            vec!["special:permission".to_string(), "admin:access".to_string()];

        // Test without permissions
        let result = integrator
            .validate_required_permissions(user_id, &required_permissions)
            .await
            .unwrap();
        assert!(!result.allowed);

        // Add one permission
        integrator
            .add_permission_policy(user_id, "special:permission", "access")
            .await
            .unwrap();
        let result = integrator
            .validate_required_permissions(user_id, &required_permissions)
            .await
            .unwrap();
        assert!(!result.allowed); // Still missing admin:access

        // Add second permission
        integrator
            .add_permission_policy(user_id, "admin:access", "access")
            .await
            .unwrap();
        let result = integrator
            .validate_required_permissions(user_id, &required_permissions)
            .await
            .unwrap();
        assert!(result.allowed);
    }

    #[tokio::test]
    async fn test_message_type_permissions() {
        let integrator = create_test_integrator().await.unwrap();
        let user_id = 1006i64;

        // Test command message type
        let result = integrator
            .validate_message_type_permissions(user_id, &MessageType::Command)
            .await
            .unwrap();
        assert!(!result.allowed);

        // Add permission for command messages
        integrator
            .add_permission_policy(user_id, "message:send:command", "send")
            .await
            .unwrap();
        let result = integrator
            .validate_message_type_permissions(user_id, &MessageType::Command)
            .await
            .unwrap();
        assert!(result.allowed);
    }

    #[tokio::test]
    async fn test_get_user_permissions() {
        let integrator = create_test_integrator().await.unwrap();
        let user_id = 1007i64;

        // Add some permissions
        integrator
            .add_permission_policy(user_id, "message:send", "user")
            .await
            .unwrap();
        integrator
            .add_permission_policy(user_id, "room:general", "send")
            .await
            .unwrap();

        let permissions = integrator.get_user_permissions(user_id).await.unwrap();
        assert!(permissions.len() >= 2);
        assert!(permissions.iter().any(|p| p.contains("message:send")));
        assert!(permissions.iter().any(|p| p.contains("room:general")));
    }

    #[tokio::test]
    async fn test_permission_policy_management() {
        let integrator = create_test_integrator().await.unwrap();
        let user_id = 1008i64;

        // Add a policy
        let added = integrator
            .add_permission_policy(user_id, "test:resource", "action")
            .await
            .unwrap();
        assert!(added);

        // Remove the policy
        let removed = integrator
            .remove_permission_policy(user_id, "test:resource", "action")
            .await
            .unwrap();
        assert!(removed);

        // Try to remove again (should return false)
        let removed_again = integrator
            .remove_permission_policy(user_id, "test:resource", "action")
            .await
            .unwrap();
        assert!(!removed_again);
    }

    /// Treats the resource and action as separate policy fields for lookup and removal.
    #[tokio::test]
    async fn should_distinguish_policy_resource_and_action_fields() {
        let integrator = create_test_integrator().await.unwrap();
        let sender = 42;
        let recipient = 43;
        assert!(integrator
            .add_permission_policy(sender, "message", "direct:send")
            .await
            .unwrap());
        assert!(integrator
            .add_permission_policy(recipient, "message:direct", "receive")
            .await
            .unwrap());
        assert!(
            !integrator
                .validate_user_access(sender, recipient)
                .await
                .unwrap()
                .allowed,
            "a colon inside a policy field must preserve its field boundary"
        );

        assert!(integrator
            .add_permission_policy(sender, "message:direct", "send")
            .await
            .unwrap());
        assert!(integrator
            .remove_permission_policy(sender, "message", "direct:send")
            .await
            .unwrap());
        assert!(
            integrator
                .validate_user_access(sender, recipient)
                .await
                .unwrap()
                .allowed
        );
        assert!(!integrator
            .remove_permission_policy(sender, "message", "direct:send")
            .await
            .unwrap());
        assert_eq!(
            integrator.get_user_permissions(sender).await.unwrap(),
            ["42:message:direct:send"]
        );
    }
}
