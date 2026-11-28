//! 文件管理器模块
//!
//! 提供高级文件管理功能，包括：
//! - 并发上传/下载控制
//! - 文件元数据持久化存储 (Redb/IndexedDB)
//! - 断点续传
//! - 本地缓存管理
//! - 自动缓存清理策略

use crate::errors::{Result, SdkError};
use crate::file_client::FileClient;
use crate::file_models::*;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Weak;
#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::RwLock;
use tokio::sync::Semaphore;

// 重新导出配置
#[cfg(not(target_arch = "wasm32"))]
pub use crate::cache::CacheConfig;

/// 进度回调接口
pub trait ProgressHandler: Send + Sync {
    fn on_progress(&self, current: u64, total: u64);
}

/// 文件管理器配置
#[derive(Debug, Clone)]
pub struct FileManagerConfig {
    /// 并发上传数量限制
    pub max_concurrent_uploads: usize,
    /// 并发下载数量限制
    pub max_concurrent_downloads: usize,
    /// 缓存根目录 (Native模式)
    pub cache_dir: PathBuf,
    /// 数据库路径 (Native模式)
    pub db_path: PathBuf,
}

impl Default for FileManagerConfig {
    fn default() -> Self {
        Self {
            max_concurrent_uploads: 3,
            max_concurrent_downloads: 3,
            cache_dir: std::env::temp_dir().join("mp_files").join("app_0"),
            db_path: std::env::temp_dir()
                .join("mp_files")
                .join("app_0")
                .join("mp_files.db"),
        }
    }
}

impl FileManagerConfig {
    /// 为配置增加 app_id 命名空间，避免多 app_id SDK 实例共享本地缓存/元数据路径。
    pub fn with_app_id(mut self, app_id: i64) -> Self {
        let scope = format!("app_{}", app_id.max(0));
        if !self.cache_dir.ends_with(&scope) {
            self.cache_dir = self.cache_dir.join(&scope);
        }

        let db_name = self
            .db_path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| "mp_files.db".to_string());
        let db_parent = self
            .db_path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let scoped_parent = if db_parent.ends_with(&scope) {
            db_parent
        } else {
            db_parent.join(&scope)
        };
        self.db_path = scoped_parent.join(db_name);
        self
    }
}

/// 本地文件状态
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    Pending,
    Uploading,
    Downloading,
    Completed,
    Failed,
    Paused,
}

/// 本地文件元数据
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalFileMetadata {
    /// 文件ID (可能是临时的 UUID)
    pub id: String,
    /// 服务器文件ID (上传完成后设置)
    pub server_file_id: Option<String>,
    /// 文件名
    pub filename: String,
    /// 文件大小
    pub file_size: i64,
    /// 内容类型
    pub content_type: String,
    /// 存储桶
    pub bucket: String,
    /// 加密类型
    pub encrypt_type: EncryptType,
    /// 加密密钥 (Base64)
    pub encryption_key: Option<String>,
    /// 本地存储路径 (Native模式)
    pub local_path: Option<String>,
    /// 分片大小
    pub chunk_size: Option<usize>,
    /// MD5
    pub md5: Option<String>,
    /// 状态
    pub status: FileStatus,
    /// 已上传的分片
    pub uploaded_parts: Vec<PartInfo>,
    /// 已上传的字节数 (用于断点续传或统计)
    pub uploaded_bytes: i64,
    /// 已下载的字节数
    pub downloaded_bytes: i64,
    /// 创建时间
    pub created_at: DateTime<Utc>,
    /// 最后访问时间
    pub last_accessed_at: DateTime<Utc>,
    /// 上传ID (用于分片上传)
    pub upload_id: Option<String>,
    /// 总分片数
    pub total_parts: Option<i32>,
}

use std::collections::HashMap;

/// 文件管理器统计
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FileManagerStats {
    /// 缓存文件总数
    pub total_files: usize,
    /// 缓存总大小
    pub total_size: i64,
    /// 按桶统计文件数量
    pub bucket_counts: HashMap<String, usize>,
    /// 按桶统计文件大小
    pub bucket_sizes: HashMap<String, i64>,
    /// 按类型统计文件数量
    pub type_counts: HashMap<String, usize>,
    /// 按类型统计文件大小
    pub type_sizes: HashMap<String, i64>,
}

/// 元数据存储接口
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait MetadataStore: Send + Sync {
    /// 初始化存储
    async fn init(&self) -> Result<()>;
    /// 保存元数据
    async fn save(&self, metadata: &LocalFileMetadata) -> Result<()>;
    /// 获取元数据
    async fn get(&self, id: &str) -> Result<Option<LocalFileMetadata>>;
    /// 删除元数据
    async fn delete(&self, id: &str) -> Result<()>;
    /// 列出所有元数据
    async fn list(&self) -> Result<Vec<LocalFileMetadata>>;
    /// 清理所有数据
    async fn clear(&self) -> Result<()>;
}

// ----------------------------------------------------------------------------
// Native Implementation (Redb)
// ----------------------------------------------------------------------------

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
#[cfg(not(target_arch = "wasm32"))]
use redb::ReadableTable;
#[cfg(not(target_arch = "wasm32"))]
const FILE_MANAGER_FILES_TABLE: redb::TableDefinition<&str, &[u8]> =
    redb::TableDefinition::new("files");
#[cfg(not(target_arch = "wasm32"))]
const FILE_MANAGER_META_TABLE: redb::TableDefinition<&str, u64> =
    redb::TableDefinition::new("meta");
#[cfg(not(target_arch = "wasm32"))]
const FILE_MANAGER_SCHEMA_VERSION_KEY: &str = "schema_version";
#[cfg(not(target_arch = "wasm32"))]
const FILE_MANAGER_SCHEMA_VERSION: u64 = 1;

#[cfg(not(target_arch = "wasm32"))]
pub struct RedbStore {
    db_path: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl RedbStore {
    pub fn new(path: PathBuf) -> Self {
        Self { db_path: path }
    }

    fn open_db(&self) -> Result<redb::Database> {
        redb::Database::create(&self.db_path)
            .map_err(|e| SdkError::Io(format!("无法打开数据库: {}", e)))
    }

    fn ensure_schema(&self, db: &redb::Database) -> Result<()> {
        let write_txn = db
            .begin_write()
            .map_err(|e| SdkError::Io(format!("无法开启事务: {}", e)))?;
        {
            let _files = write_txn
                .open_table(FILE_MANAGER_FILES_TABLE)
                .map_err(|e| SdkError::Io(format!("无法创建 files 表: {}", e)))?;
            let mut meta = write_txn
                .open_table(FILE_MANAGER_META_TABLE)
                .map_err(|e| SdkError::Io(format!("无法创建 meta 表: {}", e)))?;
            let current = meta
                .get(FILE_MANAGER_SCHEMA_VERSION_KEY)
                .map_err(|e| SdkError::Io(format!("读取 schema version 失败: {}", e)))?
                .map(|v| v.value())
                .unwrap_or(0);
            if current < FILE_MANAGER_SCHEMA_VERSION {
                meta.insert(FILE_MANAGER_SCHEMA_VERSION_KEY, FILE_MANAGER_SCHEMA_VERSION)
                    .map_err(|e| SdkError::Io(format!("写入 schema version 失败: {}", e)))?;
            }
        }
        write_txn
            .commit()
            .map_err(|e| SdkError::Io(format!("无法提交事务: {}", e)))?;
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl MetadataStore for RedbStore {
    async fn init(&self) -> Result<()> {
        let db = self.open_db()?;
        self.ensure_schema(&db)
    }

    async fn save(&self, metadata: &LocalFileMetadata) -> Result<()> {
        let db = self.open_db()?;
        let write_txn = db
            .begin_write()
            .map_err(|e| SdkError::Io(format!("无法开启事务: {}", e)))?;

        {
            let mut table = write_txn
                .open_table(FILE_MANAGER_FILES_TABLE)
                .map_err(|e| SdkError::Io(format!("无法打开表: {}", e)))?;

            let json =
                serde_json::to_vec(metadata).map_err(|e| SdkError::Serialization(e.to_string()))?;

            table
                .insert(metadata.id.as_str(), json.as_slice())
                .map_err(|e| SdkError::Io(format!("写入失败: {}", e)))?;

            // 如果有 server_file_id，也可以建立索引，这里简单起见只存主键
            // 实际可能需要二级索引
        }

        write_txn
            .commit()
            .map_err(|e| SdkError::Io(format!("无法提交事务: {}", e)))?;

        Ok(())
    }

    async fn get(&self, id: &str) -> Result<Option<LocalFileMetadata>> {
        let db = self.open_db()?;
        let read_txn = db
            .begin_read()
            .map_err(|e| SdkError::Io(format!("无法开启读事务: {}", e)))?;

        let table = read_txn
            .open_table(FILE_MANAGER_FILES_TABLE)
            .map_err(|e| SdkError::Io(format!("无法打开表: {}", e)))?;

        // 1. Try Lookup by ID (local UUID)
        let result = table
            .get(id)
            .map_err(|e| SdkError::Io(format!("读取失败: {}", e)))?;

        if let Some(value) = result {
            let metadata: LocalFileMetadata = serde_json::from_slice(value.value())
                .map_err(|e| SdkError::Serialization(e.to_string()))?;
            return Ok(Some(metadata));
        }

        // 2. Fallback: Scan for server_file_id
        // NOTE: This is O(N). For production, use a secondary index.
        let iter = table
            .iter()
            .map_err(|e| SdkError::Io(format!("遍历失败: {}", e)))?;

        for item in iter {
            let (_, value) = item.map_err(|e| SdkError::Io(format!("读取项读取失败: {}", e)))?;
            let metadata: LocalFileMetadata = serde_json::from_slice(value.value())
                .map_err(|e| SdkError::Serialization(e.to_string()))?;

            if let Some(sid) = &metadata.server_file_id {
                if sid == id {
                    return Ok(Some(metadata));
                }
            }
        }

        Ok(None)
    }

    async fn delete(&self, id: &str) -> Result<()> {
        let db = self.open_db()?;
        let write_txn = db
            .begin_write()
            .map_err(|e| SdkError::Io(format!("无法开启事务: {}", e)))?;

        {
            let mut table = write_txn
                .open_table(FILE_MANAGER_FILES_TABLE)
                .map_err(|e| SdkError::Io(format!("无法打开表: {}", e)))?;

            table
                .remove(id)
                .map_err(|e| SdkError::Io(format!("删除失败: {}", e)))?;
        }

        write_txn
            .commit()
            .map_err(|e| SdkError::Io(format!("无法提交事务: {}", e)))?;
        Ok(())
    }

    async fn list(&self) -> Result<Vec<LocalFileMetadata>> {
        let db = self.open_db()?;
        let read_txn = db
            .begin_read()
            .map_err(|e| SdkError::Io(format!("无法开启读事务: {}", e)))?;

        let table = read_txn
            .open_table(FILE_MANAGER_FILES_TABLE)
            .map_err(|e| SdkError::Io(format!("无法打开表: {}", e)))?;

        let mut list = Vec::new();
        // Redb iter requires handling errors
        let iter = table
            .iter()
            .map_err(|e| SdkError::Io(format!("遍历失败: {}", e)))?;

        for item in iter {
            let (_, value) = item.map_err(|e| SdkError::Io(format!("迭代项读取失败: {}", e)))?;
            let metadata: LocalFileMetadata = serde_json::from_slice(value.value())
                .map_err(|e| SdkError::Serialization(e.to_string()))?;
            list.push(metadata);
        }

        Ok(list)
    }

    async fn clear(&self) -> Result<()> {
        // Drop table or iterate delete
        let db = self.open_db()?;
        let write_txn = db
            .begin_write()
            .map_err(|e| SdkError::Io(format!("无法开启事务: {}", e)))?;

        {
            let table = write_txn
                .open_table(FILE_MANAGER_FILES_TABLE)
                .map_err(|e| SdkError::Io(format!("无法打开表: {}", e)))?;

            // clear is not directly available on table in older redb versions, checking docs...
            // assuming we rebuild table or iterate delete. Simple way: delete table
            // But table define assumes persistence.
            // Let's iterate delete for safety
            let len = table.len().unwrap_or(0);
            if len > 0 {
                // Not efficient for large tables but works
                //  Actually, delete_table is on write_txn
            }
        }
        write_txn
            .delete_table(FILE_MANAGER_FILES_TABLE)
            .map_err(|e| SdkError::Io(format!("删除表失败: {}", e)))?;
        {
            let _files = write_txn
                .open_table(FILE_MANAGER_FILES_TABLE)
                .map_err(|e| SdkError::Io(format!("重建 files 表失败: {}", e)))?;
            let mut meta = write_txn
                .open_table(FILE_MANAGER_META_TABLE)
                .map_err(|e| SdkError::Io(format!("打开 meta 表失败: {}", e)))?;
            meta.insert(FILE_MANAGER_SCHEMA_VERSION_KEY, FILE_MANAGER_SCHEMA_VERSION)
                .map_err(|e| SdkError::Io(format!("写入 schema version 失败: {}", e)))?;
        }

        write_txn
            .commit()
            .map_err(|e| SdkError::Io(format!("无法提交事务: {}", e)))?;

        Ok(())
    }
}

// ----------------------------------------------------------------------------
// WASM Implementation (IndexedDB via Rexie)
// ----------------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
pub struct RexieStore {
    db_name: String,
}

#[cfg(target_arch = "wasm32")]
impl RexieStore {
    pub fn new(db_name: String) -> Self {
        Self { db_name }
    }

    async fn get_db(&self) -> Result<rexie::Rexie> {
        let rexie = rexie::Rexie::builder(&self.db_name)
            .version(1)
            .add_object_store(rexie::ObjectStore::new("files").key_path("id"))
            .build()
            .await
            .map_err(|e| SdkError::Io(format!("IndexedDB log failed: {}", e)))?;
        Ok(rexie)
    }
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl MetadataStore for RexieStore {
    async fn init(&self) -> Result<()> {
        self.get_db().await?;
        Ok(())
    }

    async fn save(&self, metadata: &LocalFileMetadata) -> Result<()> {
        let db = self.get_db().await?;
        let tx = db
            .transaction(&["files"], rexie::TransactionMode::ReadWrite)
            .map_err(|e| SdkError::Io(format!("Tx failed: {}", e)))?;
        let store = tx
            .store("files")
            .map_err(|e| SdkError::Io(format!("Store failed: {}", e)))?;

        let js_value = serde_wasm_bindgen::to_value(metadata)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;

        store
            .put(&js_value, None)
            .await
            .map_err(|e| SdkError::Io(format!("Put failed: {}", e)))?;

        tx.done()
            .await
            .map_err(|e| SdkError::Io(format!("Commit failed: {}", e)))?;
        Ok(())
    }

    async fn get(&self, id: &str) -> Result<Option<LocalFileMetadata>> {
        let db = self.get_db().await?;
        let tx = db
            .transaction(&["files"], rexie::TransactionMode::ReadOnly)
            .map_err(|e| SdkError::Io(format!("Tx failed: {}", e)))?;
        let store = tx
            .store("files")
            .map_err(|e| SdkError::Io(format!("Store failed: {}", e)))?;

        let key = wasm_bindgen::JsValue::from_str(id);
        let result_opt = store
            .get(key)
            .await
            .map_err(|e| SdkError::Io(format!("Get failed: {}", e)))?;

        let js_val = if let Some(v) = result_opt {
            v
        } else {
            return Ok(None);
        };

        if js_val.is_undefined() || js_val.is_null() {
            Ok(None)
        } else {
            let metadata: LocalFileMetadata = serde_wasm_bindgen::from_value(js_val)
                .map_err(|e| SdkError::Serialization(e.to_string()))?;
            Ok(Some(metadata))
        }
    }

    async fn delete(&self, id: &str) -> Result<()> {
        let db = self.get_db().await?;
        let tx = db
            .transaction(&["files"], rexie::TransactionMode::ReadWrite)
            .map_err(|e| SdkError::Io(format!("Tx failed: {}", e)))?;
        let store = tx
            .store("files")
            .map_err(|e| SdkError::Io(format!("Store failed: {}", e)))?;

        let key = wasm_bindgen::JsValue::from_str(id);
        store
            .delete(key)
            .await
            .map_err(|e| SdkError::Io(format!("Delete failed: {}", e)))?;

        tx.done()
            .await
            .map_err(|e| SdkError::Io(format!("Commit failed: {}", e)))?;
        Ok(())
    }

    async fn list(&self) -> Result<Vec<LocalFileMetadata>> {
        let db = self.get_db().await?;
        let tx = db
            .transaction(&["files"], rexie::TransactionMode::ReadOnly)
            .map_err(|e| SdkError::Io(format!("Tx failed: {}", e)))?;
        let store = tx
            .store("files")
            .map_err(|e| SdkError::Io(format!("Store failed: {}", e)))?;

        let result = store
            .get_all(None, None)
            .await
            .map_err(|e| SdkError::Io(format!("GetAll failed: {}", e)))?;

        let mut list = Vec::new();
        for value in result {
            let metadata: LocalFileMetadata = serde_wasm_bindgen::from_value(value)
                .map_err(|e| SdkError::Serialization(e.to_string()))?;
            list.push(metadata);
        }

        Ok(list)
    }

    async fn clear(&self) -> Result<()> {
        let db = self.get_db().await?;
        let tx = db
            .transaction(&["files"], rexie::TransactionMode::ReadWrite)
            .map_err(|e| SdkError::Io(format!("Tx failed: {}", e)))?;
        let store = tx
            .store("files")
            .map_err(|e| SdkError::Io(format!("Store failed: {}", e)))?;

        store
            .clear()
            .await
            .map_err(|e| SdkError::Io(format!("Clear failed: {}", e)))?;

        tx.done()
            .await
            .map_err(|e| SdkError::Io(format!("Commit failed: {}", e)))?;
        Ok(())
    }
}

// ----------------------------------------------------------------------------
// FileManager
// ----------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
type DownloadLocks = crate::lock::Mutex<HashMap<String, Weak<AsyncMutex<()>>>>;

#[derive(Clone)]
pub struct FileManager {
    #[allow(dead_code)]
    config: FileManagerConfig,
    client: FileClient,
    store: Arc<dyn MetadataStore>,
    upload_semaphore: Arc<Semaphore>,
    download_semaphore: Arc<Semaphore>,
    #[cfg(not(target_arch = "wasm32"))]
    download_locks: Arc<DownloadLocks>,
    fs_config: Arc<RwLock<Option<FsConfigResponse>>>,
}

/// 解析块头的 IV 和密文长度，确保整个块位于文件剩余范围内。
#[cfg(not(target_arch = "wasm32"))]
fn encrypted_block_size(header: &[u8], remaining: i64) -> Option<i64> {
    let iv_len = u32::from_le_bytes(header.get(..4)?.try_into().ok()?) as usize;
    let length_start = 4usize.checked_add(iv_len)?;
    let body_start = length_start.checked_add(8)?;
    let body_size = u64::from_le_bytes(header.get(length_start..body_start)?.try_into().ok()?);
    let block_size = i64::try_from(body_size.checked_add(body_start as u64)?).ok()?;
    (block_size <= remaining).then_some(block_size)
}

/// Removes an obsolete download cache without changing the committed metadata.
#[cfg(not(target_arch = "wasm32"))]
fn remove_download_cache(path: &std::path::Path) {
    if let Err(error) = std::fs::remove_file(path) {
        tracing::warn!(kind = ?error.kind(), "failed to remove obsolete download cache");
    }
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_arch = "wasm32"))]
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_redb_store_schema_version_written_on_init() {
        let temp_root = std::env::temp_dir().join(format!(
            "mp_file_manager_schema_test_{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&temp_root).expect("create temp root");
        let db_path = temp_root.join("meta.redb");
        let store = RedbStore::new(db_path.clone());
        store.init().await.expect("init redb store");

        let db = redb::Database::create(&db_path).expect("open redb");
        let read_txn = db.begin_read().expect("begin read");
        let table = read_txn
            .open_table(FILE_MANAGER_META_TABLE)
            .expect("open meta table");
        let version = table
            .get(FILE_MANAGER_SCHEMA_VERSION_KEY)
            .expect("get schema version")
            .map(|v| v.value())
            .unwrap_or(0);
        assert_eq!(version, FILE_MANAGER_SCHEMA_VERSION);
    }
}

impl FileManager {
    pub fn new(config: FileManagerConfig, base_url: String, auth_token: Option<String>) -> Self {
        Self::new_with_app_id(config, base_url, auth_token, 0)
    }

    pub fn new_with_app_id(
        config: FileManagerConfig,
        base_url: String,
        auth_token: Option<String>,
        app_id: i64,
    ) -> Self {
        let config = config.with_app_id(app_id);
        let mut client = FileClient::new(base_url.clone());
        client.set_app_id(app_id);
        if let Some(token) = auth_token {
            client.set_auth_token(token);
        }

        #[cfg(not(target_arch = "wasm32"))]
        let store = RedbStore::new(config.db_path.clone());

        #[cfg(target_arch = "wasm32")]
        let store = RexieStore::new(format!("mp_files_app_{}", app_id.max(0)));

        Self {
            upload_semaphore: Arc::new(Semaphore::new(config.max_concurrent_uploads)),
            download_semaphore: Arc::new(Semaphore::new(config.max_concurrent_downloads)),
            #[cfg(not(target_arch = "wasm32"))]
            download_locks: Arc::default(),
            config,
            client,
            store: Arc::new(store),
            fs_config: Arc::new(RwLock::new(None)),
        }
    }

    /// 初始化管理器
    pub async fn init(&self) -> Result<()> {
        self.store.init().await?;

        #[cfg(not(target_arch = "wasm32"))]
        {
            // Native init logic
            if !self.config.cache_dir.exists() {
                std::fs::create_dir_all(&self.config.cache_dir)
                    .map_err(|e| SdkError::Io(format!("创建缓存目录失败: {}", e)))?;
            }
        }

        self.refresh_fs_config().await?;
        Ok(())
    }

    /// 刷新服务器文件系统配置
    pub async fn refresh_fs_config(&self) -> Result<()> {
        let fs_config = self.client.get_fs_config().await?;
        *self.fs_config.write().await = Some(fs_config);
        Ok(())
    }

    /// 设置认证Token
    pub fn set_auth_token(&mut self, token: String) {
        self.client.set_auth_token(token);
    }

    /// 上传文件
    pub async fn upload_file(
        &self,
        data: Vec<u8>,
        filename: String,
        bucket: String,
        encrypt_type: EncryptType,
        encryption_key: Option<String>,
        progress_handler: Option<Arc<dyn ProgressHandler>>,
    ) -> Result<String> {
        let _permit = self
            .upload_semaphore
            .acquire()
            .await
            .map_err(|e| SdkError::Unknown(format!("获取信号量失败: {}", e)))?;

        // 0. 计算 Hash 检查是否已存在或可恢复 (可选优化)
        // Check if there is a pending upload for this file?
        // Ideally we need a way to identify "same file".
        // For now, we assume this is a NEW upload request unless caller provides an ID?
        // But user asked: "本地上传到哪个分片了 下次用于从上传到的分片继续上传"
        // This implies if upload_file is called again for same file, it should resume.
        // But how do we know it's the "same file"?
        // Usually by (bucket, filename, size, hash).
        // Let's iterate pending files to find match?
        // This could be slow. Better to let user pass an ID or just handle "resume_upload(local_id)".
        // User query: "FileMananger还需进行记录分片上传 本地上传到哪个分片了 下次用于从上传到的分片继续上传"
        // "FileMananger can provide an init function... upload file...".
        // If the app restarts, it might call "upload_file" again?
        // Let's search for "Pending" or "Uploading" files with same (bucket, filename, size).
        // If found, resume it.

        let file_size = data.len() as i64;
        let pending_match = {
            let list = self.store.list().await?;
            list.into_iter().find(|m| {
                m.bucket == bucket
                    && m.filename == filename
                    && m.file_size == file_size
                    && (m.status == FileStatus::Pending
                        || m.status == FileStatus::Uploading
                        || m.status == FileStatus::Paused)
            })
        };

        let mut metadata = if let Some(existing) = pending_match {
            // Resume existing
            existing
        } else {
            // 1. 生成本地唯一ID (New Upload)
            let local_id = uuid::Uuid::new_v4().to_string();
            let created_at = crate::time::utc_now();

            // 2. 写入本地缓存 (Native only)
            #[cfg(not(target_arch = "wasm32"))]
            let local_path = {
                // Ensure dir exists
                let path = self.config.cache_dir.join(&local_id);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| SdkError::Io(format!("创建目录失败: {}", e)))?;
                }
                std::fs::write(&path, &data)
                    .map_err(|e| SdkError::Io(format!("写入本地缓存失败: {}", e)))?;
                Some(path.to_string_lossy().to_string())
            };
            #[cfg(target_arch = "wasm32")]
            let local_path: Option<String> = None;

            // 3. 初始元数据
            let content_type = ContentType::from_extension(
                std::path::Path::new(&filename)
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or(""),
            );

            let metadata = LocalFileMetadata {
                id: local_id.clone(),
                server_file_id: None,
                filename: filename.clone(),
                file_size,
                content_type: content_type.as_str().to_string(),
                bucket: bucket.clone(),
                encrypt_type,
                encryption_key: encryption_key.clone(),
                local_path: local_path.clone(),
                chunk_size: Some(crate::file_client::DEFAULT_CHUNK_SIZE),
                md5: None,
                uploaded_bytes: 0,
                status: FileStatus::Pending,
                uploaded_parts: Vec::new(),
                downloaded_bytes: 0,
                created_at,
                last_accessed_at: created_at,
                upload_id: None,
                total_parts: None,
            };
            self.store.save(&metadata).await?;
            metadata
        };

        // 4. 执行上传
        metadata.status = FileStatus::Uploading;
        self.store.save(&metadata).await?;

        // Key handling
        let key_bytes = encryption_key.as_ref().and_then(|k| BASE64.decode(k).ok());

        #[cfg(not(target_arch = "wasm32"))]
        {
            use crate::file_client::MultipartUploader;
            use std::sync::Mutex;

            let file_size = data.len();
            let threshold = {
                let fs = self.fs_config.read().await;
                fs.as_ref()
                    .map(|c| c.multipart_threshold as usize)
                    .unwrap_or(5 * 1024 * 1024)
            };

            // 如果文件小，直接上传 (Only if new, simple upload doesn't support resume)
            // If we are resuming, we must check if we have upload_id.

            if file_size <= threshold && metadata.upload_id.is_none() {
                let client = self.client.clone();
                let f_name = filename.clone();
                let b_name = bucket.clone();

                let result = tokio::task::spawn_blocking(move || {
                    client.upload(&data, &f_name, &b_name, encrypt_type, key_bytes.as_deref())
                })
                .await
                .map_err(|e| SdkError::Unknown(e.to_string()))??;

                // Finish
                metadata.status = FileStatus::Completed;
                metadata.server_file_id = Some(result.file_id.clone());
                metadata.md5 = Some(result.md5);
                metadata.uploaded_bytes = file_size as i64;
                if let Some(handler) = &progress_handler {
                    handler.on_progress(file_size as u64, file_size as u64);
                }
            } else {
                // 分片上传
                let chunk_size = crate::file_client::DEFAULT_CHUNK_SIZE;
                let total_parts = ((file_size + chunk_size - 1) / chunk_size) as i32;

                let client = self.client.clone();
                let base_url = client.get_base_url().to_string();
                let token = client.get_auth_token();
                let app_id = client.app_id();

                let data_ref = Arc::new(data);

                // Init or Resume
                let (uploader, is_resumed) = if let Some(upload_id) = &metadata.upload_id {
                    match &metadata.server_file_id {
                        Some(server_fid) => {
                            // Resume
                            let uploaded_parts_info = metadata.uploaded_parts.clone();
                            let u = MultipartUploader::resume_with_app_id(
                                &base_url,
                                &bucket,
                                server_fid,
                                upload_id,
                                total_parts,
                                uploaded_parts_info,
                                encrypt_type,
                                encryption_key.clone(),
                                token.clone(),
                                app_id,
                            );
                            (u, true)
                        }
                        None => {
                            // Should not happen if upload_id exists, but safe fallback
                            let u = tokio::task::spawn_blocking(move || {
                                MultipartUploader::init_with_options_with_app_id(
                                    &base_url,
                                    &bucket,
                                    &filename,
                                    file_size,
                                    encrypt_type,
                                    None,
                                    None,
                                    token,
                                    app_id,
                                )
                                .map(|u| {
                                    if let Some(k) = encryption_key {
                                        u.with_encryption_key(&k)
                                    } else {
                                        u
                                    }
                                })
                            })
                            .await
                            .map_err(|e| SdkError::Unknown(e.to_string()))??;
                            (u, false)
                        }
                    }
                } else {
                    // New Init
                    let u = tokio::task::spawn_blocking(move || {
                        MultipartUploader::init_with_options_with_app_id(
                            &base_url,
                            &bucket,
                            &filename,
                            file_size,
                            encrypt_type,
                            None,
                            None,
                            token,
                            app_id,
                        )
                        .map(|u| {
                            if let Some(k) = encryption_key {
                                u.with_encryption_key(&k)
                            } else {
                                u
                            }
                        })
                    })
                    .await
                    .map_err(|e| SdkError::Unknown(e.to_string()))??;
                    (u, false)
                };

                metadata.upload_id = Some(uploader.upload_id().to_string());
                // Determine server file id from uploader if not set
                if metadata.server_file_id.is_none() {
                    metadata.server_file_id = Some(uploader.file_id().to_string());
                }
                metadata.total_parts = Some(total_parts);

                if !is_resumed {
                    metadata.uploaded_parts.clear();
                    metadata.uploaded_bytes = 0;
                }
                self.store.save(&metadata).await?;

                // Wrap in Option to allow taking ownership for completion
                let uploader = Arc::new(Mutex::new(Some(uploader)));

                // Initial progress
                if let Some(handler) = &progress_handler {
                    handler.on_progress(metadata.uploaded_bytes as u64, file_size as u64);
                }

                // Parts Loop
                let mut uploaded_etags = Vec::new();

                for i in 0..total_parts {
                    let part_number = i + 1;

                    // Resume check
                    if metadata
                        .uploaded_parts
                        .iter()
                        .any(|p| p.part_number == part_number)
                    {
                        continue;
                    }

                    let start = i as usize * chunk_size;
                    let end = std::cmp::min(start + chunk_size, file_size);
                    let chunk_data = data_ref[start..end].to_vec();
                    let chunk_len = chunk_data.len();

                    let uploader_clone = uploader.clone();
                    let part_info = tokio::task::spawn_blocking(move || {
                        let mut locked = uploader_clone.lock().unwrap();
                        if let Some(u) = locked.as_mut() {
                            u.upload_part(part_number, &chunk_data)
                        } else {
                            Err(SdkError::Unknown("Uploader invalid state".to_string()))
                        }
                    })
                    .await
                    .map_err(|e| SdkError::Unknown(e.to_string()))??;

                    metadata.uploaded_parts.push(part_info.clone());
                    metadata.uploaded_bytes += chunk_len as i64;
                    metadata.last_accessed_at = crate::time::utc_now();
                    self.store.save(&metadata).await?;

                    if let Some(handler) = &progress_handler {
                        handler.on_progress(metadata.uploaded_bytes as u64, file_size as u64);
                    }

                    uploaded_etags.push(part_info); // keep for debug or if needed, though uploader has it
                }

                let uploader_clone = uploader.clone();
                let result = tokio::task::spawn_blocking(move || {
                    let mut locked = uploader_clone.lock().unwrap();
                    if let Some(u) = locked.take() {
                        u.complete()
                    } else {
                        Err(SdkError::Unknown("Uploader invalid state".to_string()))
                    }
                })
                .await
                .map_err(|e| SdkError::Unknown(e.to_string()))??;

                metadata.status = FileStatus::Completed;
                metadata.server_file_id = Some(result.file_id.clone());
                // result.storage_path is available if needed
            }
        }
        metadata.uploaded_bytes = file_size;
        if let Some(handler) = &progress_handler {
            handler.on_progress(file_size as u64, file_size as u64);
        }

        // Fix for WASM
        #[cfg(target_arch = "wasm32")]
        {
            let client = self.client.clone();
            let result = client
                .upload(
                    &data,
                    &filename,
                    &bucket,
                    encrypt_type,
                    key_bytes.as_deref(),
                )
                .await
                .map_err(|e| SdkError::Unknown(e.to_string()))?; // Sync call in WASM?

            metadata.status = FileStatus::Completed;
            metadata.server_file_id = Some(result.file_id.clone());
            metadata.md5 = Some(result.md5);
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            // Rename logic
            if let Some(path_str) = &metadata.local_path {
                if let Ok(path) = std::path::PathBuf::from(path_str).canonicalize() {
                    // Try rename
                    if let Some(fid) = &metadata.server_file_id {
                        let new_path = self.config.cache_dir.join(fid);
                        if std::fs::rename(&path, &new_path).is_ok() {
                            metadata.local_path = Some(new_path.to_string_lossy().to_string());
                        }
                    }
                }
            }
        }

        // Final save
        self.store.save(&metadata).await?;

        Ok(metadata.server_file_id.unwrap_or_default())
    }

    /// 下载文件 (支持断点续传)
    pub async fn download_file(
        &self,
        file_id: String,
        encryption_key: Option<String>,
        progress_handler: Option<Arc<dyn ProgressHandler>>,
    ) -> Result<Vec<u8>> {
        #[cfg(not(target_arch = "wasm32"))]
        let _file = self.download_lock(&file_id).lock_owned().await;
        let _permit = self
            .download_semaphore
            .acquire()
            .await
            .map_err(|e| SdkError::Unknown(format!("获取信号量失败: {}", e)))?;

        // 1. 检查本地是否有记录
        // 如果文件完整，直接返回
        if let Ok(Some(meta)) = self.store.get(&file_id).await {
            if meta.status == FileStatus::Completed {
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(path) = &meta.local_path {
                    if let Ok(data) = std::fs::read(path) {
                        let mut meta = meta;
                        meta.last_accessed_at = crate::time::utc_now();
                        let _ = self.store.save(&meta).await;
                        if let Some(handler) = &progress_handler {
                            handler.on_progress(meta.file_size as u64, meta.file_size as u64);
                        }
                        return Ok(data);
                    }
                }

                // For WASM or if local file missing but marked complete
                // Maybe just proceed to download?
            }
        }

        // 2. 初始化或获取现有元数据 (Resumption logic)
        let mut metadata = if let Ok(Some(existing_meta)) = self.store.get(&file_id).await {
            existing_meta
        } else {
            LocalFileMetadata {
                id: file_id.clone(),
                server_file_id: Some(file_id.clone()),
                filename: "unknown".to_string(), // Fetch info later if needed
                file_size: 0,
                content_type: "unknown".to_string(),
                bucket: "public".to_string(),
                encrypt_type: EncryptType::None,
                encryption_key: encryption_key.clone(),
                local_path: None,
                chunk_size: Some(crate::file_client::DEFAULT_CHUNK_SIZE),
                md5: None,
                status: FileStatus::Downloading,
                uploaded_bytes: 0,
                uploaded_parts: Vec::new(),
                downloaded_bytes: 0, // This implies starting from 0 or resumption
                created_at: crate::time::utc_now(),
                last_accessed_at: crate::time::utc_now(),
                upload_id: None,
                total_parts: None,
            }
        };

        // Ensure status is downloading
        metadata.status = FileStatus::Downloading;
        self.store.save(&metadata).await?;

        let client = self.client.clone();
        let key_bytes = encryption_key.as_ref().and_then(|k| BASE64.decode(k).ok());

        // 3. 原生平台使用断点续传器
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::io::Write;

            let info = client.get_file_info(&file_id).await?;
            if info.file_size < 0 {
                return Err(SdkError::Parse("无效的文件大小".into()));
            }

            metadata.file_size = info.file_size;
            metadata.filename = info.original_name;
            metadata.content_type = info.mime_type.unwrap_or_default();
            metadata.encrypt_type = info.encrypt_type;

            // Determine local path
            let local_path_str = if let Some(p) = &metadata.local_path {
                p.clone()
            } else {
                let p = self.config.cache_dir.join(&file_id);
                if let Some(parent) = p.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| SdkError::Io(format!("创建目录失败: {}", e)))?;
                }
                let p_str = p.to_string_lossy().to_string();
                metadata.local_path = Some(p_str.clone());
                p_str
            };
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&local_path_str)
                .map_err(|e| SdkError::Io(format!("无法打开文件用于写入: {}", e)))?;
            let file_size = file
                .metadata()
                .map_err(|e| SdkError::Io(format!("无法读取缓存长度: {e}")))?
                .len();
            let checkpoint = metadata.downloaded_bytes.max(0) as u64;
            // A short encrypted cache may end inside a block and must restart at a known boundary.
            let resume_at = if file_size < checkpoint && metadata.encrypt_type.requires_encryption()
            {
                0
            } else {
                file_size.min(checkpoint)
            };
            if resume_at > info.file_size as u64 {
                return Err(SdkError::Parse("下载缓存大于服务端文件".into()));
            }
            if file_size != resume_at {
                file.set_len(resume_at)
                    .map_err(|e| SdkError::Io(format!("无法还原已登记的下载偏移: {e}")))?;
            }

            let mut offset = resume_at as i64;
            metadata.downloaded_bytes = offset;
            self.store.save(&metadata).await?;
            while offset < info.file_size {
                let remaining = info.file_size - offset;
                let end = if metadata.encrypt_type.requires_encryption() {
                    let header_end = offset + remaining.min(64) - 1;
                    let header = self
                        .download_exact_range(&file_id, &metadata, offset, header_end)
                        .await?;
                    let length = encrypted_block_size(&header, remaining)
                        .ok_or_else(|| SdkError::Crypto("无效的下载加密块长度".into()))?;
                    offset + length - 1
                } else {
                    offset + remaining.min(crate::file_client::DEFAULT_CHUNK_SIZE as i64) - 1
                };
                let data = self
                    .download_exact_range(&file_id, &metadata, offset, end)
                    .await?;
                file.write_all(&data)
                    .map_err(|e| SdkError::Io(format!("写入文件失败: {}", e)))?;

                offset = end + 1;
                metadata.downloaded_bytes = offset;
                metadata.last_accessed_at = crate::time::utc_now();
                self.store.save(&metadata).await?;
                if let Some(handler) = &progress_handler {
                    handler.on_progress(offset as u64, info.file_size as u64);
                }
            }

            drop(file);
            let cached_bytes = std::fs::read(&local_path_str)
                .map_err(|e| SdkError::Io(format!("读取已下载文件失败: {}", e)))?;
            let final_data = if metadata.encrypt_type.requires_encryption() {
                let key = key_bytes.ok_or_else(|| {
                    SdkError::Validation("File is encrypted but no key provided".into())
                })?;
                let encryptor = crate::crypto::FileEncryptor::new(metadata.encrypt_type, &key)?;
                let mut decoded = Vec::new();
                let mut remainder = cached_bytes.as_slice();
                while !remainder.is_empty() {
                    let (encrypted, consumed) =
                        crate::crypto::deserialize_encrypted_with_len(remainder)?;
                    decoded.extend(encryptor.decrypt(&encrypted)?.plaintext);
                    remainder = &remainder[consumed..];
                }
                self.complete_encrypted_download(&mut metadata, &local_path_str, &decoded)
                    .await?;
                decoded
            } else {
                metadata.status = FileStatus::Completed;
                metadata.downloaded_bytes = info.file_size;
                self.store.save(&metadata).await?;
                cached_bytes
            };
            if resume_at == info.file_size as u64 {
                if let Some(handler) = &progress_handler {
                    handler.on_progress(resume_at, resume_at);
                }
            }
            return Ok(final_data);
        }

        // WASM Implementation (Simple fetch for now, browser handles caching mostly or we use CacheStorage? But we used IndexedDB for meta)
        #[cfg(target_arch = "wasm32")]
        {
            // For WASM, simple download
            let result = client
                .download_from_bucket(&file_id, &metadata.bucket, key_bytes.as_deref())
                .await?;

            metadata.status = FileStatus::Completed;
            if let Some(handler) = &progress_handler {
                handler.on_progress(metadata.downloaded_bytes as u64, metadata.file_size as u64);
            }

            metadata.file_size = result.data.len() as i64;
            metadata.downloaded_bytes = metadata.file_size;
            self.store.save(&metadata).await?;

            Ok(result.data)
        }
    }

    /// Reuses one lock per active file across clones of the same manager.
    #[cfg(not(target_arch = "wasm32"))]
    fn download_lock(&self, file_id: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self.download_locks.lock();
        if let Some(lock) = locks.get(file_id).and_then(Weak::upgrade) {
            return lock;
        }
        locks.retain(|_, lock| lock.strong_count() != 0);
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(file_id.to_owned(), Arc::downgrade(&lock));
        lock
    }

    /// 只向缓存提交与文件元数据及请求范围完全匹配的响应。
    #[cfg(not(target_arch = "wasm32"))]
    async fn download_exact_range(
        &self,
        file_id: &str,
        metadata: &LocalFileMetadata,
        start: i64,
        end: i64,
    ) -> Result<Vec<u8>> {
        let result = self
            .client
            .download_range_from_bucket(file_id, &metadata.bucket, start, end)
            .await?;
        if result.range != Some((start, end, metadata.file_size)) {
            return Err(SdkError::Parse("文件范围与缓存元数据不符".into()));
        }
        Ok(result.data)
    }

    /// Publishes the plaintext only after it is written, leaving ciphertext usable until commit.
    #[cfg(not(target_arch = "wasm32"))]
    async fn complete_encrypted_download(
        &self,
        metadata: &mut LocalFileMetadata,
        ciphertext_path: &str,
        plaintext: &[u8],
    ) -> Result<()> {
        use std::io::Write;

        let path = self.config.cache_dir.join(uuid::Uuid::now_v7().to_string());
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .map_err(|error| SdkError::Io(format!("创建解密缓存失败: {error}")))?;
        let written = file.write_all(plaintext);
        drop(file);
        if let Err(error) = written {
            remove_download_cache(&path);
            return Err(SdkError::Io(format!("写入解密缓存失败: {error}")));
        }
        metadata.status = FileStatus::Completed;
        metadata.downloaded_bytes = metadata.file_size;
        metadata.local_path = Some(path.to_string_lossy().into_owned());
        if let Err(error) = self.store.save(metadata).await {
            remove_download_cache(&path);
            return Err(error);
        }
        remove_download_cache(std::path::Path::new(ciphertext_path));
        Ok(())
    }

    /// 获取文件管理器统计信息
    pub async fn get_stats(&self) -> Result<FileManagerStats> {
        let files = self.store.list().await?;
        let mut stats = FileManagerStats::default();

        for file in files {
            if file.status == FileStatus::Completed {
                stats.total_files += 1;
                stats.total_size += file.file_size;

                *stats.bucket_counts.entry(file.bucket.clone()).or_insert(0) += 1;
                *stats.bucket_sizes.entry(file.bucket.clone()).or_insert(0) += file.file_size;

                *stats
                    .type_counts
                    .entry(file.content_type.clone())
                    .or_insert(0) += 1;
                *stats
                    .type_sizes
                    .entry(file.content_type.clone())
                    .or_insert(0) += file.file_size;
            }
        }

        Ok(stats)
    }

    /// 获取文件元数据
    pub async fn get_metadata(&self, id: &str) -> Result<Option<LocalFileMetadata>> {
        self.store.get(id).await
    }

    /// 清理缓存 (按策略)
    /// 自动淘汰策略：淘汰最大的文件 或 时间最早的文件
    /// 清理时间：max_age_seconds
    pub async fn clean_cache(
        &self,
        max_age_seconds: Option<i64>,
        max_size_bytes: Option<u64>,
    ) -> Result<usize> {
        let mut files = self.store.list().await?;
        let now = crate::time::utc_now();
        let mut deleted_count = 0;

        // 1. 按时间清理
        if let Some(max_age) = max_age_seconds {
            for file in &files {
                let age = (now - file.last_accessed_at).num_seconds();
                if age > max_age {
                    self.delete_local_file(file).await?;
                    deleted_count += 1;
                }
            }
        }

        // Re-fetch list after time cleanup
        files = self.store.list().await?;

        // 2. 按大小清理 (如果超过总限制)
        if let Some(max_size) = max_size_bytes {
            let mut current_total: i64 = files
                .iter()
                .filter(|f| f.local_path.is_some())
                .map(|f| f.file_size)
                .sum();

            if current_total > max_size as i64 {
                // 排序：优先淘汰这里我们选择"时间最早" or "最大".
                // 用户要求: "淘汰最大的文件 或者淘汰时间最早的文件"
                // Let's mix: sort by last_accessed_at ascending (oldest first)
                files.sort_by_key(|f| f.last_accessed_at);

                for file in files {
                    if current_total <= max_size as i64 {
                        break;
                    }
                    if let Ok(_) = self.delete_local_file(&file).await {
                        current_total -= file.file_size;
                        deleted_count += 1;
                    }
                }
            }
        }

        Ok(deleted_count)
    }

    /// 根据ID列表清理缓存
    pub async fn clean_cache_by_ids(&self, ids: &[String]) -> Result<()> {
        for id in ids {
            if let Some(meta) = self.store.get(id).await? {
                self.delete_local_file(&meta).await?;
            }
        }
        Ok(())
    }

    async fn delete_local_file(&self, meta: &LocalFileMetadata) -> Result<()> {
        // Delete physical file
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(path) = &meta.local_path {
            let _ = std::fs::remove_file(path);
        }

        // Remove from store
        self.store.delete(&meta.id).await?;
        Ok(())
    }

    /// 查询元数据接口
    pub async fn query_files(
        &self,
        bucket: Option<&str>,
        mime_type: Option<&str>,
    ) -> Result<Vec<LocalFileMetadata>> {
        let all = self.store.list().await?;
        Ok(all
            .into_iter()
            .filter(|f| {
                let bucket_match = bucket.map_or(true, |b| f.bucket == b);
                // Simple match for mime
                let mime_match = mime_type.map_or(true, |m| f.content_type.contains(m));
                bucket_match && mime_match
            })
            .collect())
    }

    /// 获取当前文件系统配置快照 (用于调试/检查)
    pub async fn get_fs_config_snapshot(&self) -> Option<FsConfigResponse> {
        self.fs_config.read().await.clone()
    }
}
