//! SQLite WASM storage implementation for WASM platforms.
//!
//! This backend is persistent and supports schema version tracking with
//! incremental migration using both an internal version table and
//! `PRAGMA user_version`.

use super::traits::{SdkStorage, SdkStorageStats};
use crate::errors::{Result, SdkError};
#[cfg(feature = "im")]
use crate::messaging_client::{ClientDeviceInfo, Message};
#[cfg(feature = "p2p")]
use crate::p2p::storage::{P2pCallStore, P2pMailboxCursorStore, P2pMessageStore};
#[cfg(feature = "p2p")]
use crate::p2p::{
    P2pCallSignalRecord, P2pCallSignalType, P2pCallState, P2pCallStateRecord, P2pCallTarget,
    P2pConversationSummary, P2pMailboxCursor, P2pMessageRecord, P2pPeerType,
};
use async_trait::async_trait;
use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::ptr;
use std::rc::Rc;

const SDK_STORAGE_SCHEMA_VERSION: i64 = 5;

pub struct SqliteWasmSdkStorage {
    app_id: i64,
    db: Rc<RefCell<WasmDbHandle>>,
}

struct WasmDbHandle {
    db: *mut sqlite_wasm_rs::sqlite3,
}

impl Drop for WasmDbHandle {
    fn drop(&mut self) {
        unsafe {
            sqlite_wasm_rs::sqlite3_close(self.db);
        }
    }
}

impl SqliteWasmSdkStorage {
    pub async fn new(database_name: &str) -> Result<Self> {
        Self::new_with_app_id(database_name, 0).await
    }

    pub async fn new_with_app_id(database_name: &str, app_id: i64) -> Result<Self> {
        let db = Self::open_db(database_name)?;
        let storage = Self {
            app_id: app_id.max(0),
            db: Rc::new(RefCell::new(WasmDbHandle { db })),
        };
        storage.ensure_schema()?;
        Ok(storage)
    }

    fn open_db(db_name: &str) -> Result<*mut sqlite_wasm_rs::sqlite3> {
        let name = if db_name.is_empty() {
            "mp_sdk_storage.sqlite"
        } else {
            db_name
        };
        let c_name = CString::new(name).map_err(|e| SdkError::StorageError(e.to_string()))?;
        let mut db = ptr::null_mut();
        let rc = unsafe {
            sqlite_wasm_rs::sqlite3_open_v2(
                c_name.as_ptr(),
                &mut db as *mut _,
                sqlite_wasm_rs::SQLITE_OPEN_READWRITE | sqlite_wasm_rs::SQLITE_OPEN_CREATE,
                ptr::null(),
            )
        };
        if rc != sqlite_wasm_rs::SQLITE_OK {
            return Err(Self::sqlite_error(db, "sqlite3_open_v2"));
        }
        Ok(db)
    }

    fn with_db<T>(&self, f: impl FnOnce(*mut sqlite_wasm_rs::sqlite3) -> Result<T>) -> Result<T> {
        let db = self.db.borrow().db;
        f(db)
    }

    fn sqlite_error(db: *mut sqlite_wasm_rs::sqlite3, context: &str) -> SdkError {
        let message = unsafe {
            let ptr = sqlite_wasm_rs::sqlite3_errmsg(db);
            if ptr.is_null() {
                context.to_string()
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        };
        SdkError::StorageError(format!("{}: {}", context, message))
    }

    fn exec_sql(db: *mut sqlite_wasm_rs::sqlite3, sql: &str) -> Result<()> {
        let c_sql = CString::new(sql).map_err(|e| SdkError::StorageError(e.to_string()))?;
        let rc = unsafe {
            sqlite_wasm_rs::sqlite3_exec(db, c_sql.as_ptr(), None, ptr::null_mut(), ptr::null_mut())
        };
        if rc != sqlite_wasm_rs::SQLITE_OK {
            return Err(Self::sqlite_error(db, "sqlite3_exec"));
        }
        Ok(())
    }

    fn prepare(
        db: *mut sqlite_wasm_rs::sqlite3,
        sql: &str,
    ) -> Result<*mut sqlite_wasm_rs::sqlite3_stmt> {
        let c_sql = CString::new(sql).map_err(|e| SdkError::StorageError(e.to_string()))?;
        let mut stmt = ptr::null_mut();
        let rc = unsafe {
            sqlite_wasm_rs::sqlite3_prepare_v2(
                db,
                c_sql.as_ptr(),
                -1,
                &mut stmt as *mut _,
                ptr::null_mut(),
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

    fn bind_int64(stmt: *mut sqlite_wasm_rs::sqlite3_stmt, idx: i32, value: i64) -> Result<()> {
        let rc = unsafe { sqlite_wasm_rs::sqlite3_bind_int64(stmt, idx, value) };
        if rc != sqlite_wasm_rs::SQLITE_OK {
            return Err(SdkError::StorageError(
                "sqlite3_bind_int64 failed".to_string(),
            ));
        }
        Ok(())
    }

    fn bind_blob(stmt: *mut sqlite_wasm_rs::sqlite3_stmt, idx: i32, value: &[u8]) -> Result<()> {
        let rc = unsafe {
            sqlite_wasm_rs::sqlite3_bind_blob(
                stmt,
                idx,
                value.as_ptr().cast(),
                value.len() as i32,
                None,
            )
        };
        if rc != sqlite_wasm_rs::SQLITE_OK {
            return Err(SdkError::StorageError(
                "sqlite3_bind_blob failed".to_string(),
            ));
        }
        Ok(())
    }

    fn bind_text(
        stmt: *mut sqlite_wasm_rs::sqlite3_stmt,
        idx: i32,
        value: &str,
    ) -> Result<CString> {
        let c_value = CString::new(value).map_err(|e| SdkError::StorageError(e.to_string()))?;
        let rc =
            unsafe { sqlite_wasm_rs::sqlite3_bind_text(stmt, idx, c_value.as_ptr(), -1, None) };
        if rc != sqlite_wasm_rs::SQLITE_OK {
            return Err(SdkError::StorageError(
                "sqlite3_bind_text failed".to_string(),
            ));
        }
        Ok(c_value)
    }

    fn step(
        db: *mut sqlite_wasm_rs::sqlite3,
        stmt: *mut sqlite_wasm_rs::sqlite3_stmt,
    ) -> Result<i32> {
        let rc = unsafe { sqlite_wasm_rs::sqlite3_step(stmt) };
        if rc == sqlite_wasm_rs::SQLITE_ROW || rc == sqlite_wasm_rs::SQLITE_DONE {
            Ok(rc)
        } else {
            Err(Self::sqlite_error(db, "sqlite3_step"))
        }
    }

    fn column_text(stmt: *mut sqlite_wasm_rs::sqlite3_stmt, idx: i32) -> Result<String> {
        unsafe {
            let ptr = sqlite_wasm_rs::sqlite3_column_text(stmt, idx);
            if ptr.is_null() {
                return Ok(String::new());
            }
            let len = sqlite_wasm_rs::sqlite3_column_bytes(stmt, idx);
            let bytes = std::slice::from_raw_parts(ptr, len as usize);
            Ok(String::from_utf8_lossy(bytes).into_owned())
        }
    }

    fn column_blob(stmt: *mut sqlite_wasm_rs::sqlite3_stmt, idx: i32) -> Result<Vec<u8>> {
        unsafe {
            let ptr = sqlite_wasm_rs::sqlite3_column_blob(stmt, idx);
            if ptr.is_null() {
                return Ok(Vec::new());
            }
            let len = sqlite_wasm_rs::sqlite3_column_bytes(stmt, idx);
            let bytes = std::slice::from_raw_parts(ptr.cast(), len as usize);
            Ok(bytes.to_vec())
        }
    }

    fn column_int64(stmt: *mut sqlite_wasm_rs::sqlite3_stmt, idx: i32) -> i64 {
        unsafe { sqlite_wasm_rs::sqlite3_column_int64(stmt, idx) }
    }

    fn query_single_int(&self, sql: &str) -> Result<i64> {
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

    fn ensure_version_table(db: *mut sqlite_wasm_rs::sqlite3) -> Result<()> {
        Self::exec_sql(
            db,
            r#"
            CREATE TABLE IF NOT EXISTS sdk_storage_schema_version (
                version INTEGER NOT NULL
            );
            "#,
        )
    }

    fn read_schema_version(db: *mut sqlite_wasm_rs::sqlite3) -> Result<i64> {
        let exists_stmt = Self::prepare(
            db,
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='sdk_storage_schema_version'",
        )?;
        let rc = Self::step(db, exists_stmt)?;
        let has_table = rc == sqlite_wasm_rs::SQLITE_ROW && Self::column_int64(exists_stmt, 0) > 0;
        Self::finalize(exists_stmt);
        if !has_table {
            return Ok(0);
        }

        let stmt = Self::prepare(db, "SELECT MAX(version) FROM sdk_storage_schema_version")?;
        let rc = Self::step(db, stmt)?;
        let version = if rc == sqlite_wasm_rs::SQLITE_ROW {
            Self::column_int64(stmt, 0)
        } else {
            0
        };
        Self::finalize(stmt);
        Ok(version.max(0))
    }

    fn set_schema_version(db: *mut sqlite_wasm_rs::sqlite3, version: i64) -> Result<()> {
        Self::ensure_version_table(db)?;
        Self::exec_sql(db, "DELETE FROM sdk_storage_schema_version")?;

        let stmt = Self::prepare(
            db,
            "INSERT INTO sdk_storage_schema_version (version) VALUES (?1)",
        )?;
        Self::bind_int64(stmt, 1, version)?;
        let _ = Self::step(db, stmt)?;
        Self::finalize(stmt);

        let pragma_sql = format!("PRAGMA user_version={}", version);
        Self::exec_sql(db, &pragma_sql)
    }

    fn migrate_to_v1(db: *mut sqlite_wasm_rs::sqlite3) -> Result<()> {
        Self::exec_sql(
            db,
            r#"
            CREATE TABLE IF NOT EXISTS messages (
                app_id INTEGER NOT NULL DEFAULT 0,
                id INTEGER NOT NULL,
                from_user INTEGER NOT NULL,
                to_user INTEGER NOT NULL,
                content TEXT NOT NULL,
                timestamp INTEGER NOT NULL,
                message_type INTEGER NOT NULL,
                is_read INTEGER NOT NULL,
                PRIMARY KEY (app_id, id)
            );

            CREATE INDEX IF NOT EXISTS idx_messages_app_user_ts
                ON messages(app_id, from_user, to_user, timestamp DESC);

            CREATE TABLE IF NOT EXISTS device_info (
                app_id INTEGER NOT NULL PRIMARY KEY,
                device_id INTEGER NOT NULL,
                user_id INTEGER NOT NULL,
                device_name TEXT NOT NULL,
                platform TEXT NOT NULL,
                is_active INTEGER NOT NULL,
                last_seen INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS session_data (
                app_id INTEGER NOT NULL,
                key TEXT NOT NULL,
                value BLOB NOT NULL,
                PRIMARY KEY (app_id, key)
            );
            "#,
        )
    }

    fn table_has_column(
        db: *mut sqlite_wasm_rs::sqlite3,
        table: &str,
        column: &str,
    ) -> Result<bool> {
        let sql = format!("PRAGMA table_info({})", table);
        let stmt = Self::prepare(db, &sql)?;
        let mut found = false;
        loop {
            let rc = Self::step(db, stmt)?;
            if rc != sqlite_wasm_rs::SQLITE_ROW {
                break;
            }
            if Self::column_text(stmt, 1)? == column {
                found = true;
                break;
            }
        }
        Self::finalize(stmt);
        Ok(found)
    }

    fn migrate_to_v2(db: *mut sqlite_wasm_rs::sqlite3) -> Result<()> {
        // v2 migration only needs to retrofit app_id when old single-tenant tables exist.
        if Self::table_has_column(db, "messages", "app_id")?
            && Self::table_has_column(db, "device_info", "app_id")?
            && Self::table_has_column(db, "session_data", "app_id")?
        {
            return Ok(());
        }

        Self::exec_sql(
            db,
            r#"
            CREATE TABLE IF NOT EXISTS messages_new (
                app_id INTEGER NOT NULL DEFAULT 0,
                id INTEGER NOT NULL,
                from_user INTEGER NOT NULL,
                to_user INTEGER NOT NULL,
                content TEXT NOT NULL,
                timestamp INTEGER NOT NULL,
                message_type INTEGER NOT NULL,
                is_read INTEGER NOT NULL,
                PRIMARY KEY (app_id, id)
            );
            INSERT OR REPLACE INTO messages_new (app_id, id, from_user, to_user, content, timestamp, message_type, is_read)
            SELECT 0, id, from_user, to_user, content, timestamp, message_type, is_read FROM messages;
            DROP TABLE messages;
            ALTER TABLE messages_new RENAME TO messages;
            CREATE INDEX IF NOT EXISTS idx_messages_app_user_ts
                ON messages(app_id, from_user, to_user, timestamp DESC);

            CREATE TABLE IF NOT EXISTS device_info_new (
                app_id INTEGER NOT NULL PRIMARY KEY,
                device_id INTEGER NOT NULL,
                user_id INTEGER NOT NULL,
                device_name TEXT NOT NULL,
                platform TEXT NOT NULL,
                is_active INTEGER NOT NULL,
                last_seen INTEGER NOT NULL
            );
            INSERT OR REPLACE INTO device_info_new (app_id, device_id, user_id, device_name, platform, is_active, last_seen)
            SELECT 0, device_id, user_id, device_name, platform, is_active, last_seen FROM device_info;
            DROP TABLE device_info;
            ALTER TABLE device_info_new RENAME TO device_info;

            CREATE TABLE IF NOT EXISTS session_data_new (
                app_id INTEGER NOT NULL,
                key TEXT NOT NULL,
                value BLOB NOT NULL,
                PRIMARY KEY (app_id, key)
            );
            INSERT OR REPLACE INTO session_data_new (app_id, key, value)
            SELECT 0, key, value FROM session_data;
            DROP TABLE session_data;
            ALTER TABLE session_data_new RENAME TO session_data;
            "#,
        )
    }

    fn migrate_to_v3(db: *mut sqlite_wasm_rs::sqlite3) -> Result<()> {
        Self::exec_sql(
            db,
            r#"
            CREATE TABLE IF NOT EXISTS p2p_messages (
                app_id INTEGER NOT NULL,
                trace_id TEXT NOT NULL,
                conversation_id TEXT NOT NULL,
                peer_type INTEGER NOT NULL,
                sender_account_id INTEGER NOT NULL,
                sender_device_id INTEGER NOT NULL,
                target_account_id INTEGER NOT NULL,
                target_device_id INTEGER NOT NULL,
                payload_type INTEGER NOT NULL,
                route INTEGER NOT NULL,
                encrypted_payload BLOB NOT NULL,
                encrypted_file_refs TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                received_at INTEGER NOT NULL,
                ttl_seconds INTEGER NOT NULL,
                PRIMARY KEY (app_id, trace_id)
            );
            CREATE INDEX IF NOT EXISTS idx_p2p_messages_app_conv_created
                ON p2p_messages(app_id, conversation_id, created_at DESC);

            CREATE TABLE IF NOT EXISTS p2p_conversations (
                app_id INTEGER NOT NULL,
                account_id INTEGER NOT NULL,
                conversation_id TEXT NOT NULL,
                peer_type INTEGER NOT NULL,
                peer_account_id INTEGER NOT NULL,
                latest_trace_id TEXT NOT NULL,
                latest_created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                unread_count INTEGER NOT NULL,
                PRIMARY KEY (app_id, account_id, conversation_id)
            );
            CREATE INDEX IF NOT EXISTS idx_p2p_conversations_app_account_updated
                ON p2p_conversations(app_id, account_id, updated_at DESC);
            "#,
        )
    }

    fn migrate_to_v4(db: *mut sqlite_wasm_rs::sqlite3) -> Result<()> {
        Self::exec_sql(
            db,
            r#"
            CREATE TABLE IF NOT EXISTS p2p_mailbox_cursors (
                app_id INTEGER NOT NULL,
                account_id INTEGER NOT NULL,
                device_id INTEGER NOT NULL,
                pulled_count INTEGER NOT NULL,
                acked_count INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (app_id, account_id, device_id)
            );
            CREATE INDEX IF NOT EXISTS idx_p2p_mailbox_cursors_app_account_updated
                ON p2p_mailbox_cursors(app_id, account_id, updated_at DESC);
            "#,
        )
    }

    fn migrate_to_v5(db: *mut sqlite_wasm_rs::sqlite3) -> Result<()> {
        Self::exec_sql(
            db,
            r#"
            CREATE TABLE IF NOT EXISTS p2p_call_states (
                app_id INTEGER NOT NULL,
                call_id TEXT NOT NULL,
                state INTEGER NOT NULL,
                targets TEXT NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (app_id, call_id)
            );
            CREATE TABLE IF NOT EXISTS p2p_call_signals (
                app_id INTEGER NOT NULL,
                call_id TEXT NOT NULL,
                sender_account_id INTEGER NOT NULL,
                sender_device_id INTEGER NOT NULL,
                target_account_id INTEGER NOT NULL,
                target_device_id INTEGER NOT NULL,
                signal_type INTEGER NOT NULL,
                encrypted_signal BLOB NOT NULL,
                created_at INTEGER NOT NULL,
                PRIMARY KEY (
                    app_id, call_id, sender_account_id, sender_device_id,
                    target_account_id, target_device_id, signal_type, created_at
                )
            );
            CREATE INDEX IF NOT EXISTS idx_p2p_call_signals_app_call_created
                ON p2p_call_signals(app_id, call_id, created_at, sender_account_id, sender_device_id);
            "#,
        )
    }

    #[cfg(feature = "p2p")]
    fn encode_call_state(state: P2pCallState) -> i64 {
        match state {
            P2pCallState::Unknown => 0,
            P2pCallState::Outgoing => 1,
            P2pCallState::Ringing => 2,
            P2pCallState::Connecting => 3,
            P2pCallState::Connected => 4,
            P2pCallState::Rejected => 5,
            P2pCallState::Ended => 6,
            P2pCallState::Failed => 7,
        }
    }

    #[cfg(feature = "p2p")]
    fn decode_call_state(value: i64) -> Result<P2pCallState> {
        match value {
            0 => Ok(P2pCallState::Unknown),
            1 => Ok(P2pCallState::Outgoing),
            2 => Ok(P2pCallState::Ringing),
            3 => Ok(P2pCallState::Connecting),
            4 => Ok(P2pCallState::Connected),
            5 => Ok(P2pCallState::Rejected),
            6 => Ok(P2pCallState::Ended),
            7 => Ok(P2pCallState::Failed),
            _ => Err(SdkError::StorageError(format!(
                "unknown p2p call state: {}",
                value
            ))),
        }
    }

    #[cfg(feature = "p2p")]
    fn encode_call_signal_type(signal_type: P2pCallSignalType) -> i64 {
        match signal_type {
            P2pCallSignalType::Unknown => 0,
            P2pCallSignalType::Offer => 1,
            P2pCallSignalType::Answer => 2,
            P2pCallSignalType::Ice => 3,
            P2pCallSignalType::Renegotiate => 4,
            P2pCallSignalType::Control => 5,
            P2pCallSignalType::Hangup => 6,
        }
    }

    #[cfg(feature = "p2p")]
    fn decode_call_signal_type(value: i64) -> Result<P2pCallSignalType> {
        match value {
            0 => Ok(P2pCallSignalType::Unknown),
            1 => Ok(P2pCallSignalType::Offer),
            2 => Ok(P2pCallSignalType::Answer),
            3 => Ok(P2pCallSignalType::Ice),
            4 => Ok(P2pCallSignalType::Renegotiate),
            5 => Ok(P2pCallSignalType::Control),
            6 => Ok(P2pCallSignalType::Hangup),
            _ => Err(SdkError::StorageError(format!(
                "unknown p2p call signal type: {}",
                value
            ))),
        }
    }

    #[cfg(feature = "p2p")]
    fn validate_call_state(&self, record: &P2pCallStateRecord) -> Result<()> {
        if record.app_id != self.app_id {
            return Err(SdkError::invalid_input(
                "p2p call state app id does not match storage scope",
            ));
        }
        if record.call_id.trim().is_empty() {
            return Err(SdkError::invalid_input("p2p call state call_id is empty"));
        }
        if record.targets.is_empty() {
            return Err(SdkError::invalid_input("p2p call state targets are empty"));
        }
        if record.updated_at > i64::MAX as u64 {
            return Err(SdkError::invalid_input(
                "p2p call state updated_at exceeds sqlite integer range",
            ));
        }
        Ok(())
    }

    #[cfg(feature = "p2p")]
    fn validate_call_signal(&self, record: &P2pCallSignalRecord) -> Result<()> {
        if record.app_id != self.app_id {
            return Err(SdkError::invalid_input(
                "p2p call signal app id does not match storage scope",
            ));
        }
        if record.call_id.trim().is_empty() {
            return Err(SdkError::invalid_input("p2p call signal call_id is empty"));
        }
        if record.sender_account_id <= 0
            || record.sender_device_id <= 0
            || record.target_account_id <= 0
            || record.target_device_id <= 0
        {
            return Err(SdkError::invalid_input(
                "p2p call signal sender or target scope is invalid",
            ));
        }
        if record.encrypted_signal.is_empty() {
            return Err(SdkError::invalid_input(
                "p2p call signal encrypted payload is empty",
            ));
        }
        if record.created_at > i64::MAX as u64 {
            return Err(SdkError::invalid_input(
                "p2p call signal created_at exceeds sqlite integer range",
            ));
        }
        Ok(())
    }

    #[cfg(feature = "p2p")]
    fn validate_mailbox_cursor(&self, cursor: &P2pMailboxCursor) -> Result<()> {
        if cursor.app_id != self.app_id {
            return Err(SdkError::invalid_input(
                "p2p mailbox cursor app id does not match storage scope",
            ));
        }
        if cursor.account_id <= 0 || cursor.device_id <= 0 {
            return Err(SdkError::invalid_input(
                "p2p mailbox cursor account or device scope is invalid",
            ));
        }
        if cursor.acked_count > cursor.pulled_count {
            return Err(SdkError::invalid_input(
                "p2p mailbox cursor acked count exceeds pulled count",
            ));
        }
        if cursor.pulled_count > i64::MAX as u64
            || cursor.acked_count > i64::MAX as u64
            || cursor.updated_at > i64::MAX as u64
        {
            return Err(SdkError::invalid_input(
                "p2p mailbox cursor fields exceed sqlite integer range",
            ));
        }
        Ok(())
    }

    #[cfg(feature = "p2p")]
    fn encode_peer_type(peer_type: P2pPeerType) -> i64 {
        match peer_type {
            P2pPeerType::Private => 1,
            P2pPeerType::Group => 2,
        }
    }

    #[cfg(feature = "p2p")]
    fn decode_peer_type(value: i64) -> Result<P2pPeerType> {
        match value {
            1 => Ok(P2pPeerType::Private),
            2 => Ok(P2pPeerType::Group),
            _ => Err(SdkError::StorageError(format!(
                "unknown p2p peer type: {}",
                value
            ))),
        }
    }

    fn ensure_schema(&self) -> Result<()> {
        self.with_db(|db| {
            let mut current = Self::read_schema_version(db)?;
            if current > SDK_STORAGE_SCHEMA_VERSION {
                return Err(SdkError::StorageError(format!(
                    "unsupported sqlite-wasm schema version: {} (latest supported: {})",
                    current, SDK_STORAGE_SCHEMA_VERSION
                )));
            }
            if current < 1 {
                Self::migrate_to_v1(db)?;
                current = 1;
                Self::set_schema_version(db, current)?;
            }
            if current < 2 {
                Self::migrate_to_v2(db)?;
                current = 2;
                Self::set_schema_version(db, current)?;
            }
            if current < 3 {
                Self::migrate_to_v3(db)?;
                current = 3;
                Self::set_schema_version(db, current)?;
            }
            if current < 4 {
                Self::migrate_to_v4(db)?;
                current = 4;
                Self::set_schema_version(db, current)?;
            }
            if current < 5 {
                Self::migrate_to_v5(db)?;
                current = 5;
                Self::set_schema_version(db, current)?;
            }
            if current < SDK_STORAGE_SCHEMA_VERSION {
                Self::set_schema_version(db, SDK_STORAGE_SCHEMA_VERSION)?;
            }
            Ok(())
        })
    }
}

#[async_trait(?Send)]
impl SdkStorage for SqliteWasmSdkStorage {
    fn app_id(&self) -> i64 {
        self.app_id
    }

    #[cfg(feature = "im")]
    async fn store_message(&self, message: &Message) -> Result<()> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                INSERT OR REPLACE INTO messages
                    (app_id, id, from_user, to_user, content, timestamp, message_type, is_read)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                "#,
            )?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            Self::bind_int64(stmt, 2, message.id)?;
            Self::bind_int64(stmt, 3, message.from_user)?;
            Self::bind_int64(stmt, 4, message.to_user)?;
            let _content = Self::bind_text(stmt, 5, &message.content)?;
            Self::bind_int64(stmt, 6, message.timestamp)?;
            Self::bind_int64(stmt, 7, i64::from(message.message_type))?;
            Self::bind_int64(stmt, 8, if message.is_read { 1 } else { 0 })?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    #[cfg(feature = "im")]
    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                SELECT id, from_user, to_user, content, timestamp, message_type, is_read
                FROM messages
                WHERE app_id = ?1 AND (from_user = ?2 OR to_user = ?2)
                ORDER BY timestamp DESC
                LIMIT ?3
                "#,
            )?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            Self::bind_int64(stmt, 2, user_id)?;
            Self::bind_int64(stmt, 3, limit as i64)?;
            let mut out = Vec::new();
            loop {
                let rc = Self::step(db, stmt)?;
                if rc != sqlite_wasm_rs::SQLITE_ROW {
                    break;
                }
                out.push(Message {
                    id: Self::column_int64(stmt, 0),
                    from_user: Self::column_int64(stmt, 1),
                    to_user: Self::column_int64(stmt, 2),
                    content: Self::column_text(stmt, 3)?,
                    timestamp: Self::column_int64(stmt, 4),
                    message_type: Self::column_int64(stmt, 5) as i32,
                    is_read: Self::column_int64(stmt, 6) != 0,
                });
            }
            Self::finalize(stmt);
            Ok(out)
        })
    }

    #[cfg(feature = "im")]
    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                INSERT OR REPLACE INTO device_info
                    (app_id, device_id, user_id, device_name, platform, is_active, last_seen)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                "#,
            )?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            Self::bind_int64(stmt, 2, device.device_id)?;
            Self::bind_int64(stmt, 3, device.user_id)?;
            let _name = Self::bind_text(stmt, 4, &device.device_name)?;
            let _platform = Self::bind_text(stmt, 5, &device.platform)?;
            Self::bind_int64(stmt, 6, if device.is_active { 1 } else { 0 })?;
            Self::bind_int64(stmt, 7, device.last_seen)?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    #[cfg(feature = "im")]
    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                SELECT device_id, user_id, device_name, platform, is_active, last_seen
                FROM device_info
                WHERE app_id = ?1
                LIMIT 1
                "#,
            )?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            let rc = Self::step(db, stmt)?;
            if rc != sqlite_wasm_rs::SQLITE_ROW {
                Self::finalize(stmt);
                return Ok(None);
            }
            let value = ClientDeviceInfo {
                device_id: Self::column_int64(stmt, 0),
                user_id: Self::column_int64(stmt, 1),
                device_name: Self::column_text(stmt, 2)?,
                platform: Self::column_text(stmt, 3)?,
                is_active: Self::column_int64(stmt, 4) != 0,
                last_seen: Self::column_int64(stmt, 5),
            };
            Self::finalize(stmt);
            Ok(Some(value))
        })
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                "INSERT OR REPLACE INTO session_data (app_id, key, value) VALUES (?1, ?2, ?3)",
            )?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            let _key = Self::bind_text(stmt, 2, key)?;
            Self::bind_blob(stmt, 3, data)?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                "SELECT value FROM session_data WHERE app_id = ?1 AND key = ?2 LIMIT 1",
            )?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            let _key = Self::bind_text(stmt, 2, key)?;
            let rc = Self::step(db, stmt)?;
            if rc != sqlite_wasm_rs::SQLITE_ROW {
                Self::finalize(stmt);
                return Ok(None);
            }
            let data = Self::column_blob(stmt, 0)?;
            Self::finalize(stmt);
            Ok(Some(data))
        })
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                "DELETE FROM session_data WHERE app_id = ?1 AND key = ?2",
            )?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            let _key = Self::bind_text(stmt, 2, key)?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    async fn get_stats(&self) -> Result<SdkStorageStats> {
        let message_count = self.with_db(|db| {
            let stmt = Self::prepare(db, "SELECT COUNT(*) FROM messages WHERE app_id = ?1")?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            let rc = Self::step(db, stmt)?;
            let value = if rc == sqlite_wasm_rs::SQLITE_ROW {
                Self::column_int64(stmt, 0).max(0) as usize
            } else {
                0
            };
            Self::finalize(stmt);
            Ok(value)
        })?;

        let device_info_count = self.with_db(|db| {
            let stmt = Self::prepare(db, "SELECT COUNT(*) FROM device_info WHERE app_id = ?1")?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            let rc = Self::step(db, stmt)?;
            let value = if rc == sqlite_wasm_rs::SQLITE_ROW {
                Self::column_int64(stmt, 0).max(0) as usize
            } else {
                0
            };
            Self::finalize(stmt);
            Ok(value)
        })?;

        let session_data_count = self.with_db(|db| {
            let stmt = Self::prepare(db, "SELECT COUNT(*) FROM session_data WHERE app_id = ?1")?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            let rc = Self::step(db, stmt)?;
            let value = if rc == sqlite_wasm_rs::SQLITE_ROW {
                Self::column_int64(stmt, 0).max(0) as usize
            } else {
                0
            };
            Self::finalize(stmt);
            Ok(value)
        })?;

        let page_count = self.query_single_int("PRAGMA page_count").unwrap_or(0);
        let page_size = self.query_single_int("PRAGMA page_size").unwrap_or(0);
        let total_size_bytes = if page_count > 0 && page_size > 0 {
            Some((page_count * page_size) as u64)
        } else {
            None
        };

        Ok(SdkStorageStats {
            message_count,
            device_info_count,
            session_data_count,
            total_size_bytes,
        })
    }

    async fn clear_all(&self) -> Result<()> {
        self.with_db(|db| {
            let sql = format!(
                r#"
                DELETE FROM messages WHERE app_id = {app_id};
                DELETE FROM device_info WHERE app_id = {app_id};
                DELETE FROM session_data WHERE app_id = {app_id};
                DELETE FROM p2p_messages WHERE app_id = {app_id};
                DELETE FROM p2p_conversations WHERE app_id = {app_id};
                DELETE FROM p2p_mailbox_cursors WHERE app_id = {app_id};
                DELETE FROM p2p_call_states WHERE app_id = {app_id};
                DELETE FROM p2p_call_signals WHERE app_id = {app_id};
                "#,
                app_id = self.app_id
            );
            Self::exec_sql(db, &sql)
        })
    }
}

#[cfg(feature = "p2p")]
#[async_trait(?Send)]
impl P2pMessageStore for SqliteWasmSdkStorage {
    async fn store_p2p_message(&self, record: P2pMessageRecord) -> Result<()> {
        if record.app_id != self.app_id {
            return Err(SdkError::invalid_input(
                "p2p message record app id does not match storage scope",
            ));
        }
        let file_refs = serde_json::to_string(&record.encrypted_file_refs)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                INSERT OR REPLACE INTO p2p_messages
                    (app_id, trace_id, conversation_id, peer_type,
                     sender_account_id, sender_device_id, target_account_id, target_device_id,
                     payload_type, route, encrypted_payload, encrypted_file_refs,
                     created_at, received_at, ttl_seconds)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                "#,
            )?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            let _trace = Self::bind_text(stmt, 2, &record.trace_id)?;
            let _conversation = Self::bind_text(stmt, 3, &record.conversation_id)?;
            Self::bind_int64(stmt, 4, Self::encode_peer_type(record.peer_type))?;
            Self::bind_int64(stmt, 5, record.sender_account_id)?;
            Self::bind_int64(stmt, 6, record.sender_device_id)?;
            Self::bind_int64(stmt, 7, record.target_account_id)?;
            Self::bind_int64(stmt, 8, record.target_device_id)?;
            Self::bind_int64(stmt, 9, i64::from(record.payload_type))?;
            Self::bind_int64(stmt, 10, i64::from(record.route))?;
            Self::bind_blob(stmt, 11, &record.encrypted_payload)?;
            let _file_refs = Self::bind_text(stmt, 12, &file_refs)?;
            Self::bind_int64(stmt, 13, record.created_at)?;
            Self::bind_int64(stmt, 14, record.received_at)?;
            Self::bind_int64(stmt, 15, record.ttl_seconds)?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    async fn list_p2p_messages_by_conversation(
        &self,
        account_id: i64,
        conversation_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pMessageRecord>> {
        self.with_db(|db| {
            let sql = if limit > 0 {
                r#"
                SELECT app_id, conversation_id, peer_type, trace_id,
                       sender_account_id, sender_device_id, target_account_id, target_device_id,
                       payload_type, route, encrypted_payload, encrypted_file_refs,
                       created_at, received_at, ttl_seconds
                FROM p2p_messages
                WHERE app_id = ?1 AND conversation_id = ?2
                  AND (sender_account_id = ?3 OR target_account_id = ?3)
                ORDER BY created_at DESC, trace_id DESC
                LIMIT ?4
                "#
            } else {
                r#"
                SELECT app_id, conversation_id, peer_type, trace_id,
                       sender_account_id, sender_device_id, target_account_id, target_device_id,
                       payload_type, route, encrypted_payload, encrypted_file_refs,
                       created_at, received_at, ttl_seconds
                FROM p2p_messages
                WHERE app_id = ?1 AND conversation_id = ?2
                  AND (sender_account_id = ?3 OR target_account_id = ?3)
                ORDER BY created_at DESC, trace_id DESC
                "#
            };
            let stmt = Self::prepare(db, sql)?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            let _conversation = Self::bind_text(stmt, 2, conversation_id)?;
            Self::bind_int64(stmt, 3, account_id)?;
            if limit > 0 {
                Self::bind_int64(stmt, 4, limit as i64)?;
            }
            let mut out = Vec::new();
            loop {
                let rc = Self::step(db, stmt)?;
                if rc != sqlite_wasm_rs::SQLITE_ROW {
                    break;
                }
                let file_refs_json = Self::column_text(stmt, 11)?;
                out.push(P2pMessageRecord {
                    app_id: Self::column_int64(stmt, 0),
                    conversation_id: Self::column_text(stmt, 1)?,
                    peer_type: Self::decode_peer_type(Self::column_int64(stmt, 2))?,
                    trace_id: Self::column_text(stmt, 3)?,
                    sender_account_id: Self::column_int64(stmt, 4),
                    sender_device_id: Self::column_int64(stmt, 5),
                    target_account_id: Self::column_int64(stmt, 6),
                    target_device_id: Self::column_int64(stmt, 7),
                    payload_type: Self::column_int64(stmt, 8) as i32,
                    route: Self::column_int64(stmt, 9) as i32,
                    encrypted_payload: Self::column_blob(stmt, 10)?,
                    encrypted_file_refs: serde_json::from_str(&file_refs_json).unwrap_or_default(),
                    created_at: Self::column_int64(stmt, 12),
                    received_at: Self::column_int64(stmt, 13),
                    ttl_seconds: Self::column_int64(stmt, 14),
                });
            }
            Self::finalize(stmt);
            Ok(out)
        })
    }

    async fn upsert_p2p_conversation(&self, summary: P2pConversationSummary) -> Result<()> {
        if summary.app_id != self.app_id {
            return Err(SdkError::invalid_input(
                "p2p conversation summary app id does not match storage scope",
            ));
        }
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                INSERT INTO p2p_conversations
                    (app_id, account_id, conversation_id, peer_type, peer_account_id,
                     latest_trace_id, latest_created_at, updated_at, unread_count)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                ON CONFLICT(app_id, account_id, conversation_id) DO UPDATE SET
                    peer_type = excluded.peer_type,
                    peer_account_id = excluded.peer_account_id,
                    latest_trace_id = excluded.latest_trace_id,
                    latest_created_at = excluded.latest_created_at,
                    updated_at = excluded.updated_at,
                    unread_count = p2p_conversations.unread_count + excluded.unread_count
                "#,
            )?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            Self::bind_int64(stmt, 2, summary.account_id)?;
            let _conversation = Self::bind_text(stmt, 3, &summary.conversation_id)?;
            Self::bind_int64(stmt, 4, Self::encode_peer_type(summary.peer_type))?;
            Self::bind_int64(stmt, 5, summary.peer_account_id)?;
            let _trace = Self::bind_text(stmt, 6, &summary.latest_trace_id)?;
            Self::bind_int64(stmt, 7, summary.latest_created_at)?;
            Self::bind_int64(stmt, 8, summary.updated_at)?;
            Self::bind_int64(stmt, 9, i64::from(summary.unread_count))?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    async fn list_p2p_conversations(
        &self,
        account_id: i64,
        peer_type: Option<P2pPeerType>,
    ) -> Result<Vec<P2pConversationSummary>> {
        self.with_db(|db| {
            let sql = if peer_type.is_some() {
                r#"
                SELECT app_id, account_id, conversation_id, peer_type, peer_account_id,
                       latest_trace_id, latest_created_at, updated_at, unread_count
                FROM p2p_conversations
                WHERE app_id = ?1 AND account_id = ?2 AND peer_type = ?3
                ORDER BY updated_at DESC, latest_trace_id DESC
                "#
            } else {
                r#"
                SELECT app_id, account_id, conversation_id, peer_type, peer_account_id,
                       latest_trace_id, latest_created_at, updated_at, unread_count
                FROM p2p_conversations
                WHERE app_id = ?1 AND account_id = ?2
                ORDER BY updated_at DESC, latest_trace_id DESC
                "#
            };
            let stmt = Self::prepare(db, sql)?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            Self::bind_int64(stmt, 2, account_id)?;
            if let Some(peer_type) = peer_type {
                Self::bind_int64(stmt, 3, Self::encode_peer_type(peer_type))?;
            }
            let mut out = Vec::new();
            loop {
                let rc = Self::step(db, stmt)?;
                if rc != sqlite_wasm_rs::SQLITE_ROW {
                    break;
                }
                out.push(P2pConversationSummary {
                    app_id: Self::column_int64(stmt, 0),
                    account_id: Self::column_int64(stmt, 1),
                    conversation_id: Self::column_text(stmt, 2)?,
                    peer_type: Self::decode_peer_type(Self::column_int64(stmt, 3))?,
                    peer_account_id: Self::column_int64(stmt, 4),
                    latest_trace_id: Self::column_text(stmt, 5)?,
                    latest_created_at: Self::column_int64(stmt, 6),
                    updated_at: Self::column_int64(stmt, 7),
                    unread_count: Self::column_int64(stmt, 8).max(0) as u32,
                });
            }
            Self::finalize(stmt);
            Ok(out)
        })
    }
}

#[cfg(feature = "p2p")]
#[async_trait(?Send)]
impl P2pMailboxCursorStore for SqliteWasmSdkStorage {
    async fn upsert_mailbox_cursor(&self, cursor: P2pMailboxCursor) -> Result<()> {
        self.validate_mailbox_cursor(&cursor)?;
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                INSERT OR REPLACE INTO p2p_mailbox_cursors
                    (app_id, account_id, device_id, pulled_count, acked_count, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                "#,
            )?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            Self::bind_int64(stmt, 2, cursor.account_id)?;
            Self::bind_int64(stmt, 3, cursor.device_id)?;
            Self::bind_int64(stmt, 4, cursor.pulled_count as i64)?;
            Self::bind_int64(stmt, 5, cursor.acked_count as i64)?;
            Self::bind_int64(stmt, 6, cursor.updated_at as i64)?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    async fn get_mailbox_cursor(
        &self,
        account_id: i64,
        device_id: i64,
    ) -> Result<Option<P2pMailboxCursor>> {
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                r#"
                SELECT app_id, account_id, device_id, pulled_count, acked_count, updated_at
                FROM p2p_mailbox_cursors
                WHERE app_id = ?1 AND account_id = ?2 AND device_id = ?3
                LIMIT 1
                "#,
            )?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            Self::bind_int64(stmt, 2, account_id)?;
            Self::bind_int64(stmt, 3, device_id)?;
            let rc = Self::step(db, stmt)?;
            if rc != sqlite_wasm_rs::SQLITE_ROW {
                Self::finalize(stmt);
                return Ok(None);
            }
            let cursor = P2pMailboxCursor {
                app_id: Self::column_int64(stmt, 0),
                account_id: Self::column_int64(stmt, 1),
                device_id: Self::column_int64(stmt, 2),
                pulled_count: Self::column_int64(stmt, 3).max(0) as u64,
                acked_count: Self::column_int64(stmt, 4).max(0) as u64,
                updated_at: Self::column_int64(stmt, 5).max(0) as u64,
            };
            Self::finalize(stmt);
            Ok(Some(cursor))
        })
    }
}

#[cfg(feature = "p2p")]
#[async_trait(?Send)]
impl P2pCallStore for SqliteWasmSdkStorage {
    async fn upsert_call_state(&self, record: P2pCallStateRecord) -> Result<()> {
        self.validate_call_state(&record)?;
        let targets = serde_json::to_string(&record.targets)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                "INSERT OR REPLACE INTO p2p_call_states (app_id, call_id, state, targets, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            let _call_id = Self::bind_text(stmt, 2, &record.call_id)?;
            Self::bind_int64(stmt, 3, Self::encode_call_state(record.state))?;
            let _targets = Self::bind_text(stmt, 4, &targets)?;
            Self::bind_int64(stmt, 5, record.updated_at as i64)?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    async fn get_call_state(&self, call_id: &str) -> Result<Option<P2pCallStateRecord>> {
        if call_id.trim().is_empty() {
            return Err(SdkError::invalid_input("p2p call state call_id is empty"));
        }
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                "SELECT app_id, call_id, state, targets, updated_at FROM p2p_call_states WHERE app_id = ?1 AND call_id = ?2 LIMIT 1",
            )?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            let _call_id = Self::bind_text(stmt, 2, call_id)?;
            let rc = Self::step(db, stmt)?;
            if rc != sqlite_wasm_rs::SQLITE_ROW {
                Self::finalize(stmt);
                return Ok(None);
            }
            let app_id = Self::column_int64(stmt, 0);
            let call_id = Self::column_text(stmt, 1)?;
            let state = Self::decode_call_state(Self::column_int64(stmt, 2))?;
            let targets: Vec<P2pCallTarget> = serde_json::from_str(&Self::column_text(stmt, 3)?)
                .map_err(|e| SdkError::Serialization(e.to_string()))?;
            let updated_at = Self::column_int64(stmt, 4).max(0) as u64;
            Self::finalize(stmt);
            Ok(Some(P2pCallStateRecord { app_id, call_id, state, targets, updated_at }))
        })
    }

    async fn store_call_signal(&self, record: P2pCallSignalRecord) -> Result<()> {
        self.validate_call_signal(&record)?;
        self.with_db(|db| {
            let stmt = Self::prepare(
                db,
                "INSERT OR REPLACE INTO p2p_call_signals (app_id, call_id, sender_account_id, sender_device_id, target_account_id, target_device_id, signal_type, encrypted_signal, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            let _call_id = Self::bind_text(stmt, 2, &record.call_id)?;
            Self::bind_int64(stmt, 3, record.sender_account_id)?;
            Self::bind_int64(stmt, 4, record.sender_device_id)?;
            Self::bind_int64(stmt, 5, record.target_account_id)?;
            Self::bind_int64(stmt, 6, record.target_device_id)?;
            Self::bind_int64(stmt, 7, Self::encode_call_signal_type(record.signal_type))?;
            Self::bind_blob(stmt, 8, &record.encrypted_signal)?;
            Self::bind_int64(stmt, 9, record.created_at as i64)?;
            let _ = Self::step(db, stmt)?;
            Self::finalize(stmt);
            Ok(())
        })
    }

    async fn list_call_signals(
        &self,
        call_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pCallSignalRecord>> {
        if call_id.trim().is_empty() {
            return Err(SdkError::invalid_input("p2p call signal call_id is empty"));
        }
        self.with_db(|db| {
            let sql = if limit > 0 {
                "SELECT app_id, call_id, sender_account_id, sender_device_id, target_account_id, target_device_id, signal_type, encrypted_signal, created_at FROM p2p_call_signals WHERE app_id = ?1 AND call_id = ?2 ORDER BY created_at, sender_account_id, sender_device_id LIMIT ?3"
            } else {
                "SELECT app_id, call_id, sender_account_id, sender_device_id, target_account_id, target_device_id, signal_type, encrypted_signal, created_at FROM p2p_call_signals WHERE app_id = ?1 AND call_id = ?2 ORDER BY created_at, sender_account_id, sender_device_id"
            };
            let stmt = Self::prepare(db, sql)?;
            Self::bind_int64(stmt, 1, self.app_id)?;
            let _call_id = Self::bind_text(stmt, 2, call_id)?;
            if limit > 0 {
                Self::bind_int64(stmt, 3, limit as i64)?;
            }
            let mut out = Vec::new();
            loop {
                let rc = Self::step(db, stmt)?;
                if rc != sqlite_wasm_rs::SQLITE_ROW {
                    break;
                }
                out.push(P2pCallSignalRecord {
                    app_id: Self::column_int64(stmt, 0),
                    call_id: Self::column_text(stmt, 1)?,
                    sender_account_id: Self::column_int64(stmt, 2),
                    sender_device_id: Self::column_int64(stmt, 3),
                    target_account_id: Self::column_int64(stmt, 4),
                    target_device_id: Self::column_int64(stmt, 5),
                    signal_type: Self::decode_call_signal_type(Self::column_int64(stmt, 6))?,
                    encrypted_signal: Self::column_blob(stmt, 7)?,
                    created_at: Self::column_int64(stmt, 8).max(0) as u64,
                });
            }
            Self::finalize(stmt);
            Ok(out)
        })
    }
}

#[cfg(all(test, target_arch = "wasm32", feature = "sqlite", feature = "p2p"))]
mod tests {
    use super::SqliteWasmSdkStorage;
    use crate::messaging_client::Message;
    use crate::p2p::storage::{P2pCallStore, P2pMessageStore};
    use crate::p2p::{
        P2pCallSignalRecord, P2pCallSignalType, P2pCallState, P2pCallStateRecord, P2pCallTarget,
        P2pConversationSummary, P2pMessageRecord, P2pPeerType,
    };
    use crate::storage::traits::SdkStorage;

    wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

    fn unique_db_name(prefix: &str) -> String {
        format!("{}_{}.db", prefix, uuid::Uuid::new_v4())
    }

    #[cfg(feature = "im")]
    fn sample_message(id: i64, from_user: i64, to_user: i64, content: &str, ts: i64) -> Message {
        Message {
            id,
            from_user,
            to_user,
            content: content.to_string(),
            timestamp: ts,
            message_type: 1,
            is_read: false,
        }
    }

    fn sample_p2p_message(app_id: i64, trace_id: &str, created_at: i64) -> P2pMessageRecord {
        P2pMessageRecord {
            app_id,
            conversation_id: "p2p:private:200".to_string(),
            peer_type: P2pPeerType::Private,
            trace_id: trace_id.to_string(),
            sender_account_id: 100,
            sender_device_id: 1001,
            target_account_id: 200,
            target_device_id: 2001,
            payload_type: 1,
            route: 2,
            encrypted_payload: vec![1, 2, 3],
            encrypted_file_refs: vec![format!("file-{trace_id}")],
            created_at,
            received_at: created_at + 1,
            ttl_seconds: 60,
        }
    }

    #[cfg(feature = "im")]
    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn sqlite_wasm_persists_across_reopen() {
        let db_name = unique_db_name("sdk_storage_sqlite_wasm_persist");
        let app_id = 7;

        let storage1 = SqliteWasmSdkStorage::new_with_app_id(&db_name, app_id)
            .await
            .expect("create storage1");
        storage1
            .store_message(&sample_message(1001, 10, 20, "persist-me", 1_716_000_001))
            .await
            .expect("store message");
        drop(storage1);

        let storage2 = SqliteWasmSdkStorage::new_with_app_id(&db_name, app_id)
            .await
            .expect("create storage2");
        let messages = storage2.load_messages(10, 10).await.expect("load messages");

        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, 1001);
        assert_eq!(messages[0].content, "persist-me");
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn sqlite_wasm_p2p_message_store_roundtrip() {
        let storage = SqliteWasmSdkStorage::new_with_app_id(
            &unique_db_name("sdk_storage_sqlite_wasm_p2p"),
            7,
        )
        .await
        .expect("create sqlite wasm storage");

        storage
            .store_p2p_message(sample_p2p_message(7, "trace-old", 100))
            .await
            .expect("store old p2p message");
        storage
            .store_p2p_message(sample_p2p_message(7, "trace-new", 300))
            .await
            .expect("store new p2p message");
        storage
            .upsert_p2p_conversation(P2pConversationSummary {
                app_id: 7,
                account_id: 100,
                conversation_id: "p2p:private:200".to_string(),
                peer_type: P2pPeerType::Private,
                peer_account_id: 200,
                latest_trace_id: "trace-new".to_string(),
                latest_created_at: 300,
                updated_at: 300,
                unread_count: 1,
            })
            .await
            .expect("insert p2p conversation");
        storage
            .upsert_p2p_conversation(P2pConversationSummary {
                app_id: 7,
                account_id: 100,
                conversation_id: "p2p:private:200".to_string(),
                peer_type: P2pPeerType::Private,
                peer_account_id: 200,
                latest_trace_id: "trace-new".to_string(),
                latest_created_at: 500,
                updated_at: 500,
                unread_count: 2,
            })
            .await
            .expect("refresh p2p conversation");

        let messages = storage
            .list_p2p_messages_by_conversation(100, "p2p:private:200", 10)
            .await
            .expect("list p2p messages");
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].trace_id, "trace-new");

        let conversations = storage
            .list_p2p_conversations(100, Some(P2pPeerType::Private))
            .await
            .expect("list p2p conversations");
        assert_eq!(conversations.len(), 1);
        assert_eq!(conversations[0].unread_count, 3);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn sqlite_wasm_p2p_call_store_roundtrip() {
        let db_name = unique_db_name("sdk_storage_sqlite_wasm_call");
        let storage = SqliteWasmSdkStorage::new_with_app_id(&db_name, 7)
            .await
            .expect("create sqlite wasm storage");

        storage
            .upsert_call_state(P2pCallStateRecord {
                app_id: 7,
                call_id: "call-1".to_string(),
                state: P2pCallState::Ringing,
                targets: vec![P2pCallTarget {
                    call_id: "call-1".to_string(),
                    app_id: 7,
                    account_id: 200,
                    device_id: 2001,
                    route: 1,
                }],
                updated_at: 100,
            })
            .await
            .expect("store call state");
        storage
            .store_call_signal(P2pCallSignalRecord {
                app_id: 7,
                call_id: "call-1".to_string(),
                sender_account_id: 100,
                sender_device_id: 1001,
                target_account_id: 200,
                target_device_id: 2001,
                signal_type: P2pCallSignalType::Offer,
                encrypted_signal: vec![1, 2, 3],
                created_at: 200,
            })
            .await
            .expect("store call signal");

        let state = storage
            .get_call_state("call-1")
            .await
            .expect("load call state")
            .expect("call state exists");
        assert_eq!(state.state, P2pCallState::Ringing);
        assert_eq!(state.targets.len(), 1);

        let signals = storage
            .list_call_signals("call-1", 10)
            .await
            .expect("list call signals");
        assert_eq!(signals.len(), 1);
        assert_eq!(signals[0].signal_type, P2pCallSignalType::Offer);

        let other_scope = SqliteWasmSdkStorage::new_with_app_id(&db_name, 8)
            .await
            .expect("create isolated sqlite wasm storage");
        assert!(other_scope
            .get_call_state("call-1")
            .await
            .expect("read isolated call state")
            .is_none());
        assert!(storage.get_call_state(" ").await.is_err());
    }

    #[cfg(feature = "im")]
    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn sqlite_wasm_migrates_legacy_schema_to_latest_with_app_id() {
        let db_name = unique_db_name("sdk_storage_sqlite_wasm_migrate");

        let seed = SqliteWasmSdkStorage::new_with_app_id(&db_name, 0)
            .await
            .expect("seed open");
        seed.with_db(|db| {
            SqliteWasmSdkStorage::exec_sql(
                db,
                r#"
                DROP TABLE IF EXISTS messages;
                DROP TABLE IF EXISTS device_info;
                DROP TABLE IF EXISTS session_data;
                DROP TABLE IF EXISTS sdk_storage_schema_version;

                CREATE TABLE messages (
                    id INTEGER PRIMARY KEY,
                    from_user INTEGER NOT NULL,
                    to_user INTEGER NOT NULL,
                    content TEXT NOT NULL,
                    timestamp INTEGER NOT NULL,
                    message_type INTEGER NOT NULL,
                    is_read INTEGER NOT NULL
                );
                CREATE TABLE device_info (
                    device_id INTEGER PRIMARY KEY,
                    user_id INTEGER NOT NULL,
                    device_name TEXT NOT NULL,
                    platform TEXT NOT NULL,
                    is_active INTEGER NOT NULL,
                    last_seen INTEGER NOT NULL
                );
                CREATE TABLE session_data (
                    key TEXT PRIMARY KEY,
                    value BLOB NOT NULL
                );

                INSERT INTO messages (id, from_user, to_user, content, timestamp, message_type, is_read)
                VALUES (9001, 111, 222, 'legacy-v1', 1716001000, 1, 0);

                CREATE TABLE sdk_storage_schema_version (version INTEGER NOT NULL);
                INSERT INTO sdk_storage_schema_version (version) VALUES (1);
                PRAGMA user_version=1;
                "#,
            )
        })
        .expect("seed legacy schema");
        drop(seed);

        let migrated = SqliteWasmSdkStorage::new_with_app_id(&db_name, 0)
            .await
            .expect("open and migrate");

        let loaded = migrated
            .load_messages(111, 10)
            .await
            .expect("load migrated messages");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, 9001);
        assert_eq!(loaded[0].content, "legacy-v1");

        let schema_version = migrated
            .with_db(|db| SqliteWasmSdkStorage::read_schema_version(db))
            .expect("read schema version");
        assert_eq!(schema_version, 5);

        let pragma_user_version = migrated
            .query_single_int("PRAGMA user_version")
            .expect("read pragma user_version");
        assert_eq!(pragma_user_version, 5);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn sqlite_wasm_rejects_future_schema_version() {
        let db_name = unique_db_name("sdk_storage_sqlite_wasm_future_schema");

        let seed = SqliteWasmSdkStorage::new_with_app_id(&db_name, 0)
            .await
            .expect("seed open");
        seed.with_db(|db| {
            SqliteWasmSdkStorage::exec_sql(
                db,
                r#"
                CREATE TABLE IF NOT EXISTS sdk_storage_schema_version (version INTEGER NOT NULL);
                DELETE FROM sdk_storage_schema_version;
                INSERT INTO sdk_storage_schema_version (version) VALUES (999);
                PRAGMA user_version=999;
                "#,
            )
        })
        .expect("seed future schema");
        drop(seed);

        let result = SqliteWasmSdkStorage::new_with_app_id(&db_name, 0).await;
        assert!(result.is_err(), "future schema should be rejected");
        let err = format!("{}", result.err().expect("error expected"));
        assert!(
            err.contains("unsupported sqlite-wasm schema version"),
            "unexpected error: {err}"
        );
    }
}
