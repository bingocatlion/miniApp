//! Adapts platform messages, errors and integrity validation to compatibility retention.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::errors::{AppError, ErrorCode};
use crate::repository::entities::MessageEntity;
use crate::repository::traits::{MessageRepository, Pagination};
use mp_im::routing::storage_management::{CleanupIntegrity, StorageMessage, StorageReader};

pub use mp_im::routing::storage_management::{
    CleanupOperation, CleanupResult, CleanupType, RetentionPolicy, StorageStats,
};

/// Trait for encryption integrity validation during storage operations
#[async_trait]
pub trait EncryptionIntegrityValidator: Send + Sync {
    /// Validate that message encryption integrity is maintained during cleanup
    async fn validate_cleanup_integrity(
        &self,
        messages: &[MessageEntity],
        preserve_metadata: bool,
    ) -> Result<bool, AppError>;

    /// Verify encrypted metadata can be safely preserved
    async fn verify_metadata_preservation(
        &self,
        message_id: Uuid,
        metadata: &serde_json::Value,
    ) -> Result<bool, AppError>;
}

/// Mock encryption integrity validator for testing
pub struct MockEncryptionValidator;

#[async_trait]
impl EncryptionIntegrityValidator for MockEncryptionValidator {
    async fn validate_cleanup_integrity(
        &self,
        messages: &[MessageEntity],
        preserve_metadata: bool,
    ) -> Result<bool, AppError> {
        // Mock validation - in real implementation, this would verify encryption integrity
        for message in messages {
            if message.content.starts_with("encrypted:") && !preserve_metadata {
                // Simulate integrity check failure for encrypted content without metadata preservation
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn verify_metadata_preservation(
        &self,
        _message_id: Uuid,
        metadata: &serde_json::Value,
    ) -> Result<bool, AppError> {
        // Mock verification - check if metadata contains encryption info
        if let Some(obj) = metadata.as_object() {
            Ok(obj.contains_key("encryption_version") || obj.contains_key("key_id"))
        } else {
            Ok(false)
        }
    }
}

/// The shared retention manager configured with the established platform interfaces.
pub type StorageManager = mp_im::routing::storage_management::StorageManager<
    dyn MessageRepository,
    dyn EncryptionIntegrityValidator,
>;

impl StorageMessage for MessageEntity {
    /// Preserves the original record creation time.
    fn created_at(&self) -> DateTime<Utc> {
        self.created_at
    }

    /// Preserves the original sender coordinate.
    fn sender_id(&self) -> i64 {
        self.sender_id
    }

    /// Borrows the original contents without copying the message.
    fn content(&self) -> &str {
        &self.content
    }
}

#[async_trait]
impl StorageReader for dyn MessageRepository {
    type Message = MessageEntity;
    type Error = AppError;

    /// Reuses the platform's first-page query and error mapping.
    async fn read_first_page(
        &self,
        user_id: i64,
        page_size: u32,
    ) -> Result<Vec<MessageEntity>, AppError> {
        self.find_by_user(user_id, Pagination::new(1, page_size))
            .await
            .map(|page| page.items)
            .map_err(|error| AppError::with_message(ErrorCode::General, error.to_string()))
    }

    /// Preserves the compatibility error code and message.
    fn integrity_error(&self) -> AppError {
        AppError::with_message(
            ErrorCode::General,
            "Encryption integrity validation failed for age-based cleanup",
        )
    }
}

#[async_trait]
impl CleanupIntegrity<MessageEntity, AppError> for dyn EncryptionIntegrityValidator {
    /// Passes full platform records to the existing integrity validator.
    async fn validate_cleanup_integrity(
        &self,
        messages: &[MessageEntity],
        preserve_metadata: bool,
    ) -> Result<bool, AppError> {
        EncryptionIntegrityValidator::validate_cleanup_integrity(self, messages, preserve_metadata)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::mock_message_repository::MockMessageRepository;
    use std::sync::Arc;

    async fn create_test_storage_manager() -> StorageManager {
        let repository = Arc::new(MockMessageRepository::new());
        let validator = Arc::new(MockEncryptionValidator);
        let policy = RetentionPolicy::default();

        StorageManager::new(repository, validator, policy)
    }

    #[tokio::test]
    async fn test_storage_manager_creation() {
        let manager = create_test_storage_manager().await;
        let stats = manager.get_storage_stats().await.unwrap();

        assert_eq!(stats.total_messages, 0);
        assert_eq!(stats.cleanup_operations_count, 0);
    }

    #[tokio::test]
    async fn test_cleanup_execution() {
        let manager = create_test_storage_manager().await;

        let result = manager.execute_cleanup().await.unwrap();

        assert!(result.encryption_integrity_maintained);
        assert!(result.cleanup_duration_ms > 0);
    }

    #[tokio::test]
    async fn test_retention_policy_update() {
        let mut manager = create_test_storage_manager().await;

        let new_policy = RetentionPolicy {
            max_age_days: 30,
            max_messages_per_conversation: Some(1000),
            max_storage_bytes: Some(500 * 1024 * 1024), // 500MB
            preserve_encrypted_metadata: false,
            cleanup_interval_hours: 12,
        };

        let result = manager.update_retention_policy(new_policy.clone()).await;
        assert!(result.is_ok());
        assert_eq!(manager.retention_policy().max_age_days, 30);
    }

    #[tokio::test]
    async fn test_storage_integrity_validation() {
        let manager = create_test_storage_manager().await;

        let integrity_ok = manager.validate_storage_integrity().await.unwrap();
        assert!(integrity_ok);
    }

    #[tokio::test]
    async fn test_cleanup_recommendations() {
        let manager = create_test_storage_manager().await;

        let recommendations = manager.get_cleanup_recommendations().await.unwrap();
        // Should have no recommendations for empty storage
        assert!(recommendations.is_empty());
    }
}
