//! Unified Storage Manager
//!
//! 统一管理SDK、im-protocol和uk-sdk-crypto三层存储

use super::backend::StorageBackend;
use super::factory::StorageFactory;
use super::traits::SdkStorage;
use crate::errors::Result;
#[cfg(all(feature = "im", not(target_arch = "wasm32")))]
use crate::errors::SdkError;
use std::sync::Arc;

/// 统一存储管理器
///
/// 协调三个独立的存储系统：
/// - SDK存储：消息、设备信息、会话数据
/// - im-protocol存储：会话密钥、设备记录（可选）
/// - uk-sdk-crypto存储：E2EE密钥、会话（可选）
pub struct UnifiedStorageManager {
    /// SDK自身数据存储
    sdk_storage: Arc<dyn SdkStorage>,

    /// im-protocol存储（可选）
    #[cfg(all(feature = "im", not(target_arch = "wasm32")))]
    im_storage: Option<Arc<dyn im_protocol::client::storage::ClientStorage>>,
}

impl UnifiedStorageManager {
    /// 创建新的统一存储管理器（仅SDK存储）
    pub fn new(sdk_storage: Arc<dyn SdkStorage>) -> Self {
        Self {
            sdk_storage,
            #[cfg(all(feature = "im", not(target_arch = "wasm32")))]
            im_storage: None,
        }
    }

    /// 从StorageBackend创建管理器
    pub async fn from_backend(backend: StorageBackend) -> Result<Self> {
        let sdk_storage = StorageFactory::create_sdk_storage(&backend).await?;
        Ok(Self::new(sdk_storage))
    }

    /// 从StorageBackend创建管理器（显式 app_id）
    pub async fn from_backend_with_app_id(backend: StorageBackend, app_id: i64) -> Result<Self> {
        let sdk_storage = StorageFactory::create_sdk_storage_with_app_id(&backend, app_id).await?;
        Ok(Self::new(sdk_storage))
    }

    /// 创建带im-protocol存储的管理器
    #[cfg(all(feature = "im", not(target_arch = "wasm32")))]
    pub fn with_im_storage(
        sdk_storage: Arc<dyn SdkStorage>,
        im_storage: Arc<dyn im_protocol::client::storage::ClientStorage>,
    ) -> Self {
        Self {
            sdk_storage,
            im_storage: Some(im_storage),
        }
    }

    /// 获取SDK存储
    pub fn sdk(&self) -> &Arc<dyn SdkStorage> {
        &self.sdk_storage
    }

    /// 获取im-protocol存储
    #[cfg(all(feature = "im", not(target_arch = "wasm32")))]
    pub fn im_protocol(&self) -> Option<&Arc<dyn im_protocol::client::storage::ClientStorage>> {
        self.im_storage.as_ref()
    }

    /// 清空所有存储
    pub async fn clear_all(&self) -> Result<()> {
        self.sdk_storage.clear_all().await?;

        #[cfg(all(feature = "im", not(target_arch = "wasm32")))]
        if let Some(im_storage) = &self.im_storage {
            im_storage.clear_all().await.map_err(|err| {
                SdkError::StorageError(format!("clear im-protocol storage: {err}"))
            })?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::MemorySdkStorage;

    #[tokio::test]
    async fn test_unified_manager_creation() {
        let sdk_storage = Arc::new(MemorySdkStorage::new());
        let manager = UnifiedStorageManager::new(sdk_storage);

        assert!(manager.sdk().get_stats().await.is_ok());
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_unified_manager_clear_all() {
        let sdk_storage = Arc::new(MemorySdkStorage::new());
        let manager = UnifiedStorageManager::new(sdk_storage);

        // 添加一些数据
        let msg = crate::messaging_client::Message {
            id: 1,
            from_user: 100,
            to_user: 200,
            content: "test".to_string(),
            timestamp: 0,
            message_type: 1,
            is_read: false,
        };
        manager.sdk().store_message(&msg).await.unwrap();

        // 清空
        manager.clear_all().await.unwrap();

        // 验证已清空
        let stats = manager.sdk().get_stats().await.unwrap();
        assert_eq!(stats.message_count, 0);
    }

    #[tokio::test]
    async fn test_from_backend() {
        let backend = StorageBackend::Memory;
        let manager = UnifiedStorageManager::from_backend(backend).await;
        assert!(manager.is_ok());

        let manager = manager.unwrap();
        let stats = manager.sdk().get_stats().await.unwrap();
        assert_eq!(stats.message_count, 0);
    }

    #[cfg(all(feature = "im", not(target_arch = "wasm32")))]
    #[tokio::test]
    async fn test_unified_manager_clear_all_with_im_storage() {
        use im_protocol::client::storage::{ClientStorage, InMemoryClientStorage, SessionKey};

        let sdk_storage = Arc::new(MemorySdkStorage::new());
        let im_storage = Arc::new(InMemoryClientStorage::new());
        im_storage
            .store_session_key(7, SessionKey::new([9u8; 32], i64::MAX))
            .await
            .expect("store im session key");

        let manager = UnifiedStorageManager::with_im_storage(sdk_storage, im_storage.clone());
        manager.clear_all().await.expect("clear all storages");

        let session = im_storage
            .get_session_key(7)
            .await
            .expect("read session after clear");
        assert!(session.is_none());
    }
}
