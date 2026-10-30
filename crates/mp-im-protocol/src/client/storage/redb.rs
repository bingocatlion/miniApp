//! Redb客户端存储实现（Native平台）
//!
//! 使用Redb嵌入式数据库存储客户端会话密钥和设备信息

use super::{ClientStorage, DeviceInfo, SessionKey};
use crate::error::{ProtocolError, ProtocolResult};
use async_trait::async_trait;
use redb::{Database, ReadableTable, TableDefinition};
use std::path::Path;

const SESSION_KEYS_TABLE: TableDefinition<u128, &[u8]> = TableDefinition::new("session_keys");
const DEVICE_INFO_TABLE: TableDefinition<u128, &[u8]> = TableDefinition::new("device_info");

/// 基于Redb的客户端存储实现
///
/// 使用Redb嵌入式数据库存储客户端数据
/// 适合Native平台的生产环境
#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
pub struct RedbClientStorage {
    app_id: i64,
    db: std::sync::Arc<Database>,
}

/// Process-wide handles of open redb files: redb allows one `Database` per file per process, so app-scoped
/// storages over the same path share it (opening it twice failed with "Database already open").
#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
fn open_shared(path: &Path) -> ProtocolResult<std::sync::Arc<Database>> {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex, OnceLock, Weak};
    static OPEN: OnceLock<Mutex<HashMap<PathBuf, Weak<Database>>>> = OnceLock::new();
    let key = std::path::absolute(path).map_err(|e| ProtocolError::InternalError(e.to_string()))?;
    let mut open = OPEN
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    open.retain(|_, db| db.strong_count() > 0);
    if let Some(db) = open.get(&key).and_then(Weak::upgrade) {
        tracing::debug!(path = %key.display(), "reusing open redb database");
        return Ok(db);
    }
    let db =
        Arc::new(Database::create(&key).map_err(|e| ProtocolError::InternalError(e.to_string()))?);
    open.insert(key, Arc::downgrade(&db));
    Ok(db)
}

#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
impl RedbClientStorage {
    const I64_SIGN_MASK: u64 = 1 << 63;

    /// 创建或打开一个Redb数据库
    pub fn new<P: AsRef<Path>>(path: P) -> ProtocolResult<Self> {
        Self::new_with_app_id(path, 0)
    }

    /// 创建或打开一个绑定 app_id 的 Redb 数据库
    pub fn new_with_app_id<P: AsRef<Path>>(path: P, app_id: i64) -> ProtocolResult<Self> {
        let db = open_shared(path.as_ref())?;
        Ok(Self { app_id, db })
    }

    /// 从字节反序列化SessionKey
    fn deserialize_session_key(bytes: &[u8]) -> ProtocolResult<SessionKey> {
        serde_json::from_slice(bytes).map_err(|e| ProtocolError::InternalError(e.to_string()))
    }

    /// 将SessionKey序列化为字节
    fn serialize_session_key(key: &SessionKey) -> ProtocolResult<Vec<u8>> {
        serde_json::to_vec(key).map_err(|e| ProtocolError::InternalError(e.to_string()))
    }

    /// 从字节反序列化DeviceInfo
    fn deserialize_device_info(bytes: &[u8]) -> ProtocolResult<DeviceInfo> {
        serde_json::from_slice(bytes).map_err(|e| ProtocolError::InternalError(e.to_string()))
    }

    /// 将DeviceInfo序列化为字节
    fn serialize_device_info(info: &DeviceInfo) -> ProtocolResult<Vec<u8>> {
        serde_json::to_vec(info).map_err(|e| ProtocolError::InternalError(e.to_string()))
    }

    fn encode_i64(value: i64) -> u64 {
        (value as u64) ^ Self::I64_SIGN_MASK
    }

    fn scoped_key(&self, raw_id: i64) -> u128 {
        ((Self::encode_i64(self.app_id) as u128) << 64) | (Self::encode_i64(raw_id) as u128)
    }

    fn scoped_range(&self) -> (u128, u128) {
        let prefix = (Self::encode_i64(self.app_id) as u128) << 64;
        (prefix, prefix | u64::MAX as u128)
    }
}

#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
#[async_trait]
impl ClientStorage for RedbClientStorage {
    fn app_id(&self) -> i64 {
        self.app_id
    }

    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> ProtocolResult<()> {
        let bytes = Self::serialize_session_key(&key)?;
        let scoped_id = self.scoped_key(session_id);
        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        {
            let mut table = write_txn
                .open_table(SESSION_KEYS_TABLE)
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
            table
                .insert(scoped_id, bytes.as_slice())
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        }
        write_txn
            .commit()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        Ok(())
    }

    async fn get_session_key(&self, session_id: i64) -> ProtocolResult<Option<SessionKey>> {
        let scoped_id = self.scoped_key(session_id);
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        let table = read_txn
            .open_table(SESSION_KEYS_TABLE)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        let result = table
            .get(scoped_id)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        match result {
            Some(bytes) => {
                let key = Self::deserialize_session_key(bytes.value())?;
                Ok(Some(key))
            }
            None => Ok(None),
        }
    }

    async fn delete_session_key(&self, session_id: i64) -> ProtocolResult<()> {
        let scoped_id = self.scoped_key(session_id);
        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        {
            let mut table = write_txn
                .open_table(SESSION_KEYS_TABLE)
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
            table
                .remove(scoped_id)
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        }
        write_txn
            .commit()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        Ok(())
    }

    async fn store_device_info(&self, device_id: i64, info: DeviceInfo) -> ProtocolResult<()> {
        let bytes = Self::serialize_device_info(&info)?;
        let scoped_id = self.scoped_key(device_id);
        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        {
            let mut table = write_txn
                .open_table(DEVICE_INFO_TABLE)
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
            table
                .insert(scoped_id, bytes.as_slice())
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        }
        write_txn
            .commit()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        Ok(())
    }

    async fn get_device_info(&self, device_id: i64) -> ProtocolResult<Option<DeviceInfo>> {
        let scoped_id = self.scoped_key(device_id);
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        let table = read_txn
            .open_table(DEVICE_INFO_TABLE)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        let result = table
            .get(scoped_id)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        match result {
            Some(bytes) => {
                let info = Self::deserialize_device_info(bytes.value())?;
                Ok(Some(info))
            }
            None => Ok(None),
        }
    }

    async fn store_device_record(&self, record: super::DeviceRecord) -> ProtocolResult<()> {
        let scoped_id = self.scoped_key(record.device_id);
        let bytes =
            serde_json::to_vec(&record).map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        {
            let mut table = write_txn
                .open_table(DEVICE_INFO_TABLE)
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
            table
                .insert(scoped_id, bytes.as_slice())
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        }
        write_txn
            .commit()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        Ok(())
    }

    async fn get_device_record(
        &self,
        device_id: i64,
    ) -> ProtocolResult<Option<super::DeviceRecord>> {
        let scoped_id = self.scoped_key(device_id);
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        let table = read_txn
            .open_table(DEVICE_INFO_TABLE)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        let result = table
            .get(scoped_id)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        match result {
            Some(bytes) => {
                let record = serde_json::from_slice(bytes.value())
                    .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
                Ok(Some(record))
            }
            None => Ok(None),
        }
    }

    async fn clear_all(&self) -> ProtocolResult<()> {
        let (range_start, range_end) = self.scoped_range();

        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        let session_keys = if let Ok(table) = read_txn.open_table(SESSION_KEYS_TABLE) {
            table
                .range(range_start..=range_end)
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?
                .map(|entry| {
                    entry
                        .map(|(key, _)| key.value())
                        .map_err(|e| ProtocolError::InternalError(e.to_string()))
                })
                .collect::<ProtocolResult<Vec<u128>>>()?
        } else {
            Vec::new()
        };

        let device_keys = if let Ok(table) = read_txn.open_table(DEVICE_INFO_TABLE) {
            table
                .range(range_start..=range_end)
                .map_err(|e| ProtocolError::InternalError(e.to_string()))?
                .map(|entry| {
                    entry
                        .map(|(key, _)| key.value())
                        .map_err(|e| ProtocolError::InternalError(e.to_string()))
                })
                .collect::<ProtocolResult<Vec<u128>>>()?
        } else {
            Vec::new()
        };

        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        if let Ok(mut table) = write_txn.open_table(SESSION_KEYS_TABLE) {
            for key in session_keys {
                table
                    .remove(key)
                    .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
            }
        }

        if let Ok(mut table) = write_txn.open_table(DEVICE_INFO_TABLE) {
            for key in device_keys {
                table
                    .remove(key)
                    .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
            }
        }

        write_txn
            .commit()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        Ok(())
    }
}

#[cfg(all(test, feature = "client-storage-redb", not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn test_redb_session_key_operations() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.redb");
        let storage = RedbClientStorage::new(&db_path).unwrap();

        let key = SessionKey::new([42u8; 32], i64::MAX);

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
    async fn test_redb_device_info_operations() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.redb");
        let storage = RedbClientStorage::new(&db_path).unwrap();

        let info = DeviceInfo {
            device_id: 1i64,
            device_model: "iPhone 14".to_string(),
            os_version: "17.0".to_string(),
            app_version: "1.0.0".to_string(),
        };

        // 存储
        storage.store_device_info(1i64, info.clone()).await.unwrap();

        // 获取
        let retrieved = storage.get_device_info(1i64).await.unwrap();
        assert!(retrieved.is_some());
        let retrieved_info = retrieved.unwrap();
        assert_eq!(retrieved_info.device_id, info.device_id);
        assert_eq!(retrieved_info.device_model, info.device_model);
    }

    #[tokio::test]
    async fn test_redb_app_id_isolation_for_same_record_id() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_app_scope.redb");

        let storage_app1 = RedbClientStorage::new_with_app_id(&db_path, 1).unwrap();
        let storage_app2 = RedbClientStorage::new_with_app_id(&db_path, 2).unwrap();

        let key1 = SessionKey::new([1u8; 32], i64::MAX);
        let key2 = SessionKey::new([2u8; 32], i64::MAX);

        storage_app1
            .store_session_key(42, key1.clone())
            .await
            .unwrap();
        storage_app2
            .store_session_key(42, key2.clone())
            .await
            .unwrap();

        let v1 = storage_app1.get_session_key(42).await.unwrap().unwrap();
        let v2 = storage_app2.get_session_key(42).await.unwrap().unwrap();

        assert_eq!(v1.symmetric_key, key1.symmetric_key);
        assert_eq!(v2.symmetric_key, key2.symmetric_key);

        storage_app1.delete_session_key(42).await.unwrap();
        assert!(storage_app1.get_session_key(42).await.unwrap().is_none());
        assert!(storage_app2.get_session_key(42).await.unwrap().is_some());
    }
}
