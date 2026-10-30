//! 客户端存储模块
//!
//! 定义客户端存储接口和实现，用于存储会话密钥、设备信息等。

use crate::error::ProtocolResult;
use crate::lock::RwLock;
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Arc;

// Redb实现（Native平台）
#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
pub mod redb;

#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
pub use redb::RedbClientStorage;

// IndexedDB实现（WASM平台）
#[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
pub mod indexeddb;

#[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
pub use indexeddb::IndexedDbClientStorage;

// SQLite实现（Native平台）
#[cfg(all(feature = "client-storage-sqlite", not(target_arch = "wasm32")))]
pub mod sqlite;

#[cfg(all(feature = "client-storage-sqlite", not(target_arch = "wasm32")))]
pub use sqlite::SqliteClientStorage;

// SQLite WASM实现（WASM平台）
#[cfg(all(feature = "client-storage-sqlite-wasm", target_arch = "wasm32"))]
#[allow(unsafe_code)]
pub mod sqlite_wasm;

#[cfg(all(feature = "client-storage-sqlite-wasm", target_arch = "wasm32"))]
pub use sqlite_wasm::SqliteWasmClientStorage;

/// 会话密钥
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SessionKey {
    pub symmetric_key: [u8; 32],
    pub expires_at: i64,
}

impl SessionKey {
    pub fn new(symmetric_key: [u8; 32], expires_at: i64) -> Self {
        Self {
            symmetric_key,
            expires_at,
        }
    }
}

/// 设备信息
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeviceInfo {
    pub device_id: i64,
    pub device_model: String,
    pub os_version: String,
    pub app_version: String,
}

/// 设备记录（包含加密密钥）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeviceRecord {
    pub device_id: i64,
    pub symmetric_key: Vec<u8>,
    pub device_info: Option<String>,
    pub created_at: i64,
    pub expires_at: i64,
}

/// 客户端存储trait
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait ClientStorage: Send + Sync {
    /// 当前存储实例绑定的 app_id
    fn app_id(&self) -> i64;

    /// 存储会话密钥
    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> ProtocolResult<()>;

    /// 获取会话密钥
    async fn get_session_key(&self, session_id: i64) -> ProtocolResult<Option<SessionKey>>;

    /// 删除会话密钥
    async fn delete_session_key(&self, session_id: i64) -> ProtocolResult<()>;

    /// 存储设备信息
    async fn store_device_info(&self, device_id: i64, info: DeviceInfo) -> ProtocolResult<()>;

    /// 获取设备信息
    async fn get_device_info(&self, device_id: i64) -> ProtocolResult<Option<DeviceInfo>>;

    /// 存储设备记录（包含加密密钥）
    async fn store_device_record(&self, record: DeviceRecord) -> ProtocolResult<()>;

    /// 获取设备记录
    async fn get_device_record(&self, device_id: i64) -> ProtocolResult<Option<DeviceRecord>>;

    /// 清空所有客户端存储数据
    async fn clear_all(&self) -> ProtocolResult<()>;
}

/// 客户端存储trait (WASM版本，不需要Send + Sync)
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait ClientStorage {
    /// 当前存储实例绑定的 app_id
    fn app_id(&self) -> i64;

    /// 存储会话密钥
    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> ProtocolResult<()>;

    /// 获取会话密钥
    async fn get_session_key(&self, session_id: i64) -> ProtocolResult<Option<SessionKey>>;

    /// 删除会话密钥
    async fn delete_session_key(&self, session_id: i64) -> ProtocolResult<()>;

    /// 存储设备信息
    async fn store_device_info(&self, device_id: i64, info: DeviceInfo) -> ProtocolResult<()>;

    /// 获取设备信息
    async fn get_device_info(&self, device_id: i64) -> ProtocolResult<Option<DeviceInfo>>;

    /// 存储设备记录（包含加密密钥）
    async fn store_device_record(&self, record: DeviceRecord) -> ProtocolResult<()>;

    /// 获取设备记录
    async fn get_device_record(&self, device_id: i64) -> ProtocolResult<Option<DeviceRecord>>;

    /// 清空所有客户端存储数据
    async fn clear_all(&self) -> ProtocolResult<()>;
}

/// 内存存储实现（用于测试）
#[derive(Clone)]
pub struct InMemoryClientStorage {
    app_id: i64,
    session_keys: Arc<RwLock<HashMap<i64, SessionKey>>>,
    device_info: Arc<RwLock<HashMap<i64, DeviceInfo>>>,
    device_records: Arc<RwLock<HashMap<i64, DeviceRecord>>>,
}

impl InMemoryClientStorage {
    pub fn new() -> Self {
        Self::new_with_app_id(0)
    }

    pub fn new_with_app_id(app_id: i64) -> Self {
        Self {
            app_id,
            session_keys: Arc::new(RwLock::new(HashMap::new())),
            device_info: Arc::new(RwLock::new(HashMap::new())),
            device_records: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

impl Default for InMemoryClientStorage {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl ClientStorage for InMemoryClientStorage {
    fn app_id(&self) -> i64 {
        self.app_id
    }

    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> ProtocolResult<()> {
        self.session_keys.write().insert(session_id, key);
        Ok(())
    }

    async fn get_session_key(&self, session_id: i64) -> ProtocolResult<Option<SessionKey>> {
        Ok(self.session_keys.read().get(&session_id).cloned())
    }

    async fn delete_session_key(&self, session_id: i64) -> ProtocolResult<()> {
        self.session_keys.write().remove(&session_id);
        Ok(())
    }

    async fn store_device_info(&self, device_id: i64, info: DeviceInfo) -> ProtocolResult<()> {
        self.device_info.write().insert(device_id, info);
        Ok(())
    }

    async fn get_device_info(&self, device_id: i64) -> ProtocolResult<Option<DeviceInfo>> {
        Ok(self.device_info.read().get(&device_id).cloned())
    }

    async fn store_device_record(&self, record: DeviceRecord) -> ProtocolResult<()> {
        self.device_records.write().insert(record.device_id, record);
        Ok(())
    }

    async fn get_device_record(&self, device_id: i64) -> ProtocolResult<Option<DeviceRecord>> {
        Ok(self.device_records.read().get(&device_id).cloned())
    }

    async fn clear_all(&self) -> ProtocolResult<()> {
        self.session_keys.write().clear();
        self.device_info.write().clear();
        self.device_records.write().clear();
        Ok(())
    }
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl ClientStorage for InMemoryClientStorage {
    fn app_id(&self) -> i64 {
        self.app_id
    }

    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> ProtocolResult<()> {
        self.session_keys.write().insert(session_id, key);
        Ok(())
    }

    async fn get_session_key(&self, session_id: i64) -> ProtocolResult<Option<SessionKey>> {
        Ok(self.session_keys.read().get(&session_id).cloned())
    }

    async fn delete_session_key(&self, session_id: i64) -> ProtocolResult<()> {
        self.session_keys.write().remove(&session_id);
        Ok(())
    }

    async fn store_device_info(&self, device_id: i64, info: DeviceInfo) -> ProtocolResult<()> {
        self.device_info.write().insert(device_id, info);
        Ok(())
    }

    async fn get_device_info(&self, device_id: i64) -> ProtocolResult<Option<DeviceInfo>> {
        Ok(self.device_info.read().get(&device_id).cloned())
    }

    async fn store_device_record(&self, record: DeviceRecord) -> ProtocolResult<()> {
        self.device_records.write().insert(record.device_id, record);
        Ok(())
    }

    async fn get_device_record(&self, device_id: i64) -> ProtocolResult<Option<DeviceRecord>> {
        Ok(self.device_records.read().get(&device_id).cloned())
    }

    async fn clear_all(&self) -> ProtocolResult<()> {
        self.session_keys.write().clear();
        self.device_info.write().clear();
        self.device_records.write().clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_in_memory_storage_session_keys() {
        let storage = InMemoryClientStorage::new();
        let key = SessionKey::new([1u8; 32], i64::MAX);

        // 存储
        storage.store_session_key(1, key.clone()).await.unwrap();

        // 获取
        let retrieved = storage.get_session_key(1).await.unwrap();
        assert!(retrieved.is_some());
        assert_eq!(retrieved.unwrap().symmetric_key, key.symmetric_key);

        // 删除
        storage.delete_session_key(1).await.unwrap();
        let deleted = storage.get_session_key(1).await.unwrap();
        assert!(deleted.is_none());
    }

    #[tokio::test]
    async fn test_in_memory_storage_device_info() {
        let storage = InMemoryClientStorage::new();
        let info = DeviceInfo {
            device_id: 12345,
            device_model: "iPhone 14".to_string(),
            os_version: "17.0".to_string(),
            app_version: "1.0.0".to_string(),
        };

        // 存储
        storage
            .store_device_info(12345, info.clone())
            .await
            .unwrap();

        // 获取
        let retrieved = storage.get_device_info(12345).await.unwrap();
        assert!(retrieved.is_some());
        let retrieved_info = retrieved.unwrap();
        assert_eq!(retrieved_info.device_id, info.device_id);
        assert_eq!(retrieved_info.device_model, info.device_model);
    }
}

#[cfg(test)]
mod property_tests {
    use super::*;
    use proptest::prelude::*;

    /// Strategy for generating random session IDs
    fn arb_session_id() -> impl Strategy<Value = i64> {
        any::<i64>().prop_filter("session_id must be positive", |&id| id > 0)
    }

    /// Strategy for generating random session keys
    fn arb_session_key() -> impl Strategy<Value = SessionKey> {
        (any::<[u8; 32]>(), any::<i64>())
            .prop_map(|(key, expires)| SessionKey::new(key, expires.max(0)))
    }

    proptest! {
        /// **Feature: role-based-refactoring, Property 5: 会话密钥存储一致性**
        /// **Validates: Requirements 2.4**
        ///
        /// For any session key, storing then retrieving should return the same key data.
        #[test]
        fn prop_session_key_storage_consistency(
            session_id in arb_session_id(),
            key in arb_session_key()
        ) {
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                let storage = InMemoryClientStorage::new();

                // 存储密钥
                storage.store_session_key(session_id, key.clone()).await.unwrap();

                // 检索密钥
                let retrieved = storage.get_session_key(session_id).await.unwrap();

                // 验证一致性
                prop_assert!(retrieved.is_some());
                let retrieved_key = retrieved.unwrap();
                prop_assert_eq!(key.symmetric_key, retrieved_key.symmetric_key);
                prop_assert_eq!(key.expires_at, retrieved_key.expires_at);

                Ok(())
            }).unwrap()
        }

        /// Test that deleting a key removes it from storage
        #[test]
        fn prop_session_key_deletion(
            session_id in arb_session_id(),
            key in arb_session_key()
        ) {
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                let storage = InMemoryClientStorage::new();

                // 存储密钥
                storage.store_session_key(session_id, key).await.unwrap();

                // 删除密钥
                storage.delete_session_key(session_id).await.unwrap();

                // 验证已删除
                let retrieved = storage.get_session_key(session_id).await.unwrap();
                prop_assert!(retrieved.is_none());

                Ok(())
            }).unwrap()
        }

        /// Test that different session IDs store independently
        #[test]
        fn prop_session_key_independence(
            session_id1 in arb_session_id(),
            session_id2 in arb_session_id(),
            key1 in arb_session_key(),
            key2 in arb_session_key()
        ) {
            // Ensure different session IDs
            prop_assume!(session_id1 != session_id2);

            tokio::runtime::Runtime::new().unwrap().block_on(async {
                let storage = InMemoryClientStorage::new();

                // 存储两个不同的密钥
                storage.store_session_key(session_id1, key1.clone()).await.unwrap();
                storage.store_session_key(session_id2, key2.clone()).await.unwrap();

                // 检索并验证
                let retrieved1 = storage.get_session_key(session_id1).await.unwrap().unwrap();
                let retrieved2 = storage.get_session_key(session_id2).await.unwrap().unwrap();

                prop_assert_eq!(key1.symmetric_key, retrieved1.symmetric_key);
                prop_assert_eq!(key2.symmetric_key, retrieved2.symmetric_key);

                Ok(())
            }).unwrap()
        }
    }
}
