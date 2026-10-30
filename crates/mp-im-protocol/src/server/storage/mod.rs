//! 服务器存储模块
//!
//! 提供服务器端设备认证存储接口和实现：
//! - ServerStorage trait: 存储接口定义
//! - InMemoryServerStorage: 内存存储实现
//! - RedbServerStorage: Redb持久化存储（native平台）
//! - PostgresServerStorage: PostgreSQL存储（生产环境）

use crate::error::ProtocolResult;
use async_trait::async_trait;

/// 设备存储记录
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeviceRecord {
    /// 设备ID (int64)
    pub device_id: i64,
    /// 对称密钥（32字节）
    pub symmetric_key: Vec<u8>,
    /// 设备信息（可选）
    pub device_info: Option<String>,
    /// 用户ID（登录后设置）
    pub user_id: Option<i64>,
    /// 创建时间戳
    pub created_at: i64,
    /// 过期时间戳
    pub expires_at: i64,
}

/// 随机数记录
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RandomRecord {
    /// 随机数值
    pub value: Vec<u8>,
    /// 关联的设备ID（如果有）
    pub device_id: Option<i64>,
    /// 创建时间戳
    pub created_at: i64,
    /// 过期时间戳
    pub expires_at: i64,
}

/// 服务器存储接口
///
/// 定义了服务器端设备密钥、设备ID和随机数的存储操作
/// 第三方可以实现此trait来支持自定义存储后端
#[async_trait]
pub trait ServerStorage: Send + Sync {
    // ========== 设备ID相关操作 ==========

    /// 检查设备ID是否已存在
    async fn device_id_exists(&self, device_id: i64) -> ProtocolResult<bool>;

    /// 存储设备ID（用于碰撞检测）
    async fn store_device_id(&self, device_id: i64) -> ProtocolResult<()>;

    /// 获取所有已存储的设备ID
    async fn get_all_device_ids(&self) -> ProtocolResult<Vec<i64>>;

    // ========== 设备密钥相关操作 ==========

    /// 存储设备密钥记录
    async fn store_device_record(&self, record: DeviceRecord) -> ProtocolResult<()>;

    /// 获取设备密钥记录
    async fn get_device_record(&self, device_id: i64) -> ProtocolResult<Option<DeviceRecord>>;

    /// 删除设备记录
    async fn delete_device_record(&self, device_id: i64) -> ProtocolResult<()>;

    /// 获取所有设备记录
    async fn get_all_device_records(&self) -> ProtocolResult<Vec<DeviceRecord>>;

    /// 更新设备的用户ID（登录后调用）
    async fn update_device_user_id(&self, device_id: i64, user_id: i64) -> ProtocolResult<bool>;

    // ========== 随机数相关操作 ==========

    /// 存储随机数
    async fn store_random(&self, random_key: &str, record: RandomRecord) -> ProtocolResult<()>;

    /// 获取随机数记录
    async fn get_random(&self, random_key: &str) -> ProtocolResult<Option<RandomRecord>>;

    /// 删除随机数记录
    async fn delete_random(&self, random_key: &str) -> ProtocolResult<()>;

    // ========== 清理操作 ==========

    /// 清理过期的记录（超过expires_at的记录）
    async fn cleanup_expired(&self) -> ProtocolResult<usize>;

    /// 清空所有数据（用于测试）
    async fn clear_all(&self) -> ProtocolResult<()>;

    /// 获取存储统计信息
    async fn get_stats(&self) -> ProtocolResult<StorageStats>;
}

/// 存储统计信息
#[derive(Debug, Clone)]
pub struct StorageStats {
    /// 已存储的设备数量
    pub device_count: usize,
    /// 已存储的随机数数量
    pub random_count: usize,
}

// ============================================================================
// 内存存储实现 - InMemoryServerStorage
// ============================================================================

use crate::lock::RwLock;
use std::collections::HashMap;
use std::sync::Arc;

/// 内存服务器存储实现
///
/// 使用Arc<RwLock<HashMap>>在内存中存储数据
/// 适合单进程测试和简单应用场景
#[derive(Clone)]
pub struct InMemoryServerStorage {
    device_ids: Arc<RwLock<Vec<i64>>>,
    device_records: Arc<RwLock<HashMap<i64, DeviceRecord>>>,
    randoms: Arc<RwLock<HashMap<String, RandomRecord>>>,
}

impl InMemoryServerStorage {
    pub fn new() -> Self {
        Self {
            device_ids: Arc::new(RwLock::new(Vec::new())),
            device_records: Arc::new(RwLock::new(HashMap::new())),
            randoms: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

impl Default for InMemoryServerStorage {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl ServerStorage for InMemoryServerStorage {
    async fn device_id_exists(&self, device_id: i64) -> ProtocolResult<bool> {
        Ok(self.device_ids.read().contains(&device_id))
    }

    async fn store_device_id(&self, device_id: i64) -> ProtocolResult<()> {
        let mut ids = self.device_ids.write();
        if !ids.contains(&device_id) {
            ids.push(device_id);
        }
        Ok(())
    }

    async fn get_all_device_ids(&self) -> ProtocolResult<Vec<i64>> {
        Ok(self.device_ids.read().clone())
    }

    async fn store_device_record(&self, record: DeviceRecord) -> ProtocolResult<()> {
        self.device_records.write().insert(record.device_id, record);
        Ok(())
    }

    async fn get_device_record(&self, device_id: i64) -> ProtocolResult<Option<DeviceRecord>> {
        Ok(self.device_records.read().get(&device_id).cloned())
    }

    async fn delete_device_record(&self, device_id: i64) -> ProtocolResult<()> {
        self.device_records.write().remove(&device_id);
        Ok(())
    }

    async fn get_all_device_records(&self) -> ProtocolResult<Vec<DeviceRecord>> {
        Ok(self.device_records.read().values().cloned().collect())
    }

    async fn update_device_user_id(&self, device_id: i64, user_id: i64) -> ProtocolResult<bool> {
        let mut records = self.device_records.write();
        if let Some(record) = records.get_mut(&device_id) {
            record.user_id = Some(user_id);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn store_random(&self, random_key: &str, record: RandomRecord) -> ProtocolResult<()> {
        self.randoms.write().insert(random_key.to_string(), record);
        Ok(())
    }

    async fn get_random(&self, random_key: &str) -> ProtocolResult<Option<RandomRecord>> {
        Ok(self.randoms.read().get(random_key).cloned())
    }

    async fn delete_random(&self, random_key: &str) -> ProtocolResult<()> {
        self.randoms.write().remove(random_key);
        Ok(())
    }

    async fn cleanup_expired(&self) -> ProtocolResult<usize> {
        let now = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        let mut count = 0;

        // 清理过期的设备记录
        {
            let mut records = self.device_records.write();
            let expired: Vec<i64> = records
                .iter()
                .filter(|(_, r)| r.expires_at < now)
                .map(|(k, _)| *k)
                .collect();
            count += expired.len();
            for key in expired {
                records.remove(&key);
            }
        }

        // 清理过期的随机数
        {
            let mut randoms = self.randoms.write();
            let expired: Vec<String> = randoms
                .iter()
                .filter(|(_, r)| r.expires_at < now)
                .map(|(k, _)| k.clone())
                .collect();
            count += expired.len();
            for key in expired {
                randoms.remove(&key);
            }
        }

        Ok(count)
    }

    async fn clear_all(&self) -> ProtocolResult<()> {
        self.device_ids.write().clear();
        self.device_records.write().clear();
        self.randoms.write().clear();
        Ok(())
    }

    async fn get_stats(&self) -> ProtocolResult<StorageStats> {
        Ok(StorageStats {
            device_count: self.device_records.read().len(),
            random_count: self.randoms.read().len(),
        })
    }
}

// ============================================================================
// Redb 存储实现（条件编译）
// ============================================================================

// ============================================================================
// PostgreSQL 存储实现（条件编译）
// ============================================================================

#[cfg(feature = "server-storage-postgres")]
pub mod postgres_impl;

#[cfg(feature = "server-storage-postgres")]
pub use postgres_impl::PostgresServerStorage;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_in_memory_device_id_operations() {
        let storage = InMemoryServerStorage::new();

        // 测试设备ID不存在
        assert!(!storage.device_id_exists(12345).await.unwrap());

        // 存储设备ID
        storage.store_device_id(12345).await.unwrap();
        assert!(storage.device_id_exists(12345).await.unwrap());

        // 获取所有设备ID
        let ids = storage.get_all_device_ids().await.unwrap();
        assert_eq!(ids.len(), 1);
        assert!(ids.contains(&12345));
    }

    #[tokio::test]
    async fn test_in_memory_device_record_operations() {
        let storage = InMemoryServerStorage::new();

        // 创建设备记录
        let record = DeviceRecord {
            device_id: 12345,
            symmetric_key: vec![1, 2, 3, 4],
            device_info: Some("iPhone 14".to_string()),
            user_id: None,
            created_at: 1000,
            expires_at: 2000,
        };

        // 存储设备记录
        storage.store_device_record(record.clone()).await.unwrap();

        // 检索设备记录
        let retrieved = storage.get_device_record(12345).await.unwrap();
        assert!(retrieved.is_some());
        assert_eq!(retrieved.unwrap().device_id, 12345);

        // 获取所有设备记录
        let records = storage.get_all_device_records().await.unwrap();
        assert_eq!(records.len(), 1);

        // 删除设备记录
        storage.delete_device_record(12345).await.unwrap();
        let deleted = storage.get_device_record(12345).await.unwrap();
        assert!(deleted.is_none());
    }

    #[tokio::test]
    async fn test_in_memory_random_operations() {
        let storage = InMemoryServerStorage::new();

        let random_record = RandomRecord {
            value: vec![5, 6, 7, 8],
            device_id: Some(12345),
            created_at: 1000,
            expires_at: 2000,
        };

        // 存储随机数
        storage
            .store_random("rand1", random_record.clone())
            .await
            .unwrap();

        // 检索随机数
        let retrieved = storage.get_random("rand1").await.unwrap();
        assert!(retrieved.is_some());
        assert_eq!(retrieved.unwrap().value, vec![5, 6, 7, 8]);

        // 删除随机数
        storage.delete_random("rand1").await.unwrap();
        let deleted = storage.get_random("rand1").await.unwrap();
        assert!(deleted.is_none());
    }

    #[tokio::test]
    async fn test_in_memory_cleanup_expired() {
        let storage = InMemoryServerStorage::new();
        let now = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        // 创建未过期的记录
        let record1 = DeviceRecord {
            device_id: 12345,
            symmetric_key: vec![1, 2, 3],
            device_info: None,
            user_id: None,
            created_at: now - 100,
            expires_at: now + 1000, // 未过期
        };

        // 创建已过期的记录
        let record2 = DeviceRecord {
            device_id: 67890,
            symmetric_key: vec![4, 5, 6],
            device_info: None,
            user_id: None,
            created_at: now - 2000,
            expires_at: now - 100, // 已过期
        };

        storage.store_device_record(record1).await.unwrap();
        storage.store_device_record(record2).await.unwrap();

        // 清理过期记录
        let cleaned = storage.cleanup_expired().await.unwrap();
        assert_eq!(cleaned, 1); // 应该清理1个过期记录

        // 验证只剩下未过期的记录
        let remaining = storage.get_all_device_records().await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].device_id, 12345);
    }

    #[tokio::test]
    async fn test_in_memory_storage_stats() {
        let storage = InMemoryServerStorage::new();

        // 添加一些记录
        storage.store_device_id(12345).await.unwrap();
        storage.store_device_id(67890).await.unwrap();

        let record = DeviceRecord {
            device_id: 12345,
            symmetric_key: vec![1, 2],
            device_info: None,
            user_id: None,
            created_at: 0,
            expires_at: 1000,
        };
        storage.store_device_record(record).await.unwrap();

        let random_record = RandomRecord {
            value: vec![3, 4],
            device_id: None,
            created_at: 0,
            expires_at: 1000,
        };
        storage.store_random("r1", random_record).await.unwrap();

        // 获取统计信息
        let stats = storage.get_stats().await.unwrap();
        assert_eq!(stats.device_count, 1); // 设备记录数
        assert_eq!(stats.random_count, 1); // 随机数记录数
    }

    #[tokio::test]
    async fn test_in_memory_clear_all() {
        let storage = InMemoryServerStorage::new();

        // 添加数据
        storage.store_device_id(12345).await.unwrap();
        let record = DeviceRecord {
            device_id: 12345,
            symmetric_key: vec![1],
            device_info: None,
            user_id: None,
            created_at: 0,
            expires_at: 1000,
        };
        storage.store_device_record(record).await.unwrap();

        // 清空
        storage.clear_all().await.unwrap();

        // 验证已清空
        let ids = storage.get_all_device_ids().await.unwrap();
        assert_eq!(ids.len(), 0);
        let records = storage.get_all_device_records().await.unwrap();
        assert_eq!(records.len(), 0);
    }
}
