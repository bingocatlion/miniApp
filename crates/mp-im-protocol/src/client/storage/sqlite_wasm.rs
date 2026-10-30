//! SQLite WASM客户端存储实现
//!
//! 使用sqlite-wasm-rs在浏览器环境中提供SQLite存储。
//! 与IndexedDB后端功能等价，适合需要SQL查询能力的WASM场景。

use super::{ClientStorage, DeviceInfo, DeviceRecord, SessionKey};
use crate::error::{ProtocolError, ProtocolResult};
use async_trait::async_trait;
use sqlite_wasm_rs as ffi;
use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::ptr;

type SqliteDb = *mut ffi::sqlite3;
type SqliteStmt = *mut ffi::sqlite3_stmt;

/// 用于保持绑定参数生命周期的缓冲区
enum BindBuffer {
    Blob(Vec<u8>),
}

/// 基于sqlite-wasm-rs的客户端存储实现（WASM平台）
///
/// 在浏览器环境中提供SQLite存储能力。
/// 适合需要SQL查询灵活性的WASM场景。
pub struct SqliteWasmClientStorage {
    app_id: i64,
    db: RefCell<SqliteDb>,
}

impl Drop for SqliteWasmClientStorage {
    fn drop(&mut self) {
        let db = *self.db.borrow();
        if !db.is_null() {
            unsafe {
                ffi::sqlite3_close(db);
            }
        }
    }
}

impl SqliteWasmClientStorage {
    /// 创建或打开一个SQLite WASM数据库
    ///
    /// # Arguments
    /// * `path` - 数据库路径（WASM VFS中的逻辑路径）
    pub async fn new(path: &str) -> ProtocolResult<Self> {
        Self::new_with_app_id(path, 0).await
    }

    /// 创建或打开一个绑定 app_id 的 SQLite WASM 数据库
    pub async fn new_with_app_id(path: &str, app_id: i64) -> ProtocolResult<Self> {
        let normalized = if path.trim().is_empty() {
            ":memory:"
        } else {
            path
        };
        let c_path = CString::new(normalized)
            .map_err(|e| ProtocolError::InternalError(format!("Invalid path: {}", e)))?;

        let mut db: SqliteDb = ptr::null_mut();
        let rc = unsafe {
            ffi::sqlite3_open_v2(
                c_path.as_ptr(),
                &mut db as *mut _,
                ffi::SQLITE_OPEN_READWRITE | ffi::SQLITE_OPEN_CREATE,
                ptr::null(),
            )
        };

        if rc != ffi::SQLITE_OK {
            let msg = Self::error_message(db);
            if !db.is_null() {
                unsafe {
                    ffi::sqlite3_close(db);
                }
            }
            return Err(ProtocolError::InternalError(format!(
                "SQLite WASM open '{}': rc={} {}",
                normalized, rc, msg
            )));
        }

        let storage = Self {
            app_id,
            db: RefCell::new(db),
        };

        // 创建表
        storage.exec(
            "CREATE TABLE IF NOT EXISTS session_keys (
                app_id INTEGER NOT NULL,
                session_id INTEGER NOT NULL,
                PRIMARY KEY (app_id, session_id),
                data BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS device_info (
                app_id INTEGER NOT NULL,
                device_id INTEGER NOT NULL,
                PRIMARY KEY (app_id, device_id),
                data BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS device_records (
                app_id INTEGER NOT NULL,
                device_id INTEGER NOT NULL,
                PRIMARY KEY (app_id, device_id),
                data BLOB NOT NULL
            );",
        )?;

        Ok(storage)
    }

    /// 执行SQL（无参数，用于DDL）
    fn exec(&self, sql: &str) -> ProtocolResult<()> {
        let db = self.get_db()?;
        let c_sql = Self::to_cstring(sql)?;
        let rc = unsafe {
            ffi::sqlite3_exec(db, c_sql.as_ptr(), None, ptr::null_mut(), ptr::null_mut())
        };
        if rc != ffi::SQLITE_OK {
            return Err(ProtocolError::InternalError(format!(
                "SQLite WASM exec: {}",
                Self::error_message(db)
            )));
        }
        Ok(())
    }

    /// 执行带参数的INSERT/UPDATE/DELETE
    fn execute_params(&self, sql: &str, params: &[SqlParam]) -> ProtocolResult<()> {
        let db = self.get_db()?;
        let stmt = Self::prepare_stmt(db, sql)?;
        let result = (|| {
            let _buffers = Self::bind(stmt, params)?;
            loop {
                let rc = unsafe { ffi::sqlite3_step(stmt) };
                if rc == ffi::SQLITE_DONE {
                    return Ok(());
                }
                if rc == ffi::SQLITE_ROW {
                    continue;
                }
                return Err(ProtocolError::InternalError(format!(
                    "SQLite WASM step: {}",
                    Self::error_message(db)
                )));
            }
        })();
        unsafe {
            ffi::sqlite3_finalize(stmt);
        }
        result
    }

    /// 执行带参数的SELECT，返回第一行的BLOB列
    fn query_blob(&self, sql: &str, params: &[SqlParam]) -> ProtocolResult<Option<Vec<u8>>> {
        let db = self.get_db()?;
        let stmt = Self::prepare_stmt(db, sql)?;
        let result = (|| {
            let _buffers = Self::bind(stmt, params)?;
            let rc = unsafe { ffi::sqlite3_step(stmt) };
            if rc == ffi::SQLITE_DONE {
                return Ok(None);
            }
            if rc != ffi::SQLITE_ROW {
                return Err(ProtocolError::InternalError(format!(
                    "SQLite WASM step: {}",
                    Self::error_message(db)
                )));
            }
            // 读取第0列 BLOB
            let blob_ptr = unsafe { ffi::sqlite3_column_blob(stmt, 0) };
            if blob_ptr.is_null() {
                return Ok(Some(Vec::new()));
            }
            let len = unsafe { ffi::sqlite3_column_bytes(stmt, 0) };
            if len <= 0 {
                return Ok(Some(Vec::new()));
            }
            let bytes = unsafe { std::slice::from_raw_parts(blob_ptr as *const u8, len as usize) };
            Ok(Some(bytes.to_vec()))
        })();
        unsafe {
            ffi::sqlite3_finalize(stmt);
        }
        result
    }

    fn get_db(&self) -> ProtocolResult<SqliteDb> {
        let db = *self.db.borrow();
        if db.is_null() {
            return Err(ProtocolError::InternalError(
                "SQLite WASM: database handle is null".to_string(),
            ));
        }
        Ok(db)
    }

    fn prepare_stmt(db: SqliteDb, sql: &str) -> ProtocolResult<SqliteStmt> {
        let c_sql = Self::to_cstring(sql)?;
        let mut stmt: SqliteStmt = ptr::null_mut();
        let rc = unsafe {
            ffi::sqlite3_prepare_v2(db, c_sql.as_ptr(), -1, &mut stmt as *mut _, ptr::null_mut())
        };
        if rc != ffi::SQLITE_OK {
            return Err(ProtocolError::InternalError(format!(
                "SQLite WASM prepare: {}",
                Self::error_message(db)
            )));
        }
        Ok(stmt)
    }

    fn bind(stmt: SqliteStmt, params: &[SqlParam]) -> ProtocolResult<Vec<BindBuffer>> {
        let mut buffers = Vec::new();
        for (idx, param) in params.iter().enumerate() {
            let index = (idx + 1) as i32;
            let rc = match param {
                SqlParam::Integer(i) => unsafe { ffi::sqlite3_bind_int64(stmt, index, *i) },
                SqlParam::Blob(b) => {
                    buffers.push(BindBuffer::Blob(b.clone()));
                    let bytes_ref = match buffers.last() {
                        Some(BindBuffer::Blob(v)) => v,
                        _ => unreachable!(),
                    };
                    let data_ptr = if bytes_ref.is_empty() {
                        ptr::null()
                    } else {
                        bytes_ref.as_ptr() as *const std::os::raw::c_void
                    };
                    unsafe {
                        ffi::sqlite3_bind_blob(stmt, index, data_ptr, bytes_ref.len() as i32, None)
                    }
                }
            };
            if rc != ffi::SQLITE_OK {
                return Err(ProtocolError::InternalError(format!(
                    "SQLite WASM bind param {}: rc={}",
                    index, rc
                )));
            }
        }
        Ok(buffers)
    }

    fn to_cstring(s: &str) -> ProtocolResult<CString> {
        CString::new(s).map_err(|e| {
            ProtocolError::InternalError(format!("SQLite WASM: string contains NUL: {}", e))
        })
    }

    fn error_message(db: SqliteDb) -> String {
        if db.is_null() {
            return "database handle is null".to_string();
        }
        let msg_ptr = unsafe { ffi::sqlite3_errmsg(db) };
        if msg_ptr.is_null() {
            "unknown error".to_string()
        } else {
            unsafe { CStr::from_ptr(msg_ptr) }
                .to_string_lossy()
                .into_owned()
        }
    }
}

/// 内部参数类型（只需 i64 和 Blob 两种）
enum SqlParam {
    Integer(i64),
    Blob(Vec<u8>),
}

#[async_trait(?Send)]
impl ClientStorage for SqliteWasmClientStorage {
    fn app_id(&self) -> i64 {
        self.app_id
    }

    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> ProtocolResult<()> {
        let bytes = serde_json::to_vec(&key)
            .map_err(|e| ProtocolError::InternalError(format!("Serialize: {}", e)))?;
        self.execute_params(
            "INSERT OR REPLACE INTO session_keys (app_id, session_id, data) VALUES (?1, ?2, ?3)",
            &[
                SqlParam::Integer(self.app_id),
                SqlParam::Integer(session_id),
                SqlParam::Blob(bytes),
            ],
        )
    }

    async fn get_session_key(&self, session_id: i64) -> ProtocolResult<Option<SessionKey>> {
        let result = self.query_blob(
            "SELECT data FROM session_keys WHERE app_id = ?1 AND session_id = ?2",
            &[
                SqlParam::Integer(self.app_id),
                SqlParam::Integer(session_id),
            ],
        )?;
        match result {
            Some(bytes) => {
                let key = serde_json::from_slice(&bytes).map_err(|e| {
                    ProtocolError::InternalError(format!("Deserialize session key: {}", e))
                })?;
                Ok(Some(key))
            }
            None => Ok(None),
        }
    }

    async fn delete_session_key(&self, session_id: i64) -> ProtocolResult<()> {
        self.execute_params(
            "DELETE FROM session_keys WHERE app_id = ?1 AND session_id = ?2",
            &[
                SqlParam::Integer(self.app_id),
                SqlParam::Integer(session_id),
            ],
        )
    }

    async fn store_device_info(&self, device_id: i64, info: DeviceInfo) -> ProtocolResult<()> {
        let bytes = serde_json::to_vec(&info)
            .map_err(|e| ProtocolError::InternalError(format!("Serialize: {}", e)))?;
        self.execute_params(
            "INSERT OR REPLACE INTO device_info (app_id, device_id, data) VALUES (?1, ?2, ?3)",
            &[
                SqlParam::Integer(self.app_id),
                SqlParam::Integer(device_id),
                SqlParam::Blob(bytes),
            ],
        )
    }

    async fn get_device_info(&self, device_id: i64) -> ProtocolResult<Option<DeviceInfo>> {
        let result = self.query_blob(
            "SELECT data FROM device_info WHERE app_id = ?1 AND device_id = ?2",
            &[SqlParam::Integer(self.app_id), SqlParam::Integer(device_id)],
        )?;
        match result {
            Some(bytes) => {
                let info = serde_json::from_slice(&bytes).map_err(|e| {
                    ProtocolError::InternalError(format!("Deserialize device info: {}", e))
                })?;
                Ok(Some(info))
            }
            None => Ok(None),
        }
    }

    async fn store_device_record(&self, record: DeviceRecord) -> ProtocolResult<()> {
        let bytes = serde_json::to_vec(&record)
            .map_err(|e| ProtocolError::InternalError(format!("Serialize: {}", e)))?;
        self.execute_params(
            "INSERT OR REPLACE INTO device_records (app_id, device_id, data) VALUES (?1, ?2, ?3)",
            &[
                SqlParam::Integer(self.app_id),
                SqlParam::Integer(record.device_id),
                SqlParam::Blob(bytes),
            ],
        )
    }

    async fn get_device_record(&self, device_id: i64) -> ProtocolResult<Option<DeviceRecord>> {
        let result = self.query_blob(
            "SELECT data FROM device_records WHERE app_id = ?1 AND device_id = ?2",
            &[SqlParam::Integer(self.app_id), SqlParam::Integer(device_id)],
        )?;
        match result {
            Some(bytes) => {
                let record = serde_json::from_slice(&bytes).map_err(|e| {
                    ProtocolError::InternalError(format!("Deserialize device record: {}", e))
                })?;
                Ok(Some(record))
            }
            None => Ok(None),
        }
    }

    async fn clear_all(&self) -> ProtocolResult<()> {
        self.execute_params(
            "DELETE FROM session_keys WHERE app_id = ?1",
            &[SqlParam::Integer(self.app_id)],
        )?;
        self.execute_params(
            "DELETE FROM device_info WHERE app_id = ?1",
            &[SqlParam::Integer(self.app_id)],
        )?;
        self.execute_params(
            "DELETE FROM device_records WHERE app_id = ?1",
            &[SqlParam::Integer(self.app_id)],
        )
    }
}
