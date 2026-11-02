//! Cross-Platform Storage Manager
//!
//! This module provides a unified storage interface that abstracts platform-specific
//! storage implementations (rusqlite for native, sqlite-wasm-rs for WASM).
//!
//! Requirements:
//! - 4.1: Native platforms use rusqlite for local message storage and retrieval
//! - 4.2: WASM platforms use sqlite-wasm-rs for browser-based persistence
//! - 4.5: Provide consistent APIs regardless of underlying storage implementation

use crate::errors::{Result, SdkError};
use crate::messaging_client::{ClientDeviceInfo, Message};
use crate::storage::StorageBackend;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
#[cfg(any(
    all(feature = "client-storage-redb", not(target_arch = "wasm32")),
    all(feature = "client-storage-indexeddb", target_arch = "wasm32")
))]
use std::collections::HashMap;
use std::sync::Arc;

// Re-export im-protocol storage types
pub use im_protocol::client::storage::{
    ClientStorage as ImProtocolClientStorage, DeviceInfo as ImDeviceInfo, DeviceRecord,
    InMemoryClientStorage, SessionKey,
};

mod js_safe;

#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
pub use im_protocol::client::storage::RedbClientStorage;

#[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
pub use im_protocol::client::storage::IndexedDbClientStorage;

#[cfg(all(feature = "client-storage-sqlite", not(target_arch = "wasm32")))]
pub use im_protocol::client::storage::SqliteClientStorage;

#[cfg(all(feature = "client-storage-sqlite-wasm", target_arch = "wasm32"))]
pub use im_protocol::client::storage::SqliteWasmClientStorage;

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

#[cfg(all(feature = "client-storage-sqlite", not(target_arch = "wasm32")))]
fn derive_im_storage_path(storage_path: &str) -> String {
    crate::storage_layout::sidecar_path(
        storage_path,
        crate::storage_layout::IM_PROTOCOL_SQLITE_SUFFIX,
    )
}

#[cfg(all(feature = "client-storage-sqlite-wasm", target_arch = "wasm32"))]
fn derive_im_database_name(database_name: &str) -> String {
    format!("{}_im_protocol_client", database_name)
}

#[cfg(any(
    test,
    all(feature = "client-storage-redb", not(target_arch = "wasm32")),
    all(feature = "client-storage-indexeddb", target_arch = "wasm32")
))]
const SDK_DEVICE_INFO_RECORD_ID: i64 = i64::MIN + 7;

#[cfg(any(
    test,
    all(feature = "client-storage-redb", not(target_arch = "wasm32")),
    all(feature = "client-storage-indexeddb", target_arch = "wasm32")
))]
const SDK_SESSION_DATA_HASH_MIX: i64 = -7046029254386353131;

#[cfg(any(
    test,
    all(feature = "client-storage-redb", not(target_arch = "wasm32")),
    all(feature = "client-storage-indexeddb", target_arch = "wasm32")
))]
fn derive_session_id_from_key(key: &str) -> i64 {
    key.as_bytes()
        .iter()
        .fold(0i64, |acc, &b| acc.wrapping_mul(31).wrapping_add(b as i64))
}

#[cfg(any(
    test,
    all(feature = "client-storage-redb", not(target_arch = "wasm32")),
    all(feature = "client-storage-indexeddb", target_arch = "wasm32")
))]
fn derive_session_data_record_id(key: &str) -> i64 {
    let mut record_id =
        derive_session_id_from_key(key).wrapping_mul(SDK_SESSION_DATA_HASH_MIX) | i64::MIN;
    if record_id == SDK_DEVICE_INFO_RECORD_ID {
        record_id = record_id.wrapping_add(1);
    }
    record_id
}

#[cfg(any(
    all(feature = "client-storage-redb", not(target_arch = "wasm32")),
    all(feature = "client-storage-indexeddb", target_arch = "wasm32")
))]
fn encode_session_data_payload(data: &[u8]) -> Result<String> {
    serde_json::to_string(data).map_err(|e| {
        SdkError::InternalError(format!(
            "Failed to serialize persisted session payload as JSON bytes: {}",
            e
        ))
    })
}

#[cfg(any(
    all(feature = "client-storage-redb", not(target_arch = "wasm32")),
    all(feature = "client-storage-indexeddb", target_arch = "wasm32")
))]
fn decode_session_data_payload(encoded: &str) -> Result<Vec<u8>> {
    serde_json::from_str(encoded).map_err(|e| {
        SdkError::InternalError(format!(
            "Failed to deserialize persisted session payload from JSON bytes: {}",
            e
        ))
    })
}

#[cfg(any(
    all(feature = "client-storage-redb", not(target_arch = "wasm32")),
    all(feature = "client-storage-indexeddb", target_arch = "wasm32")
))]
fn derive_synthetic_session_key(data: &[u8]) -> SessionKey {
    let mut key_bytes = [0u8; 32];
    let copy_len = data.len().min(key_bytes.len());
    key_bytes[..copy_len].copy_from_slice(&data[..copy_len]);
    SessionKey::new(key_bytes, i64::MAX)
}

#[cfg(any(
    all(feature = "client-storage-redb", not(target_arch = "wasm32")),
    all(feature = "client-storage-indexeddb", target_arch = "wasm32")
))]
fn conversation_id_for_message(message: &Message) -> i64 {
    if message.from_user < message.to_user {
        message.from_user * 1_000_000 + message.to_user
    } else {
        message.to_user * 1_000_000 + message.from_user
    }
}

#[cfg(any(
    all(feature = "client-storage-redb", not(target_arch = "wasm32")),
    all(feature = "client-storage-indexeddb", target_arch = "wasm32")
))]
fn extract_cached_messages(cache: &HashMap<String, Vec<u8>>) -> Vec<(String, Message)> {
    cache
        .iter()
        .filter(|(key, _)| key.starts_with("message_"))
        .filter_map(|(key, bytes)| {
            serde_json::from_slice::<Message>(bytes)
                .ok()
                .map(|message| (key.clone(), message))
        })
        .collect()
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
    /// Stores a message
    async fn store_message(&self, message: &Message) -> Result<()>;

    /// Loads messages for a user
    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>>;

    /// Stores device information
    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()>;

    /// Loads device information
    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>>;

    /// Stores session data
    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()>;

    /// Loads session data
    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>>;

    /// Deletes session data
    async fn delete_session_data(&self, key: &str) -> Result<()>;

    /// Stores a session key
    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()>;

    /// Gets a session key
    async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>>;

    /// Deletes a session key
    async fn delete_session_key(&self, session_id: i64) -> Result<()>;

    /// Stores a device record
    async fn store_device_record(&self, record: DeviceRecord) -> Result<()>;

    /// Gets a device record
    async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>>;

    /// Gets storage statistics
    async fn get_stats(&self) -> Result<StorageStats>;

    /// Clears all stored data
    async fn clear_all(&self) -> Result<()>;

    /// Performs cleanup of expired data
    async fn cleanup_expired(&self) -> Result<usize>;

    /// Performs cleanup of data older than specified days
    async fn cleanup_older_than(&self, days: u32) -> Result<usize>;

    /// Gets messages older than specified timestamp
    async fn get_messages_older_than(&self, timestamp: i64, limit: usize) -> Result<Vec<Message>>;

    /// Deletes messages by IDs while preserving encryption metadata
    async fn delete_messages_preserving_metadata(&self, message_ids: &[i64]) -> Result<usize>;

    /// Gets conversation message counts
    async fn get_conversation_message_counts(
        &self,
    ) -> Result<std::collections::HashMap<i64, usize>>;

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
    /// Stores a message
    async fn store_message(&self, message: &Message) -> Result<()>;

    /// Loads messages for a user
    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>>;

    /// Stores device information
    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()>;

    /// Loads device information
    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>>;

    /// Stores session data
    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()>;

    /// Loads session data
    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>>;

    /// Deletes session data
    async fn delete_session_data(&self, key: &str) -> Result<()>;

    /// Stores a session key
    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()>;

    /// Gets a session key
    async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>>;

    /// Deletes a session key
    async fn delete_session_key(&self, session_id: i64) -> Result<()>;

    /// Stores a device record
    async fn store_device_record(&self, record: DeviceRecord) -> Result<()>;

    /// Gets a device record
    async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>>;

    /// Gets storage statistics
    async fn get_stats(&self) -> Result<StorageStats>;

    /// Clears all stored data
    async fn clear_all(&self) -> Result<()>;

    /// Performs cleanup of expired data
    async fn cleanup_expired(&self) -> Result<usize>;

    /// Performs cleanup of data older than specified days
    async fn cleanup_older_than(&self, days: u32) -> Result<usize>;

    /// Gets messages older than specified timestamp
    async fn get_messages_older_than(&self, timestamp: i64, limit: usize) -> Result<Vec<Message>>;

    /// Deletes messages by IDs while preserving encryption metadata
    async fn delete_messages_preserving_metadata(&self, message_ids: &[i64]) -> Result<usize>;

    /// Gets conversation message counts
    async fn get_conversation_message_counts(
        &self,
    ) -> Result<std::collections::HashMap<i64, usize>>;

    /// Deletes excess messages from conversations
    async fn cleanup_conversation_excess(
        &self,
        conversation_limits: &std::collections::HashMap<i64, usize>,
    ) -> Result<usize>;
}

/// Native storage manager implementation using Redb
#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
pub struct NativeStorageManager {
    im_storage: Arc<RedbClientStorage>,
    device_info_cache: Arc<crate::lock::RwLock<Option<ClientDeviceInfo>>>,
    session_data_cache: Arc<crate::lock::RwLock<HashMap<String, Vec<u8>>>>,
    _config: StorageConfig,
}

/// Native storage manager implementation using Rusqlite
#[cfg(not(target_arch = "wasm32"))]
pub struct RusqliteStorageManager {
    storage: Arc<crate::storage_legacy::RusqliteStorage>,
    #[allow(dead_code)]
    config: StorageConfig,
}

/// Native storage manager implementation using im-protocol SQLite backend
#[cfg(all(feature = "client-storage-sqlite", not(target_arch = "wasm32")))]
pub struct NativeSqliteClientStorageManager {
    im_storage: Arc<SqliteClientStorage>,
    storage: Arc<crate::storage_legacy::RusqliteStorage>,
    _config: StorageConfig,
}

#[cfg(not(target_arch = "wasm32"))]
impl RusqliteStorageManager {
    /// Creates a new rusqlite storage manager
    pub fn new(config: StorageConfig) -> Result<Self> {
        let storage_path = config
            .storage_path
            .as_deref()
            .unwrap_or("./messaging_storage.db");

        let storage = crate::storage_legacy::RusqliteStorage::new(storage_path)?;

        Ok(Self {
            storage: Arc::new(storage),
            config,
        })
    }

    /// Gets the underlying rusqlite storage
    pub fn storage(&self) -> &Arc<crate::storage_legacy::RusqliteStorage> {
        &self.storage
    }

    pub async fn store_message(&self, message: &Message) -> Result<()> {
        <Self as StorageManager>::store_message(self, message).await
    }

    pub async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        <Self as StorageManager>::load_messages(self, user_id, limit).await
    }

    pub async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        <Self as StorageManager>::store_device_info(self, device).await
    }

    pub async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        <Self as StorageManager>::load_device_info(self).await
    }

    pub async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        <Self as StorageManager>::store_session_data(self, key, data).await
    }

    pub async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        <Self as StorageManager>::load_session_data(self, key).await
    }

    pub async fn delete_session_data(&self, key: &str) -> Result<()> {
        <Self as StorageManager>::delete_session_data(self, key).await
    }

    pub async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()> {
        <Self as StorageManager>::store_session_key(self, session_id, key).await
    }

    pub async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>> {
        <Self as StorageManager>::get_session_key(self, session_id).await
    }

    pub async fn delete_session_key(&self, session_id: i64) -> Result<()> {
        <Self as StorageManager>::delete_session_key(self, session_id).await
    }

    pub async fn store_device_record(&self, record: DeviceRecord) -> Result<()> {
        <Self as StorageManager>::store_device_record(self, record).await
    }

    pub async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>> {
        <Self as StorageManager>::get_device_record(self, device_id).await
    }

    pub async fn get_stats(&self) -> Result<StorageStats> {
        <Self as StorageManager>::get_stats(self).await
    }

    pub async fn clear_all(&self) -> Result<()> {
        <Self as StorageManager>::clear_all(self).await
    }

    pub async fn cleanup_expired(&self) -> Result<usize> {
        <Self as StorageManager>::cleanup_expired(self).await
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl StorageManager for RusqliteStorageManager {
    async fn store_message(&self, message: &Message) -> Result<()> {
        self.storage.store_message(message).await
    }

    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        self.storage.load_messages(user_id, limit).await
    }

    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        self.storage.store_device_info(device).await
    }

    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        self.storage.load_device_info().await
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        self.storage.store_session_data(key, data).await
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.storage.load_session_data(key).await
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        self.storage.delete_session_data(key).await
    }

    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()> {
        self.storage.store_session_key(session_id, key).await
    }

    async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>> {
        self.storage.get_session_key(session_id).await
    }

    async fn delete_session_key(&self, session_id: i64) -> Result<()> {
        self.storage.delete_session_key(session_id).await
    }

    async fn store_device_record(&self, record: DeviceRecord) -> Result<()> {
        self.storage.store_device_record(record).await
    }

    async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>> {
        self.storage.get_device_record(device_id).await
    }

    async fn get_stats(&self) -> Result<StorageStats> {
        self.storage.get_stats().await
    }

    async fn clear_all(&self) -> Result<()> {
        self.storage.clear_all().await
    }

    async fn cleanup_expired(&self) -> Result<usize> {
        self.storage.cleanup_expired().await
    }

    async fn cleanup_older_than(&self, days: u32) -> Result<usize> {
        self.storage.cleanup_older_than(days).await
    }

    async fn get_messages_older_than(&self, timestamp: i64, limit: usize) -> Result<Vec<Message>> {
        self.storage.get_messages_older_than(timestamp, limit).await
    }

    async fn delete_messages_preserving_metadata(&self, message_ids: &[i64]) -> Result<usize> {
        self.storage
            .delete_messages_preserving_metadata(message_ids)
            .await
    }

    async fn get_conversation_message_counts(
        &self,
    ) -> Result<std::collections::HashMap<i64, usize>> {
        self.storage.get_conversation_message_counts().await
    }

    async fn cleanup_conversation_excess(
        &self,
        conversation_limits: &std::collections::HashMap<i64, usize>,
    ) -> Result<usize> {
        self.storage
            .cleanup_conversation_excess(conversation_limits)
            .await
    }
}

#[cfg(all(feature = "client-storage-sqlite", not(target_arch = "wasm32")))]
impl NativeSqliteClientStorageManager {
    /// Creates a new native storage manager using im-protocol SQLite storage.
    ///
    /// Message/session-data APIs are delegated to SDK rusqlite storage for compatibility,
    /// while session-key/device-record APIs use im-protocol sqlite backend.
    pub fn new(config: StorageConfig) -> Result<Self> {
        let storage_path = config
            .storage_path
            .as_deref()
            .unwrap_or("./messaging_storage.db");
        let app_id = config.app_id.max(0);
        let storage = crate::storage_legacy::RusqliteStorage::new(storage_path)?;

        let im_storage_path = derive_im_storage_path(storage_path);
        let im_storage =
            SqliteClientStorage::new_with_app_id(&im_storage_path, app_id).map_err(|e| {
                SdkError::InternalError(format!(
                    "Failed to create im-protocol sqlite storage '{}': {}",
                    im_storage_path, e
                ))
            })?;

        Ok(Self {
            im_storage: Arc::new(im_storage),
            storage: Arc::new(storage),
            _config: config,
        })
    }

    /// Gets the underlying im-protocol sqlite storage.
    pub fn im_storage(&self) -> &Arc<SqliteClientStorage> {
        &self.im_storage
    }

    /// Gets the underlying SDK message storage.
    pub fn storage(&self) -> &Arc<crate::storage_legacy::RusqliteStorage> {
        &self.storage
    }
}

#[cfg(all(feature = "client-storage-sqlite", not(target_arch = "wasm32")))]
#[async_trait]
impl StorageManager for NativeSqliteClientStorageManager {
    async fn store_message(&self, message: &Message) -> Result<()> {
        self.storage.store_message(message).await
    }

    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        self.storage.load_messages(user_id, limit).await
    }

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
        self.storage.store_device_info(device).await
    }

    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        self.storage.load_device_info().await
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        self.storage.store_session_data(key, data).await
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.storage.load_session_data(key).await
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        self.storage.delete_session_data(key).await
    }

    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()> {
        self.im_storage
            .store_session_key(session_id, key)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store session key: {}", e)))
    }

    async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>> {
        self.im_storage
            .get_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get session key: {}", e)))
    }

    async fn delete_session_key(&self, session_id: i64) -> Result<()> {
        self.im_storage
            .delete_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to delete session key: {}", e)))
    }

    async fn store_device_record(&self, record: DeviceRecord) -> Result<()> {
        self.im_storage
            .store_device_record(record)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store device record: {}", e)))
    }

    async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>> {
        self.im_storage
            .get_device_record(device_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get device record: {}", e)))
    }

    async fn get_stats(&self) -> Result<StorageStats> {
        self.storage.get_stats().await
    }

    async fn clear_all(&self) -> Result<()> {
        self.storage.clear_all().await
    }

    async fn cleanup_expired(&self) -> Result<usize> {
        self.storage.cleanup_expired().await
    }

    async fn cleanup_older_than(&self, days: u32) -> Result<usize> {
        self.storage.cleanup_older_than(days).await
    }

    async fn get_messages_older_than(&self, timestamp: i64, limit: usize) -> Result<Vec<Message>> {
        self.storage.get_messages_older_than(timestamp, limit).await
    }

    async fn delete_messages_preserving_metadata(&self, message_ids: &[i64]) -> Result<usize> {
        self.storage
            .delete_messages_preserving_metadata(message_ids)
            .await
    }

    async fn get_conversation_message_counts(
        &self,
    ) -> Result<std::collections::HashMap<i64, usize>> {
        self.storage.get_conversation_message_counts().await
    }

    async fn cleanup_conversation_excess(
        &self,
        conversation_limits: &std::collections::HashMap<i64, usize>,
    ) -> Result<usize> {
        self.storage
            .cleanup_conversation_excess(conversation_limits)
            .await
    }
}

#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
impl NativeStorageManager {
    /// Creates a new native storage manager
    pub fn new(config: StorageConfig) -> Result<Self> {
        let storage_path = config
            .storage_path
            .as_deref()
            .unwrap_or("./messaging_storage.db");
        let app_id = config.app_id.max(0);

        let im_storage = RedbClientStorage::new_with_app_id(storage_path, app_id).map_err(|e| {
            SdkError::InternalError(format!("Failed to create Redb storage: {}", e))
        })?;

        Ok(Self {
            im_storage: Arc::new(im_storage),
            device_info_cache: Arc::new(crate::lock::RwLock::new(None)),
            session_data_cache: Arc::new(crate::lock::RwLock::new(HashMap::new())),
            _config: config,
        })
    }

    /// Gets the underlying im-protocol storage
    pub fn im_storage(&self) -> &Arc<RedbClientStorage> {
        &self.im_storage
    }
}

#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
#[async_trait]
impl StorageManager for NativeStorageManager {
    async fn store_message(&self, message: &Message) -> Result<()> {
        // For now, we'll serialize messages as session data
        // In a full implementation, you'd want a dedicated message table
        let key = format!("message_{}", message.id);
        let data = serde_json::to_vec(message)
            .map_err(|e| SdkError::InternalError(format!("Failed to serialize message: {}", e)))?;
        self.store_session_data(&key, &data).await
    }

    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        let cache = self.session_data_cache.read();
        let mut messages: Vec<Message> = extract_cached_messages(&cache)
            .into_iter()
            .map(|(_, message)| message)
            .filter(|message| message.to_user == user_id || message.from_user == user_id)
            .collect();
        messages.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        messages.truncate(limit);
        Ok(messages)
    }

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
        let record = DeviceRecord {
            device_id: SDK_DEVICE_INFO_RECORD_ID,
            symmetric_key: vec![0; 32],
            device_info: Some(serde_json::to_string(device).map_err(|e| {
                SdkError::InternalError(format!(
                    "Failed to serialize client device info record: {}",
                    e
                ))
            })?),
            created_at: crate::time::utc_now().timestamp(),
            expires_at: i64::MAX,
        };
        self.im_storage
            .store_device_record(record)
            .await
            .map_err(|e| {
                SdkError::InternalError(format!(
                    "Failed to persist client device info record: {}",
                    e
                ))
            })?;
        *self.device_info_cache.write() = Some(device.clone());
        Ok(())
    }

    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        if let Some(cached) = self.device_info_cache.read().clone() {
            return Ok(Some(cached));
        }

        let persisted = self
            .im_storage
            .get_device_record(SDK_DEVICE_INFO_RECORD_ID)
            .await
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to load client device info record: {}", e))
            })?;

        let Some(record) = persisted else {
            return Ok(None);
        };

        let Some(encoded) = record.device_info else {
            return Ok(None);
        };

        let parsed: ClientDeviceInfo = serde_json::from_str(&encoded).map_err(|e| {
            SdkError::InternalError(format!(
                "Failed to deserialize persisted client device info record: {}",
                e
            ))
        })?;
        *self.device_info_cache.write() = Some(parsed.clone());
        Ok(Some(parsed))
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        let session_id = derive_session_id_from_key(key);
        let session_key = derive_synthetic_session_key(data);

        self.im_storage
            .store_session_key(session_id, session_key)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store session data: {}", e)))?;
        let record = DeviceRecord {
            device_id: derive_session_data_record_id(key),
            symmetric_key: Vec::new(),
            device_info: Some(encode_session_data_payload(data)?),
            created_at: crate::time::utc_now().timestamp(),
            expires_at: i64::MAX,
        };
        self.im_storage
            .store_device_record(record)
            .await
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to persist session data payload: {}", e))
            })?;
        self.session_data_cache
            .write()
            .insert(key.to_string(), data.to_vec());
        Ok(())
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        if let Some(cached) = self.session_data_cache.read().get(key).cloned() {
            return Ok(Some(cached));
        }

        let persisted = self
            .im_storage
            .get_device_record(derive_session_data_record_id(key))
            .await
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to load persisted session payload: {}", e))
            })?;
        let Some(record) = persisted else {
            return Ok(None);
        };
        let Some(encoded_payload) = record.device_info else {
            return Ok(None);
        };
        if encoded_payload.is_empty() {
            return Ok(None);
        }

        let decoded = decode_session_data_payload(&encoded_payload)?;
        self.session_data_cache
            .write()
            .insert(key.to_string(), decoded.clone());
        Ok(Some(decoded))
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        let session_id = derive_session_id_from_key(key);
        self.im_storage
            .delete_session_key(session_id)
            .await
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to delete session data: {}", e))
            })?;
        let tombstone = DeviceRecord {
            device_id: derive_session_data_record_id(key),
            symmetric_key: Vec::new(),
            device_info: None,
            created_at: crate::time::utc_now().timestamp(),
            expires_at: crate::time::utc_now().timestamp(),
        };
        self.im_storage
            .store_device_record(tombstone)
            .await
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to clear persisted session payload: {}", e))
            })?;
        self.session_data_cache.write().remove(key);
        Ok(())
    }

    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()> {
        self.im_storage
            .store_session_key(session_id, key)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store session key: {}", e)))
    }

    async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>> {
        self.im_storage
            .get_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get session key: {}", e)))
    }

    async fn delete_session_key(&self, session_id: i64) -> Result<()> {
        self.im_storage
            .delete_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to delete session key: {}", e)))
    }

    async fn store_device_record(&self, record: DeviceRecord) -> Result<()> {
        self.im_storage
            .store_device_record(record)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store device record: {}", e)))
    }

    async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>> {
        self.im_storage
            .get_device_record(device_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get device record: {}", e)))
    }

    async fn get_stats(&self) -> Result<StorageStats> {
        let cache = self.session_data_cache.read();
        let message_count = cache
            .keys()
            .filter(|key| key.starts_with("message_"))
            .count();
        let total_size_bytes = cache
            .iter()
            .map(|(key, value)| key.len().saturating_add(value.len()) as u64)
            .sum();

        Ok(StorageStats {
            message_count,
            session_key_count: cache.len(),
            device_record_count: 0,
            total_size_bytes: Some(total_size_bytes),
        })
    }

    async fn clear_all(&self) -> Result<()> {
        let keys: Vec<String> = self.session_data_cache.read().keys().cloned().collect();
        self.session_data_cache.write().clear();
        *self.device_info_cache.write() = None;
        for key in keys {
            let session_id = derive_session_id_from_key(&key);
            self.im_storage
                .delete_session_key(session_id)
                .await
                .map_err(|e| {
                    SdkError::InternalError(format!(
                        "Failed to clear session data key '{}': {}",
                        key, e
                    ))
                })?;
        }
        Ok(())
    }

    async fn cleanup_expired(&self) -> Result<usize> {
        // Would need to implement expiration logic
        Ok(0)
    }

    async fn cleanup_older_than(&self, days: u32) -> Result<usize> {
        let cutoff = crate::time::utc_now() - chrono::Duration::days(days as i64);
        let cutoff_timestamp = cutoff.timestamp_millis();
        let to_delete: Vec<String> = {
            let cache = self.session_data_cache.read();
            extract_cached_messages(&cache)
                .into_iter()
                .filter(|(_, message)| message.timestamp < cutoff_timestamp)
                .map(|(key, _)| key)
                .collect()
        };
        for key in &to_delete {
            self.delete_session_data(key).await?;
        }
        Ok(to_delete.len())
    }

    async fn get_messages_older_than(&self, timestamp: i64, limit: usize) -> Result<Vec<Message>> {
        let cache = self.session_data_cache.read();
        let mut messages: Vec<Message> = extract_cached_messages(&cache)
            .into_iter()
            .map(|(_, message)| message)
            .filter(|message| message.timestamp < timestamp)
            .collect();
        messages.sort_by_key(|message| message.timestamp);
        messages.truncate(limit);
        Ok(messages)
    }

    async fn delete_messages_preserving_metadata(&self, message_ids: &[i64]) -> Result<usize> {
        let mut deleted = 0usize;
        for message_id in message_ids {
            let key = format!("message_{}", message_id);
            if self.load_session_data(&key).await?.is_some() {
                self.delete_session_data(&key).await?;
                deleted += 1;
            }
        }
        Ok(deleted)
    }

    async fn get_conversation_message_counts(
        &self,
    ) -> Result<std::collections::HashMap<i64, usize>> {
        let cache = self.session_data_cache.read();
        let mut counts = std::collections::HashMap::new();
        for (_, message) in extract_cached_messages(&cache) {
            let conversation_id = conversation_id_for_message(&message);
            *counts.entry(conversation_id).or_insert(0) += 1;
        }
        Ok(counts)
    }

    async fn cleanup_conversation_excess(
        &self,
        conversation_limits: &std::collections::HashMap<i64, usize>,
    ) -> Result<usize> {
        let to_delete: Vec<String> = {
            let cache = self.session_data_cache.read();
            let mut conversation_messages: std::collections::HashMap<i64, Vec<(String, i64)>> =
                std::collections::HashMap::new();

            for (key, message) in extract_cached_messages(&cache) {
                let conversation_id = conversation_id_for_message(&message);
                conversation_messages
                    .entry(conversation_id)
                    .or_insert_with(Vec::new)
                    .push((key, message.timestamp));
            }

            let mut keys = Vec::new();
            for (conversation_id, mut entries) in conversation_messages {
                if let Some(&limit) = conversation_limits.get(&conversation_id) {
                    if entries.len() > limit {
                        entries.sort_by_key(|(_, timestamp)| *timestamp);
                        let excess = entries.len() - limit;
                        keys.extend(entries.into_iter().take(excess).map(|(key, _)| key));
                    }
                }
            }
            keys
        };

        for key in &to_delete {
            self.delete_session_data(key).await?;
        }
        Ok(to_delete.len())
    }
}

/// WASM storage manager implementation using IndexedDB
#[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
pub struct WasmStorageManager {
    im_storage: Arc<IndexedDbClientStorage>,
    device_info_cache: Arc<crate::lock::RwLock<Option<ClientDeviceInfo>>>,
    session_data_cache: Arc<crate::lock::RwLock<HashMap<String, Vec<u8>>>>,
    _config: StorageConfig,
}

#[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
impl WasmStorageManager {
    /// Creates a new WASM storage manager
    pub async fn new(config: StorageConfig) -> Result<Self> {
        let db_name = config.database_name.as_deref().unwrap_or("mp_messaging");
        let app_id = config.app_id.max(0);

        let im_storage = IndexedDbClientStorage::new_with_app_id(db_name, app_id)
            .await
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to create IndexedDB storage: {}", e))
            })?;

        Ok(Self {
            im_storage: Arc::new(im_storage),
            device_info_cache: Arc::new(crate::lock::RwLock::new(None)),
            session_data_cache: Arc::new(crate::lock::RwLock::new(HashMap::new())),
            _config: config,
        })
    }

    /// Gets the underlying im-protocol storage
    pub fn im_storage(&self) -> &Arc<IndexedDbClientStorage> {
        &self.im_storage
    }

    /// Backward-compatible read of a record written before the JS-safe id scheme.
    ///
    /// Records written by older builds used ids near `i64::MIN` and
    /// `expires_at = i64::MAX`. Those that still deserialize are returned so
    /// their payload stays readable. Those whose integers were already rounded by the
    /// JS number round trip fail to deserialize. They were never readable, so
    /// they are reported as absent (with a warning) instead of failing the
    /// caller for good.
    ///
    /// # Arguments
    /// * `legacy_record_id` - the pre-fix record id.
    async fn load_legacy_device_record(&self, legacy_record_id: i64) -> Option<DeviceRecord> {
        match self.im_storage.get_device_record(legacy_record_id).await {
            Ok(record) => {
                tracing::debug!(
                    found = record.is_some(),
                    "wasm storage: legacy device record lookup"
                );
                record
            }
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "wasm storage: ignoring unreadable legacy record (pre JS-safe ids)"
                );
                None
            }
        }
    }
}

#[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
#[async_trait(?Send)]
impl StorageManager for WasmStorageManager {
    async fn store_message(&self, message: &Message) -> Result<()> {
        let key = format!("message_{}", message.id);
        let data = serde_json::to_vec(message)
            .map_err(|e| SdkError::InternalError(format!("Failed to serialize message: {}", e)))?;
        self.store_session_data(&key, &data).await
    }

    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        let cache = self.session_data_cache.read();
        let mut messages: Vec<Message> = extract_cached_messages(&cache)
            .into_iter()
            .map(|(_, message)| message)
            .filter(|message| message.to_user == user_id || message.from_user == user_id)
            .collect();
        messages.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        messages.truncate(limit);
        Ok(messages)
    }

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
        let record = DeviceRecord {
            device_id: js_safe::JS_SAFE_DEVICE_INFO_RECORD_ID,
            symmetric_key: vec![0; 32],
            device_info: Some(serde_json::to_string(device).map_err(|e| {
                SdkError::InternalError(format!(
                    "Failed to serialize client device info record: {}",
                    e
                ))
            })?),
            created_at: crate::time::utc_now().timestamp(),
            expires_at: js_safe::JS_SAFE_NEVER_EXPIRES,
        };
        debug_assert!(js_safe::record_is_js_safe(&record));
        self.im_storage
            .store_device_record(record)
            .await
            .map_err(|e| {
                SdkError::InternalError(format!(
                    "Failed to persist client device info record: {}",
                    e
                ))
            })?;
        *self.device_info_cache.write() = Some(device.clone());
        Ok(())
    }

    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        if let Some(cached) = self.device_info_cache.read().clone() {
            return Ok(Some(cached));
        }

        let persisted = self
            .im_storage
            .get_device_record(js_safe::JS_SAFE_DEVICE_INFO_RECORD_ID)
            .await
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to load client device info record: {}", e))
            })?;
        let persisted = match persisted {
            Some(record) => Some(record),
            None => {
                self.load_legacy_device_record(SDK_DEVICE_INFO_RECORD_ID)
                    .await
            }
        };

        let Some(record) = persisted else {
            return Ok(None);
        };

        let Some(encoded) = record.device_info else {
            return Ok(None);
        };

        let parsed: ClientDeviceInfo = serde_json::from_str(&encoded).map_err(|e| {
            SdkError::InternalError(format!(
                "Failed to deserialize persisted client device info record: {}",
                e
            ))
        })?;
        *self.device_info_cache.write() = Some(parsed.clone());
        Ok(Some(parsed))
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        tracing::debug!(
            key_len = key.len(),
            data_len = data.len(),
            "wasm store_session_data"
        );
        let session_id = js_safe::session_key_id(derive_session_id_from_key(key));
        let session_key = SessionKey::new(
            derive_synthetic_session_key(data).symmetric_key,
            js_safe::JS_SAFE_NEVER_EXPIRES,
        );

        self.im_storage
            .store_session_key(session_id, session_key)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store session data: {}", e)))?;
        let record = js_safe::session_data_record(
            js_safe::session_data_record_id(derive_session_data_record_id(key)),
            encode_session_data_payload(data)?,
            crate::time::utc_now().timestamp(),
        );
        debug_assert!(js_safe::record_is_js_safe(&record));
        self.im_storage
            .store_device_record(record)
            .await
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to persist session data payload: {}", e))
            })?;
        self.session_data_cache
            .write()
            .insert(key.to_string(), data.to_vec());
        Ok(())
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        if let Some(cached) = self.session_data_cache.read().get(key).cloned() {
            return Ok(Some(cached));
        }

        let legacy_record_id = derive_session_data_record_id(key);
        let persisted = self
            .im_storage
            .get_device_record(js_safe::session_data_record_id(legacy_record_id))
            .await
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to load persisted session payload: {}", e))
            })?;
        let persisted = match persisted {
            Some(record) => Some(record),
            None => self.load_legacy_device_record(legacy_record_id).await,
        };
        let Some(record) = persisted else {
            tracing::debug!(key_len = key.len(), "wasm load_session_data: miss");
            return Ok(None);
        };
        let Some(encoded_payload) = record.device_info else {
            return Ok(None);
        };
        if encoded_payload.is_empty() {
            return Ok(None);
        }

        let decoded = decode_session_data_payload(&encoded_payload)?;
        self.session_data_cache
            .write()
            .insert(key.to_string(), decoded.clone());
        Ok(Some(decoded))
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        tracing::debug!(key_len = key.len(), "wasm delete_session_data");
        let session_id = js_safe::session_key_id(derive_session_id_from_key(key));
        self.im_storage
            .delete_session_key(session_id)
            .await
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to delete session data: {}", e))
            })?;
        let tombstone = DeviceRecord {
            device_id: js_safe::session_data_record_id(derive_session_data_record_id(key)),
            symmetric_key: Vec::new(),
            device_info: None,
            created_at: crate::time::utc_now().timestamp(),
            expires_at: crate::time::utc_now().timestamp(),
        };
        self.im_storage
            .store_device_record(tombstone)
            .await
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to clear persisted session payload: {}", e))
            })?;
        self.session_data_cache.write().remove(key);
        Ok(())
    }

    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()> {
        self.im_storage
            .store_session_key(session_id, key)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store session key: {}", e)))
    }

    async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>> {
        self.im_storage
            .get_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get session key: {}", e)))
    }

    async fn delete_session_key(&self, session_id: i64) -> Result<()> {
        self.im_storage
            .delete_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to delete session key: {}", e)))
    }

    async fn store_device_record(&self, record: DeviceRecord) -> Result<()> {
        self.im_storage
            .store_device_record(record)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store device record: {}", e)))
    }

    async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>> {
        self.im_storage
            .get_device_record(device_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get device record: {}", e)))
    }

    async fn get_stats(&self) -> Result<StorageStats> {
        let cache = self.session_data_cache.read();
        let message_count = cache
            .keys()
            .filter(|key| key.starts_with("message_"))
            .count();
        let total_size_bytes = cache
            .iter()
            .map(|(key, value)| key.len().saturating_add(value.len()) as u64)
            .sum();

        Ok(StorageStats {
            message_count,
            session_key_count: cache.len(),
            device_record_count: 0,
            total_size_bytes: Some(total_size_bytes),
        })
    }

    async fn clear_all(&self) -> Result<()> {
        let keys: Vec<String> = self.session_data_cache.read().keys().cloned().collect();
        self.session_data_cache.write().clear();
        *self.device_info_cache.write() = None;
        for key in keys {
            let session_id = derive_session_id_from_key(&key);
            self.im_storage
                .delete_session_key(session_id)
                .await
                .map_err(|e| {
                    SdkError::InternalError(format!(
                        "Failed to clear session data key '{}': {}",
                        key, e
                    ))
                })?;
        }
        Ok(())
    }

    async fn cleanup_expired(&self) -> Result<usize> {
        Ok(0)
    }

    async fn cleanup_older_than(&self, days: u32) -> Result<usize> {
        let cutoff = crate::time::utc_now() - chrono::Duration::days(days as i64);
        let cutoff_timestamp = cutoff.timestamp_millis();
        let to_delete: Vec<String> = {
            let cache = self.session_data_cache.read();
            extract_cached_messages(&cache)
                .into_iter()
                .filter(|(_, message)| message.timestamp < cutoff_timestamp)
                .map(|(key, _)| key)
                .collect()
        };
        for key in &to_delete {
            self.delete_session_data(key).await?;
        }
        Ok(to_delete.len())
    }

    async fn get_messages_older_than(&self, timestamp: i64, limit: usize) -> Result<Vec<Message>> {
        let cache = self.session_data_cache.read();
        let mut messages: Vec<Message> = extract_cached_messages(&cache)
            .into_iter()
            .map(|(_, message)| message)
            .filter(|message| message.timestamp < timestamp)
            .collect();
        messages.sort_by_key(|message| message.timestamp);
        messages.truncate(limit);
        Ok(messages)
    }

    async fn delete_messages_preserving_metadata(&self, message_ids: &[i64]) -> Result<usize> {
        let mut deleted = 0usize;
        for message_id in message_ids {
            let key = format!("message_{}", message_id);
            if self.load_session_data(&key).await?.is_some() {
                self.delete_session_data(&key).await?;
                deleted += 1;
            }
        }
        Ok(deleted)
    }

    async fn get_conversation_message_counts(
        &self,
    ) -> Result<std::collections::HashMap<i64, usize>> {
        let cache = self.session_data_cache.read();
        let mut counts = std::collections::HashMap::new();
        for (_, message) in extract_cached_messages(&cache) {
            let conversation_id = conversation_id_for_message(&message);
            *counts.entry(conversation_id).or_insert(0) += 1;
        }
        Ok(counts)
    }

    async fn cleanup_conversation_excess(
        &self,
        conversation_limits: &std::collections::HashMap<i64, usize>,
    ) -> Result<usize> {
        let to_delete: Vec<String> = {
            let cache = self.session_data_cache.read();
            let mut conversation_messages: std::collections::HashMap<i64, Vec<(String, i64)>> =
                std::collections::HashMap::new();

            for (key, message) in extract_cached_messages(&cache) {
                let conversation_id = conversation_id_for_message(&message);
                conversation_messages
                    .entry(conversation_id)
                    .or_insert_with(Vec::new)
                    .push((key, message.timestamp));
            }

            let mut keys = Vec::new();
            for (conversation_id, mut entries) in conversation_messages {
                if let Some(&limit) = conversation_limits.get(&conversation_id) {
                    if entries.len() > limit {
                        entries.sort_by_key(|(_, timestamp)| *timestamp);
                        let excess = entries.len() - limit;
                        keys.extend(entries.into_iter().take(excess).map(|(key, _)| key));
                    }
                }
            }
            keys
        };

        for key in &to_delete {
            self.delete_session_data(key).await?;
        }
        Ok(to_delete.len())
    }
}

/// In-memory storage manager (for testing and fallback)
pub struct InMemoryStorageManager {
    im_storage: Arc<InMemoryClientStorage>,
    messages: Arc<crate::lock::RwLock<Vec<Message>>>,
    device_info: Arc<crate::lock::RwLock<Option<ClientDeviceInfo>>>,
    session_data: Arc<crate::lock::RwLock<std::collections::HashMap<String, Vec<u8>>>>,
    #[allow(dead_code)]
    config: StorageConfig,
}

impl InMemoryStorageManager {
    /// Creates a new in-memory storage manager
    pub fn new(config: StorageConfig) -> Self {
        Self {
            im_storage: Arc::new(InMemoryClientStorage::new()),
            messages: Arc::new(crate::lock::RwLock::new(Vec::new())),
            device_info: Arc::new(crate::lock::RwLock::new(None)),
            session_data: Arc::new(crate::lock::RwLock::new(std::collections::HashMap::new())),
            config,
        }
    }

    /// Gets the underlying im-protocol storage
    pub fn im_storage(&self) -> &Arc<InMemoryClientStorage> {
        &self.im_storage
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl StorageManager for InMemoryStorageManager {
    async fn store_message(&self, message: &Message) -> Result<()> {
        self.messages.write().push(message.clone());
        Ok(())
    }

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

    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()> {
        self.im_storage
            .store_session_key(session_id, key)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store session key: {}", e)))
    }

    async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>> {
        self.im_storage
            .get_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get session key: {}", e)))
    }

    async fn delete_session_key(&self, session_id: i64) -> Result<()> {
        self.im_storage
            .delete_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to delete session key: {}", e)))
    }

    async fn store_device_record(&self, record: DeviceRecord) -> Result<()> {
        self.im_storage
            .store_device_record(record)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store device record: {}", e)))
    }

    async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>> {
        self.im_storage
            .get_device_record(device_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get device record: {}", e)))
    }

    async fn get_stats(&self) -> Result<StorageStats> {
        Ok(StorageStats {
            message_count: self.messages.read().len(),
            session_key_count: 0,
            device_record_count: 0,
            total_size_bytes: None,
        })
    }

    async fn clear_all(&self) -> Result<()> {
        self.messages.write().clear();
        self.session_data.write().clear();
        Ok(())
    }

    async fn cleanup_expired(&self) -> Result<usize> {
        Ok(0)
    }

    async fn cleanup_older_than(&self, days: u32) -> Result<usize> {
        let cutoff = crate::time::utc_now() - chrono::Duration::days(days as i64);
        let cutoff_timestamp = cutoff.timestamp_millis();

        let mut messages = self.messages.write();
        let initial_count = messages.len();
        messages.retain(|msg| msg.timestamp >= cutoff_timestamp);
        let deleted_count = initial_count - messages.len();

        Ok(deleted_count)
    }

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

    async fn delete_messages_preserving_metadata(&self, message_ids: &[i64]) -> Result<usize> {
        let mut messages = self.messages.write();
        let initial_count = messages.len();
        messages.retain(|msg| !message_ids.contains(&msg.id));
        let deleted_count = initial_count - messages.len();

        Ok(deleted_count)
    }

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
    async fn store_message(&self, message: &Message) -> Result<()> {
        self.messages.write().push(message.clone());
        Ok(())
    }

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

    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()> {
        self.im_storage
            .store_session_key(session_id, key)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store session key: {}", e)))
    }

    async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>> {
        self.im_storage
            .get_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get session key: {}", e)))
    }

    async fn delete_session_key(&self, session_id: i64) -> Result<()> {
        self.im_storage
            .delete_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to delete session key: {}", e)))
    }

    async fn store_device_record(&self, record: DeviceRecord) -> Result<()> {
        self.im_storage
            .store_device_record(record)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store device record: {}", e)))
    }

    async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>> {
        self.im_storage
            .get_device_record(device_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get device record: {}", e)))
    }

    async fn get_stats(&self) -> Result<StorageStats> {
        Ok(StorageStats {
            message_count: self.messages.read().len(),
            session_key_count: 0,
            device_record_count: 0,
            total_size_bytes: None,
        })
    }

    async fn clear_all(&self) -> Result<()> {
        self.messages.write().clear();
        self.session_data.write().clear();
        Ok(())
    }

    async fn cleanup_expired(&self) -> Result<usize> {
        Ok(0)
    }

    async fn cleanup_older_than(&self, days: u32) -> Result<usize> {
        let cutoff = crate::time::utc_now() - chrono::Duration::days(days as i64);
        let cutoff_timestamp = cutoff.timestamp_millis();

        let mut messages = self.messages.write();
        let initial_count = messages.len();
        messages.retain(|msg| msg.timestamp >= cutoff_timestamp);
        let deleted_count = initial_count - messages.len();

        Ok(deleted_count)
    }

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

    async fn delete_messages_preserving_metadata(&self, message_ids: &[i64]) -> Result<usize> {
        let mut messages = self.messages.write();
        let initial_count = messages.len();
        messages.retain(|msg| !message_ids.contains(&msg.id));
        let deleted_count = initial_count - messages.len();

        Ok(deleted_count)
    }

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

/// Factory function to create the appropriate storage manager for the current platform
#[cfg(not(target_arch = "wasm32"))]
pub fn create_storage_manager(config: StorageConfig) -> Result<Box<dyn StorageManager>> {
    let mut config = config;

    if let Some(preferred_backend) = config.preferred_backend.clone() {
        match preferred_backend {
            StorageBackend::Memory => {
                tracing::info!("Using configured in-memory storage backend");
                return Ok(Box::new(InMemoryStorageManager::new(config)));
            }
            StorageBackend::Rusqlite { path } => {
                tracing::info!("Using configured native rusqlite storage backend: {}", path);
                config.storage_path = Some(path);
                #[cfg(feature = "client-storage-sqlite")]
                {
                    return match NativeSqliteClientStorageManager::new(config.clone()) {
                        Ok(manager) => Ok(Box::new(manager)),
                        Err(err) => {
                            tracing::warn!(
                                "Failed to initialize configured im-protocol sqlite storage manager: {}. Falling back to legacy rusqlite storage.",
                                err
                            );
                            match RusqliteStorageManager::new(config.clone()) {
                                Ok(manager) => Ok(Box::new(manager)),
                                Err(err) => Err(err),
                            }
                        }
                    };
                }
                #[cfg(not(feature = "client-storage-sqlite"))]
                return match RusqliteStorageManager::new(config.clone()) {
                    Ok(manager) => Ok(Box::new(manager)),
                    Err(err) => {
                        tracing::warn!(
                            "Failed to initialize configured rusqlite storage manager: {}. Falling back to in-memory storage.",
                            err
                        );
                        Ok(Box::new(InMemoryStorageManager::new(config)))
                    }
                };
            }
            StorageBackend::Redb { path } => {
                tracing::info!("Using configured native redb storage backend: {}", path);
                config.storage_path = Some(path);
                #[cfg(feature = "client-storage-redb")]
                {
                    return match NativeStorageManager::new(config.clone()) {
                        Ok(manager) => Ok(Box::new(manager)),
                        Err(err) => {
                            tracing::warn!(
                                "Failed to initialize configured redb storage manager: {}. Falling back to in-memory storage.",
                                err
                            );
                            Ok(Box::new(InMemoryStorageManager::new(config)))
                        }
                    };
                }
                #[cfg(not(feature = "client-storage-redb"))]
                {
                    tracing::warn!(
                        "Configured redb backend requested but feature `client-storage-redb` is disabled. Falling back to default backend selection."
                    );
                }
            }
        }
    }

    #[cfg(feature = "client-storage-sqlite")]
    {
        match NativeSqliteClientStorageManager::new(config.clone()) {
            Ok(manager) => return Ok(Box::new(manager)),
            Err(err) => {
                tracing::warn!(
                    "Failed to initialize im-protocol sqlite storage manager: {}. Falling back to SDK rusqlite storage.",
                    err
                );
            }
        }
    }

    // Try to create rusqlite storage, fall back to in-memory if it fails
    match RusqliteStorageManager::new(config.clone()) {
        Ok(manager) => Ok(Box::new(manager)),
        Err(_) => {
            // Fall back to in-memory storage if rusqlite fails
            let manager = InMemoryStorageManager::new(config);
            Ok(Box::new(manager))
        }
    }
}

/// WASM storage manager implementation using sqlite-wasm-rs
#[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
pub struct WasmSqliteStorageManager {
    storage: Arc<crate::storage_legacy::WasmStorage>,
    _config: StorageConfig,
}

#[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
impl WasmSqliteStorageManager {
    /// Creates a new WASM SQLite storage manager
    pub async fn new(config: StorageConfig) -> Result<Self> {
        let db_name = config.database_name.as_deref().unwrap_or("mp_messaging");

        let storage = crate::storage_legacy::WasmStorage::new(db_name).await?;

        Ok(Self {
            storage: Arc::new(storage),
            _config: config,
        })
    }

    /// Gets the underlying WASM storage
    pub fn storage(&self) -> &Arc<crate::storage_legacy::WasmStorage> {
        &self.storage
    }
}

#[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
#[async_trait(?Send)]
impl StorageManager for WasmSqliteStorageManager {
    async fn store_message(&self, message: &Message) -> Result<()> {
        self.storage.store_message(message).await
    }

    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        self.storage.load_messages(user_id, limit).await
    }

    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        self.storage.store_device_info(device).await
    }

    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        self.storage.load_device_info().await
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        self.storage.store_session_data(key, data).await
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.storage.load_session_data(key).await
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        self.storage.delete_session_data(key).await
    }

    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()> {
        self.storage.store_session_key(session_id, key).await
    }

    async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>> {
        self.storage.get_session_key(session_id).await
    }

    async fn delete_session_key(&self, session_id: i64) -> Result<()> {
        self.storage.delete_session_key(session_id).await
    }

    async fn store_device_record(&self, record: DeviceRecord) -> Result<()> {
        self.storage.store_device_record(record).await
    }

    async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>> {
        self.storage.get_device_record(device_id).await
    }

    async fn get_stats(&self) -> Result<StorageStats> {
        self.storage.get_stats().await
    }

    async fn clear_all(&self) -> Result<()> {
        self.storage.clear_all().await
    }

    async fn cleanup_expired(&self) -> Result<usize> {
        self.storage.cleanup_expired().await
    }

    async fn cleanup_older_than(&self, days: u32) -> Result<usize> {
        self.storage.cleanup_older_than(days).await
    }

    async fn get_messages_older_than(&self, timestamp: i64, limit: usize) -> Result<Vec<Message>> {
        self.storage.get_messages_older_than(timestamp, limit).await
    }

    async fn delete_messages_preserving_metadata(&self, message_ids: &[i64]) -> Result<usize> {
        self.storage
            .delete_messages_preserving_metadata(message_ids)
            .await
    }

    async fn get_conversation_message_counts(
        &self,
    ) -> Result<std::collections::HashMap<i64, usize>> {
        self.storage.get_conversation_message_counts().await
    }

    async fn cleanup_conversation_excess(
        &self,
        conversation_limits: &std::collections::HashMap<i64, usize>,
    ) -> Result<usize> {
        self.storage
            .cleanup_conversation_excess(conversation_limits)
            .await
    }
}

/// WASM storage manager using im-protocol sqlite-wasm backend for key/device data.
#[cfg(all(
    target_arch = "wasm32",
    feature = "sqlite",
    feature = "client-storage-sqlite-wasm"
))]
pub struct WasmClientSqliteStorageManager {
    im_storage: Arc<SqliteWasmClientStorage>,
    storage: Arc<crate::storage_legacy::WasmStorage>,
    _config: StorageConfig,
}

#[cfg(all(
    target_arch = "wasm32",
    feature = "sqlite",
    feature = "client-storage-sqlite-wasm"
))]
impl WasmClientSqliteStorageManager {
    pub async fn new(config: StorageConfig) -> Result<Self> {
        let db_name = config.database_name.as_deref().unwrap_or("mp_messaging");
        let app_id = config.app_id.max(0);

        let storage = crate::storage_legacy::WasmStorage::new(db_name).await?;
        let im_db_name = derive_im_database_name(db_name);
        let im_storage = SqliteWasmClientStorage::new_with_app_id(&im_db_name, app_id)
            .await
            .map_err(|e| {
                SdkError::InternalError(format!(
                    "Failed to create im-protocol sqlite wasm storage '{}': {}",
                    im_db_name, e
                ))
            })?;

        Ok(Self {
            im_storage: Arc::new(im_storage),
            storage: Arc::new(storage),
            _config: config,
        })
    }

    pub fn im_storage(&self) -> &Arc<SqliteWasmClientStorage> {
        &self.im_storage
    }
}

#[cfg(all(
    target_arch = "wasm32",
    feature = "sqlite",
    feature = "client-storage-sqlite-wasm"
))]
#[async_trait(?Send)]
impl StorageManager for WasmClientSqliteStorageManager {
    async fn store_message(&self, message: &Message) -> Result<()> {
        self.storage.store_message(message).await
    }

    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        self.storage.load_messages(user_id, limit).await
    }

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
        self.storage.store_device_info(device).await
    }

    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        self.storage.load_device_info().await
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        self.storage.store_session_data(key, data).await
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.storage.load_session_data(key).await
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        self.storage.delete_session_data(key).await
    }

    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> Result<()> {
        self.im_storage
            .store_session_key(session_id, key)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store session key: {}", e)))
    }

    async fn get_session_key(&self, session_id: i64) -> Result<Option<SessionKey>> {
        self.im_storage
            .get_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get session key: {}", e)))
    }

    async fn delete_session_key(&self, session_id: i64) -> Result<()> {
        self.im_storage
            .delete_session_key(session_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to delete session key: {}", e)))
    }

    async fn store_device_record(&self, record: DeviceRecord) -> Result<()> {
        self.im_storage
            .store_device_record(record)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to store device record: {}", e)))
    }

    async fn get_device_record(&self, device_id: i64) -> Result<Option<DeviceRecord>> {
        self.im_storage
            .get_device_record(device_id)
            .await
            .map_err(|e| SdkError::InternalError(format!("Failed to get device record: {}", e)))
    }

    async fn get_stats(&self) -> Result<StorageStats> {
        self.storage.get_stats().await
    }

    async fn clear_all(&self) -> Result<()> {
        self.storage.clear_all().await
    }

    async fn cleanup_expired(&self) -> Result<usize> {
        self.storage.cleanup_expired().await
    }

    async fn cleanup_older_than(&self, days: u32) -> Result<usize> {
        self.storage.cleanup_older_than(days).await
    }

    async fn get_messages_older_than(&self, timestamp: i64, limit: usize) -> Result<Vec<Message>> {
        self.storage.get_messages_older_than(timestamp, limit).await
    }

    async fn delete_messages_preserving_metadata(&self, message_ids: &[i64]) -> Result<usize> {
        self.storage
            .delete_messages_preserving_metadata(message_ids)
            .await
    }

    async fn get_conversation_message_counts(
        &self,
    ) -> Result<std::collections::HashMap<i64, usize>> {
        self.storage.get_conversation_message_counts().await
    }

    async fn cleanup_conversation_excess(
        &self,
        conversation_limits: &std::collections::HashMap<i64, usize>,
    ) -> Result<usize> {
        self.storage
            .cleanup_conversation_excess(conversation_limits)
            .await
    }
}

/// Factory function to create the appropriate storage manager for WASM
#[cfg(target_arch = "wasm32")]
pub async fn create_storage_manager(config: StorageConfig) -> Result<Box<dyn StorageManager>> {
    let mut config = config;

    if let Some(preferred_backend) = config.preferred_backend.clone() {
        match preferred_backend {
            StorageBackend::Memory => {
                tracing::info!("Using configured wasm in-memory storage backend");
                return Ok(Box::new(InMemoryStorageManager::new(config)));
            }
            StorageBackend::IndexedDb { database_name } => {
                tracing::info!(
                    "Using configured wasm IndexedDB storage backend: {}",
                    database_name
                );
                config.database_name = Some(database_name);
                #[cfg(feature = "client-storage-indexeddb")]
                {
                    return match WasmStorageManager::new(config.clone()).await {
                        Ok(manager) => Ok(Box::new(manager)),
                        Err(err) => {
                            tracing::warn!(
                                "Failed to initialize configured IndexedDB storage manager: {}. Falling back to in-memory storage.",
                                err
                            );
                            Ok(Box::new(InMemoryStorageManager::new(config)))
                        }
                    };
                }
                #[cfg(not(feature = "client-storage-indexeddb"))]
                {
                    tracing::warn!(
                        "Configured IndexedDB backend requested but feature `client-storage-indexeddb` is disabled. Falling back to in-memory storage."
                    );
                    return Ok(Box::new(InMemoryStorageManager::new(config)));
                }
            }
            StorageBackend::SqliteWasm { database_name } => {
                tracing::info!(
                    "Using configured wasm sqlite storage backend: {}",
                    database_name
                );
                config.database_name = Some(database_name);
                #[cfg(feature = "sqlite")]
                {
                    #[cfg(feature = "client-storage-sqlite-wasm")]
                    {
                        if let Ok(manager) =
                            WasmClientSqliteStorageManager::new(config.clone()).await
                        {
                            return Ok(Box::new(manager));
                        }
                    }
                    return match WasmSqliteStorageManager::new(config.clone()).await {
                        Ok(manager) => Ok(Box::new(manager)),
                        Err(err) => {
                            tracing::warn!(
                                "Failed to initialize configured wasm sqlite storage manager: {}. Falling back to in-memory storage.",
                                err
                            );
                            Ok(Box::new(InMemoryStorageManager::new(config)))
                        }
                    };
                }
                #[cfg(not(feature = "sqlite"))]
                {
                    tracing::warn!(
                        "Configured wasm sqlite backend requested but feature `sqlite` is disabled. Falling back to in-memory storage."
                    );
                    return Ok(Box::new(InMemoryStorageManager::new(config)));
                }
            }
        }
    }

    #[cfg(feature = "sqlite")]
    {
        #[cfg(feature = "client-storage-sqlite-wasm")]
        {
            match WasmClientSqliteStorageManager::new(config.clone()).await {
                Ok(manager) => return Ok(Box::new(manager)),
                Err(err) => {
                    tracing::warn!(
                        "Failed to initialize im-protocol sqlite wasm storage manager: {}. Falling back to SDK wasm sqlite storage.",
                        err
                    );
                }
            }
        }

        // Try to create WASM SQLite storage, fall back to in-memory if it fails
        match WasmSqliteStorageManager::new(config.clone()).await {
            Ok(manager) => Ok(Box::new(manager)),
            Err(_) => {
                // Fall back to in-memory storage if WASM SQLite fails
                let manager = InMemoryStorageManager::new(config);
                Ok(Box::new(manager))
            }
        }
    }

    #[cfg(all(feature = "client-storage-indexeddb", not(feature = "sqlite")))]
    {
        match WasmStorageManager::new(config.clone()).await {
            Ok(manager) => Ok(Box::new(manager)),
            Err(_) => {
                let manager = InMemoryStorageManager::new(config);
                Ok(Box::new(manager))
            }
        }
    }

    #[cfg(not(any(feature = "sqlite", feature = "client-storage-indexeddb")))]
    {
        Ok(Box::new(InMemoryStorageManager::new(config)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_in_memory_storage_manager() {
        let config = StorageConfig::default();
        let manager = InMemoryStorageManager::new(config);

        // Test session key operations
        let session_key = SessionKey::new([42u8; 32], i64::MAX);
        manager
            .store_session_key(1, session_key.clone())
            .await
            .unwrap();

        let retrieved = manager.get_session_key(1).await.unwrap();
        assert!(retrieved.is_some());
        assert_eq!(retrieved.unwrap().symmetric_key, session_key.symmetric_key);

        // Test session data operations
        let data = b"test data";
        manager.store_session_data("test_key", data).await.unwrap();

        let loaded = manager.load_session_data("test_key").await.unwrap();
        assert!(loaded.is_some());
        assert_eq!(loaded.unwrap(), data);

        // Test device info operations
        let device = ClientDeviceInfo {
            device_id: 111,
            user_id: 222,
            device_name: "InMemory Device".to_string(),
            platform: "test".to_string(),
            is_active: true,
            last_seen: crate::time::utc_now().timestamp_millis(),
        };
        manager.store_device_info(&device).await.unwrap();
        let loaded_device = manager.load_device_info().await.unwrap();
        assert!(loaded_device.is_some());
        let loaded_device = loaded_device.unwrap();
        assert_eq!(loaded_device.device_id, device.device_id);
        assert_eq!(loaded_device.user_id, device.user_id);
        assert_eq!(loaded_device.device_name, device.device_name);

        // Test message operations
        let message = Message {
            id: 1,
            from_user: 100,
            to_user: 200,
            content: "Hello".to_string(),
            timestamp: crate::time::utc_now().timestamp_millis(),
            message_type: 1,
            is_read: false,
        };

        manager.store_message(&message).await.unwrap();
        let messages = manager.load_messages(200, 10).await.unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "Hello");

        // Test stats
        let stats = manager.get_stats().await.unwrap();
        assert_eq!(stats.message_count, 1);

        // Test clear
        manager.clear_all().await.unwrap();
        let stats = manager.get_stats().await.unwrap();
        assert_eq!(stats.message_count, 0);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_rusqlite_storage_manager_device_info_roundtrip() {
        use tempfile::tempdir;

        let dir = tempdir().unwrap();
        let db_path = dir.path().join("rusqlite_manager.db");
        let config = StorageConfig {
            app_id: 0,
            storage_path: Some(db_path.to_string_lossy().to_string()),
            database_name: None,
            auto_cleanup: false,
            cleanup_interval_secs: 3600,
            preferred_backend: None,
        };
        let manager = RusqliteStorageManager::new(config).unwrap();

        let device = ClientDeviceInfo {
            device_id: 9001,
            user_id: 42,
            device_name: "Rusqlite Device".to_string(),
            platform: "native-test".to_string(),
            is_active: true,
            last_seen: crate::time::utc_now().timestamp_millis(),
        };

        manager.store_device_info(&device).await.unwrap();
        let loaded = manager.load_device_info().await.unwrap();
        assert!(loaded.is_some());
        let loaded = loaded.unwrap();
        assert_eq!(loaded.device_id, device.device_id);
        assert_eq!(loaded.user_id, device.user_id);
        assert_eq!(loaded.device_name, device.device_name);
    }

    #[tokio::test]
    async fn test_device_record_operations() {
        let config = StorageConfig::default();
        let manager = InMemoryStorageManager::new(config);

        let record = DeviceRecord {
            device_id: 12345,
            symmetric_key: vec![1, 2, 3, 4, 5],
            device_info: Some("Test Device".to_string()),
            created_at: crate::time::utc_now().timestamp(),
            expires_at: crate::time::utc_now().timestamp() + 3600,
        };

        manager.store_device_record(record.clone()).await.unwrap();

        let retrieved = manager.get_device_record(12345).await.unwrap();
        assert!(retrieved.is_some());
        let retrieved_record = retrieved.unwrap();
        assert_eq!(retrieved_record.device_id, record.device_id);
        assert_eq!(retrieved_record.symmetric_key, record.symmetric_key);
    }

    #[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
    #[tokio::test]
    async fn test_native_storage_manager() {
        use tempfile::tempdir;

        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");

        let config = StorageConfig {
            app_id: 0,
            storage_path: Some(db_path.to_str().unwrap().to_string()),
            database_name: None,
            auto_cleanup: false,
            cleanup_interval_secs: 3600,
            preferred_backend: None,
        };
        let reopen_config = config.clone();

        let manager = NativeStorageManager::new(config).unwrap();

        // Test session key operations
        let session_key = SessionKey::new([42u8; 32], i64::MAX);
        manager
            .store_session_key(1, session_key.clone())
            .await
            .unwrap();

        let retrieved = manager.get_session_key(1).await.unwrap();
        assert!(retrieved.is_some());
        assert_eq!(retrieved.unwrap().symmetric_key, session_key.symmetric_key);

        let device = ClientDeviceInfo {
            device_id: 777,
            user_id: 888,
            device_name: "Redb Device".to_string(),
            platform: "native-test".to_string(),
            is_active: true,
            last_seen: crate::time::utc_now().timestamp_millis(),
        };
        manager.store_device_info(&device).await.unwrap();
        let loaded_device = manager.load_device_info().await.unwrap();
        assert!(loaded_device.is_some());
        let loaded_device = loaded_device.unwrap();
        assert_eq!(loaded_device.device_id, device.device_id);
        assert_eq!(loaded_device.user_id, device.user_id);

        let payload = b"redb-session-payload";
        manager
            .store_session_data("session_key_1", payload)
            .await
            .unwrap();
        let loaded_payload = manager.load_session_data("session_key_1").await.unwrap();
        assert_eq!(loaded_payload.as_deref(), Some(payload.as_slice()));

        let message = Message {
            id: 10,
            from_user: 111,
            to_user: 222,
            content: "cached message".to_string(),
            timestamp: crate::time::utc_now().timestamp_millis(),
            message_type: 1,
            is_read: false,
        };
        manager.store_message(&message).await.unwrap();
        let loaded_messages = manager.load_messages(222, 10).await.unwrap();
        assert_eq!(loaded_messages.len(), 1);
        assert_eq!(loaded_messages[0].id, 10);

        let stats = manager.get_stats().await.unwrap();
        assert_eq!(stats.message_count, 1);
        assert!(stats.session_key_count >= 2);

        drop(manager);
        let reopened = NativeStorageManager::new(reopen_config).unwrap();
        let persisted_device = reopened.load_device_info().await.unwrap();
        assert!(persisted_device.is_some());
        let persisted_device = persisted_device.unwrap();
        assert_eq!(persisted_device.device_id, device.device_id);
        assert_eq!(persisted_device.user_id, device.user_id);

        let persisted_payload = reopened.load_session_data("session_key_1").await.unwrap();
        assert_eq!(persisted_payload.as_deref(), Some(payload.as_slice()));
    }

    #[cfg(all(feature = "client-storage-sqlite", not(target_arch = "wasm32")))]
    #[tokio::test]
    async fn test_native_sqlite_client_storage_manager() {
        use tempfile::tempdir;

        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_sdk.db");

        let config = StorageConfig {
            app_id: 0,
            storage_path: Some(db_path.to_string_lossy().to_string()),
            database_name: None,
            auto_cleanup: false,
            cleanup_interval_secs: 3600,
            preferred_backend: None,
        };

        let manager = NativeSqliteClientStorageManager::new(config).unwrap();

        // im-protocol sqlite backend path: session key
        let session_key = SessionKey::new([7u8; 32], i64::MAX);
        manager
            .store_session_key(100, session_key.clone())
            .await
            .unwrap();
        let loaded_key = manager.get_session_key(100).await.unwrap().unwrap();
        assert_eq!(loaded_key.symmetric_key, session_key.symmetric_key);

        // SDK rusqlite backend path: message history
        let message = Message {
            id: 1,
            from_user: 11,
            to_user: 22,
            content: "hello".to_string(),
            timestamp: crate::time::utc_now().timestamp_millis(),
            message_type: 1,
            is_read: false,
        };
        manager.store_message(&message).await.unwrap();
        let loaded_messages = manager.load_messages(22, 10).await.unwrap();
        assert_eq!(loaded_messages.len(), 1);
        assert_eq!(loaded_messages[0].content, "hello");

        let device = ClientDeviceInfo {
            device_id: 12,
            user_id: 34,
            device_name: "Sqlite Client Device".to_string(),
            platform: "native-test".to_string(),
            is_active: true,
            last_seen: crate::time::utc_now().timestamp_millis(),
        };
        manager.store_device_info(&device).await.unwrap();
        let loaded_device = manager.load_device_info().await.unwrap();
        assert!(loaded_device.is_some());
        let loaded_device = loaded_device.unwrap();
        assert_eq!(loaded_device.device_id, device.device_id);
        assert_eq!(loaded_device.user_id, device.user_id);
        assert_eq!(loaded_device.device_name, device.device_name);
    }
}
