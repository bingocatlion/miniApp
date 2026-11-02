//! SDK storage trait definitions for Native and WASM platforms

use crate::errors::Result;
#[cfg(feature = "im")]
use crate::messaging_client::{ClientDeviceInfo, Message};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// Storage statistics
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SdkStorageStats {
    pub message_count: usize,
    pub device_info_count: usize,
    pub session_data_count: usize,
    pub total_size_bytes: Option<u64>,
}

/// SDK core data storage trait (Native platform with Send + Sync)
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait SdkStorage: Send + Sync {
    fn app_id(&self) -> i64;

    #[cfg(feature = "im")]
    async fn store_message(&self, message: &Message) -> Result<()>;
    #[cfg(feature = "im")]
    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>>;
    #[cfg(feature = "im")]
    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()>;
    #[cfg(feature = "im")]
    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>>;
    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()>;
    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>>;
    async fn delete_session_data(&self, key: &str) -> Result<()>;
    async fn get_stats(&self) -> Result<SdkStorageStats>;
    async fn clear_all(&self) -> Result<()>;
}

/// SDK core data storage trait (WASM platform without Send)
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait SdkStorage {
    fn app_id(&self) -> i64;

    #[cfg(feature = "im")]
    async fn store_message(&self, message: &Message) -> Result<()>;
    #[cfg(feature = "im")]
    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>>;
    #[cfg(feature = "im")]
    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()>;
    #[cfg(feature = "im")]
    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>>;
    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()>;
    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>>;
    async fn delete_session_data(&self, key: &str) -> Result<()>;
    async fn get_stats(&self) -> Result<SdkStorageStats>;
    async fn clear_all(&self) -> Result<()>;
}
