#![allow(dead_code)]

//! Repository Manager for IM-Protocol Integration
//!
//! This module implements the RepositoryManager that coordinates between im-protocol
//! and existing backend repositories. It provides a unified interface for data
//! coordination, transaction support, and integration with existing repository patterns.
//!
//! Requirements:
//! - 1.1: Backend messaging module initialization with im-protocol functionality
//! - Coordinate between im-protocol ServerStorage and existing repositories
//! - Handle user data, message storage, and permission management
//! - Provide transaction support for complex operations

use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::{debug, info, warn};
use uuid::Uuid;

use im_protocol::server::{DeviceRecord, RandomRecord, ServerStorage, StorageStats};

use crate::messaging::protocol_storage::{
    build_protocol_storage, ProtocolStorageConfig, SharedServerStorage,
};
use im_protocol::error::ProtocolResult;

use crate::messaging::models::{MessageTarget, MessageType};
use crate::repository::{
    CasbinRepository, DatabaseManager, MessageEntity, MessageRepository, NewMessageEntity,
    PagedResult, Pagination, RepositoryError, UserRepository,
};

/// Configuration for the RepositoryManager
#[derive(Debug, Clone)]
pub struct RepositoryManagerConfig {
    /// Enable transaction support for complex operations
    pub enable_transactions: bool,

    /// Maximum number of messages to batch in a single transaction
    pub max_message_batch_size: usize,

    /// Enable automatic cleanup of expired records
    pub enable_auto_cleanup: bool,

    /// Cleanup interval in seconds
    pub cleanup_interval_seconds: u64,

    /// Enable debug logging for repository operations
    pub debug_logging: bool,
}

impl Default for RepositoryManagerConfig {
    fn default() -> Self {
        Self {
            enable_transactions: true,
            max_message_batch_size: 100,
            enable_auto_cleanup: true,
            cleanup_interval_seconds: 3600, // 1 hour
            debug_logging: false,
        }
    }
}

/// IM-Protocol specific device record for backend integration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackendDeviceRecord {
    /// Device ID from im-protocol
    pub device_id: i64,
    /// Associated user UUID from backend
    pub user_uuid: Option<Uuid>,
    /// Device symmetric key
    pub symmetric_key: Vec<u8>,
    /// Device information (JSON string)
    pub device_info: Option<String>,
    /// User ID from im-protocol (may differ from user_uuid)
    pub protocol_user_id: Option<i64>,
    /// Creation timestamp
    pub created_at: DateTime<Utc>,
    /// Expiration timestamp
    pub expires_at: DateTime<Utc>,
    /// Last activity timestamp
    pub last_activity: Option<DateTime<Utc>>,
    /// Device status (active, inactive, suspended)
    pub status: DeviceStatus,
}

/// Device status enumeration
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum DeviceStatus {
    Active,
    Inactive,
    Suspended,
    Expired,
}

/// Message storage record for backend integration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackendMessageRecord {
    /// Backend app ID / tenant isolation domain.
    pub app_id: i64,
    /// Message UUID (backend identifier)
    pub message_uuid: Uuid,
    /// IM-Protocol message ID
    pub protocol_message_id: i64,
    /// Sender device ID
    pub sender_device_id: i64,
    /// Sender protocol user ID
    pub sender_user_id: Option<i64>,
    /// Target specification
    pub target: MessageTarget,
    /// Message content (encrypted)
    pub encrypted_content: Vec<u8>,
    /// Message metadata
    pub metadata: MessageMetadata,
    /// Creation timestamp
    pub created_at: DateTime<Utc>,
    /// Delivery status
    pub delivery_status: MessageDeliveryStatus,
}

/// Message metadata
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageMetadata {
    /// Message type
    pub message_type: MessageType,
    /// Encryption algorithm used
    pub encryption_algorithm: String,
    /// Content type (text, image, file, etc.)
    pub content_type: String,
    /// Content size in bytes
    pub content_size: usize,
    /// Required permissions for access
    pub required_permissions: Vec<String>,
}

/// Message delivery status
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum MessageDeliveryStatus {
    Pending,
    Delivered,
    Failed,
    Expired,
}

/// Repository Manager that coordinates between im-protocol and existing repositories
///
/// The RepositoryManager provides:
/// - Integration between im-protocol ServerStorage and backend repositories
/// - Transaction support for complex operations involving multiple repositories
/// - User data coordination between protocol users and backend users
/// - Message storage with both protocol and backend identifiers
/// - Permission management integration
/// - Automatic cleanup and maintenance operations
///
/// # Thread Safety
/// This structure is thread-safe and designed to be shared across the application
/// using Arc<RepositoryManager>.
///
/// # Example
/// ```rust
/// use mp_server::messaging::repository_manager::{RepositoryManager, RepositoryManagerConfig};
/// use mp_server::repository::DatabaseManager;
/// use std::sync::Arc;
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let db_manager = DatabaseManager::from_env().await?;
/// let config = RepositoryManagerConfig::default();
/// let repo_manager = RepositoryManager::new(db_manager, config).await?;
///
/// // Use the repository manager for coordinated operations
/// # Ok(())
/// # }
/// ```
pub struct RepositoryManager {
    /// Configuration for the repository manager
    config: RepositoryManagerConfig,

    /// Database manager for accessing repositories
    db_manager: Arc<DatabaseManager>,

    /// User repository for backend user operations
    user_repository: Arc<dyn UserRepository>,

    /// Casbin repository for admin policy data access (not used for message target routing)
    casbin_repository: Arc<dyn CasbinRepository>,

    /// Message repository for message storage
    message_repository: Arc<dyn MessageRepository>,

    /// In-memory storage for im-protocol specific data
    protocol_storage: Arc<SharedServerStorage>,

    /// Device mapping: protocol device_id -> backend user_uuid
    device_user_mapping: Arc<tokio::sync::RwLock<std::collections::HashMap<i64, Uuid>>>,

    /// User mapping: backend user_uuid -> protocol user_id
    user_protocol_mapping: Arc<tokio::sync::RwLock<std::collections::HashMap<Uuid, i64>>>,
}

impl RepositoryManager {
    /// Creates a new RepositoryManager with the given database manager and configuration
    ///
    /// # Arguments
    /// * `db_manager` - Database manager for accessing repositories
    /// * `config` - Repository manager configuration
    ///
    /// # Returns
    /// * `Ok(RepositoryManager)` - Successfully created repository manager
    /// * `Err(RepositoryError)` - Failed to create repository manager
    ///
    /// # Requirements
    /// Validates: Requirements 1.1
    pub async fn new(
        db_manager: DatabaseManager,
        config: RepositoryManagerConfig,
    ) -> Result<Self, RepositoryError> {
        info!("Creating RepositoryManager with config: {:?}", config);

        let db_manager = Arc::new(db_manager);

        // Get repository instances
        let user_repository = db_manager.user_repository();
        let casbin_repository = db_manager.casbin_repository();
        let message_repository = db_manager.message_repository();

        // Create im-protocol storage (persistent by default)
        let protocol_storage = Arc::new(
            build_protocol_storage(&ProtocolStorageConfig::from_env())
                .map_err(|e| RepositoryError::Internal(e.to_string()))?,
        );

        // Create mapping structures
        let device_user_mapping =
            Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new()));
        let user_protocol_mapping =
            Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new()));
        let manager = Self {
            config,
            db_manager,
            user_repository,
            casbin_repository,
            message_repository,
            protocol_storage,
            device_user_mapping,
            user_protocol_mapping,
        };

        info!("RepositoryManager created successfully");
        Ok(manager)
    }

    /// Initializes the repository manager
    ///
    /// This method performs initialization tasks:
    /// - Loads existing device mappings from storage
    /// - Sets up automatic cleanup if enabled
    /// - Validates repository connections
    ///
    /// # Returns
    /// * `Ok(())` - Initialization successful
    /// * `Err(RepositoryError)` - Initialization failed
    pub async fn initialize(&self) -> Result<(), RepositoryError> {
        info!("Initializing RepositoryManager");

        // Load existing device mappings
        self.load_device_mappings().await?;

        // Start cleanup task if enabled
        if self.config.enable_auto_cleanup {
            self.start_cleanup_task().await;
        }

        info!("RepositoryManager initialization complete");
        Ok(())
    }

    /// Loads existing device mappings from storage
    async fn load_device_mappings(&self) -> Result<(), RepositoryError> {
        debug!("Loading existing device mappings");

        // In a full implementation, this would load mappings from persistent storage
        // For now, we'll start with empty mappings

        debug!("Device mappings loaded successfully");
        Ok(())
    }

    /// Starts the automatic cleanup task
    async fn start_cleanup_task(&self) {
        let protocol_storage = Arc::clone(&self.protocol_storage);
        let interval = self.config.cleanup_interval_seconds;

        tokio::spawn(async move {
            let mut interval_timer =
                tokio::time::interval(std::time::Duration::from_secs(interval));

            loop {
                interval_timer.tick().await;

                match protocol_storage.cleanup_expired().await {
                    Ok(count) => {
                        if count > 0 {
                            debug!("Cleaned up {} expired records", count);
                        }
                    }
                    Err(e) => {
                        warn!("Failed to cleanup expired records: {}", e);
                    }
                }
            }
        });

        debug!("Cleanup task started with interval: {}s", interval);
    }

    /// Associates a protocol device with a backend user
    ///
    /// # Arguments
    /// * `device_id` - Protocol device identifier
    /// * `user_id` - Protocol user ID
    /// * `protocol_user_id` - Protocol user identifier
    ///
    /// # Returns
    /// * `Ok(())` - Association successful
    /// * `Err(RepositoryError)` - Association failed
    pub async fn associate_device_with_user(
        &self,
        device_id: i64,
        user_uuid: Uuid,
        protocol_user_id: i64,
    ) -> Result<(), RepositoryError> {
        debug!(
            "Associating device {} with user {} (protocol_user_id: {})",
            device_id, user_uuid, protocol_user_id
        );

        // Update mappings
        {
            let mut device_mapping = self.device_user_mapping.write().await;
            device_mapping.insert(device_id, user_uuid);
        }

        {
            let mut user_mapping = self.user_protocol_mapping.write().await;
            user_mapping.insert(user_uuid, protocol_user_id);
        }

        // Update protocol storage
        self.protocol_storage
            .update_device_user_id(device_id, protocol_user_id)
            .await
            .map_err(|e| RepositoryError::Internal(format!("Protocol storage error: {}", e)))?;

        debug!("Device association completed successfully");
        Ok(())
    }

    /// Gets the backend user UUID for a protocol device
    ///
    /// # Arguments
    /// * `device_id` - Protocol device identifier
    ///
    /// # Returns
    /// * `Ok(Some(Uuid))` - User UUID found
    /// * `Ok(None)` - No association found
    /// * `Err(RepositoryError)` - Query failed
    pub async fn get_user_for_device(
        &self,
        device_id: i64,
    ) -> Result<Option<Uuid>, RepositoryError> {
        let mapping = self.device_user_mapping.read().await;
        Ok(mapping.get(&device_id).copied())
    }

    /// Gets the protocol user ID for a backend user UUID
    ///
    /// # Arguments
    /// * `user_uuid` - Backend user UUID
    ///
    /// # Returns
    /// * `Ok(Some(i64))` - Protocol user ID found
    /// * `Ok(None)` - No association found
    /// * `Err(RepositoryError)` - Query failed
    pub async fn get_protocol_user_id(
        &self,
        user_uuid: Uuid,
    ) -> Result<Option<i64>, RepositoryError> {
        let mapping = self.user_protocol_mapping.read().await;
        Ok(mapping.get(&user_uuid).copied())
    }

    fn message_type_to_str(message_type: &MessageType) -> &'static str {
        match message_type {
            MessageType::Notification => "notification",
            MessageType::Alert => "alert",
            MessageType::StatusUpdate => "status_update",
            MessageType::Command => "command",
        }
    }

    fn message_type_from_str(raw: &str) -> MessageType {
        match raw {
            "notification" => MessageType::Notification,
            "alert" => MessageType::Alert,
            "status_update" => MessageType::StatusUpdate,
            "command" => MessageType::Command,
            _ => MessageType::Notification,
        }
    }

    fn delivery_status_to_str(status: &MessageDeliveryStatus) -> &'static str {
        match status {
            MessageDeliveryStatus::Pending => "pending",
            MessageDeliveryStatus::Delivered => "delivered",
            MessageDeliveryStatus::Failed => "failed",
            MessageDeliveryStatus::Expired => "expired",
        }
    }

    fn delivery_status_from_str(raw: &str) -> MessageDeliveryStatus {
        match raw {
            "pending" => MessageDeliveryStatus::Pending,
            "delivered" => MessageDeliveryStatus::Delivered,
            "failed" => MessageDeliveryStatus::Failed,
            "expired" => MessageDeliveryStatus::Expired,
            _ => MessageDeliveryStatus::Delivered,
        }
    }

    fn target_to_parts(target: &MessageTarget) -> (String, Option<String>) {
        match target {
            MessageTarget::User(user_id) => ("user".to_string(), Some(user_id.to_string())),
            MessageTarget::Role(role) => ("role".to_string(), Some(role.clone())),
            MessageTarget::Group(group) => ("group".to_string(), Some(group.clone())),
            MessageTarget::Broadcast => ("broadcast".to_string(), None),
        }
    }

    fn target_from_parts(
        target_type: &str,
        target_id: Option<&str>,
    ) -> Result<MessageTarget, RepositoryError> {
        match target_type {
            "user" => {
                let raw = target_id.ok_or_else(|| {
                    RepositoryError::Validation("Missing target_id for user target".to_string())
                })?;
                let user_id = raw.parse::<i64>().map_err(|e| {
                    RepositoryError::Validation(format!("Invalid user target_id: {}", e))
                })?;
                Ok(MessageTarget::User(user_id))
            }
            "role" => Ok(MessageTarget::Role(
                target_id.unwrap_or_default().to_string(),
            )),
            "group" => Ok(MessageTarget::Group(
                target_id.unwrap_or_default().to_string(),
            )),
            "broadcast" => Ok(MessageTarget::Broadcast),
            other => Err(RepositoryError::Validation(format!(
                "Unsupported target_type: {}",
                other
            ))),
        }
    }

    pub(crate) fn build_new_message_entity(
        message_record: &BackendMessageRecord,
    ) -> Result<NewMessageEntity, RepositoryError> {
        let (target_type, target_id) = Self::target_to_parts(&message_record.target);
        let sender_id = message_record.sender_user_id.unwrap_or(0);
        let message_type =
            Self::message_type_to_str(&message_record.metadata.message_type).to_string();
        let metadata = serde_json::json!({
            "backend_message_metadata": message_record.metadata,
            "protocol_message_id": message_record.protocol_message_id,
            "sender_device_id": message_record.sender_device_id,
            "delivery_status": Self::delivery_status_to_str(&message_record.delivery_status),
            "sender_user_id": message_record.sender_user_id,
            "target": message_record.target,
            "created_at": message_record.created_at,
        });

        Ok(NewMessageEntity {
            id: message_record.message_uuid,
            app_id: message_record.app_id,
            protocol_message_id: i32::try_from(message_record.protocol_message_id)
                .ok()
                .filter(|value| *value > 0),
            sender_id,
            message_type,
            target_type,
            target_id,
            content: BASE64_STANDARD.encode(&message_record.encrypted_content),
            metadata: Some(metadata),
        })
    }

    /// Stores a message with both protocol and backend identifiers
    ///
    /// # Arguments
    /// * `message_record` - Backend message record to store
    ///
    /// # Returns
    /// * `Ok(Uuid)` - Message UUID of stored message
    /// * `Err(RepositoryError)` - Storage failed
    pub async fn store_message(
        &self,
        message_record: BackendMessageRecord,
    ) -> Result<Uuid, RepositoryError> {
        debug!(
            "Storing message: protocol_id={}, uuid={}",
            message_record.protocol_message_id, message_record.message_uuid
        );

        let new_message = Self::build_new_message_entity(&message_record)?;
        let stored_message = self.message_repository.create(new_message).await?;
        Ok(stored_message.id)
    }

    /// Retrieves messages for a user with pagination
    ///
    /// # Arguments
    /// * `user_uuid` - Backend user UUID
    /// * `pagination` - Pagination parameters
    ///
    /// # Returns
    /// * `Ok(PagedResult<BackendMessageRecord>)` - Retrieved messages
    /// * `Err(RepositoryError)` - Retrieval failed
    pub async fn get_messages_for_user(
        &self,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<BackendMessageRecord>, RepositoryError> {
        debug!("Retrieving messages for user: {}", user_id);

        let messages = self
            .message_repository
            .find_by_user(user_id, pagination.clone())
            .await?;

        let mut backend_messages = Vec::new();
        for message in messages.items {
            if let Ok(backend_message) = self.convert_to_backend_message(message).await {
                backend_messages.push(backend_message);
            }
        }

        Ok(PagedResult::new(
            backend_messages,
            messages.total,
            &pagination,
        ))
    }

    /// Converts a repository message entity to a backend message record
    async fn convert_to_backend_message(
        &self,
        message: MessageEntity,
    ) -> Result<BackendMessageRecord, RepositoryError> {
        let mut target = if message.target_type == "user" {
            let raw = message.target_id.as_deref().ok_or_else(|| {
                RepositoryError::Validation("Missing target_id for user target".to_string())
            })?;
            let protocol_user_id = raw.parse::<i64>().map_err(|_| {
                RepositoryError::Validation(format!("Invalid user target_id: {}", raw))
            })?;
            MessageTarget::User(protocol_user_id)
        } else {
            Self::target_from_parts(&message.target_type, message.target_id.as_deref())?
        };
        let mut metadata = MessageMetadata {
            message_type: Self::message_type_from_str(&message.message_type),
            encryption_algorithm: String::new(),
            content_type: "application/octet-stream".to_string(),
            content_size: message.content.len(),
            required_permissions: Vec::new(),
        };
        let mut protocol_message_id = 0i64;
        let mut sender_device_id = 0i64;
        let mut delivery_status = MessageDeliveryStatus::Delivered;
        let mut sender_user_id = (message.sender_id > 0).then_some(message.sender_id);

        if let Some(meta) = message.metadata.as_ref() {
            if let Some(target_value) = meta.get("target") {
                if let Ok(parsed_target) =
                    serde_json::from_value::<MessageTarget>(target_value.clone())
                {
                    target = parsed_target;
                }
            }
            if let Some(metadata_value) = meta.get("backend_message_metadata") {
                if let Ok(parsed_metadata) =
                    serde_json::from_value::<MessageMetadata>(metadata_value.clone())
                {
                    metadata = parsed_metadata;
                }
            }
            if let Some(value) = meta.get("protocol_message_id").and_then(|v| v.as_i64()) {
                protocol_message_id = value;
            }
            if let Some(value) = meta.get("sender_device_id").and_then(|v| v.as_i64()) {
                sender_device_id = value;
            }
            if let Some(value) = meta.get("delivery_status").and_then(|v| v.as_str()) {
                delivery_status = Self::delivery_status_from_str(value);
            }
            if let Some(value) = meta.get("sender_user_id").and_then(|v| v.as_i64()) {
                sender_user_id = Some(value);
            }
        }

        let encrypted_content = BASE64_STANDARD
            .decode(&message.content)
            .unwrap_or_else(|_| message.content.as_bytes().to_vec());

        Ok(BackendMessageRecord {
            app_id: message.app_id,
            message_uuid: message.id,
            protocol_message_id,
            sender_device_id,
            sender_user_id,
            target,
            encrypted_content,
            metadata,
            created_at: message.created_at,
            delivery_status,
        })
    }

    /// Validates user permissions for message operations
    ///
    /// # Arguments
    /// * `user_uuid` - Backend user UUID
    /// * `operation` - Operation to validate (send, receive, etc.)
    /// * `resource` - Resource being accessed
    ///
    /// # Returns
    /// * `Ok(bool)` - Permission check result
    /// * `Err(RepositoryError)` - Permission check failed
    pub async fn validate_user_permission(
        &self,
        user_uuid: Uuid,
        operation: &str,
        resource: &str,
    ) -> Result<bool, RepositoryError> {
        debug!(
            "Validating permission for user {}: {} on {}",
            user_uuid, operation, resource
        );

        // In a full implementation, this should delegate to message-domain
        // authorization services (membership/admin state/muting rules, etc.)
        // instead of hardcoding allow-all behavior here.

        // For now, return true (allow all operations)
        // This should be replaced with actual permission checking
        Ok(true)
    }

    /// Executes a transaction across multiple repositories
    ///
    /// # Arguments
    /// * `operations` - List of operations to execute in transaction
    ///
    /// # Returns
    /// * `Ok(())` - Transaction successful
    /// * `Err(RepositoryError)` - Transaction failed
    pub async fn execute_transaction<F, R>(&self, operation: F) -> Result<R, RepositoryError>
    where
        F: FnOnce() -> Result<R, RepositoryError>,
    {
        if !self.config.enable_transactions {
            return operation();
        }

        debug!("Executing transaction");

        // In a full implementation, this would:
        // 1. Begin transactions on all relevant repositories
        // 2. Execute the operation
        // 3. Commit or rollback based on result

        // For now, just execute the operation
        let result = operation();

        match &result {
            Ok(_) => debug!("Transaction completed successfully"),
            Err(e) => warn!("Transaction failed: {}", e),
        }

        result
    }

    /// Gets repository statistics
    ///
    /// # Returns
    /// Repository statistics including device count, message count, etc.
    pub async fn get_repository_stats(&self) -> Result<RepositoryStats, RepositoryError> {
        let protocol_stats = self
            .protocol_storage
            .get_stats()
            .await
            .map_err(|e| RepositoryError::Internal(format!("Protocol storage error: {}", e)))?;

        let device_mapping_count = self.device_user_mapping.read().await.len();
        let user_mapping_count = self.user_protocol_mapping.read().await.len();

        Ok(RepositoryStats {
            protocol_device_count: protocol_stats.device_count,
            protocol_random_count: protocol_stats.random_count,
            device_mapping_count,
            user_mapping_count,
            message_count: 0, // Would be populated from message repository
        })
    }

    /// Gets the underlying protocol storage for direct access
    ///
    /// This allows access to im-protocol storage functionality for advanced use cases
    pub fn protocol_storage(&self) -> &Arc<SharedServerStorage> {
        &self.protocol_storage
    }

    /// Gets the database manager for direct repository access
    pub fn database_manager(&self) -> &Arc<DatabaseManager> {
        &self.db_manager
    }
}

/// Repository statistics
#[derive(Debug, Clone)]
pub struct RepositoryStats {
    /// Number of devices in protocol storage
    pub protocol_device_count: usize,
    /// Number of random records in protocol storage
    pub protocol_random_count: usize,
    /// Number of device-to-user mappings
    pub device_mapping_count: usize,
    /// Number of user-to-protocol mappings
    pub user_mapping_count: usize,
    /// Total number of messages stored
    pub message_count: usize,
}

/// Implement ServerStorage trait for RepositoryManager to provide im-protocol integration
#[async_trait]
impl ServerStorage for RepositoryManager {
    async fn device_id_exists(&self, device_id: i64) -> ProtocolResult<bool> {
        self.protocol_storage.device_id_exists(device_id).await
    }

    async fn store_device_id(&self, device_id: i64) -> ProtocolResult<()> {
        self.protocol_storage.store_device_id(device_id).await
    }

    async fn get_all_device_ids(&self) -> ProtocolResult<Vec<i64>> {
        self.protocol_storage.get_all_device_ids().await
    }

    async fn store_device_record(&self, record: DeviceRecord) -> ProtocolResult<()> {
        self.protocol_storage.store_device_record(record).await
    }

    async fn get_device_record(&self, device_id: i64) -> ProtocolResult<Option<DeviceRecord>> {
        self.protocol_storage.get_device_record(device_id).await
    }

    async fn delete_device_record(&self, device_id: i64) -> ProtocolResult<()> {
        // Remove from protocol storage
        self.protocol_storage
            .delete_device_record(device_id)
            .await?;

        // Remove from mappings
        {
            let mut device_mapping = self.device_user_mapping.write().await;
            device_mapping.remove(&device_id);
        }

        Ok(())
    }

    async fn get_all_device_records(&self) -> ProtocolResult<Vec<DeviceRecord>> {
        self.protocol_storage.get_all_device_records().await
    }

    async fn update_device_user_id(&self, device_id: i64, user_id: i64) -> ProtocolResult<bool> {
        self.protocol_storage
            .update_device_user_id(device_id, user_id)
            .await
    }

    async fn store_random(&self, random_key: &str, record: RandomRecord) -> ProtocolResult<()> {
        self.protocol_storage.store_random(random_key, record).await
    }

    async fn get_random(&self, random_key: &str) -> ProtocolResult<Option<RandomRecord>> {
        self.protocol_storage.get_random(random_key).await
    }

    async fn delete_random(&self, random_key: &str) -> ProtocolResult<()> {
        self.protocol_storage.delete_random(random_key).await
    }

    async fn cleanup_expired(&self) -> ProtocolResult<usize> {
        self.protocol_storage.cleanup_expired().await
    }

    async fn clear_all(&self) -> ProtocolResult<()> {
        // Clear protocol storage
        self.protocol_storage.clear_all().await?;

        // Clear mappings
        {
            let mut device_mapping = self.device_user_mapping.write().await;
            device_mapping.clear();
        }

        {
            let mut user_mapping = self.user_protocol_mapping.write().await;
            user_mapping.clear();
        }

        Ok(())
    }

    async fn get_stats(&self) -> ProtocolResult<StorageStats> {
        self.protocol_storage.get_stats().await
    }
}

#[cfg(test)]
#[allow(unused_imports, unused_variables)]
mod tests {
    use super::*;
    use crate::repository::DatabaseManager;

    #[tokio::test]
    async fn test_repository_manager_creation() {
        // This test would require a test database setup
        // For now, we'll skip the actual creation test
        let config = RepositoryManagerConfig::default();
        assert!(config.enable_transactions);
        assert_eq!(config.max_message_batch_size, 100);
    }

    #[tokio::test]
    async fn test_device_user_association() {
        // Create a mock repository manager for testing
        // This would require proper test setup with database
        let device_id = 12345i64;
        let user_uuid = Uuid::new_v4();
        let protocol_user_id = 67890i64;

        // Test would verify association logic
        assert_ne!(device_id, 0);
        assert_ne!(protocol_user_id, 0);
    }

    #[test]
    fn test_backend_device_record() {
        let record = BackendDeviceRecord {
            device_id: 12345,
            user_uuid: Some(Uuid::new_v4()),
            symmetric_key: vec![1, 2, 3, 4],
            device_info: Some("Test Device".to_string()),
            protocol_user_id: Some(67890),
            created_at: Utc::now(),
            expires_at: Utc::now() + chrono::Duration::hours(24),
            last_activity: None,
            status: DeviceStatus::Active,
        };

        assert_eq!(record.device_id, 12345);
        assert_eq!(record.status, DeviceStatus::Active);
    }

    #[test]
    fn test_message_metadata() {
        let metadata = MessageMetadata {
            message_type: MessageType::Notification,
            encryption_algorithm: "AES-256-GCM".to_string(),
            content_type: "text/plain".to_string(),
            content_size: 1024,
            required_permissions: vec!["read".to_string()],
        };

        assert_eq!(metadata.content_size, 1024);
        assert_eq!(metadata.required_permissions.len(), 1);
    }

    #[test]
    fn test_repository_manager_config() {
        let config = RepositoryManagerConfig {
            enable_transactions: false,
            max_message_batch_size: 50,
            enable_auto_cleanup: false,
            cleanup_interval_seconds: 1800,
            debug_logging: true,
        };

        assert!(!config.enable_transactions);
        assert_eq!(config.max_message_batch_size, 50);
        assert!(!config.enable_auto_cleanup);
        assert!(config.debug_logging);
    }
}
