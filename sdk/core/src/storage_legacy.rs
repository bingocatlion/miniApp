//! Storage module
//!
//! This module provides storage abstraction for different backends
//! including SQLite, IndexedDB (for WASM), and in-memory storage.

use crate::{SdkError, SdkResult};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Storage key-value pair
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageItem {
    pub key: String,
    pub value: Vec<u8>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

/// Storage backend trait
#[async_trait]
pub trait StorageBackend: Send + Sync {
    /// Get a value by key
    async fn get(&self, key: &str) -> SdkResult<Option<Vec<u8>>>;

    /// Set a value by key
    async fn set(&self, key: &str, value: Vec<u8>) -> SdkResult<()>;

    /// Delete a value by key
    async fn delete(&self, key: &str) -> SdkResult<()>;

    /// Check if a key exists
    async fn exists(&self, key: &str) -> SdkResult<bool>;

    /// List all keys with optional prefix
    async fn list_keys(&self, prefix: Option<&str>) -> SdkResult<Vec<String>>;

    /// Clear all data
    async fn clear(&self) -> SdkResult<()>;

    /// Get storage size in bytes
    async fn size(&self) -> SdkResult<u64>;
}

/// In-memory storage backend (for testing and temporary use)
#[derive(Debug, Default)]
pub struct MemoryStorage {
    data: Arc<RwLock<HashMap<String, StorageItem>>>,
}

impl MemoryStorage {
    /// Create a new in-memory storage
    pub fn new() -> Self {
        Self {
            data: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

#[async_trait]
impl StorageBackend for MemoryStorage {
    async fn get(&self, key: &str) -> SdkResult<Option<Vec<u8>>> {
        let data = self.data.read().await;
        Ok(data.get(key).map(|item| item.value.clone()))
    }

    async fn set(&self, key: &str, value: Vec<u8>) -> SdkResult<()> {
        let mut data = self.data.write().await;
        let now = crate::time::utc_now();

        let item = StorageItem {
            key: key.to_string(),
            value,
            created_at: now,
            updated_at: now,
        };

        data.insert(key.to_string(), item);
        Ok(())
    }

    async fn delete(&self, key: &str) -> SdkResult<()> {
        let mut data = self.data.write().await;
        data.remove(key);
        Ok(())
    }

    async fn exists(&self, key: &str) -> SdkResult<bool> {
        let data = self.data.read().await;
        Ok(data.contains_key(key))
    }

    async fn list_keys(&self, prefix: Option<&str>) -> SdkResult<Vec<String>> {
        let data = self.data.read().await;
        let keys: Vec<String> = match prefix {
            Some(prefix) => data
                .keys()
                .filter(|key| key.starts_with(prefix))
                .cloned()
                .collect(),
            None => data.keys().cloned().collect(),
        };
        Ok(keys)
    }

    async fn clear(&self) -> SdkResult<()> {
        let mut data = self.data.write().await;
        data.clear();
        Ok(())
    }

    async fn size(&self) -> SdkResult<u64> {
        let data = self.data.read().await;
        let size = data
            .values()
            .map(|item| item.key.len() + item.value.len())
            .sum::<usize>() as u64;
        Ok(size)
    }
}

/// Runs native SQLite away from the caller's executor, including standalone storage consumers.
#[cfg(not(target_arch = "wasm32"))]
async fn run_legacy_sqlite<T: Send + 'static, E: Send + 'static>(
    query: impl FnOnce() -> std::result::Result<T, E> + Send + 'static,
    worker_error: fn(String) -> E,
) -> std::result::Result<T, E> {
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        return runtime
            .spawn_blocking(query)
            .await
            .map_err(|error| worker_error(format!("legacy SQLite worker failed: {error}")))?;
    }

    let (send, receive) = futures::channel::oneshot::channel();
    std::thread::Builder::new()
        .name("mp-legacy-sqlite".to_owned())
        .spawn(move || {
            let _ = send.send(query());
        })
        .map_err(|error| worker_error(format!("start legacy SQLite worker: {error}")))?;
    receive
        .await
        .map_err(|error| worker_error(format!("legacy SQLite worker stopped: {error}")))?
}

/// SQLite storage backend (rusqlite-based)
#[cfg(all(feature = "sqlite", not(target_arch = "wasm32")))]
pub struct SqliteStorage {
    db_path: std::path::PathBuf,
}

#[cfg(all(feature = "sqlite", not(target_arch = "wasm32")))]
impl SqliteStorage {
    /// Create a new SQLite storage
    pub async fn new(database_url: &str) -> SdkResult<Self> {
        let path = database_url
            .strip_prefix("sqlite://")
            .or_else(|| database_url.strip_prefix("sqlite:"))
            .unwrap_or(database_url);
        let storage = Self {
            db_path: std::path::PathBuf::from(path),
        };
        storage
            .with_connection(|conn| {
                conn.execute_batch(
                    "CREATE TABLE IF NOT EXISTS storage (
                    key TEXT PRIMARY KEY,
                    value BLOB NOT NULL,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                )",
                )
                .map_err(|error| SdkError::StorageError(error.to_string()))
            })
            .await?;
        Ok(storage)
    }

    /// Runs the open and query on a blocking thread, keeping the connection on that thread.
    async fn with_connection<T: Send + 'static>(
        &self,
        query: impl FnOnce(&rusqlite::Connection) -> SdkResult<T> + Send + 'static,
    ) -> SdkResult<T> {
        let path = self.db_path.clone();
        run_legacy_sqlite(
            move || {
                let connection = rusqlite::Connection::open(path)
                    .map_err(|error| SdkError::StorageError(error.to_string()))?;
                query(&connection)
            },
            SdkError::StorageError,
        )
        .await
    }
}

#[cfg(all(feature = "sqlite", not(target_arch = "wasm32")))]
#[async_trait]
impl StorageBackend for SqliteStorage {
    async fn get(&self, key: &str) -> SdkResult<Option<Vec<u8>>> {
        let key = key.to_owned();
        self.with_connection(move |conn| {
            let mut stmt = conn
                .prepare("SELECT value FROM storage WHERE key = ?1")
                .map_err(|e| SdkError::StorageError(e.to_string()))?;
            let mut rows = stmt
                .query(rusqlite::params![key])
                .map_err(|e| SdkError::StorageError(e.to_string()))?;
            if let Some(row) = rows
                .next()
                .map_err(|e| SdkError::StorageError(e.to_string()))?
            {
                Ok(Some(row.get(0)?))
            } else {
                Ok(None)
            }
        })
        .await
    }

    async fn set(&self, key: &str, value: Vec<u8>) -> SdkResult<()> {
        let key = key.to_owned();
        self.with_connection(move |conn| {
            let now = crate::time::utc_now().to_rfc3339();
            conn.execute(
                r#"
                INSERT OR REPLACE INTO storage (key, value, created_at, updated_at)
                VALUES (?1, ?2, COALESCE((SELECT created_at FROM storage WHERE key = ?1), ?3), ?3)
                "#,
                rusqlite::params![key, value, now],
            )
            .map_err(|e| SdkError::StorageError(e.to_string()))?;
            Ok(())
        })
        .await
    }

    async fn delete(&self, key: &str) -> SdkResult<()> {
        let key = key.to_owned();
        self.with_connection(move |conn| {
            conn.execute("DELETE FROM storage WHERE key = ?1", rusqlite::params![key])
                .map_err(|e| SdkError::StorageError(e.to_string()))?;
            Ok(())
        })
        .await
    }

    async fn exists(&self, key: &str) -> SdkResult<bool> {
        let key = key.to_owned();
        self.with_connection(move |conn| {
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM storage WHERE key = ?1",
                    rusqlite::params![key],
                    |row| row.get(0),
                )
                .map_err(|e| SdkError::StorageError(e.to_string()))?;
            Ok(count > 0)
        })
        .await
    }

    async fn list_keys(&self, prefix: Option<&str>) -> SdkResult<Vec<String>> {
        let prefix = prefix.map(str::to_owned);
        self.with_connection(move |conn| {
            let mut keys = Vec::new();
            match prefix {
                Some(prefix) => {
                    let like = format!("{}%", prefix);
                    let mut stmt = conn
                        .prepare("SELECT key FROM storage WHERE key LIKE ?1")
                        .map_err(|e| SdkError::StorageError(e.to_string()))?;
                    let rows = stmt
                        .query_map(rusqlite::params![like], |row| row.get::<_, String>(0))
                        .map_err(|e| SdkError::StorageError(e.to_string()))?;
                    for row in rows {
                        keys.push(row.map_err(|e| SdkError::StorageError(e.to_string()))?);
                    }
                }
                None => {
                    let mut stmt = conn
                        .prepare("SELECT key FROM storage")
                        .map_err(|e| SdkError::StorageError(e.to_string()))?;
                    let rows = stmt
                        .query_map([], |row| row.get::<_, String>(0))
                        .map_err(|e| SdkError::StorageError(e.to_string()))?;
                    for row in rows {
                        keys.push(row.map_err(|e| SdkError::StorageError(e.to_string()))?);
                    }
                }
            }
            Ok(keys)
        })
        .await
    }

    async fn clear(&self) -> SdkResult<()> {
        self.with_connection(move |conn| {
            conn.execute("DELETE FROM storage", [])
                .map_err(|e| SdkError::StorageError(e.to_string()))?;
            Ok(())
        })
        .await
    }

    async fn size(&self) -> SdkResult<u64> {
        self.with_connection(move |conn| {
            let total: i64 = conn
                .query_row(
                    "SELECT SUM(LENGTH(key) + LENGTH(value)) FROM storage",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| SdkError::StorageError(e.to_string()))?;
            Ok(total.max(0) as u64)
        })
        .await
    }
}

/// Storage manager that provides a unified interface
pub struct StorageManager {
    backend: Box<dyn StorageBackend>,
}

impl StorageManager {
    /// Create a new storage manager with the given backend
    pub fn new(backend: Box<dyn StorageBackend>) -> Self {
        Self { backend }
    }

    /// Create a memory storage manager
    pub fn memory() -> Self {
        Self::new(Box::new(MemoryStorage::new()))
    }

    /// Create a SQLite storage manager
    #[cfg(all(feature = "sqlite", not(target_arch = "wasm32")))]
    pub async fn sqlite(database_url: &str) -> SdkResult<Self> {
        let backend = SqliteStorage::new(database_url).await?;
        Ok(Self::new(Box::new(backend)))
    }

    /// Get a value by key
    pub async fn get(&self, key: &str) -> SdkResult<Option<Vec<u8>>> {
        self.backend.get(key).await
    }

    /// Get a typed value by key
    pub async fn get_typed<T>(&self, key: &str) -> SdkResult<Option<T>>
    where
        T: for<'de> Deserialize<'de>,
    {
        match self.get(key).await? {
            Some(data) => {
                let value = serde_json::from_slice(&data)
                    .map_err(|e| SdkError::serialization(e.to_string()))?;
                Ok(Some(value))
            }
            None => Ok(None),
        }
    }

    /// Set a value by key
    pub async fn set(&self, key: &str, value: Vec<u8>) -> SdkResult<()> {
        self.backend.set(key, value).await
    }

    /// Set a typed value by key
    pub async fn set_typed<T>(&self, key: &str, value: &T) -> SdkResult<()>
    where
        T: Serialize,
    {
        let data = serde_json::to_vec(value).map_err(|e| SdkError::serialization(e.to_string()))?;
        self.set(key, data).await
    }

    /// Delete a value by key
    pub async fn delete(&self, key: &str) -> SdkResult<()> {
        self.backend.delete(key).await
    }

    /// Check if a key exists
    pub async fn exists(&self, key: &str) -> SdkResult<bool> {
        self.backend.exists(key).await
    }

    /// List all keys with optional prefix
    pub async fn list_keys(&self, prefix: Option<&str>) -> SdkResult<Vec<String>> {
        self.backend.list_keys(prefix).await
    }

    /// Clear all data
    pub async fn clear(&self) -> SdkResult<()> {
        self.backend.clear().await
    }

    /// Get storage size in bytes
    pub async fn size(&self) -> SdkResult<u64> {
        self.backend.size().await
    }
}

// Rusqlite-based storage for native platforms.
#[cfg(not(target_arch = "wasm32"))]
pub struct RusqliteStorage {
    db_path: std::path::PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl RusqliteStorage {
    pub fn new(path: &str) -> crate::errors::Result<Self> {
        let db_path = std::path::PathBuf::from(path);
        let conn = rusqlite::Connection::open(&db_path)
            .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
        Self::initialize_schema(&conn)?;
        Ok(Self { db_path })
    }

    /// Opens the synchronous legacy data store from an async caller without blocking its executor.
    #[cfg(feature = "im")]
    pub(crate) async fn open(path: &str) -> crate::errors::Result<Self> {
        let path = path.to_owned();
        run_legacy_sqlite(
            move || Self::new(&path),
            crate::errors::SdkError::StorageError,
        )
        .await
    }

    /// Keeps connection setup and the entire query on a blocking worker.
    async fn with_connection<T: Send + 'static>(
        &self,
        query: impl FnOnce(&mut rusqlite::Connection) -> crate::errors::Result<T> + Send + 'static,
    ) -> crate::errors::Result<T> {
        let path = self.db_path.clone();
        run_legacy_sqlite(
            move || {
                let mut connection = rusqlite::Connection::open(path)
                    .map_err(|error| crate::errors::SdkError::InternalError(error.to_string()))?;
                query(&mut connection)
            },
            crate::errors::SdkError::StorageError,
        )
        .await
    }

    fn initialize_schema(conn: &rusqlite::Connection) -> crate::errors::Result<()> {
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS messages (
                id INTEGER PRIMARY KEY,
                from_user INTEGER NOT NULL,
                to_user INTEGER NOT NULL,
                content TEXT NOT NULL,
                timestamp INTEGER NOT NULL,
                message_type INTEGER NOT NULL,
                is_read INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS session_keys (
                session_id INTEGER PRIMARY KEY,
                symmetric_key BLOB NOT NULL,
                expires_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS device_records (
                device_id INTEGER PRIMARY KEY,
                symmetric_key BLOB NOT NULL,
                device_info TEXT,
                created_at INTEGER NOT NULL,
                expires_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS session_data (
                key TEXT PRIMARY KEY,
                value BLOB NOT NULL
            );

            CREATE TABLE IF NOT EXISTS device_info (
                device_id INTEGER PRIMARY KEY,
                user_id INTEGER NOT NULL,
                device_name TEXT NOT NULL,
                platform TEXT NOT NULL,
                is_active INTEGER NOT NULL,
                last_seen INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_messages_timestamp ON messages(timestamp DESC);
            "#,
        )
        .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
        Ok(())
    }

    pub async fn store_message(
        &self,
        message: &crate::messaging_client::Message,
    ) -> crate::errors::Result<()> {
        let message = message.clone();
        self.with_connection(move |conn| {
            conn.execute(
                r#"
                INSERT OR REPLACE INTO messages
                    (id, from_user, to_user, content, timestamp, message_type, is_read)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                "#,
                rusqlite::params![
                    message.id,
                    message.from_user,
                    message.to_user,
                    message.content.as_str(),
                    message.timestamp,
                    message.message_type,
                    if message.is_read { 1 } else { 0 }
                ],
            )
            .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            Ok(())
        })
        .await
    }

    pub async fn load_messages(
        &self,
        user_id: i64,
        limit: usize,
    ) -> crate::errors::Result<Vec<crate::messaging_client::Message>> {
        self.with_connection(move |conn| {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT id, from_user, to_user, content, timestamp, message_type, is_read
                    FROM messages
                    WHERE from_user = ?1 OR to_user = ?1
                    ORDER BY timestamp DESC
                    LIMIT ?2
                    "#,
                )
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;

            let rows = stmt
                .query_map(rusqlite::params![user_id, limit as i64], |row| {
                    Ok(crate::messaging_client::Message {
                        id: row.get(0)?,
                        from_user: row.get(1)?,
                        to_user: row.get(2)?,
                        content: row.get(3)?,
                        timestamp: row.get(4)?,
                        message_type: row.get(5)?,
                        is_read: row.get::<_, i64>(6)? != 0,
                    })
                })
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;

            let mut messages = Vec::new();
            for msg in rows {
                messages
                    .push(msg.map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?);
            }
            Ok(messages)
        })
        .await
    }

    pub async fn store_device_info(
        &self,
        device: &crate::messaging_client::ClientDeviceInfo,
    ) -> crate::errors::Result<()> {
        let device = device.clone();
        self.with_connection(move |conn| {
            conn.execute(
                r#"
                INSERT OR REPLACE INTO device_info
                    (device_id, user_id, device_name, platform, is_active, last_seen)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                "#,
                rusqlite::params![
                    device.device_id,
                    device.user_id,
                    device.device_name.as_str(),
                    device.platform.as_str(),
                    if device.is_active { 1 } else { 0 },
                    device.last_seen
                ],
            )
            .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            Ok(())
        })
        .await
    }

    pub async fn load_device_info(
        &self,
    ) -> crate::errors::Result<Option<crate::messaging_client::ClientDeviceInfo>> {
        self.with_connection(move |conn| {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT device_id, user_id, device_name, platform, is_active, last_seen
                    FROM device_info
                    ORDER BY last_seen DESC
                    LIMIT 1
                    "#,
                )
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;

            let mut rows = stmt
                .query([])
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            if let Some(row) = rows
                .next()
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?
            {
                Ok(Some(crate::messaging_client::ClientDeviceInfo {
                    device_id: row.get(0)?,
                    user_id: row.get(1)?,
                    device_name: row.get(2)?,
                    platform: row.get(3)?,
                    is_active: row.get::<_, i64>(4)? != 0,
                    last_seen: row.get(5)?,
                }))
            } else {
                Ok(None)
            }
        })
        .await
    }

    pub async fn store_session_data(&self, key: &str, data: &[u8]) -> crate::errors::Result<()> {
        let key = key.to_owned();
        let data = data.to_vec();
        self.with_connection(move |conn| {
            conn.execute(
                r#"
                INSERT OR REPLACE INTO session_data (key, value)
                VALUES (?1, ?2)
                "#,
                rusqlite::params![key, data],
            )
            .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            Ok(())
        })
        .await
    }

    pub async fn load_session_data(&self, key: &str) -> crate::errors::Result<Option<Vec<u8>>> {
        let key = key.to_owned();
        self.with_connection(move |conn| {
            let mut stmt = conn
                .prepare("SELECT value FROM session_data WHERE key = ?1")
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            let mut rows = stmt
                .query(rusqlite::params![key])
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            if let Some(row) = rows
                .next()
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?
            {
                Ok(Some(row.get(0)?))
            } else {
                Ok(None)
            }
        })
        .await
    }

    pub async fn delete_session_data(&self, key: &str) -> crate::errors::Result<()> {
        let key = key.to_owned();
        self.with_connection(move |conn| {
            conn.execute(
                "DELETE FROM session_data WHERE key = ?1",
                rusqlite::params![key],
            )
            .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            Ok(())
        })
        .await
    }

    pub async fn store_session_key(
        &self,
        session_id: i64,
        key: im_protocol::client::storage::SessionKey,
    ) -> crate::errors::Result<()> {
        self.with_connection(move |conn| {
            conn.execute(
                r#"
                INSERT OR REPLACE INTO session_keys (session_id, symmetric_key, expires_at)
                VALUES (?1, ?2, ?3)
                "#,
                rusqlite::params![session_id, key.symmetric_key.to_vec(), key.expires_at],
            )
            .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            Ok(())
        })
        .await
    }

    pub async fn get_session_key(
        &self,
        session_id: i64,
    ) -> crate::errors::Result<Option<im_protocol::client::storage::SessionKey>> {
        self.with_connection(move |conn| {
            let mut stmt = conn
                .prepare("SELECT symmetric_key, expires_at FROM session_keys WHERE session_id = ?1")
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            let mut rows = stmt
                .query(rusqlite::params![session_id])
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            if let Some(row) = rows
                .next()
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?
            {
                let bytes: Vec<u8> = row.get(0)?;
                let mut symmetric_key = [0u8; 32];
                let len = bytes.len().min(32);
                symmetric_key[..len].copy_from_slice(&bytes[..len]);
                Ok(Some(im_protocol::client::storage::SessionKey::new(
                    symmetric_key,
                    row.get(1)?,
                )))
            } else {
                Ok(None)
            }
        })
        .await
    }

    pub async fn delete_session_key(&self, session_id: i64) -> crate::errors::Result<()> {
        self.with_connection(move |conn| {
            conn.execute(
                "DELETE FROM session_keys WHERE session_id = ?1",
                rusqlite::params![session_id],
            )
            .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            Ok(())
        })
        .await
    }

    pub async fn store_device_record(
        &self,
        record: im_protocol::client::storage::DeviceRecord,
    ) -> crate::errors::Result<()> {
        self.with_connection(move |conn| {
            conn.execute(
                r#"
                INSERT OR REPLACE INTO device_records
                    (device_id, symmetric_key, device_info, created_at, expires_at)
                VALUES (?1, ?2, ?3, ?4, ?5)
                "#,
                rusqlite::params![
                    record.device_id,
                    record.symmetric_key,
                    record.device_info,
                    record.created_at,
                    record.expires_at
                ],
            )
            .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            Ok(())
        })
        .await
    }

    pub async fn get_device_record(
        &self,
        device_id: i64,
    ) -> crate::errors::Result<Option<im_protocol::client::storage::DeviceRecord>> {
        self.with_connection(move |conn| {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT device_id, symmetric_key, device_info, created_at, expires_at
                    FROM device_records
                    WHERE device_id = ?1
                    "#,
                )
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            let mut rows = stmt
                .query(rusqlite::params![device_id])
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            if let Some(row) = rows
                .next()
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?
            {
                Ok(Some(im_protocol::client::storage::DeviceRecord {
                    device_id: row.get(0)?,
                    symmetric_key: row.get(1)?,
                    device_info: row.get(2)?,
                    created_at: row.get(3)?,
                    expires_at: row.get(4)?,
                }))
            } else {
                Ok(None)
            }
        })
        .await
    }

    pub async fn get_stats(&self) -> crate::errors::Result<crate::storage_manager::StorageStats> {
        self.with_connection(move |conn| {
            let message_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            let session_key_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM session_keys", [], |row| row.get(0))
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            let device_record_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM device_records", [], |row| row.get(0))
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;

            let page_count: i64 = conn
                .query_row("PRAGMA page_count", [], |row| row.get(0))
                .unwrap_or(0);
            let page_size: i64 = conn
                .query_row("PRAGMA page_size", [], |row| row.get(0))
                .unwrap_or(0);
            let total_size_bytes = if page_count > 0 && page_size > 0 {
                Some((page_count * page_size) as u64)
            } else {
                None
            };

            Ok(crate::storage_manager::StorageStats {
                message_count: message_count as usize,
                session_key_count: session_key_count as usize,
                device_record_count: device_record_count as usize,
                total_size_bytes,
            })
        })
        .await
    }

    pub async fn clear_all(&self) -> crate::errors::Result<()> {
        self.with_connection(move |conn| {
            let transaction = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|error| crate::errors::SdkError::InternalError(error.to_string()))?;
            transaction
                .execute("DELETE FROM messages", [])
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            transaction
                .execute("DELETE FROM session_keys", [])
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            transaction
                .execute("DELETE FROM device_records", [])
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            transaction
                .execute("DELETE FROM session_data", [])
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            transaction
                .execute("DELETE FROM device_info", [])
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            transaction
                .commit()
                .map_err(|error| crate::errors::SdkError::InternalError(error.to_string()))?;
            Ok(())
        })
        .await
    }

    pub async fn cleanup_expired(&self) -> crate::errors::Result<usize> {
        self.with_connection(move |conn| {
            let transaction = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|error| crate::errors::SdkError::InternalError(error.to_string()))?;
            let now = crate::time::utc_now().timestamp();
            let deleted_keys = transaction
                .execute(
                    "DELETE FROM session_keys WHERE expires_at <= ?1",
                    rusqlite::params![now],
                )
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            let deleted_records = transaction
                .execute(
                    "DELETE FROM device_records WHERE expires_at <= ?1",
                    rusqlite::params![now],
                )
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            transaction
                .commit()
                .map_err(|error| crate::errors::SdkError::InternalError(error.to_string()))?;
            Ok(deleted_keys + deleted_records)
        })
        .await
    }

    pub async fn cleanup_older_than(&self, days: u32) -> crate::errors::Result<usize> {
        self.with_connection(move |conn| {
            let cutoff = crate::time::utc_now() - chrono::Duration::days(days as i64);
            let cutoff_ts = cutoff.timestamp_millis();
            let deleted = conn
                .execute(
                    "DELETE FROM messages WHERE timestamp < ?1",
                    rusqlite::params![cutoff_ts],
                )
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            Ok(deleted)
        })
        .await
    }

    pub async fn get_messages_older_than(
        &self,
        timestamp: i64,
        limit: usize,
    ) -> crate::errors::Result<Vec<crate::messaging_client::Message>> {
        self.with_connection(move |conn| {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT id, from_user, to_user, content, timestamp, message_type, is_read
                    FROM messages
                    WHERE timestamp < ?1
                    ORDER BY timestamp ASC
                    LIMIT ?2
                    "#,
                )
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;

            let rows = stmt
                .query_map(rusqlite::params![timestamp, limit as i64], |row| {
                    Ok(crate::messaging_client::Message {
                        id: row.get(0)?,
                        from_user: row.get(1)?,
                        to_user: row.get(2)?,
                        content: row.get(3)?,
                        timestamp: row.get(4)?,
                        message_type: row.get(5)?,
                        is_read: row.get::<_, i64>(6)? != 0,
                    })
                })
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;

            let mut messages = Vec::new();
            for msg in rows {
                messages
                    .push(msg.map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?);
            }
            Ok(messages)
        })
        .await
    }

    pub async fn delete_messages_preserving_metadata(
        &self,
        message_ids: &[i64],
    ) -> crate::errors::Result<usize> {
        if message_ids.is_empty() {
            return Ok(0);
        }

        let message_ids = message_ids.to_vec();
        self.with_connection(move |conn| {
            let placeholders = std::iter::repeat("?")
                .take(message_ids.len())
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!("DELETE FROM messages WHERE id IN ({})", placeholders);
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            let params = rusqlite::params_from_iter(message_ids.iter());
            let deleted = stmt
                .execute(params)
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            Ok(deleted)
        })
        .await
    }

    pub async fn get_conversation_message_counts(
        &self,
    ) -> crate::errors::Result<std::collections::HashMap<i64, usize>> {
        self.with_connection(move |conn| {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT
                        CASE
                            WHEN from_user < to_user THEN from_user * 1000000 + to_user
                            ELSE to_user * 1000000 + from_user
                        END AS conversation_id,
                        COUNT(*)
                    FROM messages
                    GROUP BY conversation_id
                    "#,
                )
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            let mut rows = stmt
                .query([])
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
            let mut counts = std::collections::HashMap::new();
            while let Some(row) = rows
                .next()
                .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?
            {
                let conversation_id: i64 = row.get(0)?;
                let count: i64 = row.get(1)?;
                counts.insert(conversation_id, count as usize);
            }
            Ok(counts)
        })
        .await
    }

    pub async fn cleanup_conversation_excess(
        &self,
        conversation_limits: &std::collections::HashMap<i64, usize>,
    ) -> crate::errors::Result<usize> {
        if conversation_limits.is_empty() {
            return Ok(0);
        }

        let conversation_limits = conversation_limits.clone();
        self.with_connection(move |conn| {
            let transaction = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|error| crate::errors::SdkError::InternalError(error.to_string()))?;
            let mut total_deleted = 0usize;

            for (conversation_id, limit) in conversation_limits.iter() {
                let mut stmt = transaction
                    .prepare(
                        r#"
                        SELECT id
                        FROM messages
                        WHERE (
                            CASE
                                WHEN from_user < to_user THEN from_user * 1000000 + to_user
                                ELSE to_user * 1000000 + from_user
                            END
                        ) = ?1
                        ORDER BY timestamp DESC
                        "#,
                    )
                    .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
                let rows = stmt
                    .query_map(rusqlite::params![conversation_id], |row| {
                        row.get::<_, i64>(0)
                    })
                    .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;

                let mut ids = Vec::new();
                for row in rows {
                    ids.push(
                        row.map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?,
                    );
                }

                if ids.len() > *limit {
                    let to_delete = &ids[*limit..];
                    let placeholders = std::iter::repeat("?")
                        .take(to_delete.len())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let sql = format!("DELETE FROM messages WHERE id IN ({})", placeholders);
                    let mut delete_stmt = transaction
                        .prepare(&sql)
                        .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
                    let deleted = delete_stmt
                        .execute(rusqlite::params_from_iter(to_delete.iter()))
                        .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
                    total_deleted += deleted;
                }
            }

            transaction
                .commit()
                .map_err(|error| crate::errors::SdkError::InternalError(error.to_string()))?;
            Ok(total_deleted)
        })
        .await
    }
}

#[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
mod wasm_file_cache;
#[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
pub(crate) use wasm_file_cache::WasmFileCacheStorage;

// WASM storage implementation backed by sqlite-wasm-rs.
#[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
pub struct WasmStorage {
    db: std::rc::Rc<std::cell::RefCell<WasmDbHandle>>,
}

#[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
struct WasmDbHandle {
    db: *mut sqlite_wasm_rs::sqlite3,
}

#[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
impl Drop for WasmDbHandle {
    fn drop(&mut self) {
        unsafe {
            sqlite_wasm_rs::sqlite3_close(self.db);
        }
    }
}

#[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
impl WasmStorage {
    pub async fn new(db_name: &str) -> crate::errors::Result<Self> {
        let db = Self::open_db(db_name)?;
        Self::initialize_schema(db)?;
        Ok(Self {
            db: std::rc::Rc::new(std::cell::RefCell::new(WasmDbHandle { db })),
        })
    }

    fn open_db(db_name: &str) -> crate::errors::Result<*mut sqlite_wasm_rs::sqlite3> {
        let name = if db_name.is_empty() {
            "mp_messaging.db"
        } else {
            db_name
        };
        let c_name = std::ffi::CString::new(name)
            .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
        let mut db = std::ptr::null_mut();
        let rc = unsafe {
            sqlite_wasm_rs::sqlite3_open_v2(
                c_name.as_ptr(),
                &mut db as *mut _,
                sqlite_wasm_rs::SQLITE_OPEN_READWRITE | sqlite_wasm_rs::SQLITE_OPEN_CREATE,
                std::ptr::null(),
            )
        };
        if rc != sqlite_wasm_rs::SQLITE_OK {
            return Err(Self::sqlite_error(db, "sqlite3_open_v2"));
        }
        Ok(db)
    }

    fn initialize_schema(db: *mut sqlite_wasm_rs::sqlite3) -> crate::errors::Result<()> {
        let schema = r#"
            CREATE TABLE IF NOT EXISTS messages (
                id INTEGER PRIMARY KEY,
                from_user INTEGER NOT NULL,
                to_user INTEGER NOT NULL,
                content TEXT NOT NULL,
                timestamp INTEGER NOT NULL,
                message_type INTEGER NOT NULL,
                is_read INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS session_keys (
                session_id INTEGER PRIMARY KEY,
                symmetric_key BLOB NOT NULL,
                expires_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS device_records (
                device_id INTEGER PRIMARY KEY,
                symmetric_key BLOB NOT NULL,
                device_info TEXT,
                created_at INTEGER NOT NULL,
                expires_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS session_data (
                key TEXT PRIMARY KEY,
                value BLOB NOT NULL
            );

            CREATE TABLE IF NOT EXISTS device_info (
                device_id INTEGER PRIMARY KEY,
                user_id INTEGER NOT NULL,
                device_name TEXT NOT NULL,
                platform TEXT NOT NULL,
                is_active INTEGER NOT NULL,
                last_seen INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_messages_timestamp ON messages(timestamp DESC);
        "#;
        Self::exec_sql(db, schema)
    }

    fn with_db<T>(
        &self,
        f: impl FnOnce(*mut sqlite_wasm_rs::sqlite3) -> crate::errors::Result<T>,
    ) -> crate::errors::Result<T> {
        let db = self.db.borrow().db;
        f(db)
    }

    fn sqlite_error(db: *mut sqlite_wasm_rs::sqlite3, context: &str) -> crate::errors::SdkError {
        let msg = unsafe {
            let ptr = sqlite_wasm_rs::sqlite3_errmsg(db);
            if ptr.is_null() {
                context.to_string()
            } else {
                std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        };
        crate::errors::SdkError::InternalError(format!("{}: {}", context, msg))
    }

    fn exec_sql(db: *mut sqlite_wasm_rs::sqlite3, sql: &str) -> crate::errors::Result<()> {
        let c_sql = std::ffi::CString::new(sql)
            .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
        let rc = unsafe {
            sqlite_wasm_rs::sqlite3_exec(
                db,
                c_sql.as_ptr(),
                None,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if rc != sqlite_wasm_rs::SQLITE_OK {
            return Err(Self::sqlite_error(db, "sqlite3_exec"));
        }
        Ok(())
    }

    fn prepare(
        db: *mut sqlite_wasm_rs::sqlite3,
        sql: &str,
    ) -> crate::errors::Result<*mut sqlite_wasm_rs::sqlite3_stmt> {
        let c_sql = std::ffi::CString::new(sql)
            .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
        let mut stmt = std::ptr::null_mut();
        let rc = unsafe {
            sqlite_wasm_rs::sqlite3_prepare_v2(
                db,
                c_sql.as_ptr(),
                -1,
                &mut stmt as *mut _,
                std::ptr::null_mut(),
            )
        };
        if rc != sqlite_wasm_rs::SQLITE_OK {
            return Err(Self::sqlite_error(db, "sqlite3_prepare_v2"));
        }
        Ok(stmt)
    }

    fn finalize(stmt: *mut sqlite_wasm_rs::sqlite3_stmt) {
        unsafe {
            sqlite_wasm_rs::sqlite3_finalize(stmt);
        }
    }

    fn bind_int64(
        stmt: *mut sqlite_wasm_rs::sqlite3_stmt,
        index: i32,
        value: i64,
    ) -> crate::errors::Result<()> {
        let rc = unsafe { sqlite_wasm_rs::sqlite3_bind_int64(stmt, index, value) };
        if rc != sqlite_wasm_rs::SQLITE_OK {
            return Err(crate::errors::SdkError::InternalError(
                "sqlite3_bind_int64 failed".to_string(),
            ));
        }
        Ok(())
    }

    fn bind_blob(
        stmt: *mut sqlite_wasm_rs::sqlite3_stmt,
        index: i32,
        value: &[u8],
    ) -> crate::errors::Result<()> {
        let rc = unsafe {
            sqlite_wasm_rs::sqlite3_bind_blob(
                stmt,
                index,
                value.as_ptr().cast(),
                value.len() as i32,
                None,
            )
        };
        if rc != sqlite_wasm_rs::SQLITE_OK {
            return Err(crate::errors::SdkError::InternalError(
                "sqlite3_bind_blob failed".to_string(),
            ));
        }
        Ok(())
    }

    fn bind_null(stmt: *mut sqlite_wasm_rs::sqlite3_stmt, index: i32) -> crate::errors::Result<()> {
        let rc = unsafe { sqlite_wasm_rs::sqlite3_bind_null(stmt, index) };
        if rc != sqlite_wasm_rs::SQLITE_OK {
            return Err(crate::errors::SdkError::InternalError(
                "sqlite3_bind_null failed".to_string(),
            ));
        }
        Ok(())
    }

    fn bind_text(
        stmt: *mut sqlite_wasm_rs::sqlite3_stmt,
        index: i32,
        value: &str,
    ) -> crate::errors::Result<std::ffi::CString> {
        let c_value = std::ffi::CString::new(value)
            .map_err(|e| crate::errors::SdkError::InternalError(e.to_string()))?;
        let rc =
            unsafe { sqlite_wasm_rs::sqlite3_bind_text(stmt, index, c_value.as_ptr(), -1, None) };
        if rc != sqlite_wasm_rs::SQLITE_OK {
            return Err(crate::errors::SdkError::InternalError(
                "sqlite3_bind_text failed".to_string(),
            ));
        }
        Ok(c_value)
    }

    fn step(
        db: *mut sqlite_wasm_rs::sqlite3,
        stmt: *mut sqlite_wasm_rs::sqlite3_stmt,
    ) -> crate::errors::Result<i32> {
        let rc = unsafe { sqlite_wasm_rs::sqlite3_step(stmt) };
        if rc == sqlite_wasm_rs::SQLITE_ROW || rc == sqlite_wasm_rs::SQLITE_DONE {
            Ok(rc)
        } else {
            Err(Self::sqlite_error(db, "sqlite3_step"))
        }
    }

    fn column_text(
        stmt: *mut sqlite_wasm_rs::sqlite3_stmt,
        col: i32,
    ) -> crate::errors::Result<String> {
        unsafe {
            let ptr = sqlite_wasm_rs::sqlite3_column_text(stmt, col);
            if ptr.is_null() {
                return Ok(String::new());
            }
            let len = sqlite_wasm_rs::sqlite3_column_bytes(stmt, col);
            let bytes = std::slice::from_raw_parts(ptr, len as usize);
            Ok(String::from_utf8_lossy(bytes).into_owned())
        }
    }

    fn column_blob(
        stmt: *mut sqlite_wasm_rs::sqlite3_stmt,
        col: i32,
    ) -> crate::errors::Result<Vec<u8>> {
        unsafe {
            let ptr = sqlite_wasm_rs::sqlite3_column_blob(stmt, col);
            if ptr.is_null() {
                return Ok(Vec::new());
            }
            let len = sqlite_wasm_rs::sqlite3_column_bytes(stmt, col);
            let bytes = std::slice::from_raw_parts(ptr.cast(), len as usize);
            Ok(bytes.to_vec())
        }
    }

    fn column_int64(stmt: *mut sqlite_wasm_rs::sqlite3_stmt, col: i32) -> i64 {
        unsafe { sqlite_wasm_rs::sqlite3_column_int64(stmt, col) }
    }

    fn query_single_int(&self, sql: &str) -> crate::errors::Result<i64> {
        self.with_db(|db| {
            let stmt = Self::prepare(db, sql)?;
            let rc = Self::step(db, stmt)?;
            let value = if rc == sqlite_wasm_rs::SQLITE_ROW {
                Self::column_int64(stmt, 0)
            } else {
                0
            };
            Self::finalize(stmt);
            Ok(value)
        })
    }

    pub async fn store_message(
        &self,
        message: &crate::messaging_client::Message,
    ) -> crate::errors::Result<()> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                INSERT OR REPLACE INTO messages
                    (id, from_user, to_user, content, timestamp, message_type, is_read)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                "#,
            )?;
            let _content = Self::bind_text(stmt, 4, &message.content)?;
            Self::bind_int64(stmt, 1, message.id)?;
            Self::bind_int64(stmt, 2, message.from_user)?;
            Self::bind_int64(stmt, 3, message.to_user)?;
            Self::bind_int64(stmt, 5, message.timestamp)?;
            Self::bind_int64(stmt, 6, message.message_type as i64)?;
            Self::bind_int64(stmt, 7, if message.is_read { 1 } else { 0 })?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    pub async fn load_messages(
        &self,
        user_id: i64,
        limit: usize,
    ) -> crate::errors::Result<Vec<crate::messaging_client::Message>> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                SELECT id, from_user, to_user, content, timestamp, message_type, is_read
                FROM messages
                WHERE from_user = ?1 OR to_user = ?1
                ORDER BY timestamp DESC
                LIMIT ?2
                "#,
            )?;
            Self::bind_int64(stmt, 1, user_id)?;
            Self::bind_int64(stmt, 2, limit as i64)?;

            let mut messages = Vec::new();
            loop {
                let rc = Self::step(db, stmt)?;
                if rc == sqlite_wasm_rs::SQLITE_ROW {
                    let message = crate::messaging_client::Message {
                        id: Self::column_int64(stmt, 0),
                        from_user: Self::column_int64(stmt, 1),
                        to_user: Self::column_int64(stmt, 2),
                        content: Self::column_text(stmt, 3)?,
                        timestamp: Self::column_int64(stmt, 4),
                        message_type: Self::column_int64(stmt, 5) as i32,
                        is_read: Self::column_int64(stmt, 6) != 0,
                    };
                    messages.push(message);
                } else {
                    break;
                }
            }
            Self::finalize(stmt);
            Ok(messages)
        })
    }

    pub async fn store_device_info(
        &self,
        device: &crate::messaging_client::ClientDeviceInfo,
    ) -> crate::errors::Result<()> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                INSERT OR REPLACE INTO device_info
                    (device_id, user_id, device_name, platform, is_active, last_seen)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                "#,
            )?;
            let _name = Self::bind_text(stmt, 3, &device.device_name)?;
            let _platform = Self::bind_text(stmt, 4, &device.platform)?;
            Self::bind_int64(stmt, 1, device.device_id)?;
            Self::bind_int64(stmt, 2, device.user_id)?;
            Self::bind_int64(stmt, 5, if device.is_active { 1 } else { 0 })?;
            Self::bind_int64(stmt, 6, device.last_seen)?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    pub async fn load_device_info(
        &self,
    ) -> crate::errors::Result<Option<crate::messaging_client::ClientDeviceInfo>> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                SELECT device_id, user_id, device_name, platform, is_active, last_seen
                FROM device_info
                ORDER BY last_seen DESC
                LIMIT 1
                "#,
            )?;
            let rc = Self::step(db, stmt)?;
            if rc == sqlite_wasm_rs::SQLITE_ROW {
                let info = crate::messaging_client::ClientDeviceInfo {
                    device_id: Self::column_int64(stmt, 0),
                    user_id: Self::column_int64(stmt, 1),
                    device_name: Self::column_text(stmt, 2)?,
                    platform: Self::column_text(stmt, 3)?,
                    is_active: Self::column_int64(stmt, 4) != 0,
                    last_seen: Self::column_int64(stmt, 5),
                };
                Self::finalize(stmt);
                Ok(Some(info))
            } else {
                Self::finalize(stmt);
                Ok(None)
            }
        })
    }

    pub async fn store_session_data(&self, key: &str, data: &[u8]) -> crate::errors::Result<()> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                "INSERT OR REPLACE INTO session_data (key, value) VALUES (?1, ?2)",
            )?;
            let _key = Self::bind_text(stmt, 1, key)?;
            Self::bind_blob(stmt, 2, data)?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    pub async fn load_session_data(&self, key: &str) -> crate::errors::Result<Option<Vec<u8>>> {
        self.with_db(|db| {
            let stmt = Self::prepare(db, "SELECT value FROM session_data WHERE key = ?1")?;
            let _key = Self::bind_text(stmt, 1, key)?;
            let rc = Self::step(db, stmt)?;
            if rc == sqlite_wasm_rs::SQLITE_ROW {
                let value = Self::column_blob(stmt, 0)?;
                Self::finalize(stmt);
                Ok(Some(value))
            } else {
                Self::finalize(stmt);
                Ok(None)
            }
        })
    }

    pub async fn delete_session_data(&self, key: &str) -> crate::errors::Result<()> {
        self.with_db(|db| {
            let stmt = Self::prepare(db, "DELETE FROM session_data WHERE key = ?1")?;
            let _key = Self::bind_text(stmt, 1, key)?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    pub async fn store_session_key(
        &self,
        session_id: i64,
        key: im_protocol::client::storage::SessionKey,
    ) -> crate::errors::Result<()> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                "INSERT OR REPLACE INTO session_keys (session_id, symmetric_key, expires_at) VALUES (?1, ?2, ?3)",
            )?;
            Self::bind_int64(stmt, 1, session_id)?;
            Self::bind_blob(stmt, 2, &key.symmetric_key)?;
            Self::bind_int64(stmt, 3, key.expires_at)?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    pub async fn get_session_key(
        &self,
        session_id: i64,
    ) -> crate::errors::Result<Option<im_protocol::client::storage::SessionKey>> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                "SELECT symmetric_key, expires_at FROM session_keys WHERE session_id = ?1",
            )?;
            Self::bind_int64(stmt, 1, session_id)?;
            let rc = Self::step(db, stmt)?;
            if rc == sqlite_wasm_rs::SQLITE_ROW {
                let bytes = Self::column_blob(stmt, 0)?;
                let mut symmetric_key = [0u8; 32];
                let len = bytes.len().min(32);
                symmetric_key[..len].copy_from_slice(&bytes[..len]);
                let expires_at = Self::column_int64(stmt, 1);
                Self::finalize(stmt);
                Ok(Some(im_protocol::client::storage::SessionKey::new(
                    symmetric_key,
                    expires_at,
                )))
            } else {
                Self::finalize(stmt);
                Ok(None)
            }
        })
    }

    pub async fn delete_session_key(&self, session_id: i64) -> crate::errors::Result<()> {
        self.with_db(|db| {
            let stmt = Self::prepare(db, "DELETE FROM session_keys WHERE session_id = ?1")?;
            Self::bind_int64(stmt, 1, session_id)?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    pub async fn store_device_record(
        &self,
        record: im_protocol::client::storage::DeviceRecord,
    ) -> crate::errors::Result<()> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                INSERT OR REPLACE INTO device_records
                    (device_id, symmetric_key, device_info, created_at, expires_at)
                VALUES (?1, ?2, ?3, ?4, ?5)
                "#,
            )?;
            Self::bind_int64(stmt, 1, record.device_id)?;
            Self::bind_blob(stmt, 2, &record.symmetric_key)?;
            let _info = match record.device_info.as_ref() {
                Some(info) => Some(Self::bind_text(stmt, 3, info)?),
                None => {
                    Self::bind_null(stmt, 3)?;
                    None
                }
            };
            Self::bind_int64(stmt, 4, record.created_at)?;
            Self::bind_int64(stmt, 5, record.expires_at)?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    pub async fn get_device_record(
        &self,
        device_id: i64,
    ) -> crate::errors::Result<Option<im_protocol::client::storage::DeviceRecord>> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                SELECT device_id, symmetric_key, device_info, created_at, expires_at
                FROM device_records
                WHERE device_id = ?1
                "#,
            )?;
            Self::bind_int64(stmt, 1, device_id)?;
            let rc = Self::step(db, stmt)?;
            if rc == sqlite_wasm_rs::SQLITE_ROW {
                let record = im_protocol::client::storage::DeviceRecord {
                    device_id: Self::column_int64(stmt, 0),
                    symmetric_key: Self::column_blob(stmt, 1)?,
                    device_info: {
                        let text = Self::column_text(stmt, 2)?;
                        if text.is_empty() {
                            None
                        } else {
                            Some(text)
                        }
                    },
                    created_at: Self::column_int64(stmt, 3),
                    expires_at: Self::column_int64(stmt, 4),
                };
                Self::finalize(stmt);
                Ok(Some(record))
            } else {
                Self::finalize(stmt);
                Ok(None)
            }
        })
    }

    pub async fn get_stats(&self) -> crate::errors::Result<crate::storage_manager::StorageStats> {
        let message_count = self.query_single_int("SELECT COUNT(*) FROM messages")? as usize;
        let session_key_count =
            self.query_single_int("SELECT COUNT(*) FROM session_keys")? as usize;
        let device_record_count =
            self.query_single_int("SELECT COUNT(*) FROM device_records")? as usize;

        let page_count = self.query_single_int("PRAGMA page_count").unwrap_or(0);
        let page_size = self.query_single_int("PRAGMA page_size").unwrap_or(0);
        let total_size_bytes = if page_count > 0 && page_size > 0 {
            Some((page_count * page_size) as u64)
        } else {
            None
        };

        Ok(crate::storage_manager::StorageStats {
            message_count,
            session_key_count,
            device_record_count,
            total_size_bytes,
        })
    }

    pub async fn clear_all(&self) -> crate::errors::Result<()> {
        self.with_db(|db| {
            Self::exec_sql(db, "DELETE FROM messages")?;
            Self::exec_sql(db, "DELETE FROM session_keys")?;
            Self::exec_sql(db, "DELETE FROM device_records")?;
            Self::exec_sql(db, "DELETE FROM session_data")?;
            Self::exec_sql(db, "DELETE FROM device_info")?;
            Ok(())
        })
    }

    pub async fn cleanup_expired(&self) -> crate::errors::Result<usize> {
        let now = crate::time::utc_now().timestamp();
        self.with_db(|db| {
            let stmt_keys = Self::prepare(db, "DELETE FROM session_keys WHERE expires_at <= ?1")?;
            Self::bind_int64(stmt_keys, 1, now)?;
            let rc = Self::step(db, stmt_keys)?;
            let deleted_keys = if rc == sqlite_wasm_rs::SQLITE_DONE {
                unsafe { sqlite_wasm_rs::sqlite3_changes(db) as usize }
            } else {
                0
            };
            Self::finalize(stmt_keys);

            let stmt_records =
                Self::prepare(db, "DELETE FROM device_records WHERE expires_at <= ?1")?;
            Self::bind_int64(stmt_records, 1, now)?;
            let _ = Self::step(db, stmt_records)?;
            let deleted_records = unsafe { sqlite_wasm_rs::sqlite3_changes(db) as usize };
            Self::finalize(stmt_records);

            Ok(deleted_keys + deleted_records)
        })
    }

    pub async fn cleanup_older_than(&self, days: u32) -> crate::errors::Result<usize> {
        let cutoff = crate::time::utc_now() - chrono::Duration::days(days as i64);
        let cutoff_ts = cutoff.timestamp_millis();
        self.with_db(|db| {
            let stmt = Self::prepare(db, "DELETE FROM messages WHERE timestamp < ?1")?;
            Self::bind_int64(stmt, 1, cutoff_ts)?;
            let _ = Self::step(db, stmt)?;
            let deleted = unsafe { sqlite_wasm_rs::sqlite3_changes(db) as usize };
            Self::finalize(stmt);
            Ok(deleted)
        })
    }

    pub async fn get_messages_older_than(
        &self,
        timestamp: i64,
        limit: usize,
    ) -> crate::errors::Result<Vec<crate::messaging_client::Message>> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                SELECT id, from_user, to_user, content, timestamp, message_type, is_read
                FROM messages
                WHERE timestamp < ?1
                ORDER BY timestamp ASC
                LIMIT ?2
                "#,
            )?;
            Self::bind_int64(stmt, 1, timestamp)?;
            Self::bind_int64(stmt, 2, limit as i64)?;

            let mut messages = Vec::new();
            loop {
                let rc = Self::step(db, stmt)?;
                if rc == sqlite_wasm_rs::SQLITE_ROW {
                    let message = crate::messaging_client::Message {
                        id: Self::column_int64(stmt, 0),
                        from_user: Self::column_int64(stmt, 1),
                        to_user: Self::column_int64(stmt, 2),
                        content: Self::column_text(stmt, 3)?,
                        timestamp: Self::column_int64(stmt, 4),
                        message_type: Self::column_int64(stmt, 5) as i32,
                        is_read: Self::column_int64(stmt, 6) != 0,
                    };
                    messages.push(message);
                } else {
                    break;
                }
            }
            Self::finalize(stmt);
            Ok(messages)
        })
    }

    pub async fn delete_messages_preserving_metadata(
        &self,
        message_ids: &[i64],
    ) -> crate::errors::Result<usize> {
        if message_ids.is_empty() {
            return Ok(0);
        }
        self.with_db(|db| {
            let placeholders = (0..message_ids.len())
                .map(|i| format!("?{}", i + 1))
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!("DELETE FROM messages WHERE id IN ({})", placeholders);
            let stmt = Self::prepare(db, &sql)?;
            for (idx, id) in message_ids.iter().enumerate() {
                Self::bind_int64(stmt, (idx + 1) as i32, *id)?;
            }
            let _ = Self::step(db, stmt)?;
            let deleted = unsafe { sqlite_wasm_rs::sqlite3_changes(db) as usize };
            Self::finalize(stmt);
            Ok(deleted)
        })
    }

    pub async fn get_conversation_message_counts(
        &self,
    ) -> crate::errors::Result<std::collections::HashMap<i64, usize>> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                SELECT
                    CASE
                        WHEN from_user < to_user THEN from_user * 1000000 + to_user
                        ELSE to_user * 1000000 + from_user
                    END AS conversation_id,
                    COUNT(*)
                FROM messages
                GROUP BY conversation_id
                "#,
            )?;
            let mut counts = std::collections::HashMap::new();
            loop {
                let rc = Self::step(db, stmt)?;
                if rc == sqlite_wasm_rs::SQLITE_ROW {
                    let conversation_id = Self::column_int64(stmt, 0);
                    let count = Self::column_int64(stmt, 1) as usize;
                    counts.insert(conversation_id, count);
                } else {
                    break;
                }
            }
            Self::finalize(stmt);
            Ok(counts)
        })
    }

    pub async fn cleanup_conversation_excess(
        &self,
        conversation_limits: &std::collections::HashMap<i64, usize>,
    ) -> crate::errors::Result<usize> {
        if conversation_limits.is_empty() {
            return Ok(0);
        }

        let mut total_deleted = 0usize;
        for (conversation_id, limit) in conversation_limits.iter() {
            let ids = self.with_db(|db| {
                let stmt = Self::prepare(
                    db,
                    r#"
                    SELECT id
                    FROM messages
                    WHERE (
                        CASE
                            WHEN from_user < to_user THEN from_user * 1000000 + to_user
                            ELSE to_user * 1000000 + from_user
                        END
                    ) = ?1
                    ORDER BY timestamp DESC
                    "#,
                )?;
                Self::bind_int64(stmt, 1, *conversation_id)?;
                let mut ids = Vec::new();
                loop {
                    let rc = Self::step(db, stmt)?;
                    if rc == sqlite_wasm_rs::SQLITE_ROW {
                        ids.push(Self::column_int64(stmt, 0));
                    } else {
                        break;
                    }
                }
                Self::finalize(stmt);
                Ok(ids)
            })?;

            if ids.len() > *limit {
                let to_delete = &ids[*limit..];
                total_deleted += self.delete_messages_preserving_metadata(to_delete).await?;
            }
        }

        Ok(total_deleted)
    }
}

impl std::fmt::Debug for StorageManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StorageManager")
            .field("backend", &"<dyn StorageBackend>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_memory_storage() {
        let storage = StorageManager::memory();

        // Test set and get
        storage
            .set("test_key", b"test_value".to_vec())
            .await
            .unwrap();
        let value = storage.get("test_key").await.unwrap();
        assert_eq!(value, Some(b"test_value".to_vec()));

        // Test exists
        assert!(storage.exists("test_key").await.unwrap());
        assert!(!storage.exists("nonexistent").await.unwrap());

        // Test delete
        storage.delete("test_key").await.unwrap();
        assert!(!storage.exists("test_key").await.unwrap());
    }

    #[tokio::test]
    async fn test_typed_storage() {
        let storage = StorageManager::memory();

        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct TestData {
            name: String,
            value: i32,
        }

        let data = TestData {
            name: "test".to_string(),
            value: 42,
        };

        // Set typed data
        storage.set_typed("typed_key", &data).await.unwrap();

        // Get typed data
        let retrieved: Option<TestData> = storage.get_typed("typed_key").await.unwrap();
        assert_eq!(retrieved, Some(data));
    }

    #[tokio::test]
    async fn test_list_keys_with_prefix() {
        let storage = StorageManager::memory();

        // Set multiple keys
        storage.set("user:1", b"data1".to_vec()).await.unwrap();
        storage.set("user:2", b"data2".to_vec()).await.unwrap();
        storage.set("config:theme", b"dark".to_vec()).await.unwrap();

        // List all keys
        let all_keys = storage.list_keys(None).await.unwrap();
        assert_eq!(all_keys.len(), 3);

        // List keys with prefix
        let user_keys = storage.list_keys(Some("user:")).await.unwrap();
        assert_eq!(user_keys.len(), 2);
        assert!(user_keys.contains(&"user:1".to_string()));
        assert!(user_keys.contains(&"user:2".to_string()));
    }

    #[tokio::test]
    async fn test_storage_size() {
        let storage = StorageManager::memory();

        assert_eq!(storage.size().await.unwrap(), 0);

        storage.set("key1", b"value1".to_vec()).await.unwrap();
        let size1 = storage.size().await.unwrap();
        assert!(size1 > 0);

        storage.set("key2", b"value2".to_vec()).await.unwrap();
        let size2 = storage.size().await.unwrap();
        assert!(size2 > size1);

        storage.clear().await.unwrap();
        assert_eq!(storage.size().await.unwrap(), 0);
    }
}
