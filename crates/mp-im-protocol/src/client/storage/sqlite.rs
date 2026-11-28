//! SQLite客户端存储实现（Native平台）
//!
//! 使用rusqlite嵌入式数据库存储客户端会话密钥和设备信息。
//! 与Redb后端功能等价，适合需要SQL查询灵活性的场景。

use super::{ClientStorage, DeviceInfo, DeviceRecord, SessionKey};
use crate::error::{ProtocolError, ProtocolResult};
use async_trait::async_trait;
use rusqlite::Connection;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::Mutex;

const CLIENT_STORAGE_SCHEMA_VERSION: i64 = 2;

/// 基于SQLite的客户端存储实现
///
/// 使用rusqlite嵌入式数据库存储客户端数据。
/// 适合Native平台的生产环境，提供比Redb更灵活的SQL查询能力。
pub struct SqliteClientStorage {
    app_id: i64,
    conn: Arc<Mutex<Connection>>,
}

impl SqliteClientStorage {
    /// Retains the connection permit until the blocking SQL operation has finished.
    async fn with_connection<T: Send + 'static>(
        &self,
        query: impl FnOnce(&mut Connection, i64) -> ProtocolResult<T> + Send + 'static,
    ) -> ProtocolResult<T> {
        let mut connection = self.conn.clone().lock_owned().await;
        let app_id = self.app_id;
        let query = move || query(&mut connection, app_id);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            return runtime.spawn_blocking(query).await.map_err(|error| {
                ProtocolError::InternalError(format!(
                    "SQLite client storage worker failed: {error}"
                ))
            })?;
        }

        // ClientStorage can also be driven by a native executor other than Tokio.
        let (send, result) = futures::channel::oneshot::channel();
        std::thread::Builder::new()
            .name("mp-im-sqlite".to_owned())
            .spawn(move || {
                let _ = send.send(query());
            })
            .map_err(|error| {
                ProtocolError::InternalError(format!("start SQLite worker: {error}"))
            })?;
        result.await.map_err(|error| {
            ProtocolError::InternalError(format!("SQLite client storage worker stopped: {error}"))
        })?
    }

    /// 创建或打开一个SQLite数据库
    ///
    /// 自动创建所需的表结构。
    pub fn new<P: AsRef<Path>>(path: P) -> ProtocolResult<Self> {
        Self::new_with_app_id(path, 0)
    }

    /// 创建或打开一个绑定 app_id 的 SQLite 数据库
    pub fn new_with_app_id<P: AsRef<Path>>(path: P, app_id: i64) -> ProtocolResult<Self> {
        let conn = Connection::open(path)
            .map_err(|e| ProtocolError::InternalError(format!("SQLite open: {}", e)))?;

        // 启用 WAL 模式提升并发性能
        conn.execute_batch("PRAGMA journal_mode=WAL;")
            .map_err(|e| ProtocolError::InternalError(format!("SQLite WAL: {}", e)))?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS client_storage_schema_version (
                version INTEGER PRIMARY KEY
            );",
        )
        .map_err(|e| ProtocolError::InternalError(format!("SQLite schema table init: {}", e)))?;

        Self::migrate_schema_if_needed(&conn)?;

        // 创建表
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS session_keys (
                app_id INTEGER NOT NULL,
                session_id INTEGER NOT NULL,
                data BLOB NOT NULL,
                PRIMARY KEY (app_id, session_id)
            );
            CREATE TABLE IF NOT EXISTS device_info (
                app_id INTEGER NOT NULL,
                device_id INTEGER NOT NULL,
                data BLOB NOT NULL,
                PRIMARY KEY (app_id, device_id)
            );
            CREATE TABLE IF NOT EXISTS device_records (
                app_id INTEGER NOT NULL,
                device_id INTEGER NOT NULL,
                data BLOB NOT NULL,
                PRIMARY KEY (app_id, device_id)
            );",
        )
        .map_err(|e| ProtocolError::InternalError(format!("SQLite init: {}", e)))?;

        Self::set_schema_version(&conn, CLIENT_STORAGE_SCHEMA_VERSION)?;

        Ok(Self {
            app_id,
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// 从字节反序列化SessionKey
    fn deserialize_session_key(bytes: &[u8]) -> ProtocolResult<SessionKey> {
        serde_json::from_slice(bytes)
            .map_err(|e| ProtocolError::InternalError(format!("Deserialize session key: {}", e)))
    }

    /// 将SessionKey序列化为字节
    fn serialize_session_key(key: &SessionKey) -> ProtocolResult<Vec<u8>> {
        serde_json::to_vec(key)
            .map_err(|e| ProtocolError::InternalError(format!("Serialize session key: {}", e)))
    }

    /// 从字节反序列化DeviceInfo
    fn deserialize_device_info(bytes: &[u8]) -> ProtocolResult<DeviceInfo> {
        serde_json::from_slice(bytes)
            .map_err(|e| ProtocolError::InternalError(format!("Deserialize device info: {}", e)))
    }

    /// 将DeviceInfo序列化为字节
    fn serialize_device_info(info: &DeviceInfo) -> ProtocolResult<Vec<u8>> {
        serde_json::to_vec(info)
            .map_err(|e| ProtocolError::InternalError(format!("Serialize device info: {}", e)))
    }

    /// 从字节反序列化DeviceRecord
    fn deserialize_device_record(bytes: &[u8]) -> ProtocolResult<DeviceRecord> {
        serde_json::from_slice(bytes)
            .map_err(|e| ProtocolError::InternalError(format!("Deserialize device record: {}", e)))
    }

    /// 将DeviceRecord序列化为字节
    fn serialize_device_record(record: &DeviceRecord) -> ProtocolResult<Vec<u8>> {
        serde_json::to_vec(record)
            .map_err(|e| ProtocolError::InternalError(format!("Serialize device record: {}", e)))
    }

    fn table_exists(conn: &Connection, table: &str) -> ProtocolResult<bool> {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(1) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                rusqlite::params![table],
                |row| row.get(0),
            )
            .map_err(|e| ProtocolError::InternalError(format!("SQLite table exists: {}", e)))?;
        Ok(count > 0)
    }

    fn table_has_column(conn: &Connection, table: &str, column: &str) -> ProtocolResult<bool> {
        if !Self::table_exists(conn, table)? {
            return Ok(false);
        }

        let pragma = format!("PRAGMA table_info({})", table);
        let mut stmt = conn
            .prepare(&pragma)
            .map_err(|e| ProtocolError::InternalError(format!("SQLite pragma prepare: {}", e)))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| ProtocolError::InternalError(format!("SQLite pragma query: {}", e)))?;

        while let Some(row) = rows
            .next()
            .map_err(|e| ProtocolError::InternalError(format!("SQLite pragma next: {}", e)))?
        {
            let name: String = row.get(1).map_err(|e| {
                ProtocolError::InternalError(format!("SQLite pragma col name: {}", e))
            })?;
            if name == column {
                return Ok(true);
            }
        }

        Ok(false)
    }

    fn migrate_table_to_app_id(
        conn: &Connection,
        table: &str,
        create_sql: &str,
        copy_sql_template: &str,
    ) -> ProtocolResult<()> {
        if !Self::table_exists(conn, table)? || Self::table_has_column(conn, table, "app_id")? {
            return Ok(());
        }

        let legacy = format!("{}_legacy_app0", table);
        let copy_sql = copy_sql_template.replace("{legacy}", &legacy);
        let migration_sql = format!(
            "BEGIN IMMEDIATE;
             DROP TABLE IF EXISTS {legacy};
             ALTER TABLE {table} RENAME TO {legacy};
             {create_sql};
             {copy_sql};
             DROP TABLE {legacy};
             COMMIT;"
        );

        conn.execute_batch(&migration_sql)
            .map_err(|e| ProtocolError::InternalError(format!("SQLite migrate {}: {}", table, e)))
    }

    fn migrate_schema_if_needed(conn: &Connection) -> ProtocolResult<()> {
        Self::migrate_table_to_app_id(
            conn,
            "session_keys",
            "CREATE TABLE session_keys (
                app_id INTEGER NOT NULL,
                session_id INTEGER NOT NULL,
                data BLOB NOT NULL,
                PRIMARY KEY (app_id, session_id)
            )",
            "INSERT INTO session_keys (app_id, session_id, data)
             SELECT 0, session_id, data FROM {legacy}",
        )?;

        Self::migrate_table_to_app_id(
            conn,
            "device_info",
            "CREATE TABLE device_info (
                app_id INTEGER NOT NULL,
                device_id INTEGER NOT NULL,
                data BLOB NOT NULL,
                PRIMARY KEY (app_id, device_id)
            )",
            "INSERT INTO device_info (app_id, device_id, data)
             SELECT 0, device_id, data FROM {legacy}",
        )?;

        Self::migrate_table_to_app_id(
            conn,
            "device_records",
            "CREATE TABLE device_records (
                app_id INTEGER NOT NULL,
                device_id INTEGER NOT NULL,
                data BLOB NOT NULL,
                PRIMARY KEY (app_id, device_id)
            )",
            "INSERT INTO device_records (app_id, device_id, data)
             SELECT 0, device_id, data FROM {legacy}",
        )?;

        Ok(())
    }

    fn set_schema_version(conn: &Connection, version: i64) -> ProtocolResult<()> {
        conn.execute("DELETE FROM client_storage_schema_version", [])
            .map_err(|e| {
                ProtocolError::InternalError(format!("SQLite clear schema version: {}", e))
            })?;
        conn.execute(
            "INSERT INTO client_storage_schema_version (version) VALUES (?1)",
            rusqlite::params![version],
        )
        .map_err(|e| ProtocolError::InternalError(format!("SQLite set schema version: {}", e)))?;
        Ok(())
    }
}

#[async_trait]
impl ClientStorage for SqliteClientStorage {
    fn app_id(&self) -> i64 {
        self.app_id
    }

    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> ProtocolResult<()> {
        self.with_connection(move |conn, app_id| {
            let bytes = Self::serialize_session_key(&key)?;
            conn.execute(
                "INSERT OR REPLACE INTO session_keys (app_id, session_id, data) VALUES (?1, ?2, ?3)",
                rusqlite::params![app_id, session_id, bytes],
            )
            .map_err(|e| ProtocolError::InternalError(format!("SQLite store session key: {}", e)))?;
            Ok(())
        }).await
    }

    async fn get_session_key(&self, session_id: i64) -> ProtocolResult<Option<SessionKey>> {
        self.with_connection(move |conn, app_id| {
            let mut stmt = conn
                .prepare("SELECT data FROM session_keys WHERE app_id = ?1 AND session_id = ?2")
                .map_err(|e| {
                    ProtocolError::InternalError(format!("SQLite prepare get session key: {}", e))
                })?;

            let result = stmt
                .query_row(rusqlite::params![app_id, session_id], |row| {
                    let data: Vec<u8> = row.get(0)?;
                    Ok(data)
                })
                .optional()
                .map_err(|e| {
                    ProtocolError::InternalError(format!("SQLite get session key: {}", e))
                })?;

            match result {
                Some(bytes) => Ok(Some(Self::deserialize_session_key(&bytes)?)),
                None => Ok(None),
            }
        })
        .await
    }

    async fn delete_session_key(&self, session_id: i64) -> ProtocolResult<()> {
        self.with_connection(move |conn, app_id| {
            conn.execute(
                "DELETE FROM session_keys WHERE app_id = ?1 AND session_id = ?2",
                rusqlite::params![app_id, session_id],
            )
            .map_err(|e| {
                ProtocolError::InternalError(format!("SQLite delete session key: {}", e))
            })?;
            Ok(())
        })
        .await
    }

    async fn store_device_info(&self, device_id: i64, info: DeviceInfo) -> ProtocolResult<()> {
        self.with_connection(move |conn, app_id| {
            let bytes = Self::serialize_device_info(&info)?;
            conn.execute(
                "INSERT OR REPLACE INTO device_info (app_id, device_id, data) VALUES (?1, ?2, ?3)",
                rusqlite::params![app_id, device_id, bytes],
            )
            .map_err(|e| {
                ProtocolError::InternalError(format!("SQLite store device info: {}", e))
            })?;
            Ok(())
        })
        .await
    }

    async fn get_device_info(&self, device_id: i64) -> ProtocolResult<Option<DeviceInfo>> {
        self.with_connection(move |conn, app_id| {
            let mut stmt = conn
                .prepare("SELECT data FROM device_info WHERE app_id = ?1 AND device_id = ?2")
                .map_err(|e| {
                    ProtocolError::InternalError(format!("SQLite prepare get device info: {}", e))
                })?;

            let result = stmt
                .query_row(rusqlite::params![app_id, device_id], |row| {
                    let data: Vec<u8> = row.get(0)?;
                    Ok(data)
                })
                .optional()
                .map_err(|e| {
                    ProtocolError::InternalError(format!("SQLite get device info: {}", e))
                })?;

            match result {
                Some(bytes) => Ok(Some(Self::deserialize_device_info(&bytes)?)),
                None => Ok(None),
            }
        })
        .await
    }

    async fn store_device_record(&self, record: DeviceRecord) -> ProtocolResult<()> {
        self.with_connection(move |conn, app_id| {
            let bytes = Self::serialize_device_record(&record)?;
            conn.execute(
                "INSERT OR REPLACE INTO device_records (app_id, device_id, data) VALUES (?1, ?2, ?3)",
                rusqlite::params![app_id, record.device_id, bytes],
            )
            .map_err(|e| ProtocolError::InternalError(format!("SQLite store device record: {}", e)))?;
            Ok(())
        }).await
    }

    async fn get_device_record(&self, device_id: i64) -> ProtocolResult<Option<DeviceRecord>> {
        self.with_connection(move |conn, app_id| {
            let mut stmt = conn
                .prepare("SELECT data FROM device_records WHERE app_id = ?1 AND device_id = ?2")
                .map_err(|e| {
                    ProtocolError::InternalError(format!("SQLite prepare get device record: {}", e))
                })?;

            let result = stmt
                .query_row(rusqlite::params![app_id, device_id], |row| {
                    let data: Vec<u8> = row.get(0)?;
                    Ok(data)
                })
                .optional()
                .map_err(|e| {
                    ProtocolError::InternalError(format!("SQLite get device record: {}", e))
                })?;

            match result {
                Some(bytes) => Ok(Some(Self::deserialize_device_record(&bytes)?)),
                None => Ok(None),
            }
        })
        .await
    }

    async fn clear_all(&self) -> ProtocolResult<()> {
        self.with_connection(move |conn, app_id| {
            let transaction = conn.transaction().map_err(|error| {
                ProtocolError::InternalError(format!("SQLite clear transaction: {error}"))
            })?;
            transaction
                .execute(
                    "DELETE FROM session_keys WHERE app_id = ?1",
                    rusqlite::params![app_id],
                )
                .map_err(|e| {
                    ProtocolError::InternalError(format!("SQLite clear session keys: {}", e))
                })?;
            transaction
                .execute(
                    "DELETE FROM device_info WHERE app_id = ?1",
                    rusqlite::params![app_id],
                )
                .map_err(|e| {
                    ProtocolError::InternalError(format!("SQLite clear device info: {}", e))
                })?;
            transaction
                .execute(
                    "DELETE FROM device_records WHERE app_id = ?1",
                    rusqlite::params![app_id],
                )
                .map_err(|e| {
                    ProtocolError::InternalError(format!("SQLite clear device records: {}", e))
                })?;
            transaction.commit().map_err(|error| {
                ProtocolError::InternalError(format!("SQLite commit clear transaction: {error}"))
            })
        })
        .await
    }
}

// 需要引入 optional() 方法
use rusqlite::OptionalExtension;

#[cfg(all(test, feature = "client-storage-sqlite", not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use tempfile::tempdir;

    /// A session write waiting on a SQLite lock leaves the client executor available.
    #[tokio::test]
    async fn should_yield_when_protocol_sqlite_write_is_locked() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("locked.db");
        let storage = SqliteClientStorage::new(&path).unwrap();
        let (locked, wait_for_lock) = tokio::sync::oneshot::channel();
        let (release, wait_for_release) = std::sync::mpsc::channel();
        let owner = std::thread::spawn(move || {
            let connection = Connection::open(path).unwrap();
            connection.execute_batch("BEGIN IMMEDIATE").unwrap();
            locked.send(()).unwrap();
            let _ = wait_for_release.recv_timeout(std::time::Duration::from_secs(2));
            connection.execute_batch("COMMIT").unwrap();
        });
        wait_for_lock.await.unwrap();

        let key = SessionKey::new([17; 32], i64::MAX);
        let mut write = std::pin::pin!(storage.store_session_key(42, key));
        tokio::select! {
            biased;
            result = &mut write => panic!("protocol SQLite write occupied the executor until lock release: {result:?}"),
            _ = tokio::task::yield_now() => {}
        }
        release
            .send(())
            .expect("the executor can release the write lock");
        write.await.unwrap();
        owner.join().unwrap();
        assert_eq!(
            storage
                .get_session_key(42)
                .await
                .unwrap()
                .unwrap()
                .symmetric_key,
            [17; 32]
        );
    }

    /// Standalone protocol clients can use SQLite without entering a Tokio runtime.
    #[test]
    fn should_load_protocol_sqlite_data_on_a_non_tokio_executor() {
        let directory = tempdir().unwrap();
        let storage = SqliteClientStorage::new(directory.path().join("session.db")).unwrap();
        let mut executor = futures::executor::LocalPool::new();
        executor.run_until(async {
            storage
                .store_session_key(5, SessionKey::new([8; 32], i64::MAX))
                .await
                .unwrap();
            let key = storage.get_session_key(5).await.unwrap().unwrap();
            assert_eq!(key.symmetric_key, [8; 32]);
            storage.delete_session_key(5).await.unwrap();
            assert!(storage.get_session_key(5).await.unwrap().is_none());
        });
    }

    #[tokio::test]
    async fn test_sqlite_session_key_operations() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_client.db");
        let storage = SqliteClientStorage::new(&db_path).unwrap();

        let key = SessionKey::new([42u8; 32], i64::MAX);

        // 存储
        storage.store_session_key(1, key.clone()).await.unwrap();

        // 获取
        let retrieved = storage.get_session_key(1).await.unwrap();
        assert!(retrieved.is_some());
        let retrieved_key = retrieved.unwrap();
        assert_eq!(retrieved_key.symmetric_key, key.symmetric_key);
        assert_eq!(retrieved_key.expires_at, key.expires_at);

        // 删除
        storage.delete_session_key(1).await.unwrap();
        let deleted = storage.get_session_key(1).await.unwrap();
        assert!(deleted.is_none());
    }

    #[tokio::test]
    async fn test_sqlite_device_info_operations() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_client.db");
        let storage = SqliteClientStorage::new(&db_path).unwrap();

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
        assert_eq!(retrieved_info.os_version, info.os_version);
        assert_eq!(retrieved_info.app_version, info.app_version);
    }

    #[tokio::test]
    async fn test_sqlite_device_record_operations() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_client.db");
        let storage = SqliteClientStorage::new(&db_path).unwrap();

        let record = DeviceRecord {
            device_id: 100,
            symmetric_key: vec![0xAA; 32],
            device_info: Some("test device".to_string()),
            created_at: 1000000,
            expires_at: 9999999,
        };

        // 存储
        storage.store_device_record(record.clone()).await.unwrap();

        // 获取
        let retrieved = storage.get_device_record(100).await.unwrap();
        assert!(retrieved.is_some());
        let retrieved_record = retrieved.unwrap();
        assert_eq!(retrieved_record.device_id, record.device_id);
        assert_eq!(retrieved_record.symmetric_key, record.symmetric_key);
        assert_eq!(retrieved_record.device_info, record.device_info);
        assert_eq!(retrieved_record.created_at, record.created_at);
        assert_eq!(retrieved_record.expires_at, record.expires_at);

        // 获取不存在的记录
        let missing = storage.get_device_record(999).await.unwrap();
        assert!(missing.is_none());
    }

    #[tokio::test]
    async fn test_sqlite_session_key_overwrite() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_client.db");
        let storage = SqliteClientStorage::new(&db_path).unwrap();

        let key1 = SessionKey::new([1u8; 32], 1000);
        let key2 = SessionKey::new([2u8; 32], 2000);

        // 存储 key1
        storage.store_session_key(1, key1).await.unwrap();

        // 覆盖为 key2
        storage.store_session_key(1, key2.clone()).await.unwrap();

        // 验证是 key2
        let retrieved = storage.get_session_key(1).await.unwrap().unwrap();
        assert_eq!(retrieved.symmetric_key, key2.symmetric_key);
        assert_eq!(retrieved.expires_at, key2.expires_at);
    }

    #[tokio::test]
    async fn test_sqlite_multiple_session_keys_independent() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_client.db");
        let storage = SqliteClientStorage::new(&db_path).unwrap();

        let key1 = SessionKey::new([1u8; 32], 1000);
        let key2 = SessionKey::new([2u8; 32], 2000);

        storage.store_session_key(100, key1.clone()).await.unwrap();
        storage.store_session_key(200, key2.clone()).await.unwrap();

        // 删除 100 不影响 200
        storage.delete_session_key(100).await.unwrap();
        assert!(storage.get_session_key(100).await.unwrap().is_none());

        let still_there = storage.get_session_key(200).await.unwrap().unwrap();
        assert_eq!(still_there.symmetric_key, key2.symmetric_key);
    }

    #[tokio::test]
    async fn test_sqlite_migrates_legacy_schema_to_app_id() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_client_legacy.db");

        {
            let legacy = Connection::open(&db_path).unwrap();
            legacy
                .execute_batch(
                    "CREATE TABLE session_keys (
                        session_id INTEGER PRIMARY KEY,
                        data BLOB NOT NULL
                     );
                     CREATE TABLE device_info (
                        device_id INTEGER PRIMARY KEY,
                        data BLOB NOT NULL
                     );
                     CREATE TABLE device_records (
                        device_id INTEGER PRIMARY KEY,
                        data BLOB NOT NULL
                     );
                     CREATE TABLE client_storage_schema_version (
                        version INTEGER PRIMARY KEY
                     );
                     INSERT INTO client_storage_schema_version (version) VALUES (1);",
                )
                .unwrap();

            let key = SessionKey::new([7u8; 32], 7777);
            let key_bytes = serde_json::to_vec(&key).unwrap();
            legacy
                .execute(
                    "INSERT INTO session_keys (session_id, data) VALUES (?1, ?2)",
                    rusqlite::params![99i64, key_bytes],
                )
                .unwrap();
        }

        let storage_app0 = SqliteClientStorage::new_with_app_id(&db_path, 0).unwrap();
        let migrated = storage_app0.get_session_key(99).await.unwrap();
        assert!(migrated.is_some());

        let storage_app1 = SqliteClientStorage::new_with_app_id(&db_path, 1).unwrap();
        assert!(storage_app1.get_session_key(99).await.unwrap().is_none());

        let verify = Connection::open(&db_path).unwrap();
        let mut stmt = verify.prepare("PRAGMA table_info(session_keys)").unwrap();
        let names: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert!(names.iter().any(|name| name == "app_id"));

        let version: i64 = verify
            .query_row(
                "SELECT MAX(version) FROM client_storage_schema_version",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, CLIENT_STORAGE_SCHEMA_VERSION);
    }

    #[tokio::test]
    async fn test_sqlite_device_info_and_record_independent() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_client.db");
        let storage = SqliteClientStorage::new(&db_path).unwrap();

        let info = DeviceInfo {
            device_id: 1,
            device_model: "Test".to_string(),
            os_version: "1.0".to_string(),
            app_version: "1.0".to_string(),
        };
        let record = DeviceRecord {
            device_id: 1,
            symmetric_key: vec![0xFF; 32],
            device_info: None,
            created_at: 0,
            expires_at: 0,
        };

        // 同一 device_id 的 info 和 record 互不干扰（不同表）
        storage.store_device_info(1, info.clone()).await.unwrap();
        storage.store_device_record(record.clone()).await.unwrap();

        let got_info = storage.get_device_info(1).await.unwrap().unwrap();
        let got_record = storage.get_device_record(1).await.unwrap().unwrap();

        assert_eq!(got_info.device_model, "Test");
        assert_eq!(got_record.symmetric_key, vec![0xFF; 32]);
    }

    #[tokio::test]
    async fn test_sqlite_delete_nonexistent_session_key() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_client.db");
        let storage = SqliteClientStorage::new(&db_path).unwrap();

        // 删除不存在的 key 不应报错
        storage.delete_session_key(999).await.unwrap();
    }
}
