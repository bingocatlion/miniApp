//! 向后兼容性测试
//!
//! **验证: 需求 7.1, 7.2**
//!
//! 这些测试验证：
//! - 旧的API路径仍然可用（带有废弃警告）
//! - 旧的类型别名仍然可以使用
//! - 迁移路径清晰明确

#![allow(deprecated)] // 允许使用废弃的API进行测试

use mp_im_protocol::protocol;
use mp_im_protocol::{MessageCodec, ProtocolError, ProtocolResult};

// ============================================================================
// 测试旧模块仍然可以导入（虽然已废弃）
// ============================================================================

#[test]
#[allow(unused_imports)]
fn test_old_modules_still_importable() {
    // 旧模块应该仍然可以导入
    use mp_im_protocol::container;
    use mp_im_protocol::update;

    // 如果能编译通过，说明旧模块仍然可用
    assert!(true);
}

// ============================================================================
// 客户端向后兼容性测试
// ============================================================================

#[cfg(feature = "client")]
mod client_backward_compatibility {
    use super::*;

    #[test]
    fn test_old_update_processor_alias() {
        // Note: UpdateProcessor requires a StateManager implementation
        // This test just verifies the type alias exists
        use mp_im_protocol::OldStateManager;
        use mp_im_protocol::OldUpdateProcessor;

        // Type alias should exist
        assert!(true);
    }

    #[test]
    fn test_old_rpc_client_alias() {
        use mp_im_protocol::OldRpcClient;
        use std::time::Duration;

        let _rpc = OldRpcClient::new(Duration::from_secs(30));
        assert!(true);
    }

    #[test]
    fn test_old_device_storage_trait() {
        use mp_im_protocol::device_storage::InMemoryDeviceStorage;
        use mp_im_protocol::DeviceStorage;

        // 旧的DeviceStorage trait应该仍然可用
        let _storage: Box<dyn DeviceStorage> = Box::new(InMemoryDeviceStorage::new());
        assert!(true);
    }
}

// ============================================================================
// 服务器向后兼容性测试
// ============================================================================

#[cfg(feature = "server")]
mod server_backward_compatibility {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn test_old_container_manager_alias() {
        use mp_im_protocol::OldMessageContainerManager;

        let _mgr = OldMessageContainerManager::new(10, 1000);
        assert!(true);
    }

    #[test]
    fn test_old_container_stats_alias() {
        use mp_im_protocol::OldContainerStats;

        let stats = OldContainerStats {
            pending_updates_count: 0,
            next_container_id: 1,
            next_message_id: 1,
        };

        assert_eq!(stats.pending_updates_count, 0);
    }

    #[test]
    fn test_old_device_record_alias() {
        use mp_im_protocol::OldDeviceRecord;

        let record = OldDeviceRecord {
            device_id: 12345,
            symmetric_key: vec![0u8; 32],
            device_info: None,
            user_id: None,
            created_at: 0,
            expires_at: 0,
        };

        assert_eq!(record.device_id, 12345);
    }

    #[test]
    fn test_old_random_record_alias() {
        use mp_im_protocol::OldRandomRecord;

        let record = OldRandomRecord {
            value: vec![1, 2, 3, 4],
            device_id: Some(12345),
            created_at: 0,
            expires_at: 0,
        };

        assert_eq!(record.device_id, Some(12345));
    }
}

// ============================================================================
// 共享模块向后兼容性测试
// ============================================================================

#[test]
fn test_shared_modules_unchanged() {
    // 共享模块的API应该保持不变

    // Protocol类型
    let _container = protocol::MessageContainer {
        container_id: 1,
        server_timestamp: 0,
        client_timestamp: 0,
        messages: vec![],
        message_count: 0,
        auth_key_hash: vec![],
        seq_no: 0,
        encrypted: false,
        compressed: false,
        compression_type: 0,
        uncompressed_size: 0,
    };

    // 错误类型
    let _error: ProtocolResult<()> = Err(ProtocolError::InvalidState);

    // 编解码器
    let _codec = MessageCodec::new(1024 * 1024, 1024);

    assert!(true);
}

// ============================================================================
// 迁移路径测试
// ============================================================================

#[cfg(all(feature = "client", feature = "server"))]
mod migration_path_tests {
    use super::*;

    /// The retired ECDH authenticators (`ClientDeviceAuthenticator`, `ServerDeviceAuthenticator`,
    /// `ServerKeyPair`, `OldClientDeviceAuthenticator`, `OldServerDeviceAuthenticator`, `DeviceAuthState`) were
    /// removed with the insecure layer, not deprecated: the migration path is wire2.
    #[test]
    fn test_migration_from_ecdh_authenticators_to_wire2() {
        use mp_im_protocol::client::WireClientConfig;
        use mp_im_protocol::server::ServerKeyManager;
        let keys = ServerKeyManager::ephemeral_for_development();
        let wire = WireClientConfig::new(keys.pinned_key().expect("active key"), "app_test");
        assert_eq!(wire.server_key, keys.pinned_key().unwrap());
    }

    #[test]
    fn test_migration_storage_traits() {
        use mp_im_protocol::device_storage::InMemoryDeviceStorage;

        // 旧方式（已废弃）
        use mp_im_protocol::DeviceStorage;
        let _old_storage: Box<dyn DeviceStorage> = Box::new(InMemoryDeviceStorage::new());

        // 新方式（推荐）
        use mp_im_protocol::server::{InMemoryServerStorage, ServerStorage};
        let _new_storage: Box<dyn ServerStorage> = Box::new(InMemoryServerStorage::new());

        // 两种方式都应该工作
        assert!(true);
    }
}

// ============================================================================
// 功能测试：验证旧API仍然能正常工作
// ============================================================================

#[cfg(feature = "server")]
#[test]
fn test_old_api_functional_server() {
    use mp_im_protocol::message::UpdateBuilder;
    use mp_im_protocol::OldMessageContainerManager;

    let mut mgr = OldMessageContainerManager::new(10, 1000);

    let update = UpdateBuilder::new(1, 100, 1)
        .build_new_message(1001, 101, 201, "compat test".to_string())
        .expect("should build update");

    // 旧API应该仍然能正常工作
    let result = mgr.add_update(update);
    assert!(result.is_none()); // 批次未满，不应返回容器
}
