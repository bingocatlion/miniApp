//! In-memory storage implementation (cross-platform, for testing)

use super::traits::{SdkStorage, SdkStorageStats};
use crate::errors::Result;
use crate::messaging_client::{ClientDeviceInfo, Message};
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

pub struct MemorySdkStorage {
    app_id: i64,
    messages: Arc<RwLock<HashMap<(i64, i64), Message>>>,
    device_info: Arc<RwLock<HashMap<i64, ClientDeviceInfo>>>,
    session_data: Arc<RwLock<HashMap<(i64, String), Vec<u8>>>>,
}

impl MemorySdkStorage {
    pub fn new() -> Self {
        Self::new_with_app_id(0)
    }

    pub fn new_with_app_id(app_id: i64) -> Self {
        Self {
            app_id: app_id.max(0),
            messages: Arc::new(RwLock::new(HashMap::new())),
            device_info: Arc::new(RwLock::new(HashMap::new())),
            session_data: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl SdkStorage for MemorySdkStorage {
    fn app_id(&self) -> i64 {
        self.app_id
    }

    async fn store_message(&self, message: &Message) -> Result<()> {
        self.messages
            .write()
            .unwrap()
            .insert((self.app_id, message.id), message.clone());
        Ok(())
    }

    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        let messages = self.messages.read().unwrap();
        let mut result: Vec<Message> = messages
            .iter()
            .filter(|((app_id, _), message)| {
                *app_id == self.app_id
                    && (message.from_user == user_id || message.to_user == user_id)
            })
            .map(|(_, message)| message.clone())
            .collect();
        result.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        result.truncate(limit);
        Ok(result)
    }

    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        self.device_info
            .write()
            .unwrap()
            .insert(self.app_id, device.clone());
        Ok(())
    }

    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        Ok(self.device_info.read().unwrap().get(&self.app_id).cloned())
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        self.session_data
            .write()
            .unwrap()
            .insert((self.app_id, key.to_string()), data.to_vec());
        Ok(())
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .session_data
            .read()
            .unwrap()
            .get(&(self.app_id, key.to_string()))
            .cloned())
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        self.session_data
            .write()
            .unwrap()
            .remove(&(self.app_id, key.to_string()));
        Ok(())
    }

    async fn get_stats(&self) -> Result<SdkStorageStats> {
        let message_count = self
            .messages
            .read()
            .unwrap()
            .keys()
            .filter(|(app_id, _)| *app_id == self.app_id)
            .count();
        let device_info_count =
            usize::from(self.device_info.read().unwrap().contains_key(&self.app_id));
        let session_data_count = self
            .session_data
            .read()
            .unwrap()
            .keys()
            .filter(|(app_id, _)| *app_id == self.app_id)
            .count();

        Ok(SdkStorageStats {
            message_count,
            device_info_count,
            session_data_count,
            total_size_bytes: None,
        })
    }

    async fn clear_all(&self) -> Result<()> {
        self.messages
            .write()
            .unwrap()
            .retain(|(app_id, _), _| *app_id != self.app_id);
        self.device_info.write().unwrap().remove(&self.app_id);
        self.session_data
            .write()
            .unwrap()
            .retain(|(app_id, _), _| *app_id != self.app_id);
        Ok(())
    }
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl SdkStorage for MemorySdkStorage {
    fn app_id(&self) -> i64 {
        self.app_id
    }

    async fn store_message(&self, message: &Message) -> Result<()> {
        self.messages
            .write()
            .unwrap()
            .insert((self.app_id, message.id), message.clone());
        Ok(())
    }

    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        let messages = self.messages.read().unwrap();
        let mut result: Vec<Message> = messages
            .iter()
            .filter(|((app_id, _), message)| {
                *app_id == self.app_id
                    && (message.from_user == user_id || message.to_user == user_id)
            })
            .map(|(_, message)| message.clone())
            .collect();
        result.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        result.truncate(limit);
        Ok(result)
    }

    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        self.device_info
            .write()
            .unwrap()
            .insert(self.app_id, device.clone());
        Ok(())
    }

    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        Ok(self.device_info.read().unwrap().get(&self.app_id).cloned())
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        self.session_data
            .write()
            .unwrap()
            .insert((self.app_id, key.to_string()), data.to_vec());
        Ok(())
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .session_data
            .read()
            .unwrap()
            .get(&(self.app_id, key.to_string()))
            .cloned())
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        self.session_data
            .write()
            .unwrap()
            .remove(&(self.app_id, key.to_string()));
        Ok(())
    }

    async fn get_stats(&self) -> Result<SdkStorageStats> {
        let message_count = self
            .messages
            .read()
            .unwrap()
            .keys()
            .filter(|(app_id, _)| *app_id == self.app_id)
            .count();
        let device_info_count =
            usize::from(self.device_info.read().unwrap().contains_key(&self.app_id));
        let session_data_count = self
            .session_data
            .read()
            .unwrap()
            .keys()
            .filter(|(app_id, _)| *app_id == self.app_id)
            .count();

        Ok(SdkStorageStats {
            message_count,
            device_info_count,
            session_data_count,
            total_size_bytes: None,
        })
    }

    async fn clear_all(&self) -> Result<()> {
        self.messages
            .write()
            .unwrap()
            .retain(|(app_id, _), _| *app_id != self.app_id);
        self.device_info.write().unwrap().remove(&self.app_id);
        self.session_data
            .write()
            .unwrap()
            .retain(|(app_id, _), _| *app_id != self.app_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_message(id: i64, from: i64, to: i64) -> Message {
        Message {
            id,
            from_user: from,
            to_user: to,
            content: format!("Test message {}", id),
            timestamp: chrono::Utc::now().timestamp(),
            message_type: 1,
            is_read: false,
        }
    }

    fn create_test_device() -> ClientDeviceInfo {
        ClientDeviceInfo {
            device_id: 123,
            user_id: 456,
            device_name: "Test Device".to_string(),
            platform: "test".to_string(),
            is_active: true,
            last_seen: chrono::Utc::now().timestamp(),
        }
    }

    #[tokio::test]
    async fn test_store_and_load_messages() {
        let storage = MemorySdkStorage::new();
        let msg1 = create_test_message(1, 100, 200);
        let msg2 = create_test_message(2, 100, 300);
        let msg3 = create_test_message(3, 200, 100);

        storage.store_message(&msg1).await.unwrap();
        storage.store_message(&msg2).await.unwrap();
        storage.store_message(&msg3).await.unwrap();

        let messages = storage.load_messages(100, 10).await.unwrap();
        assert_eq!(messages.len(), 3);
    }

    #[tokio::test]
    async fn test_store_and_load_device_info() {
        let storage = MemorySdkStorage::new();
        let device = create_test_device();

        storage.store_device_info(&device).await.unwrap();
        let loaded = storage.load_device_info().await.unwrap();

        assert!(loaded.is_some());
        assert_eq!(loaded.unwrap().device_id, 123);
    }

    #[tokio::test]
    async fn test_session_data() {
        let storage = MemorySdkStorage::new();
        let data = b"test session data";

        storage.store_session_data("key1", data).await.unwrap();
        let loaded = storage.load_session_data("key1").await.unwrap();

        assert!(loaded.is_some());
        assert_eq!(loaded.unwrap(), data);

        storage.delete_session_data("key1").await.unwrap();
        let deleted = storage.load_session_data("key1").await.unwrap();
        assert!(deleted.is_none());
    }

    #[tokio::test]
    async fn test_get_stats() {
        let storage = MemorySdkStorage::new();
        let msg = create_test_message(1, 100, 200);
        let device = create_test_device();

        storage.store_message(&msg).await.unwrap();
        storage.store_device_info(&device).await.unwrap();
        storage.store_session_data("key1", b"data").await.unwrap();

        let stats = storage.get_stats().await.unwrap();
        assert_eq!(stats.message_count, 1);
        assert_eq!(stats.device_info_count, 1);
        assert_eq!(stats.session_data_count, 1);
    }

    #[tokio::test]
    async fn test_clear_all() {
        let storage = MemorySdkStorage::new();
        let msg = create_test_message(1, 100, 200);
        let device = create_test_device();

        storage.store_message(&msg).await.unwrap();
        storage.store_device_info(&device).await.unwrap();
        storage.store_session_data("key1", b"data").await.unwrap();

        storage.clear_all().await.unwrap();

        let stats = storage.get_stats().await.unwrap();
        assert_eq!(stats.message_count, 0);
        assert_eq!(stats.device_info_count, 0);
        assert_eq!(stats.session_data_count, 0);
    }
}
