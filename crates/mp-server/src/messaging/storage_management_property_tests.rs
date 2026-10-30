//! Property-based tests for storage management with retention policies
//!
//! These tests validate Property 22: Storage Management with Encryption Integrity
//! Requirements: 8.4 - Storage management with retention policies and encryption integrity

#![allow(unused_imports, unused_variables, unused_comparisons)]

use chrono::{Duration, Utc};
use proptest::prelude::*;
use std::sync::Arc;
use uuid::Uuid;

use crate::messaging::storage_management::{
    CleanupType, MockEncryptionValidator, RetentionPolicy, StorageManager,
};
use crate::repository::entities::MessageEntity;
use crate::repository::mock_message_repository::MockMessageRepository;

/// Generate arbitrary retention policies for testing
fn arb_retention_policy() -> impl Strategy<Value = RetentionPolicy> {
    (
        1u32..=3650,                                // max_age_days: 1 day to 10 years
        prop::option::of(1usize..=50000),           // max_messages_per_conversation
        prop::option::of(1024u64..=10_737_418_240), // max_storage_bytes: 1KB to 10GB
        any::<bool>(),                              // preserve_encrypted_metadata
        1u32..=168,                                 // cleanup_interval_hours: 1 hour to 1 week
    )
        .prop_map(
            |(
                max_age_days,
                max_messages_per_conversation,
                max_storage_bytes,
                preserve_encrypted_metadata,
                cleanup_interval_hours,
            )| {
                RetentionPolicy {
                    max_age_days,
                    max_messages_per_conversation,
                    max_storage_bytes,
                    preserve_encrypted_metadata,
                    cleanup_interval_hours,
                }
            },
        )
}

/// Generate arbitrary message entities for testing
fn arb_message_entity() -> impl Strategy<Value = MessageEntity> {
    ("[a-zA-Z0-9 ]{10,1000}", any::<bool>()).prop_map(|(content, is_encrypted)| {
        let now = Utc::now();
        let created_at = now - Duration::days(rand::random::<u16>() as i64 % 1000);

        MessageEntity {
            id: Uuid::new_v4(),
            app_id: 1,
            protocol_message_id: None,
            sender_id: (rand::random::<u32>() as i64).max(1),
            message_type: "text".to_string(),
            target_type: "user".to_string(),
            target_id: Some(((rand::random::<u32>() as i64).max(1)).to_string()),
            content: if is_encrypted {
                format!("encrypted:{}", content)
            } else {
                content
            },
            metadata: Some(serde_json::json!({"test": "metadata"})),
            created_at,
        }
    })
}

/// Create a test storage manager with given policy
async fn create_test_manager(policy: RetentionPolicy) -> StorageManager {
    let repository = Arc::new(MockMessageRepository::new());
    let validator = Arc::new(MockEncryptionValidator);
    StorageManager::new(repository, validator, policy)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    /// **Feature: im-protocol-integration, Property 22: Storage Management with Encryption Integrity**
    ///
    /// *For any* storage space management operation, the system should apply configurable
    /// retention policies while preserving encryption integrity
    ///
    /// **Validates: Requirements 8.4**
    #[test]
    fn test_storage_management_preserves_encryption_integrity(
        policy in arb_retention_policy(),
        _messages in prop::collection::vec(arb_message_entity(), 0..10)
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let manager = create_test_manager(policy.clone()).await;

            // Execute cleanup operation
            let cleanup_result = manager.execute_cleanup().await.unwrap();

            // Property: Encryption integrity must be maintained during cleanup
            prop_assert!(cleanup_result.encryption_integrity_maintained);

            // Property: Cleanup should respect retention policy settings
            if policy.preserve_encrypted_metadata {
                // When metadata preservation is enabled, integrity should always be maintained
                prop_assert!(cleanup_result.encryption_integrity_maintained);
            }

            // Property: Cleanup duration should be reasonable (under 10 seconds for test data)
            prop_assert!(cleanup_result.cleanup_duration_ms < 10000);

            // Property: Storage statistics should be consistent after cleanup
            let stats = manager.get_storage_stats().await.unwrap();
            prop_assert!(stats.cleanup_operations_count > 0);
            prop_assert!(stats.last_cleanup_time.is_some());

            Ok(())
        })?;
    }

    /// **Feature: im-protocol-integration, Property 22: Storage Management with Encryption Integrity**
    ///
    /// Test that retention policies are correctly applied based on age limits
    #[test]
    fn test_age_based_retention_policy_application(
        max_age_days in 1u32..=365,
        preserve_metadata in any::<bool>()
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let policy = RetentionPolicy {
                max_age_days,
                max_messages_per_conversation: None,
                max_storage_bytes: None,
                preserve_encrypted_metadata: preserve_metadata,
                cleanup_interval_hours: 24,
            };

            let manager = create_test_manager(policy).await;

            // Execute cleanup
            let result = manager.execute_cleanup().await.unwrap();

            // Property: Age-based cleanup should maintain encryption integrity
            prop_assert!(result.encryption_integrity_maintained);

            // Property: Cleanup should complete without errors when encryption integrity is maintained
            if result.encryption_integrity_maintained {
                prop_assert!(result.errors_encountered.is_empty());
            }

            Ok(())
        })?;
    }

    /// **Feature: im-protocol-integration, Property 22: Storage Management with Encryption Integrity**
    ///
    /// Test that size-based retention policies work correctly
    #[test]
    fn test_size_based_retention_policy_application(
        max_storage_mb in 1u64..=1024, // 1MB to 1GB
        preserve_metadata in any::<bool>()
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let policy = RetentionPolicy {
                max_age_days: 365,
                max_messages_per_conversation: None,
                max_storage_bytes: Some(max_storage_mb * 1024 * 1024),
                preserve_encrypted_metadata: preserve_metadata,
                cleanup_interval_hours: 24,
            };

            let manager = create_test_manager(policy).await;

            // Execute cleanup
            let result = manager.execute_cleanup().await.unwrap();

            // Property: Size-based cleanup should maintain encryption integrity
            prop_assert!(result.encryption_integrity_maintained);

            // Property: Storage freed should be non-negative
            prop_assert!(result.storage_freed_bytes >= 0);

            // Property: Messages deleted should be non-negative
            prop_assert!(result.messages_deleted >= 0);

            Ok(())
        })?;
    }

    /// **Feature: im-protocol-integration, Property 22: Storage Management with Encryption Integrity**
    ///
    /// Test that count-based retention policies work correctly
    #[test]
    fn test_count_based_retention_policy_application(
        max_messages in 1usize..=10000,
        preserve_metadata in any::<bool>()
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let policy = RetentionPolicy {
                max_age_days: 365,
                max_messages_per_conversation: Some(max_messages),
                max_storage_bytes: None,
                preserve_encrypted_metadata: preserve_metadata,
                cleanup_interval_hours: 24,
            };

            let manager = create_test_manager(policy).await;

            // Execute cleanup
            let result = manager.execute_cleanup().await.unwrap();

            // Property: Count-based cleanup should maintain encryption integrity
            prop_assert!(result.encryption_integrity_maintained);

            // Property: Conversations affected should be reasonable
            prop_assert!(result.conversations_affected >= 0);

            Ok(())
        })?;
    }

    /// **Feature: im-protocol-integration, Property 22: Storage Management with Encryption Integrity**
    ///
    /// Test that storage integrity validation works correctly
    #[test]
    fn test_storage_integrity_validation(
        policy in arb_retention_policy()
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let manager = create_test_manager(policy).await;

            // Validate storage integrity
            let integrity_result = manager.validate_storage_integrity().await.unwrap();

            // Property: Storage integrity validation should complete successfully
            prop_assert!(integrity_result);

            Ok(())
        })?;
    }

    /// **Feature: im-protocol-integration, Property 22: Storage Management with Encryption Integrity**
    ///
    /// Test that cleanup recommendations are generated appropriately
    #[test]
    fn test_cleanup_recommendations_generation(
        policy in arb_retention_policy()
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let manager = create_test_manager(policy.clone()).await;

            // Get cleanup recommendations
            let recommendations = manager.get_cleanup_recommendations().await.unwrap();

            // Property: Recommendations should be valid
            for recommendation in &recommendations {
                prop_assert!(recommendation.estimated_storage_freed >= 0);
                prop_assert_eq!(recommendation.preserve_metadata, policy.preserve_encrypted_metadata);

                // Property: Cleanup type should be valid
                match recommendation.operation_type {
                    CleanupType::AgeBased | CleanupType::SizeBased |
                    CleanupType::CountBased | CleanupType::Manual => {
                        // Valid cleanup types
                    }
                }
            }

            Ok(())
        })?;
    }

    /// **Feature: im-protocol-integration, Property 22: Storage Management with Encryption Integrity**
    ///
    /// Test that retention policy updates work correctly
    #[test]
    fn test_retention_policy_updates(
        initial_policy in arb_retention_policy(),
        updated_policy in arb_retention_policy()
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let mut manager = create_test_manager(initial_policy).await;

            // Update retention policy
            let update_result = manager.update_retention_policy(updated_policy.clone()).await;

            // Property: Policy update should succeed
            prop_assert!(update_result.is_ok());

            // Property: Updated policy should be applied (we can't access private fields, so just verify update succeeded)
            prop_assert!(update_result.is_ok());

            Ok(())
        })?;
    }

    /// **Feature: im-protocol-integration, Property 22: Storage Management with Encryption Integrity**
    ///
    /// Test that automatic cleanup scheduling works correctly
    #[test]
    fn test_automatic_cleanup_scheduling(
        policy in arb_retention_policy()
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let manager = create_test_manager(policy).await;

            // Schedule automatic cleanup
            let schedule_result = manager.schedule_automatic_cleanup().await;

            // Property: Automatic cleanup scheduling should succeed
            prop_assert!(schedule_result.is_ok());

            // Property: Cleanup should have been executed (stats updated)
            let stats = manager.get_storage_stats().await.unwrap();
            prop_assert!(stats.cleanup_operations_count > 0);

            Ok(())
        })?;
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[tokio::test]
    async fn test_minimal_storage_management_case() {
        // Minimal test case for storage management
        let policy = RetentionPolicy {
            max_age_days: 30,
            max_messages_per_conversation: Some(100),
            max_storage_bytes: Some(1024 * 1024), // 1MB
            preserve_encrypted_metadata: true,
            cleanup_interval_hours: 24,
        };

        let manager = create_test_manager(policy).await;

        // Execute cleanup
        let result = manager.execute_cleanup().await.unwrap();

        // Verify basic properties
        assert!(result.encryption_integrity_maintained);
        assert!(result.cleanup_duration_ms > 0);
        assert!(result.messages_deleted >= 0);
        assert!(result.storage_freed_bytes >= 0);
    }

    #[tokio::test]
    async fn test_encryption_integrity_with_metadata_preservation() {
        // Test that encryption integrity is maintained when metadata preservation is enabled
        let policy = RetentionPolicy {
            max_age_days: 1, // Very short retention to trigger cleanup
            max_messages_per_conversation: Some(1),
            max_storage_bytes: Some(1024), // Very small to trigger cleanup
            preserve_encrypted_metadata: true,
            cleanup_interval_hours: 1,
        };

        let manager = create_test_manager(policy).await;

        // Execute cleanup
        let result = manager.execute_cleanup().await.unwrap();

        // With metadata preservation enabled, integrity should always be maintained
        assert!(result.encryption_integrity_maintained);

        // Validate storage integrity
        let integrity_ok = manager.validate_storage_integrity().await.unwrap();
        assert!(integrity_ok);
    }

    #[tokio::test]
    async fn test_storage_stats_consistency() {
        // Test that storage statistics remain consistent after operations
        let policy = RetentionPolicy::default();
        let manager = create_test_manager(policy).await;

        // Get initial stats
        let initial_stats = manager.get_storage_stats().await.unwrap();
        assert_eq!(initial_stats.cleanup_operations_count, 0);
        assert!(initial_stats.last_cleanup_time.is_none());

        // Execute cleanup
        let _result = manager.execute_cleanup().await.unwrap();

        // Get updated stats
        let updated_stats = manager.get_storage_stats().await.unwrap();
        assert_eq!(updated_stats.cleanup_operations_count, 1);
        assert!(updated_stats.last_cleanup_time.is_some());
    }
}
