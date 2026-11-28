//! Cross-Platform Storage Manager
//!
//! This module provides a unified storage interface that abstracts platform-specific
//! storage implementations (rusqlite for native, sqlite-wasm-rs for WASM).
//!
//! Layering (f6 task 2.3): this file holds the feature-independent part — [`StorageConfig`],
//! [`StorageStats`], the [`StorageManager`] trait, [`InMemoryStorageManager`] and, for
//! builds without `im`, [`SdkStorageManager`] over the `storage/` backends (sdk-fork-plan §1:
//! "非 im 下映射到 storage/ 自有实现"). The IM-only parts (im-protocol client storage,
//! legacy message databases and their factory) live in `storage_manager_im.rs` behind `im`;
//! trait methods about messages, IM devices and session keys exist only with `im`.
//!
//! Requirements:
//! - 4.1: Native platforms use rusqlite for local message storage and retrieval
//! - 4.2: WASM platforms use sqlite-wasm-rs for browser-based persistence
//! - 4.5: Provide consistent APIs regardless of underlying storage implementation

use crate::errors::Result;
#[cfg(feature = "im")]
use crate::errors::SdkError;
#[cfg(feature = "im")]
use crate::messaging_client::{ClientDeviceInfo, Message};
use crate::storage::StorageBackend;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[cfg(feature = "im")]
mod js_safe;

/// IM storage managers (im-protocol client storage, legacy message databases).
#[cfg(feature = "im")]
#[path = "storage_manager_im.rs"]
mod im;
#[cfg(feature = "im")]
pub use im::*;

/// Opens and migrates native storage without using the caller's async worker.
#[cfg(all(feature = "im", not(target_arch = "wasm32")))]
pub(crate) async fn create_storage_manager_off_thread(
    config: StorageConfig,
) -> Result<Box<dyn StorageManager>> {
    tokio::task::spawn_blocking(move || create_storage_manager(config))
        .await
        .map_err(|error| {
            crate::errors::SdkError::StorageError(format!("storage open worker failed: {error}"))
        })?
}

/// Storage configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageConfig {
    /// SDK 实例绑定的 app_id（0 表示兼容历史单租户）
    #[serde(default)]
    pub app_id: i64,

    /// Messaging database **file** path for native platforms.
    ///
    /// This is the storage-manager layer, below `SdkConfig`: `SdkClient` fills it with
    /// `StorageLayout::messaging_db_path()` (`D/messaging_storage.db` for `SdkConfig::storage_path
    /// = D`, see [`crate::storage_layout`]). Sidecars (`.im_protocol_client.sqlite`) are derived
    /// from it.
    pub storage_path: Option<String>,

    /// Database name for WASM platforms
    pub database_name: Option<String>,

    /// Enable automatic cleanup of expired data
    pub auto_cleanup: bool,

    /// Cleanup interval in seconds
    pub cleanup_interval_secs: u64,

    /// Runtime preferred backend (optional). When unset, keeps existing auto-selection behavior.
    #[serde(default)]
    pub preferred_backend: Option<StorageBackend>,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            app_id: 0,
            storage_path: Some("./messaging_storage.db".to_string()),
            database_name: Some("mp_messaging".to_string()),
            auto_cleanup: true,
            cleanup_interval_secs: 3600, // 1 hour
            preferred_backend: None,
        }
    }
}

/// Storage statistics
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageStats {
    /// Number of messages stored
    pub message_count: usize,

    /// Number of session keys stored
    pub session_key_count: usize,

    /// Number of device records stored
    pub device_record_count: usize,

    /// Total storage size in bytes (if available)
    pub total_size_bytes: Option<u64>,
}

/// Unified storage manager trait
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait StorageManager: Send + Sync {
    #[cfg(feature = "im")]
    /// Stores a message
    async fn store_message(&self, message: &Message) -> Result<()>;

    #[cfg(feature = "im")]
    /// Loads messages for a user
    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>>;

    #[cfg(feature = "im")]
    /// Stores device information
    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()>;

    #[cfg(feature = "im")]
    /// Loads device information
    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>>;

    /// Stores session data
    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()>;

    /// Loads session data
    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>>;

    /// Deletes session data
    async fn delete_session_data(&self, key: &str) -> Result<()>;

    #[cfg(feature = "im")]
    /// Stores a session key
    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()>;

    #[cfg(feature = "im")]
    /// Gets a session key
    async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>>;

    #[cfg(feature = "im")]
    /// Deletes a session key
    async fn delete_session_key(&self, session_id: i64) -> Result<()>;

    #[cfg(feature = "im")]
    /// Stores a device record
    async fn store_device_record(&self, record: DeviceRecord) -> Result<()>;

    #[cfg(feature = "im")]
    /// Gets a device record
    async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>>;

    /// Gets storage statistics
    async fn get_stats(&self) -> Result<StorageStats>;

    /// Clears all stored data
    async fn clear_all(&self) -> Result<()>;

    /// Performs cleanup of expired data
    async fn cleanup_expired(&self) -> Result<usize>;

    #[cfg(feature = "im")]
    /// Performs cleanup of data older than specified days
    async fn cleanup_older_than(&self, days: u32) -> Result<usize>;

    #[cfg(feature = "im")]
    /// Gets messages older than specified timestamp
    async fn get_messages_older_than(&self, timestamp: i64, limit: usize) -> Result<Vec<Message>>;

    #[cfg(feature = "im")]
    /// Deletes messages by IDs while preserving encryption metadata
    async fn delete_messages_preserving_metadata(&self, message_ids: &[i64]) -> Result<usize>;

    #[cfg(feature = "im")]
    /// Gets conversation message counts
    async fn get_conversation_message_counts(
        &self,
    ) -> Result<std::collections::HashMap<i64, usize>>;

    #[cfg(feature = "im")]
    /// Deletes excess messages from conversations
    async fn cleanup_conversation_excess(
        &self,
        conversation_limits: &std::collections::HashMap<i64, usize>,
    ) -> Result<usize>;
}

/// Unified storage manager trait (WASM version)
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait StorageManager {
    #[cfg(feature = "im")]
    /// Stores a message
    async fn store_message(&self, message: &Message) -> Result<()>;

    #[cfg(feature = "im")]
    /// Loads messages for a user
    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>>;

    #[cfg(feature = "im")]
    /// Stores device information
    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()>;

    #[cfg(feature = "im")]
    /// Loads device information
    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>>;

    /// Stores session data
    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()>;

    /// Loads session data
    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>>;

    /// Deletes session data
    async fn delete_session_data(&self, key: &str) -> Result<()>;

    #[cfg(feature = "im")]
    /// Stores a session key
    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()>;

    #[cfg(feature = "im")]
    /// Gets a session key
    async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>>;

    #[cfg(feature = "im")]
    /// Deletes a session key
    async fn delete_session_key(&self, session_id: i64) -> Result<()>;

    #[cfg(feature = "im")]
    /// Stores a device record
    async fn store_device_record(&self, record: DeviceRecord) -> Result<()>;

    #[cfg(feature = "im")]
    /// Gets a device record
    async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>>;

    /// Gets storage statistics
    async fn get_stats(&self) -> Result<StorageStats>;

    /// Clears all stored data
    async fn clear_all(&self) -> Result<()>;

    /// Performs cleanup of expired data
    async fn cleanup_expired(&self) -> Result<usize>;

    #[cfg(feature = "im")]
    /// Performs cleanup of data older than specified days
    async fn cleanup_older_than(&self, days: u32) -> Result<usize>;

    #[cfg(feature = "im")]
    /// Gets messages older than specified timestamp
    async fn get_messages_older_than(&self, timestamp: i64, limit: usize) -> Result<Vec<Message>>;

    #[cfg(feature = "im")]
    /// Deletes messages by IDs while preserving encryption metadata
    async fn delete_messages_preserving_metadata(&self, message_ids: &[i64]) -> Result<usize>;

    #[cfg(feature = "im")]
    /// Gets conversation message counts
    async fn get_conversation_message_counts(
        &self,
    ) -> Result<std::collections::HashMap<i64, usize>>;

    #[cfg(feature = "im")]
    /// Deletes excess messages from conversations
    async fn cleanup_conversation_excess(
        &self,
        conversation_limits: &std::collections::HashMap<i64, usize>,
    ) -> Result<usize>;
}

/// In-memory storage manager (for testing and fallback)
pub struct InMemoryStorageManager {
    #[cfg(feature = "im")]
    im_storage: Arc<InMemoryClientStorage>,
    #[cfg(feature = "im")]
    messages: Arc<crate::lock::RwLock<Vec<Message>>>,
    #[cfg(feature = "im")]
    device_info: Arc<crate::lock::RwLock<Option<ClientDeviceInfo>>>,
    session_data: Arc<crate::lock::RwLock<std::collections::HashMap<String, Vec<u8>>>>,
    #[allow(dead_code)]
    config: StorageConfig,
}

impl InMemoryStorageManager {
    /// Creates a new in-memory storage manager
    pub fn new(config: StorageConfig) -> Self {
        Self {
            #[cfg(feature = "im")]
            im_storage: Arc::new(InMemoryClientStorage::new()),
            #[cfg(feature = "im")]
            messages: Arc::new(crate::lock::RwLock::new(Vec::new())),
            #[cfg(feature = "im")]
            device_info: Arc::new(crate::lock::RwLock::new(None)),
            session_data: Arc::new(crate::lock::RwLock::new(std::collections::HashMap::new())),
            config,
        }
    }

    /// Gets the underlying im-protocol storage
    #[cfg(feature = "im")]
    pub fn im_storage(&self) -> &Arc<InMemoryClientStorage> {
        &self.im_storage
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl StorageManager for InMemoryStorageManager {
    #[cfg(feature = "im")]
    async fn store_message(&self, message: &Message) -> Result<()> {
        self.messages.write().push(message.clone());
        Ok(())
    }

    #[cfg(feature = "im")]
    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        let messages = self.messages.read();
        let filtered: Vec<Message> = messages
            .iter()
            .filter(|m| m.to_user == user_id || m.from_user == user_id)
            .take(limit)
            .cloned()
            .collect();
        Ok(filtered)
    }

    #[cfg(feature = "im")]
    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        let im_device_info = ImDeviceInfo {
            device_id: device.device_id,
            device_model: device.device_name.clone(),
            os_version: device.platform.clone(),
            app_version: "1.0.0".to_string(),
        };

        self.im_storage
            .store_device_info(device.device_id, im_device_info)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store device info: {}", e)))?;
        *self.device_info.write() = Some(device.clone());
        Ok(())
    }

    #[cfg(feature = "im")]
    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        Ok(self.device_info.read().clone())
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        self.session_data
            .write()
            .insert(key.to_string(), data.to_vec());
        Ok(())
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.session_data.read().get(key).cloned())
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        self.session_data.write().remove(key);
        Ok(())
    }

    #[cfg(feature = "im")]
    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()> {
        self.im_storage
            .store_session_key(session_id, key)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store session key: {}", e)))
    }

    #[cfg(feature = "im")]
    async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>> {
        self.im_storage
            .get_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get session key: {}", e)))
    }

    #[cfg(feature = "im")]
    async fn delete_session_key(&self, session_id: i64) -> Result<()> {
        self.im_storage
            .delete_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to delete session key: {}", e)))
    }

    #[cfg(feature = "im")]
    async fn store_device_record(&self, record: DeviceRecord) -> Result<()> {
        self.im_storage
            .store_device_record(record)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store device record: {}", e)))
    }

    #[cfg(feature = "im")]
    async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>> {
        self.im_storage
            .get_device_record(device_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get device record: {}", e)))
    }

    async fn get_stats(&self) -> Result<StorageStats> {
        Ok(StorageStats {
            #[cfg(feature = "im")]
            message_count: self.messages.read().len(),
            #[cfg(not(feature = "im"))]
            message_count: 0,
            session_key_count: 0,
            device_record_count: 0,
            total_size_bytes: None,
        })
    }

    async fn clear_all(&self) -> Result<()> {
        #[cfg(feature = "im")]
        self.messages.write().clear();
        self.session_data.write().clear();
        Ok(())
    }

    async fn cleanup_expired(&self) -> Result<usize> {
        Ok(0)
    }

    #[cfg(feature = "im")]
    async fn cleanup_older_than(&self, days: u32) -> Result<usize> {
        let cutoff = crate::time::utc_now() - chrono::Duration::days(days as i64);
        let cutoff_timestamp = cutoff.timestamp_millis();

        let mut messages = self.messages.write();
        let initial_count = messages.len();
        messages.retain(|msg| msg.timestamp >= cutoff_timestamp);
        let deleted_count = initial_count - messages.len();

        Ok(deleted_count)
    }

    #[cfg(feature = "im")]
    async fn get_messages_older_than(&self, timestamp: i64, limit: usize) -> Result<Vec<Message>> {
        let messages = self.messages.read();
        let mut older_messages: Vec<Message> = messages
            .iter()
            .filter(|msg| msg.timestamp < timestamp)
            .cloned()
            .collect();

        older_messages.sort_by_key(|msg| msg.timestamp);
        older_messages.truncate(limit);

        Ok(older_messages)
    }

    #[cfg(feature = "im")]
    async fn delete_messages_preserving_metadata(&self, message_ids: &[i64]) -> Result<usize> {
        let mut messages = self.messages.write();
        let initial_count = messages.len();
        messages.retain(|msg| !message_ids.contains(&msg.id));
        let deleted_count = initial_count - messages.len();

        Ok(deleted_count)
    }

    #[cfg(feature = "im")]
    async fn get_conversation_message_counts(
        &self,
    ) -> Result<std::collections::HashMap<i64, usize>> {
        let messages = self.messages.read();
        let mut counts = std::collections::HashMap::new();

        for message in messages.iter() {
            // Create a conversation ID from user IDs
            let conversation_id = if message.from_user < message.to_user {
                message.from_user * 1000000 + message.to_user
            } else {
                message.to_user * 1000000 + message.from_user
            };

            *counts.entry(conversation_id).or_insert(0) += 1;
        }

        Ok(counts)
    }

    #[cfg(feature = "im")]
    async fn cleanup_conversation_excess(
        &self,
        conversation_limits: &std::collections::HashMap<i64, usize>,
    ) -> Result<usize> {
        let mut messages = self.messages.write();
        let initial_count = messages.len();

        // Group messages by conversation
        let mut conversation_messages: std::collections::HashMap<i64, Vec<usize>> =
            std::collections::HashMap::new();

        for (index, message) in messages.iter().enumerate() {
            let conversation_id = if message.from_user < message.to_user {
                message.from_user * 1000000 + message.to_user
            } else {
                message.to_user * 1000000 + message.from_user
            };

            conversation_messages
                .entry(conversation_id)
                .or_insert_with(Vec::new)
                .push(index);
        }

        // Collect indices to remove
        let mut indices_to_remove = Vec::new();

        for (conversation_id, indices) in conversation_messages {
            if let Some(&limit) = conversation_limits.get(&conversation_id) {
                if indices.len() > limit {
                    // Sort by timestamp (oldest first) and mark excess for removal
                    let mut indexed_messages: Vec<(usize, i64)> = indices
                        .iter()
                        .map(|&i| (i, messages[i].timestamp))
                        .collect();
                    indexed_messages.sort_by_key(|(_, timestamp)| *timestamp);

                    // Mark oldest messages for removal
                    let excess_count = indices.len() - limit;
                    for (index, _) in indexed_messages.iter().take(excess_count) {
                        indices_to_remove.push(*index);
                    }
                }
            }
        }

        // Remove messages in reverse order to maintain indices
        indices_to_remove.sort_by(|a, b| b.cmp(a));
        for index in indices_to_remove {
            messages.remove(index);
        }

        let deleted_count = initial_count - messages.len();
        Ok(deleted_count)
    }
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl StorageManager for InMemoryStorageManager {
    #[cfg(feature = "im")]
    async fn store_message(&self, message: &Message) -> Result<()> {
        self.messages.write().push(message.clone());
        Ok(())
    }

    #[cfg(feature = "im")]
    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        let messages = self.messages.read();
        let filtered: Vec<Message> = messages
            .iter()
            .filter(|m| m.to_user == user_id || m.from_user == user_id)
            .take(limit)
            .cloned()
            .collect();
        Ok(filtered)
    }

    #[cfg(feature = "im")]
    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        let im_device_info = ImDeviceInfo {
            device_id: device.device_id,
            device_model: device.device_name.clone(),
            os_version: device.platform.clone(),
            app_version: "1.0.0".to_string(),
        };

        self.im_storage
            .store_device_info(device.device_id, im_device_info)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store device info: {}", e)))?;
        *self.device_info.write() = Some(device.clone());
        Ok(())
    }

    #[cfg(feature = "im")]
    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        Ok(self.device_info.read().clone())
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        self.session_data
            .write()
            .insert(key.to_string(), data.to_vec());
        Ok(())
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.session_data.read().get(key).cloned())
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        self.session_data.write().remove(key);
        Ok(())
    }

    #[cfg(feature = "im")]
    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()> {
        self.im_storage
            .store_session_key(session_id, key)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store session key: {}", e)))
    }

    #[cfg(feature = "im")]
    async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>> {
        self.im_storage
            .get_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get session key: {}", e)))
    }

    #[cfg(feature = "im")]
    async fn delete_session_key(&self, session_id: i64) -> Result<()> {
        self.im_storage
            .delete_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to delete session key: {}", e)))
    }

    #[cfg(feature = "im")]
    async fn store_device_record(&self, record: DeviceRecord) -> Result<()> {
        self.im_storage
            .store_device_record(record)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store device record: {}", e)))
    }

    #[cfg(feature = "im")]
    async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>> {
        self.im_storage
            .get_device_record(device_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get device record: {}", e)))
    }

    async fn get_stats(&self) -> Result<StorageStats> {
        Ok(StorageStats {
            #[cfg(feature = "im")]
            message_count: self.messages.read().len(),
            #[cfg(not(feature = "im"))]
            message_count: 0,
            session_key_count: 0,
            device_record_count: 0,
            total_size_bytes: None,
        })
    }

    async fn clear_all(&self) -> Result<()> {
        #[cfg(feature = "im")]
        self.messages.write().clear();
        self.session_data.write().clear();
        Ok(())
    }

    async fn cleanup_expired(&self) -> Result<usize> {
        Ok(0)
    }

    #[cfg(feature = "im")]
    async fn cleanup_older_than(&self, days: u32) -> Result<usize> {
        let cutoff = crate::time::utc_now() - chrono::Duration::days(days as i64);
        let cutoff_timestamp = cutoff.timestamp_millis();

        let mut messages = self.messages.write();
        let initial_count = messages.len();
        messages.retain(|msg| msg.timestamp >= cutoff_timestamp);
        let deleted_count = initial_count - messages.len();

        Ok(deleted_count)
    }

    #[cfg(feature = "im")]
    async fn get_messages_older_than(&self, timestamp: i64, limit: usize) -> Result<Vec<Message>> {
        let messages = self.messages.read();
        let mut older_messages: Vec<Message> = messages
            .iter()
            .filter(|msg| msg.timestamp < timestamp)
            .cloned()
            .collect();

        older_messages.sort_by_key(|msg| msg.timestamp);
        older_messages.truncate(limit);

        Ok(older_messages)
    }

    #[cfg(feature = "im")]
    async fn delete_messages_preserving_metadata(&self, message_ids: &[i64]) -> Result<usize> {
        let mut messages = self.messages.write();
        let initial_count = messages.len();
        messages.retain(|msg| !message_ids.contains(&msg.id));
        let deleted_count = initial_count - messages.len();

        Ok(deleted_count)
    }

    #[cfg(feature = "im")]
    async fn get_conversation_message_counts(
        &self,
    ) -> Result<std::collections::HashMap<i64, usize>> {
        let messages = self.messages.read();
        let mut counts = std::collections::HashMap::new();

        for message in messages.iter() {
            // Create a conversation ID from user IDs
            let conversation_id = if message.from_user < message.to_user {
                message.from_user * 1000000 + message.to_user
            } else {
                message.to_user * 1000000 + message.from_user
            };

            *counts.entry(conversation_id).or_insert(0) += 1;
        }

        Ok(counts)
    }

    #[cfg(feature = "im")]
    async fn cleanup_conversation_excess(
        &self,
        conversation_limits: &std::collections::HashMap<i64, usize>,
    ) -> Result<usize> {
        let mut messages = self.messages.write();
        let initial_count = messages.len();

        // Group messages by conversation
        let mut conversation_messages: std::collections::HashMap<i64, Vec<usize>> =
            std::collections::HashMap::new();

        for (index, message) in messages.iter().enumerate() {
            let conversation_id = if message.from_user < message.to_user {
                message.from_user * 1000000 + message.to_user
            } else {
                message.to_user * 1000000 + message.from_user
            };

            conversation_messages
                .entry(conversation_id)
                .or_insert_with(Vec::new)
                .push(index);
        }

        // Collect indices to remove
        let mut indices_to_remove = Vec::new();

        for (conversation_id, indices) in conversation_messages {
            if let Some(&limit) = conversation_limits.get(&conversation_id) {
                if indices.len() > limit {
                    // Sort by timestamp (oldest first) and mark excess for removal
                    let mut indexed_messages: Vec<(usize, i64)> = indices
                        .iter()
                        .map(|&i| (i, messages[i].timestamp))
                        .collect();
                    indexed_messages.sort_by_key(|(_, timestamp)| *timestamp);

                    // Mark oldest messages for removal
                    let excess_count = indices.len() - limit;
                    for (index, _) in indexed_messages.iter().take(excess_count) {
                        indices_to_remove.push(*index);
                    }
                }
            }
        }

        // Remove messages in reverse order to maintain indices
        indices_to_remove.sort_by(|a, b| b.cmp(a));
        for index in indices_to_remove {
            messages.remove(index);
        }

        let deleted_count = initial_count - messages.len();
        Ok(deleted_count)
    }
}

/// [`StorageManager`] over a `storage/` backend ([`crate::storage::SdkStorage`]).
///
/// Builds without `im` keep only session data (auth tokens, app KV) and use this adapter;
/// `im` builds keep the upstream message-capable managers from `storage_manager_im.rs`.
#[cfg(not(feature = "im"))]
pub struct SdkStorageManager {
    storage: Arc<dyn crate::storage::SdkStorage>,
}

#[cfg(not(feature = "im"))]
impl SdkStorageManager {
    /// Wraps an existing `storage/` backend.
    pub fn new(storage: Arc<dyn crate::storage::SdkStorage>) -> Self {
        Self { storage }
    }

    /// Returns the wrapped `storage/` backend.
    pub fn storage(&self) -> &Arc<dyn crate::storage::SdkStorage> {
        &self.storage
    }
}

/// Generates the `StorageManager` impl of [`SdkStorageManager`] for the native (`Send`) and
/// wasm (`?Send`) trait variants; both delegate every call to the wrapped backend.
#[cfg(not(feature = "im"))]
macro_rules! impl_sdk_storage_manager {
    ($($async_trait:tt)*) => {
        $($async_trait)*
        impl StorageManager for SdkStorageManager {
            async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
                tracing::debug!(key, len = data.len(), "SdkStorageManager::store_session_data");
                self.storage.store_session_data(key, data).await
            }

            async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
                let loaded = self.storage.load_session_data(key).await;
                tracing::debug!(key, found = matches!(loaded, Ok(Some(_))), "SdkStorageManager::load_session_data");
                loaded
            }

            async fn delete_session_data(&self, key: &str) -> Result<()> {
                tracing::debug!(key, "SdkStorageManager::delete_session_data");
                self.storage.delete_session_data(key).await
            }

            async fn get_stats(&self) -> Result<StorageStats> {
                let stats = self.storage.get_stats().await?;
                Ok(StorageStats {
                    message_count: stats.message_count,
                    session_key_count: stats.session_data_count,
                    device_record_count: stats.device_info_count,
                    total_size_bytes: stats.total_size_bytes,
                })
            }

            async fn clear_all(&self) -> Result<()> {
                tracing::debug!("SdkStorageManager::clear_all");
                self.storage.clear_all().await
            }

            async fn cleanup_expired(&self) -> Result<usize> {
                Ok(0)
            }
        }
    };
}

#[cfg(all(not(feature = "im"), not(target_arch = "wasm32")))]
impl_sdk_storage_manager!(#[async_trait]);
#[cfg(all(not(feature = "im"), target_arch = "wasm32"))]
impl_sdk_storage_manager!(#[async_trait(?Send)]);

/// Opens the native `storage/` backend selected by `config` (non-IM builds).
#[cfg(all(not(feature = "im"), not(target_arch = "wasm32")))]
fn open_native_sdk_storage(
    config: &StorageConfig,
) -> Result<Option<Arc<dyn crate::storage::SdkStorage>>> {
    use crate::storage::{redb_impl::RedbSdkStorage, rusqlite_impl::RusqliteSdkStorage};
    let app_id = config.app_id.max(0);
    match config.preferred_backend.clone() {
        Some(StorageBackend::Memory) => Ok(None),
        Some(StorageBackend::Redb { path }) => Ok(Some(Arc::new(RedbSdkStorage::new_with_app_id(
            &path, app_id,
        )?))),
        Some(StorageBackend::Rusqlite { path }) => Ok(Some(Arc::new(
            RusqliteSdkStorage::open_with_app_id(&path, app_id)?,
        ))),
        None => match config.storage_path.as_deref() {
            Some(path) if path != crate::storage_layout::IN_MEMORY_STORAGE_PATH => Ok(Some(
                Arc::new(RusqliteSdkStorage::open_with_app_id(path, app_id)?),
            )),
            _ => Ok(None),
        },
    }
}

/// Factory function to create the storage manager for the current platform (non-IM builds).
///
/// Uses the `storage/` backend named by `preferred_backend`, else rusqlite at
/// `storage_path`; `Memory`, `":memory:"` or an open failure fall back to
/// [`InMemoryStorageManager`] like the IM factory does.
#[cfg(all(not(feature = "im"), not(target_arch = "wasm32")))]
pub fn create_storage_manager(config: StorageConfig) -> Result<Box<dyn StorageManager>> {
    tracing::debug!(
        app_id = config.app_id,
        backend = ?config.preferred_backend,
        "create_storage_manager (non-im)"
    );
    match open_native_sdk_storage(&config) {
        Ok(Some(storage)) => Ok(Box::new(SdkStorageManager::new(storage))),
        Ok(None) => Ok(Box::new(InMemoryStorageManager::new(config))),
        Err(err) => {
            tracing::warn!(
                "Failed to open SDK storage: {}. Falling back to in-memory storage.",
                err
            );
            Ok(Box::new(InMemoryStorageManager::new(config)))
        }
    }
}

/// Factory function to create the storage manager for WASM (non-IM builds).
///
/// Uses the `storage/` backend named by `preferred_backend`, else IndexedDB named
/// `database_name`; failures fall back to [`InMemoryStorageManager`].
#[cfg(all(not(feature = "im"), target_arch = "wasm32"))]
pub async fn create_storage_manager(config: StorageConfig) -> Result<Box<dyn StorageManager>> {
    tracing::debug!(
        app_id = config.app_id,
        backend = ?config.preferred_backend,
        "create_storage_manager (non-im, wasm)"
    );
    let backend = match config.preferred_backend.clone() {
        Some(backend) => backend,
        None => StorageBackend::IndexedDb {
            database_name: config
                .database_name
                .clone()
                .unwrap_or_else(|| "mp_messaging".to_string()),
        },
    };
    if matches!(backend, StorageBackend::Memory) {
        return Ok(Box::new(InMemoryStorageManager::new(config)));
    }
    match crate::storage::StorageFactory::create_sdk_storage_with_app_id(&backend, config.app_id)
        .await
    {
        Ok(storage) => Ok(Box::new(SdkStorageManager::new(storage))),
        Err(err) => {
            tracing::warn!(
                "Failed to open SDK storage: {}. Falling back to in-memory storage.",
                err
            );
            Ok(Box::new(InMemoryStorageManager::new(config)))
        }
    }
}

#[cfg(all(test, not(feature = "im")))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn should_roundtrip_session_data_when_in_memory_without_im() {
        let manager = InMemoryStorageManager::new(StorageConfig::default());
        manager.store_session_data("k", b"v").await.unwrap();
        assert_eq!(
            manager.load_session_data("k").await.unwrap(),
            Some(b"v".to_vec())
        );
        manager.delete_session_data("k").await.unwrap();
        assert_eq!(manager.load_session_data("k").await.unwrap(), None);
        assert_eq!(manager.get_stats().await.unwrap().message_count, 0);
        manager.store_session_data("k2", b"v").await.unwrap();
        manager.clear_all().await.unwrap();
        assert_eq!(manager.load_session_data("k2").await.unwrap(), None);
        assert_eq!(manager.cleanup_expired().await.unwrap(), 0);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn should_persist_session_data_when_rusqlite_backend_without_im() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db").to_string_lossy().to_string();
        let config = StorageConfig {
            storage_path: Some(path.clone()),
            ..StorageConfig::default()
        };
        {
            let manager = create_storage_manager(config.clone()).unwrap();
            manager
                .store_session_data("auth_token", b"tok")
                .await
                .unwrap();
        }
        let reopened = create_storage_manager(config).unwrap();
        assert_eq!(
            reopened.load_session_data("auth_token").await.unwrap(),
            Some(b"tok".to_vec())
        );
        reopened.clear_all().await.unwrap();
        assert_eq!(
            reopened.load_session_data("auth_token").await.unwrap(),
            None
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn should_use_memory_when_storage_path_is_memory_marker() {
        let config = StorageConfig {
            storage_path: Some(crate::storage_layout::IN_MEMORY_STORAGE_PATH.to_string()),
            ..StorageConfig::default()
        };
        let manager = create_storage_manager(config).unwrap();
        manager.store_session_data("k", b"v").await.unwrap();
        assert_eq!(
            manager.load_session_data("k").await.unwrap(),
            Some(b"v".to_vec())
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn should_use_redb_when_preferred_backend_is_redb() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.redb").to_string_lossy().to_string();
        let config = StorageConfig {
            preferred_backend: Some(StorageBackend::Redb { path }),
            ..StorageConfig::default()
        };
        let manager = create_storage_manager(config).unwrap();
        manager.store_session_data("k", b"v").await.unwrap();
        assert_eq!(
            manager.load_session_data("k").await.unwrap(),
            Some(b"v".to_vec())
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn should_fall_back_to_memory_when_path_cannot_open() {
        let dir = tempfile::tempdir().unwrap();
        // A directory is not a database file: rusqlite fails to open it.
        let config = StorageConfig {
            storage_path: Some(dir.path().to_string_lossy().to_string()),
            ..StorageConfig::default()
        };
        let manager = create_storage_manager(config).unwrap();
        manager.store_session_data("k", b"v").await.unwrap();
        assert_eq!(
            manager.load_session_data("k").await.unwrap(),
            Some(b"v".to_vec())
        );
    }
}
