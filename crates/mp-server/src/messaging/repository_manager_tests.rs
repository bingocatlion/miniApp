//! Unit tests for RepositoryManager
//!
//! These tests validate the core functionality of the RepositoryManager
//! including device-user associations, message storage coordination,
//! and integration with im-protocol ServerStorage interface.

#[cfg(test)]
mod tests {
    use super::super::repository_manager::*;
    use chrono::Utc;
    use std::collections::HashMap;
    use std::sync::Arc;
    use tokio::sync::RwLock;
    use uuid::Uuid;

    // Mock implementations for testing

    /// Mock DatabaseManager for testing
    #[allow(dead_code)]
    struct MockDatabaseManager;

    #[allow(dead_code)]
    impl MockDatabaseManager {
        fn new() -> Self {
            Self
        }
    }

    /// Create a test repository manager configuration
    fn create_test_config() -> RepositoryManagerConfig {
        RepositoryManagerConfig {
            enable_transactions: true,
            max_message_batch_size: 10,
            enable_auto_cleanup: false, // Disable for tests
            cleanup_interval_seconds: 60,
            debug_logging: true,
        }
    }

    /// Create a test backend device record
    fn create_test_device_record() -> BackendDeviceRecord {
        BackendDeviceRecord {
            device_id: 12345,
            user_uuid: Some(Uuid::new_v4()),
            symmetric_key: vec![1, 2, 3, 4, 5, 6, 7, 8],
            device_info: Some("Test Device".to_string()),
            protocol_user_id: Some(67890),
            created_at: Utc::now(),
            expires_at: Utc::now() + chrono::Duration::hours(24),
            last_activity: None,
            status: DeviceStatus::Active,
        }
    }

    /// Create a test message metadata
    fn create_test_message_metadata() -> MessageMetadata {
        MessageMetadata {
            message_type: crate::messaging::models::MessageType::Notification,
            encryption_algorithm: "AES-256-GCM".to_string(),
            content_type: "text/plain".to_string(),
            content_size: 1024,
            required_permissions: vec!["read".to_string(), "write".to_string()],
        }
    }

    /// Create a test backend message record
    fn create_test_message_record() -> BackendMessageRecord {
        BackendMessageRecord {
            app_id: 4242,
            message_uuid: Uuid::new_v4(),
            protocol_message_id: 98765,
            sender_device_id: 12345,
            sender_user_id: Some(67890),
            target: crate::messaging::models::MessageTarget::User(98765),
            encrypted_content: vec![10, 20, 30, 40, 50],
            metadata: create_test_message_metadata(),
            created_at: Utc::now(),
            delivery_status: MessageDeliveryStatus::Pending,
        }
    }

    #[test]
    fn test_repository_manager_config_creation() {
        let config = RepositoryManagerConfig::default();

        assert!(config.enable_transactions);
        assert_eq!(config.max_message_batch_size, 100);
        assert!(config.enable_auto_cleanup);
        assert_eq!(config.cleanup_interval_seconds, 3600);
        assert!(!config.debug_logging);
    }

    #[test]
    fn test_repository_manager_config_custom() {
        let config = create_test_config();

        assert!(config.enable_transactions);
        assert_eq!(config.max_message_batch_size, 10);
        assert!(!config.enable_auto_cleanup);
        assert_eq!(config.cleanup_interval_seconds, 60);
        assert!(config.debug_logging);
    }

    #[test]
    fn test_backend_device_record_creation() {
        let record = create_test_device_record();

        assert_eq!(record.device_id, 12345);
        assert!(record.user_uuid.is_some());
        assert_eq!(record.symmetric_key, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(record.device_info, Some("Test Device".to_string()));
        assert_eq!(record.protocol_user_id, Some(67890));
        assert_eq!(record.status, DeviceStatus::Active);
        assert!(record.expires_at > record.created_at);
    }

    #[test]
    fn test_device_status_variants() {
        let active = DeviceStatus::Active;
        let inactive = DeviceStatus::Inactive;
        let suspended = DeviceStatus::Suspended;
        let expired = DeviceStatus::Expired;

        assert_eq!(active, DeviceStatus::Active);
        assert_eq!(inactive, DeviceStatus::Inactive);
        assert_eq!(suspended, DeviceStatus::Suspended);
        assert_eq!(expired, DeviceStatus::Expired);

        // Test that different statuses are not equal
        assert_ne!(active, inactive);
        assert_ne!(suspended, expired);
    }

    #[test]
    fn test_message_metadata_creation() {
        let metadata = create_test_message_metadata();

        assert_eq!(metadata.encryption_algorithm, "AES-256-GCM");
        assert_eq!(metadata.content_type, "text/plain");
        assert_eq!(metadata.content_size, 1024);
        assert_eq!(metadata.required_permissions.len(), 2);
        assert!(metadata.required_permissions.contains(&"read".to_string()));
        assert!(metadata.required_permissions.contains(&"write".to_string()));
    }

    #[test]
    fn test_backend_message_record_creation() {
        let record = create_test_message_record();

        assert_eq!(record.app_id, 4242);
        assert_eq!(record.protocol_message_id, 98765);
        assert_eq!(record.sender_device_id, 12345);
        assert_eq!(record.sender_user_id, Some(67890));
        assert_eq!(record.encrypted_content, vec![10, 20, 30, 40, 50]);
        assert_eq!(record.delivery_status, MessageDeliveryStatus::Pending);
        assert_eq!(record.metadata.content_size, 1024);
    }

    #[test]
    fn test_message_delivery_status_variants() {
        let pending = MessageDeliveryStatus::Pending;
        let delivered = MessageDeliveryStatus::Delivered;
        let failed = MessageDeliveryStatus::Failed;
        let expired = MessageDeliveryStatus::Expired;

        assert_eq!(pending, MessageDeliveryStatus::Pending);
        assert_eq!(delivered, MessageDeliveryStatus::Delivered);
        assert_eq!(failed, MessageDeliveryStatus::Failed);
        assert_eq!(expired, MessageDeliveryStatus::Expired);

        // Test that different statuses are not equal
        assert_ne!(pending, delivered);
        assert_ne!(failed, expired);
    }

    #[test]
    fn test_repository_stats_creation() {
        let stats = RepositoryStats {
            protocol_device_count: 5,
            protocol_random_count: 3,
            device_mapping_count: 4,
            user_mapping_count: 4,
            message_count: 100,
        };

        assert_eq!(stats.protocol_device_count, 5);
        assert_eq!(stats.protocol_random_count, 3);
        assert_eq!(stats.device_mapping_count, 4);
        assert_eq!(stats.user_mapping_count, 4);
        assert_eq!(stats.message_count, 100);
    }

    // Integration tests would require actual database setup
    // These are placeholder tests for the main functionality

    #[tokio::test]
    async fn test_device_user_mapping_logic() {
        // Test the core mapping logic without database dependencies
        let device_mapping: Arc<RwLock<HashMap<i64, Uuid>>> = Arc::new(RwLock::new(HashMap::new()));
        let user_mapping: Arc<RwLock<HashMap<Uuid, i64>>> = Arc::new(RwLock::new(HashMap::new()));

        let device_id = 12345i64;
        let user_uuid = Uuid::new_v4();
        let protocol_user_id = 67890i64;

        // Simulate the association logic
        {
            let mut device_map = device_mapping.write().await;
            device_map.insert(device_id, user_uuid);
        }

        {
            let mut user_map = user_mapping.write().await;
            user_map.insert(user_uuid, protocol_user_id);
        }

        // Verify the mappings
        {
            let device_map = device_mapping.read().await;
            assert_eq!(device_map.get(&device_id), Some(&user_uuid));
        }

        {
            let user_map = user_mapping.read().await;
            assert_eq!(user_map.get(&user_uuid), Some(&protocol_user_id));
        }
    }

    #[tokio::test]
    async fn test_device_user_mapping_removal() {
        // Test mapping removal logic
        let device_mapping: Arc<RwLock<HashMap<i64, Uuid>>> = Arc::new(RwLock::new(HashMap::new()));

        let device_id = 12345i64;
        let user_uuid = Uuid::new_v4();

        // Add mapping
        {
            let mut device_map = device_mapping.write().await;
            device_map.insert(device_id, user_uuid);
        }

        // Verify it exists
        {
            let device_map = device_mapping.read().await;
            assert!(device_map.contains_key(&device_id));
        }

        // Remove mapping
        {
            let mut device_map = device_mapping.write().await;
            device_map.remove(&device_id);
        }

        // Verify it's removed
        {
            let device_map = device_mapping.read().await;
            assert!(!device_map.contains_key(&device_id));
        }
    }

    #[test]
    fn test_serialization_deserialization() {
        // Test that our structs can be serialized/deserialized
        let device_record = create_test_device_record();
        let message_record = create_test_message_record();

        // Test device record serialization
        let device_json = serde_json::to_string(&device_record).unwrap();
        let deserialized_device: BackendDeviceRecord = serde_json::from_str(&device_json).unwrap();
        assert_eq!(deserialized_device.device_id, device_record.device_id);
        assert_eq!(deserialized_device.status, device_record.status);

        // Test message record serialization
        let message_json = serde_json::to_string(&message_record).unwrap();
        let deserialized_message: BackendMessageRecord =
            serde_json::from_str(&message_json).unwrap();
        assert_eq!(
            deserialized_message.protocol_message_id,
            message_record.protocol_message_id
        );
        assert_eq!(
            deserialized_message.delivery_status,
            message_record.delivery_status
        );
        assert_eq!(deserialized_message.app_id, message_record.app_id);
    }

    #[test]
    fn test_backend_message_record_preserves_app_id() {
        let record = create_test_message_record();
        let json = serde_json::to_string(&record).unwrap();
        let decoded: BackendMessageRecord = serde_json::from_str(&json).unwrap();

        assert_eq!(decoded.app_id, 4242);
    }

    #[test]
    fn test_store_message_entity_uses_record_app_id() {
        let record = create_test_message_record();
        let new_message = RepositoryManager::build_new_message_entity(&record).unwrap();

        assert_eq!(new_message.app_id, 4242);
        assert_eq!(new_message.id, record.message_uuid);
        assert_eq!(new_message.protocol_message_id, Some(98765));
    }

    #[test]
    fn test_message_metadata_serialization() {
        let metadata = create_test_message_metadata();

        let json = serde_json::to_string(&metadata).unwrap();
        let deserialized: MessageMetadata = serde_json::from_str(&json).unwrap();

        assert_eq!(
            deserialized.encryption_algorithm,
            metadata.encryption_algorithm
        );
        assert_eq!(deserialized.content_type, metadata.content_type);
        assert_eq!(deserialized.content_size, metadata.content_size);
        assert_eq!(
            deserialized.required_permissions,
            metadata.required_permissions
        );
    }

    #[tokio::test]
    async fn test_concurrent_mapping_access() {
        // Test concurrent access to mappings
        let device_mapping: Arc<RwLock<HashMap<i64, Uuid>>> = Arc::new(RwLock::new(HashMap::new()));

        let mapping_clone = Arc::clone(&device_mapping);

        // Spawn multiple tasks that access the mapping
        let handles: Vec<_> = (0..10)
            .map(|i| {
                let mapping = Arc::clone(&device_mapping);
                tokio::spawn(async move {
                    let device_id = i as i64;
                    let user_uuid = Uuid::new_v4();

                    // Write to mapping
                    {
                        let mut map = mapping.write().await;
                        map.insert(device_id, user_uuid);
                    }

                    // Read from mapping
                    {
                        let map = mapping.read().await;
                        assert!(map.contains_key(&device_id));
                    }

                    device_id
                })
            })
            .collect();

        // Wait for all tasks to complete
        for handle in handles {
            let device_id = handle.await.unwrap();
            assert!(device_id >= 0 && device_id < 10);
        }

        // Verify final state
        {
            let map = mapping_clone.read().await;
            assert_eq!(map.len(), 10);
        }
    }

    #[test]
    fn test_error_handling() {
        // Test error scenarios
        use crate::repository::RepositoryError;

        // Test conversion from repository error to string
        let error = RepositoryError::NotFound("Test entity not found".to_string());
        let error_string = format!("{}", error);
        assert!(error_string.contains("Test entity not found"));

        // Test internal error creation
        let internal_error = RepositoryError::Internal("Internal test error".to_string());
        let internal_string = format!("{}", internal_error);
        assert!(internal_string.contains("Internal test error"));
    }
}
