//! WASM 实现 UpdatesStorage trait
//!
//! 默认维护一份内存态用于高频读写；启用 `sqlite` feature 时，
//! 每次写操作都会将内存快照持久化到 sqlite-wasm-rs。

use super::storage::{
    decode_envelope_dialog_record, decode_envelope_state_entry, Result, UpdatesStorage,
    UpdatesWriteBatch,
};
use super::types::*;
use crate::errors::SdkError;
use crate::lock::Mutex;
use crate::wire2_config::EnvelopeSyncScope;
use async_trait::async_trait;
use futures::FutureExt;
use im_protocol::protocol::StateEntry;
use prost::Message;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

#[cfg(feature = "sqlite")]
const SNAPSHOT_ROW_ID: i64 = 1;
#[cfg(feature = "sqlite")]
const SNAPSHOT_FORMAT_LEGACY: i64 = 1;
#[cfg(feature = "sqlite")]
const SNAPSHOT_FORMAT_I64: i64 = 2;
#[cfg(feature = "sqlite")]
const SNAPSHOT_FORMAT_SCOPED: i64 = 3;
#[cfg(feature = "sqlite")]
const SNAPSHOT_FORMAT_STATE_ENTRIES: i64 = 4;
#[cfg(feature = "sqlite")]
const SNAPSHOT_FORMAT_DIALOG_RECORDS: i64 = 5;
#[cfg(feature = "sqlite")]
const SNAPSHOT_FORMAT_HISTORY: i64 = 6;
#[cfg(feature = "sqlite")]
const SNAPSHOT_FORMAT_ACKED_QTS: i64 = 7;
#[cfg(feature = "sqlite")]
const DEFAULT_DB_NAME: &str = "mp_updates.db";
const WASM_UPDATES_SCHEMA_V1: i32 = 1;
const WASM_UPDATES_SCHEMA_V2: i32 = 2;
const WASM_UPDATES_SCHEMA_V3: i32 = 3;
const WASM_UPDATES_SCHEMA_LATEST: i32 = WASM_UPDATES_SCHEMA_V3;

/// WASM 平台 Updates 存储
pub struct WasmUpdatesStorage {
    _db_name: String,
    app_id: i64,
    state: Arc<Mutex<WasmStorageState>>,
    #[cfg(feature = "sqlite")]
    db: Option<Arc<Mutex<WasmDbHandle>>>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct WasmStorageState<AccountState = ScopedUpdatesState> {
    updates_state: AccountState,
    channel_pts: HashMap<i64, i32>,
    messages: HashMap<(i32, i64, i64), LocalMessage>,
    dialogs: HashMap<(i64, i32, i64), LocalDialog>,
    users: HashMap<i64, LocalUser>,
    contacts: HashMap<i64, LocalContact>,
    chats: HashMap<i64, LocalChat>,
    channels: HashMap<i64, LocalChannel>,
    holes: HashMap<(i32, i64), Vec<MessageHole>>,
    pending_updates: Vec<PendingUpdate>,
    pending_requests: Vec<PendingRequest>,
    next_request_id: i64,
    schema_version: i32,
    last_vacuum_at: Option<i64>,
}

/// Keeps the existing app cursor and its negotiated device cursors in the same atomic snapshot.
#[derive(Default, Clone, Serialize, Deserialize)]
struct ScopedUpdatesState {
    legacy: LocalUpdatesState,
    envelope: HashMap<EnvelopeSyncScope, LocalUpdatesState>,
    state_entries: HashMap<EnvelopeSyncScope, HashMap<String, Vec<u8>>>,
    dialog_records: HashMap<EnvelopeSyncScope, HashMap<i64, Vec<u8>>>,
    history_records: HashMap<(EnvelopeSyncScope, i64), BTreeMap<i64, Vec<u8>>>,
    envelope_acked_qts: HashMap<EnvelopeSyncScope, i64>,
}

/// Account cursor representation written by snapshot format 3.
#[cfg(feature = "sqlite")]
#[derive(Deserialize)]
struct ScopedUpdatesStateV3 {
    legacy: LocalUpdatesState,
    envelope: HashMap<EnvelopeSyncScope, LocalUpdatesState>,
}

/// Snapshot format 4 introduced scoped state entries before the dialog cache.
#[cfg(feature = "sqlite")]
#[derive(Deserialize)]
struct ScopedUpdatesStateV4 {
    legacy: LocalUpdatesState,
    envelope: HashMap<EnvelopeSyncScope, LocalUpdatesState>,
    state_entries: HashMap<EnvelopeSyncScope, HashMap<String, Vec<u8>>>,
}

/// Snapshot format 5 includes dialogs and progress but no history ranges.
#[cfg(feature = "sqlite")]
#[derive(Deserialize)]
struct ScopedUpdatesStateV5 {
    legacy: LocalUpdatesState,
    envelope: HashMap<EnvelopeSyncScope, LocalUpdatesState>,
    state_entries: HashMap<EnvelopeSyncScope, HashMap<String, Vec<u8>>>,
    dialog_records: HashMap<EnvelopeSyncScope, HashMap<i64, Vec<u8>>>,
}

/// Snapshot format 6 stored the applied inbox cursor without a separate confirmation.
#[cfg(feature = "sqlite")]
#[derive(Deserialize)]
struct ScopedUpdatesStateV6 {
    legacy: LocalUpdatesState,
    envelope: HashMap<EnvelopeSyncScope, LocalUpdatesState>,
    state_entries: HashMap<EnvelopeSyncScope, HashMap<String, Vec<u8>>>,
    dialog_records: HashMap<EnvelopeSyncScope, HashMap<i64, Vec<u8>>>,
    history_records: HashMap<(EnvelopeSyncScope, i64), BTreeMap<i64, Vec<u8>>>,
}

#[cfg(feature = "sqlite")]
impl<AccountState> WasmStorageState<AccountState> {
    /// Upgrades the cursor data while carrying forward the surrounding snapshot.
    fn map_account_state(
        self,
        convert: impl FnOnce(AccountState) -> ScopedUpdatesState,
    ) -> WasmStorageState {
        let old = self;
        WasmStorageState {
            updates_state: convert(old.updates_state),
            channel_pts: old.channel_pts,
            messages: old.messages,
            dialogs: old.dialogs,
            users: old.users,
            contacts: old.contacts,
            chats: old.chats,
            channels: old.channels,
            holes: old.holes,
            pending_updates: old.pending_updates,
            pending_requests: old.pending_requests,
            next_request_id: old.next_request_id,
            schema_version: old.schema_version,
            last_vacuum_at: old.last_vacuum_at,
        }
    }
}

#[cfg(feature = "sqlite")]
type SqliteDb = *mut sqlite_wasm_rs::sqlite3;

#[cfg(feature = "sqlite")]
struct WasmDbHandle {
    db: SqliteDb,
}

#[cfg(feature = "sqlite")]
unsafe impl Send for WasmDbHandle {}

#[cfg(feature = "sqlite")]
unsafe impl Sync for WasmDbHandle {}

#[cfg(feature = "sqlite")]
impl Drop for WasmDbHandle {
    fn drop(&mut self) {
        unsafe {
            sqlite_wasm_rs::sqlite3_close(self.db);
        }
    }
}

impl WasmUpdatesStorage {
    fn migrate_state_to_latest(state: &mut WasmStorageState) {
        if state.schema_version <= 0 {
            state.schema_version = WASM_UPDATES_SCHEMA_V1;
        }
        if state.schema_version < WASM_UPDATES_SCHEMA_V2 {
            // v1 -> v2: reserve migration hook for app_id-related metadata.
            state.schema_version = WASM_UPDATES_SCHEMA_V2;
        }
        if state.schema_version < WASM_UPDATES_SCHEMA_V3 {
            // v2 -> v3: reserve migration hook for app_id scoped state partition.
            state.schema_version = WASM_UPDATES_SCHEMA_V3;
        }
        if state.schema_version > WASM_UPDATES_SCHEMA_LATEST {
            state.schema_version = WASM_UPDATES_SCHEMA_LATEST;
        }
    }

    fn recompute_dialog_after_message_delete_locked(
        state: &mut WasmStorageState,
        app_id: i64,
        peer_type: i32,
        peer_id: i64,
    ) {
        let Some(dialog) = state.dialogs.get_mut(&(app_id, peer_type, peer_id)) else {
            return;
        };

        let mut latest_message: Option<LocalMessage> = None;
        let mut unread_count: i32 = 0;
        for message in state
            .messages
            .values()
            .filter(|message| message.peer_type == peer_type && message.peer_id == peer_id)
        {
            if !message.is_outgoing && message.message_id > dialog.read_inbox_max {
                unread_count = unread_count.saturating_add(1);
            }
            if latest_message
                .as_ref()
                .map(|latest| message.message_id > latest.message_id)
                .unwrap_or(true)
            {
                latest_message = Some(message.clone());
            }
        }

        if let Some(message) = latest_message {
            dialog.top_message = message.message_id;
            dialog.updated_at = message.date;
            dialog.unread_count = unread_count;
        } else {
            dialog.top_message = 0;
            dialog.updated_at = 0;
            dialog.unread_count = 0;
        }
        dialog.app_id = app_id;
    }

    /// 打开或创建 Updates 数据库（同步版本）
    pub fn open_sync(db_name: &str) -> Result<Self> {
        Self::open_sync_with_app_id(db_name, 0)
    }

    /// 打开或创建 Updates 数据库（同步版本，带 app_id 隔离）
    pub fn open_sync_with_app_id(db_name: &str, app_id: i64) -> Result<Self> {
        let scoped_db_name = scoped_db_name(db_name, app_id);

        #[cfg(feature = "sqlite")]
        {
            let handle = WasmDbHandle {
                db: Self::open_db(scoped_db_name.as_str())?,
            };
            Self::initialize_schema(handle.db)?;
            let mut restored_state =
                Self::load_state_snapshot(handle.db)?.unwrap_or_else(|| WasmStorageState {
                    schema_version: WASM_UPDATES_SCHEMA_LATEST,
                    ..WasmStorageState::default()
                });
            Self::migrate_state_to_latest(&mut restored_state);
            restored_state.updates_state.legacy.app_id = app_id;

            return Ok(Self {
                _db_name: scoped_db_name,
                app_id,
                state: Arc::new(Mutex::new(restored_state)),
                db: Some(Arc::new(Mutex::new(handle))),
            });
        }

        #[cfg(not(feature = "sqlite"))]
        {
            Ok(Self {
                _db_name: scoped_db_name,
                app_id,
                state: Arc::new(Mutex::new(WasmStorageState {
                    updates_state: ScopedUpdatesState {
                        legacy: LocalUpdatesState {
                            app_id,
                            ..LocalUpdatesState::default()
                        },
                        ..ScopedUpdatesState::default()
                    },
                    schema_version: WASM_UPDATES_SCHEMA_LATEST,
                    ..WasmStorageState::default()
                })),
            })
        }
    }

    /// 打开或创建 Updates 数据库（异步兼容入口）
    pub async fn open(db_name: &str) -> Result<Self> {
        Self::open_sync_with_app_id(db_name, 0)
    }

    /// 打开或创建 Updates 数据库（异步兼容入口，带 app_id 隔离）
    pub async fn open_with_app_id(db_name: &str, app_id: i64) -> Result<Self> {
        Self::open_sync_with_app_id(db_name, app_id)
    }

    #[cfg(feature = "sqlite")]
    fn open_db(db_name: &str) -> Result<SqliteDb> {
        let name = normalized_db_name(db_name);
        let c_name = std::ffi::CString::new(name.as_str())
            .map_err(|err| SdkError::InternalError(format!("invalid db name: {}", err)))?;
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
            return Err(Self::sqlite_error(
                db,
                format!("sqlite3_open_v2 failed, rc={}", rc).as_str(),
            ));
        }
        Ok(db)
    }

    #[cfg(feature = "sqlite")]
    /// Initializes the snapshot table and adds a format discriminator to existing databases.
    fn initialize_schema(db: SqliteDb) -> Result<()> {
        let schema = r#"
            CREATE TABLE IF NOT EXISTS wasm_updates_snapshot (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                state_blob BLOB NOT NULL,
                updated_at INTEGER NOT NULL DEFAULT 0,
                state_format INTEGER NOT NULL DEFAULT 1
            );
        "#;
        Self::exec_sql(db, "BEGIN IMMEDIATE")?;
        let result = (|| {
            Self::exec_sql(db, schema)?;
            let stmt = Self::prepare(
                db,
                "SELECT 1 FROM pragma_table_info('wasm_updates_snapshot') WHERE name = 'state_format'",
            )?;
            let found = Self::step(db, stmt);
            Self::finalize(stmt);
            if found? == sqlite_wasm_rs::SQLITE_DONE {
                Self::exec_sql(
                    db,
                    "ALTER TABLE wasm_updates_snapshot ADD COLUMN state_format INTEGER NOT NULL DEFAULT 1",
                )?;
            }
            Self::exec_sql(db, "COMMIT")
        })();
        if result.is_err() {
            if let Err(error) = Self::exec_sql(db, "ROLLBACK") {
                tracing::warn!(%error, "wasm updates schema rollback failed");
            }
        }
        result
    }

    #[cfg(feature = "sqlite")]
    fn sqlite_error(db: SqliteDb, context: &str) -> SdkError {
        if db.is_null() {
            return SdkError::InternalError(format!("{}: sqlite db is null", context));
        }
        let msg = unsafe {
            let ptr = sqlite_wasm_rs::sqlite3_errmsg(db);
            if ptr.is_null() {
                context.to_string()
            } else {
                std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        };
        SdkError::InternalError(format!("{}: {}", context, msg))
    }

    #[cfg(feature = "sqlite")]
    fn exec_sql(db: SqliteDb, sql: &str) -> Result<()> {
        let c_sql = std::ffi::CString::new(sql)
            .map_err(|err| SdkError::InternalError(format!("invalid sql text: {}", err)))?;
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

    #[cfg(feature = "sqlite")]
    fn prepare(db: SqliteDb, sql: &str) -> Result<*mut sqlite_wasm_rs::sqlite3_stmt> {
        let c_sql = std::ffi::CString::new(sql)
            .map_err(|err| SdkError::InternalError(format!("invalid sql text: {}", err)))?;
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

    #[cfg(feature = "sqlite")]
    fn finalize(stmt: *mut sqlite_wasm_rs::sqlite3_stmt) {
        unsafe {
            sqlite_wasm_rs::sqlite3_finalize(stmt);
        }
    }

    #[cfg(feature = "sqlite")]
    fn bind_int64(stmt: *mut sqlite_wasm_rs::sqlite3_stmt, index: i32, value: i64) -> Result<()> {
        let rc = unsafe { sqlite_wasm_rs::sqlite3_bind_int64(stmt, index, value) };
        if rc != sqlite_wasm_rs::SQLITE_OK {
            return Err(SdkError::InternalError(
                "sqlite3_bind_int64 failed".to_string(),
            ));
        }
        Ok(())
    }

    #[cfg(feature = "sqlite")]
    fn bind_blob(stmt: *mut sqlite_wasm_rs::sqlite3_stmt, index: i32, value: &[u8]) -> Result<()> {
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
            return Err(SdkError::InternalError(
                "sqlite3_bind_blob failed".to_string(),
            ));
        }
        Ok(())
    }

    #[cfg(feature = "sqlite")]
    fn step(db: SqliteDb, stmt: *mut sqlite_wasm_rs::sqlite3_stmt) -> Result<i32> {
        let rc = unsafe { sqlite_wasm_rs::sqlite3_step(stmt) };
        if rc == sqlite_wasm_rs::SQLITE_ROW || rc == sqlite_wasm_rs::SQLITE_DONE {
            Ok(rc)
        } else {
            Err(Self::sqlite_error(db, "sqlite3_step"))
        }
    }

    #[cfg(feature = "sqlite")]
    fn column_blob(stmt: *mut sqlite_wasm_rs::sqlite3_stmt, col: i32) -> Result<Vec<u8>> {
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

    #[cfg(feature = "sqlite")]
    /// Loads the snapshot using the representation stored alongside it.
    fn load_state_snapshot(db: SqliteDb) -> Result<Option<WasmStorageState>> {
        let stmt = Self::prepare(
            db,
            "SELECT state_blob, state_format FROM wasm_updates_snapshot WHERE id = ?1 LIMIT 1",
        )?;
        let result = (|| {
            Self::bind_int64(stmt, 1, SNAPSHOT_ROW_ID)?;
            let rc = Self::step(db, stmt)?;
            if rc != sqlite_wasm_rs::SQLITE_ROW {
                return Ok(None);
            }
            let blob = Self::column_blob(stmt, 0)?;
            let format = unsafe { sqlite_wasm_rs::sqlite3_column_int64(stmt, 1) };
            let decoded = match format {
                SNAPSHOT_FORMAT_LEGACY => bincode::deserialize::<
                    WasmStorageState<LegacyLocalUpdatesState>,
                >(&blob)
                .map(|state| {
                    state.map_account_state(|legacy| ScopedUpdatesState {
                        legacy: legacy.into(),
                        ..ScopedUpdatesState::default()
                    })
                }),
                SNAPSHOT_FORMAT_I64 => bincode::deserialize::<WasmStorageState<LocalUpdatesState>>(
                    &blob,
                )
                .map(|state| {
                    state.map_account_state(|legacy| ScopedUpdatesState {
                        legacy,
                        ..ScopedUpdatesState::default()
                    })
                }),
                SNAPSHOT_FORMAT_SCOPED => bincode::deserialize::<
                    WasmStorageState<ScopedUpdatesStateV3>,
                >(&blob)
                .map(|state| {
                    state.map_account_state(|old| ScopedUpdatesState {
                        legacy: old.legacy,
                        envelope: old.envelope,
                        ..Default::default()
                    })
                }),
                SNAPSHOT_FORMAT_STATE_ENTRIES => bincode::deserialize::<
                    WasmStorageState<ScopedUpdatesStateV4>,
                >(&blob)
                .map(|state| {
                    state.map_account_state(|old| ScopedUpdatesState {
                        legacy: old.legacy,
                        envelope: old.envelope,
                        state_entries: old.state_entries,
                        ..Default::default()
                    })
                }),
                SNAPSHOT_FORMAT_DIALOG_RECORDS => bincode::deserialize::<
                    WasmStorageState<ScopedUpdatesStateV5>,
                >(&blob)
                .map(|state| {
                    state.map_account_state(|old| ScopedUpdatesState {
                        legacy: old.legacy,
                        envelope: old.envelope,
                        state_entries: old.state_entries,
                        dialog_records: old.dialog_records,
                        ..Default::default()
                    })
                }),
                SNAPSHOT_FORMAT_HISTORY => bincode::deserialize::<
                    WasmStorageState<ScopedUpdatesStateV6>,
                >(&blob)
                .map(|state| {
                    state.map_account_state(|old| ScopedUpdatesState {
                        legacy: old.legacy,
                        envelope: old.envelope,
                        state_entries: old.state_entries,
                        dialog_records: old.dialog_records,
                        history_records: old.history_records,
                        ..Default::default()
                    })
                }),
                SNAPSHOT_FORMAT_ACKED_QTS => bincode::deserialize::<WasmStorageState>(&blob),
                _ => {
                    return Err(SdkError::InternalError(format!(
                        "unsupported wasm updates snapshot format {format}"
                    )))
                }
            };
            let state = decoded.map_err(|err| {
                SdkError::InternalError(format!(
                    "deserialize wasm updates snapshot failed: {}",
                    err
                ))
            })?;
            tracing::debug!(format, "loaded wasm updates snapshot");
            Ok(Some(state))
        })();
        Self::finalize(stmt);
        result
    }

    #[cfg(feature = "sqlite")]
    /// Commits the snapshot data and its encoding version in the same row write.
    fn persist_state_snapshot(db: SqliteDb, state: &WasmStorageState) -> Result<()> {
        let encoded = bincode::serialize(state).map_err(|err| {
            SdkError::InternalError(format!("serialize wasm updates snapshot failed: {}", err))
        })?;
        let stmt = Self::prepare(
            db,
            r#"
            INSERT INTO wasm_updates_snapshot (id, state_blob, updated_at, state_format)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(id) DO UPDATE SET
                state_blob = excluded.state_blob,
                updated_at = excluded.updated_at,
                state_format = excluded.state_format
            "#,
        )?;
        let result = (|| {
            Self::bind_int64(stmt, 1, SNAPSHOT_ROW_ID)?;
            Self::bind_blob(stmt, 2, encoded.as_slice())?;
            Self::bind_int64(stmt, 3, now_seconds())?;
            Self::bind_int64(stmt, 4, SNAPSHOT_FORMAT_ACKED_QTS)?;
            let _ = Self::step(db, stmt)?;
            Ok(())
        })();
        Self::finalize(stmt);
        result
    }

    /// Writes a durable snapshot when the store has a backing database.
    fn persist_locked(&self, state: &WasmStorageState) -> Result<()> {
        #[cfg(feature = "sqlite")]
        if let Some(db) = &self.db {
            return Self::persist_state_snapshot(db.lock().db, state);
        }
        let _ = state;
        Ok(())
    }

    fn state_size_bytes(&self, state: &WasmStorageState) -> u64 {
        #[cfg(feature = "sqlite")]
        {
            bincode::serialized_size(state).unwrap_or(0)
        }
        #[cfg(not(feature = "sqlite"))]
        {
            let _ = state;
            0
        }
    }
}

#[async_trait(?Send)]
impl UpdatesStorage for WasmUpdatesStorage {
    /// Stages changes in a private snapshot, saves it once and then publishes the new state.
    async fn try_commit_batch(&self, batch: &mut dyn UpdatesWriteBatch) -> Result<bool> {
        let mut state = self.state.lock();
        let staged = Self {
            _db_name: self._db_name.clone(),
            app_id: self.app_id,
            state: Arc::new(Mutex::new(state.clone())),
            #[cfg(feature = "sqlite")]
            db: None,
        };
        batch.apply(&staged).now_or_never().ok_or_else(|| {
            SdkError::InternalError(
                "WASM updates batch suspended before committing its snapshot".into(),
            )
        })??;
        let next = std::mem::take(&mut *staged.state.lock());
        self.persist_locked(&next)?;
        *state = next;
        tracing::debug!(app_id = self.app_id, "committed WASM updates batch");
        Ok(true)
    }

    fn app_id(&self) -> i64 {
        self.app_id
    }

    // 组1: 状态
    async fn get_updates_state(&self) -> Result<LocalUpdatesState> {
        let mut updates_state = self.state.lock().updates_state.legacy;
        updates_state.app_id = self.app_id;
        Ok(updates_state)
    }

    async fn save_updates_state(&self, updates_state: &LocalUpdatesState) -> Result<()> {
        let mut state = self.state.lock();
        let mut scoped_state = *updates_state;
        scoped_state.app_id = self.app_id;
        state.updates_state.legacy = scoped_state;
        self.persist_locked(&state)
    }

    /// Loads the negotiated position for this account and device.
    async fn get_envelope_sync_state(
        &self,
        scope: &EnvelopeSyncScope,
    ) -> Result<Option<LocalUpdatesState>> {
        scope.validate(self.app_id)?;
        Ok(self.state.lock().updates_state.envelope.get(scope).copied())
    }

    /// Updates the scope in the same snapshot that stores the committed messages.
    async fn save_envelope_sync_state(
        &self,
        scope: &EnvelopeSyncScope,
        cursor: &LocalUpdatesState,
    ) -> Result<()> {
        scope.validate(self.app_id)?;
        let mut state = self.state.lock();
        let previous = state.updates_state.envelope.insert(
            scope.clone(),
            LocalUpdatesState {
                app_id: self.app_id,
                ..*cursor
            },
        );
        if let Err(error) = self.persist_locked(&state) {
            match previous {
                Some(previous) => {
                    state.updates_state.envelope.insert(scope.clone(), previous);
                }
                None => {
                    state.updates_state.envelope.remove(scope);
                }
            }
            return Err(error);
        }
        Ok(())
    }

    /// Loads the last server-confirmed inbox position for the scoped device.
    async fn get_envelope_acked_qts(&self, scope: &EnvelopeSyncScope) -> Result<Option<i64>> {
        scope.validate(self.app_id)?;
        Ok(self
            .state
            .lock()
            .updates_state
            .envelope_acked_qts
            .get(scope)
            .copied())
    }

    /// Persists the inbox confirmation in the same versioned snapshot as its applied position.
    async fn save_envelope_acked_qts(&self, scope: &EnvelopeSyncScope, qts: i64) -> Result<()> {
        scope.validate(self.app_id)?;
        if qts < 0 {
            return Err(SdkError::invalid_input(
                "confirmed inbox QTS must be non-negative",
            ));
        }
        let mut state = self.state.lock();
        if state
            .updates_state
            .envelope_acked_qts
            .get(scope)
            .is_some_and(|&previous| previous >= qts)
        {
            return Ok(());
        }
        let previous = state
            .updates_state
            .envelope_acked_qts
            .insert(scope.clone(), qts);
        if let Err(error) = self.persist_locked(&state) {
            if let Some(previous) = previous {
                state
                    .updates_state
                    .envelope_acked_qts
                    .insert(scope.clone(), previous);
            } else {
                state.updates_state.envelope_acked_qts.remove(scope);
            }
            return Err(error);
        }
        Ok(())
    }
    /// Removes one receipt, restoring it if persistence fails outside an existing batch.
    async fn clear_envelope_acked_qts(&self, scope: &EnvelopeSyncScope) -> Result<()> {
        scope.validate(self.app_id)?;
        let mut state = self.state.lock();
        let Some(previous) = state.updates_state.envelope_acked_qts.remove(scope) else {
            return Ok(());
        };
        if let Err(error) = self.persist_locked(&state) {
            state
                .updates_state
                .envelope_acked_qts
                .insert(scope.clone(), previous);
            return Err(error);
        }
        Ok(())
    }

    /// Returns the entry owned by this authenticated device in the snapshot.
    async fn get_envelope_state_entry(
        &self,
        scope: &EnvelopeSyncScope,
        entity_key: &str,
    ) -> Result<Option<StateEntry>> {
        scope.validate(self.app_id)?;
        self.state
            .lock()
            .updates_state
            .state_entries
            .get(scope)
            .and_then(|entries| entries.get(entity_key))
            .map(|data| decode_envelope_state_entry(data))
            .transpose()
    }

    /// Lists direct-dialog state from the authenticated device's snapshot.
    async fn get_envelope_dm_pin_entries(
        &self,
        scope: &EnvelopeSyncScope,
    ) -> Result<Vec<StateEntry>> {
        let mut entries = self.get_envelope_dialog_pin_entries(scope).await?;
        entries.retain(|entry| {
            entry
                .entity_key
                .starts_with(super::dialog_pin::DM_STATE_PREFIX)
        });
        Ok(entries)
    }

    /// Lists only the authenticated device's private and basic-group pins.
    async fn get_envelope_dialog_pin_entries(
        &self,
        scope: &EnvelopeSyncScope,
    ) -> Result<Vec<StateEntry>> {
        scope.validate(self.app_id)?;
        let state = self.state.lock();
        let Some(entries) = state.updates_state.state_entries.get(scope) else {
            return Ok(Vec::new());
        };
        entries
            .iter()
            .filter(|(key, _)| super::dialog_pin::is_pin_key(key))
            .map(|(_, data)| decode_envelope_state_entry(data))
            .collect()
    }

    /// Updates the canonical value alongside the cursor in the staged snapshot.
    async fn save_envelope_state_entry(
        &self,
        scope: &EnvelopeSyncScope,
        entry: &StateEntry,
    ) -> Result<()> {
        scope.validate(self.app_id)?;
        let mut state = self.state.lock();
        let entries = state
            .updates_state
            .state_entries
            .entry(scope.clone())
            .or_default();
        if let Some(previous) = entries.get(&entry.entity_key) {
            if decode_envelope_state_entry(previous)?.seq >= entry.seq {
                return Ok(());
            }
        }
        let previous = entries.insert(entry.entity_key.clone(), entry.encode_to_vec());
        if let Err(error) = self.persist_locked(&state) {
            let entries = state
                .updates_state
                .state_entries
                .get_mut(scope)
                .expect("entry was staged");
            match previous {
                Some(payload) => {
                    entries.insert(entry.entity_key.clone(), payload);
                }
                None => {
                    entries.remove(&entry.entity_key);
                }
            }
            if entries.is_empty() {
                state.updates_state.state_entries.remove(scope);
            }
            return Err(error);
        }
        Ok(())
    }

    /// Both WASM modes commit scoped dialogs with the staged account snapshot.
    fn supports_envelope_dialogs(&self) -> bool {
        true
    }

    /// Reads one dialog or progress in the authenticated keyspace.
    async fn get_envelope_dialog_record(
        &self,
        scope: &EnvelopeSyncScope,
        peer_id: i64,
    ) -> Result<Option<EnvelopeDialogRecord>> {
        scope.validate(self.app_id)?;
        self.state
            .lock()
            .updates_state
            .dialog_records
            .get(scope)
            .and_then(|records| records.get(&peer_id))
            .map(|payload| decode_envelope_dialog_record(payload))
            .transpose()
    }

    /// Loads the dialog records for this authenticated device without progress metadata.
    async fn list_envelope_dialog_records(
        &self,
        scope: &EnvelopeSyncScope,
    ) -> Result<Vec<EnvelopeDialogRecord>> {
        scope.validate(self.app_id)?;
        let state = self.state.lock();
        let Some(records) = state.updates_state.dialog_records.get(scope) else {
            return Ok(Vec::new());
        };
        records
            .iter()
            .filter(|(peer_id, _)| **peer_id > 0)
            .map(|(_, payload)| decode_envelope_dialog_record(payload))
            .collect()
    }

    /// Stages the dialog or progress record, restoring the old value if persistence fails.
    async fn save_envelope_dialog_record(
        &self,
        scope: &EnvelopeSyncScope,
        peer_id: i64,
        record: &EnvelopeDialogRecord,
    ) -> Result<()> {
        scope.validate(self.app_id)?;
        let mut state = self.state.lock();
        let records = state
            .updates_state
            .dialog_records
            .entry(scope.clone())
            .or_default();
        let previous = records.insert(peer_id, record.encode_to_vec());
        if let Err(error) = self.persist_locked(&state) {
            let records = state
                .updates_state
                .dialog_records
                .get_mut(scope)
                .expect("dialog was staged");
            if let Some(previous) = previous {
                records.insert(peer_id, previous);
            } else {
                records.remove(&peer_id);
                if records.is_empty() {
                    state.updates_state.dialog_records.remove(scope);
                }
            }
            return Err(error);
        }
        Ok(())
    }

    /// Clears the canonical rows in the privately staged updates snapshot.
    async fn invalidate_envelope_plain_cache(&self, scope: &EnvelopeSyncScope) -> Result<()> {
        scope.validate(self.app_id)?;
        #[cfg(feature = "sqlite")]
        if self.db.is_some() {
            return Err(SdkError::Config(
                "Wire2 cache rebuild requires a batch".into(),
            ));
        }
        let mut state = self.state.lock();
        state.updates_state.dialog_records.remove(scope);
        state.updates_state.state_entries.remove(scope);
        state
            .updates_state
            .history_records
            .retain(|(owner, _), _| owner != scope);
        Ok(())
    }

    /// Uses the same atomic snapshot for canonical messages and verified ranges.
    fn supports_envelope_history(&self) -> bool {
        true
    }

    /// Reads only the requested sequence interval from the ordered history map.
    async fn read_envelope_history_records(
        &self,
        scope: &EnvelopeSyncScope,
        peer_id: i64,
        positions: std::ops::RangeInclusive<i64>,
        limit: usize,
        ascending: bool,
    ) -> Result<Vec<Vec<u8>>> {
        scope.validate(self.app_id)?;
        if positions.is_empty() {
            return Ok(Vec::new());
        }
        let state = self.state.lock();
        let Some(records) = state
            .updates_state
            .history_records
            .get(&(scope.clone(), peer_id))
        else {
            return Ok(Vec::new());
        };
        let rows = records.range(positions);
        if ascending {
            Ok(rows
                .take(limit)
                .map(|(_, payload)| payload.clone())
                .collect())
        } else {
            Ok(rows
                .rev()
                .take(limit)
                .map(|(_, payload)| payload.clone())
                .collect())
        }
    }

    /// Stages a canonical row and restores its previous state on persistence failure.
    async fn save_envelope_history_record(
        &self,
        scope: &EnvelopeSyncScope,
        peer_id: i64,
        position: i64,
        payload: &[u8],
    ) -> Result<()> {
        scope.validate(self.app_id)?;
        let key = (scope.clone(), peer_id);
        let mut state = self.state.lock();
        let histories = &mut state.updates_state.history_records;
        let previous = histories
            .entry(key.clone())
            .or_default()
            .insert(position, payload.to_vec());
        if let Err(error) = self.persist_locked(&state) {
            let histories = &mut state.updates_state.history_records;
            let records = histories.get_mut(&key).expect("history row was staged");
            if let Some(previous) = previous {
                records.insert(position, previous);
            } else {
                records.remove(&position);
                if records.is_empty() {
                    histories.remove(&key);
                }
            }
            return Err(error);
        }
        Ok(())
    }

    /// Uses this scope's negative keys to identify basic groups.
    async fn envelope_group_history_ids(&self, scope: &EnvelopeSyncScope) -> Result<Vec<i64>> {
        scope.validate(self.app_id)?;
        Ok(self
            .state
            .lock()
            .updates_state
            .history_records
            .keys()
            .filter(|(owner, key)| owner == scope && *key < 0)
            .map(|(_, key)| -key)
            .collect())
    }

    /// Stages the removal of a group's exact payloads with other account effects.
    async fn delete_envelope_group_history(
        &self,
        scope: &EnvelopeSyncScope,
        group_id: i64,
    ) -> Result<()> {
        scope.validate(self.app_id)?;
        if group_id <= 0 {
            return Err(SdkError::invalid_input("invalid basic-group history ID"));
        }
        let mut state = self.state.lock();
        state
            .updates_state
            .history_records
            .remove(&(scope.clone(), -group_id));
        self.persist_locked(&state)
    }

    async fn get_channel_pts(&self, channel_id: i64) -> Result<i32> {
        Ok(self
            .state
            .lock()
            .channel_pts
            .get(&channel_id)
            .copied()
            .unwrap_or(0))
    }

    async fn save_channel_pts(&self, channel_id: i64, pts: i32) -> Result<()> {
        let mut state = self.state.lock();
        state.channel_pts.insert(channel_id, pts.max(0));
        self.persist_locked(&state)
    }

    async fn delete_all_channel_pts(&self) -> Result<()> {
        let mut state = self.state.lock();
        state.channel_pts.clear();
        self.persist_locked(&state)
    }

    // 组2: 消息
    async fn upsert_message(&self, message: &LocalMessage) -> Result<()> {
        let mut state = self.state.lock();
        state.messages.insert(
            (message.peer_type, message.peer_id, message.message_id),
            message.clone(),
        );
        self.persist_locked(&state)
    }

    async fn upsert_messages(&self, messages: &[LocalMessage]) -> Result<()> {
        let mut state = self.state.lock();
        for message in messages {
            state.messages.insert(
                (message.peer_type, message.peer_id, message.message_id),
                message.clone(),
            );
        }
        self.persist_locked(&state)
    }

    async fn delete_messages(
        &self,
        peer_type: i32,
        peer_id: i64,
        message_ids: &[i64],
    ) -> Result<()> {
        let mut state = self.state.lock();
        for message_id in message_ids {
            state.messages.remove(&(peer_type, peer_id, *message_id));
        }
        Self::recompute_dialog_after_message_delete_locked(
            &mut state,
            self.app_id,
            peer_type,
            peer_id,
        );
        self.persist_locked(&state)
    }

    async fn lookup_message_coords_by_ids(
        &self,
        message_ids: &[i64],
    ) -> Result<Vec<(i32, i64, i64)>> {
        if message_ids.is_empty() {
            return Ok(Vec::new());
        }

        let id_set: HashSet<i64> = message_ids.iter().copied().collect();
        let mut found = Vec::new();
        for (key, _) in &self.state.lock().messages {
            if id_set.contains(&key.2) {
                found.push((key.0, key.1, key.2));
            }
        }
        Ok(found)
    }

    async fn delete_messages_by_peer(&self, peer_type: i32, peer_id: i64) -> Result<()> {
        let mut state = self.state.lock();
        state
            .messages
            .retain(|(pt, pi, _), _| !(*pt == peer_type && *pi == peer_id));
        Self::recompute_dialog_after_message_delete_locked(
            &mut state,
            self.app_id,
            peer_type,
            peer_id,
        );
        self.persist_locked(&state)
    }

    async fn delete_all_non_e2e_messages(&self) -> Result<()> {
        let mut state = self.state.lock();
        state.messages.retain(|_, message| message.is_e2e);
        self.persist_locked(&state)
    }

    async fn message_exists(&self, peer_type: i32, peer_id: i64, message_id: i64) -> Result<bool> {
        Ok(self
            .state
            .lock()
            .messages
            .contains_key(&(peer_type, peer_id, message_id)))
    }

    async fn get_message_by_local_request_id(
        &self,
        local_request_id: i64,
    ) -> Result<Option<LocalMessage>> {
        Ok(self
            .state
            .lock()
            .messages
            .values()
            .find(|message| message.local_request_id == Some(local_request_id))
            .cloned())
    }

    async fn get_messages_backward(
        &self,
        peer_type: i32,
        peer_id: i64,
        before_id: i64,
        limit: usize,
    ) -> Result<Vec<LocalMessage>> {
        let mut messages: Vec<LocalMessage> = self
            .state
            .lock()
            .messages
            .values()
            .filter(|message| {
                message.peer_type == peer_type
                    && message.peer_id == peer_id
                    && message.message_id < before_id
            })
            .cloned()
            .collect();
        messages.sort_by(|left, right| right.message_id.cmp(&left.message_id));
        messages.truncate(limit);
        Ok(messages)
    }

    async fn get_messages_forward(
        &self,
        peer_type: i32,
        peer_id: i64,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<LocalMessage>> {
        let mut messages: Vec<LocalMessage> = self
            .state
            .lock()
            .messages
            .values()
            .filter(|message| {
                message.peer_type == peer_type
                    && message.peer_id == peer_id
                    && message.message_id > after_id
            })
            .cloned()
            .collect();
        messages.sort_by_key(|message| message.message_id);
        messages.truncate(limit);
        Ok(messages)
    }

    async fn get_messages_around(
        &self,
        peer_type: i32,
        peer_id: i64,
        around_id: i64,
        limit: usize,
    ) -> Result<Vec<LocalMessage>> {
        let half = (limit / 2).max(1);
        let mut before = self
            .get_messages_backward(peer_type, peer_id, around_id.saturating_add(1), half)
            .await?;
        before.reverse();
        let mut after = self
            .get_messages_forward(peer_type, peer_id, around_id, half)
            .await?;
        before.append(&mut after);
        before.truncate(limit);
        Ok(before)
    }

    async fn get_max_message_id(&self, peer_type: i32, peer_id: i64) -> Result<Option<i64>> {
        Ok(self
            .state
            .lock()
            .messages
            .values()
            .filter(|message| message.peer_type == peer_type && message.peer_id == peer_id)
            .map(|message| message.message_id)
            .max())
    }

    async fn search_messages(&self, query: &str, limit: usize) -> Result<Vec<LocalMessage>> {
        let query = query.trim().to_ascii_lowercase();
        if query.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        let mut messages: Vec<LocalMessage> = self
            .state
            .lock()
            .messages
            .values()
            .filter(|message| {
                message
                    .message_text
                    .as_ref()
                    .map(|text| text.to_ascii_lowercase().contains(query.as_str()))
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        messages.sort_by(|left, right| {
            right
                .date
                .cmp(&left.date)
                .then(right.message_id.cmp(&left.message_id))
        });
        messages.truncate(limit);
        Ok(messages)
    }

    // 组3: 会话
    async fn upsert_dialog(&self, dialog: &LocalDialog) -> Result<()> {
        let mut state = self.state.lock();
        let mut record = dialog.clone();
        record.app_id = self.app_id;
        state
            .dialogs
            .insert((self.app_id, record.peer_type, record.peer_id), record);
        self.persist_locked(&state)
    }

    async fn update_dialog_top_message(
        &self,
        peer_type: i32,
        peer_id: i64,
        top_message: i64,
        date: i64,
    ) -> Result<()> {
        let mut state = self.state.lock();
        if let Some(dialog) = state.dialogs.get_mut(&(self.app_id, peer_type, peer_id)) {
            dialog.top_message = top_message;
            dialog.updated_at = date;
            return self.persist_locked(&state);
        }
        Ok(())
    }

    async fn update_dialog_read_state(
        &self,
        peer_type: i32,
        peer_id: i64,
        read_inbox_max: Option<i64>,
        read_outbox_max: Option<i64>,
        unread_count: Option<i32>,
    ) -> Result<()> {
        let mut state = self.state.lock();
        if let Some(dialog) = state.dialogs.get_mut(&(self.app_id, peer_type, peer_id)) {
            if let Some(read_inbox_max) = read_inbox_max {
                dialog.read_inbox_max = read_inbox_max;
            }
            if let Some(read_outbox_max) = read_outbox_max {
                dialog.read_outbox_max = read_outbox_max;
            }
            if let Some(unread_count) = unread_count {
                dialog.unread_count = unread_count;
            }
            return self.persist_locked(&state);
        }
        Ok(())
    }

    async fn get_dialog(&self, peer_type: i32, peer_id: i64) -> Result<Option<LocalDialog>> {
        Ok(self
            .state
            .lock()
            .dialogs
            .get(&(self.app_id, peer_type, peer_id))
            .cloned())
    }

    async fn get_dialogs(
        &self,
        folder_id: i32,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<LocalDialog>> {
        let app_id = self.app_id;
        let mut dialogs: Vec<LocalDialog> = self
            .state
            .lock()
            .dialogs
            .values()
            .filter(|dialog| dialog.app_id == app_id && dialog.folder_id == folder_id)
            .cloned()
            .collect();
        dialogs.sort_by(super::dialog_pin::compare_dialogs);
        Ok(dialogs.into_iter().skip(offset).take(limit).collect())
    }

    async fn delete_all_dialogs(&self) -> Result<()> {
        let app_id = self.app_id;
        let mut state = self.state.lock();
        state.dialogs.retain(|k, _| k.0 != app_id);
        self.persist_locked(&state)
    }

    // 组4: 用户/群组
    async fn upsert_users(&self, users: &[LocalUser]) -> Result<()> {
        let mut state = self.state.lock();
        for user in users {
            state.users.insert(user.user_id, user.clone());
        }
        self.persist_locked(&state)
    }

    async fn get_user(&self, user_id: i64) -> Result<Option<LocalUser>> {
        Ok(self.state.lock().users.get(&user_id).cloned())
    }

    async fn user_exists(&self, user_id: i64) -> Result<bool> {
        Ok(self.state.lock().users.contains_key(&user_id))
    }

    async fn upsert_contacts(&self, contacts: &[LocalContact]) -> Result<()> {
        let mut state = self.state.lock();
        for contact in contacts {
            state.contacts.insert(contact.user_id, contact.clone());
        }
        self.persist_locked(&state)
    }

    async fn get_contacts(&self) -> Result<Vec<LocalContact>> {
        Ok(self.state.lock().contacts.values().cloned().collect())
    }

    async fn delete_contact(&self, user_id: i64) -> Result<()> {
        let mut state = self.state.lock();
        state.contacts.remove(&user_id);
        self.persist_locked(&state)
    }

    async fn clear_contacts(&self) -> Result<()> {
        let mut state = self.state.lock();
        state.contacts.clear();
        self.persist_locked(&state)
    }

    async fn upsert_chats(&self, chats: &[LocalChat]) -> Result<()> {
        let mut state = self.state.lock();
        for chat in chats {
            state.chats.insert(chat.chat_id, chat.clone());
        }
        self.persist_locked(&state)
    }

    async fn get_chat(&self, chat_id: i64) -> Result<Option<LocalChat>> {
        Ok(self.state.lock().chats.get(&chat_id).cloned())
    }

    async fn upsert_channels(&self, channels: &[LocalChannel]) -> Result<()> {
        let mut state = self.state.lock();
        for channel in channels {
            state.channels.insert(channel.channel_id, channel.clone());
        }
        self.persist_locked(&state)
    }

    async fn get_channel(&self, channel_id: i64) -> Result<Option<LocalChannel>> {
        Ok(self.state.lock().channels.get(&channel_id).cloned())
    }

    async fn chat_exists(&self, chat_type: i32, chat_id: i64) -> Result<bool> {
        let state = self.state.lock();
        let exists = if chat_type == 3 {
            state.channels.contains_key(&chat_id)
        } else {
            state.chats.contains_key(&chat_id)
        };
        Ok(exists)
    }

    // 组5: 空洞
    async fn create_first_holes(
        &self,
        peer_type: i32,
        peer_id: i64,
        top_message_id: i64,
    ) -> Result<()> {
        if top_message_id <= 1 {
            return Ok(());
        }
        let mut state = self.state.lock();
        let entry = state.holes.entry((peer_type, peer_id)).or_default();
        if entry.is_empty() {
            entry.push(MessageHole {
                peer_type,
                peer_id,
                hole_start: 1,
                hole_end: top_message_id.saturating_sub(1),
            });
            return self.persist_locked(&state);
        }
        Ok(())
    }

    async fn close_holes_in_table(
        &self,
        peer_type: i32,
        peer_id: i64,
        min_id: i64,
        max_id: i64,
    ) -> Result<()> {
        let mut state = self.state.lock();
        let holes = state.holes.entry((peer_type, peer_id)).or_default();
        close_holes(holes, min_id, max_id);
        self.persist_locked(&state)
    }

    async fn close_holes_in_media(
        &self,
        peer_type: i32,
        peer_id: i64,
        _media_type: i32,
        min_id: i64,
        max_id: i64,
    ) -> Result<()> {
        let mut state = self.state.lock();
        let holes = state.holes.entry((peer_type, peer_id)).or_default();
        close_holes(holes, min_id, max_id);
        self.persist_locked(&state)
    }

    async fn done_holes_in_table(&self, peer_type: i32, peer_id: i64, max_id: i64) -> Result<()> {
        let mut state = self.state.lock();
        if let Some(holes) = state.holes.get_mut(&(peer_type, peer_id)) {
            let mut next_holes = Vec::with_capacity(holes.len());
            for hole in holes.drain(..) {
                if hole.hole_end <= max_id {
                    continue;
                }
                if hole.hole_start <= max_id {
                    next_holes.push(MessageHole {
                        peer_type: hole.peer_type,
                        peer_id: hole.peer_id,
                        hole_start: max_id.saturating_add(1),
                        hole_end: hole.hole_end,
                    });
                } else {
                    next_holes.push(hole);
                }
            }
            *holes = next_holes;
            return self.persist_locked(&state);
        }
        Ok(())
    }

    async fn get_holes(&self, peer_type: i32, peer_id: i64) -> Result<Vec<MessageHole>> {
        Ok(self
            .state
            .lock()
            .holes
            .get(&(peer_type, peer_id))
            .cloned()
            .unwrap_or_default())
    }

    async fn delete_all_holes(&self, peer_type: i32, peer_id: i64) -> Result<()> {
        let mut state = self.state.lock();
        state.holes.remove(&(peer_type, peer_id));
        self.persist_locked(&state)
    }

    async fn delete_all_holes_global(&self) -> Result<()> {
        let mut state = self.state.lock();
        state.holes.clear();
        self.persist_locked(&state)
    }

    async fn has_holes(&self, peer_type: i32, peer_id: i64) -> Result<bool> {
        Ok(self
            .state
            .lock()
            .holes
            .get(&(peer_type, peer_id))
            .map(|holes| !holes.is_empty())
            .unwrap_or(false))
    }

    // 组6: 清理 + 队列
    async fn cleanup_for_too_long(&self) -> Result<()> {
        let mut state = self.state.lock();
        state.messages.clear();
        state.dialogs.clear();
        state.channel_pts.clear();
        state.holes.clear();
        state.pending_updates.clear();
        self.persist_locked(&state)
    }

    async fn cleanup_channel_for_too_long(&self, channel_id: i64) -> Result<()> {
        let mut state = self.state.lock();
        state.channel_pts.remove(&channel_id);
        state
            .messages
            .retain(|(peer_type, peer_id, _), _| !(*peer_type == 3 && *peer_id == channel_id));
        state.dialogs.remove(&(self.app_id, 3, channel_id));
        state.holes.remove(&(3, channel_id));
        self.persist_locked(&state)
    }

    async fn store_pending_update(&self, pending: &PendingUpdate) -> Result<()> {
        let mut state = self.state.lock();
        state.pending_updates.push(pending.clone());
        self.persist_locked(&state)
    }

    async fn drain_applicable_pending_updates(
        &self,
        update_type: &str,
        up_to_seq: i64,
    ) -> Result<Vec<PendingUpdate>> {
        let mut state = self.state.lock();
        let mut drained = Vec::new();
        let mut retained = Vec::new();
        for pending in state.pending_updates.drain(..) {
            let type_match = pending_update_type_name(pending.update_type) == update_type;
            let seq_match = pending.sequence_value <= up_to_seq;
            if type_match && seq_match {
                drained.push(pending);
            } else {
                retained.push(pending);
            }
        }
        state.pending_updates = retained;
        self.persist_locked(&state)?;
        Ok(drained)
    }

    async fn cleanup_expired_pending_updates(&self) -> Result<()> {
        let now = now_seconds();
        let mut state = self.state.lock();
        state
            .pending_updates
            .retain(|pending| pending.expires_at > now);
        self.persist_locked(&state)
    }

    // 组7: 持久化请求 + 迁移
    async fn insert_pending_request(
        &self,
        method_id: i32,
        method_name: &str,
        params: &[u8],
        priority: i32,
        depends_on: Option<i64>,
    ) -> Result<i64> {
        let mut state = self.state.lock();
        state.next_request_id = state.next_request_id.saturating_add(1);
        let local_request_id = state.next_request_id;
        state.pending_requests.push(PendingRequest {
            local_request_id,
            method_id,
            method_name: method_name.to_string(),
            params_data: params.to_vec(),
            created_at: now_seconds(),
            retry_count: 0,
            max_retries: 3,
            status: PendingRequestStatus::Pending,
            last_error: None,
            depends_on,
            priority,
            extra_data: None,
        });
        self.persist_locked(&state)?;
        Ok(local_request_id)
    }

    async fn get_pending_requests(&self) -> Result<Vec<PendingRequest>> {
        Ok(self.state.lock().pending_requests.clone())
    }

    async fn update_pending_status(&self, local_request_id: i64, status: i32) -> Result<()> {
        let mut state = self.state.lock();
        if let Some(pending) = state
            .pending_requests
            .iter_mut()
            .find(|item| item.local_request_id == local_request_id)
        {
            pending.status = match status {
                0 => PendingRequestStatus::Pending,
                1 => PendingRequestStatus::Sending,
                2 => PendingRequestStatus::Success,
                3 => PendingRequestStatus::Failed,
                5 => PendingRequestStatus::Expired,
                _ => PendingRequestStatus::Failed,
            };
            if pending.status == PendingRequestStatus::Failed {
                pending.retry_count = pending.retry_count.saturating_add(1);
            }
            return self.persist_locked(&state);
        }
        Ok(())
    }

    async fn reset_sending_requests_to_pending(&self) -> Result<()> {
        let mut state = self.state.lock();
        for pending in &mut state.pending_requests {
            if pending.status == PendingRequestStatus::Sending {
                pending.status = PendingRequestStatus::Pending;
            }
        }
        self.persist_locked(&state)
    }

    async fn delete_pending_request(&self, local_request_id: i64) -> Result<()> {
        let mut state = self.state.lock();
        state
            .pending_requests
            .retain(|item| item.local_request_id != local_request_id);
        self.persist_locked(&state)
    }

    async fn get_schema_version(&self) -> Result<i32> {
        Ok(self.state.lock().schema_version)
    }

    async fn migrate_to_latest(&self) -> Result<()> {
        let mut state = self.state.lock();
        Self::migrate_state_to_latest(&mut state);
        self.persist_locked(&state)
    }

    async fn run_data_retention_cleanup(
        &self,
        max_message_age_days: Option<u64>,
        max_messages_per_dialog: Option<u64>,
        max_total_messages: Option<u64>,
        now_ts: i64,
        vacuum_interval_secs: i64,
    ) -> Result<UpdatesDataCleanupStats> {
        let mut state = self.state.lock();
        let mut stats = UpdatesDataCleanupStats::default();

        if let Some(days) = max_message_age_days {
            let cutoff = now_ts.saturating_sub(
                i64::try_from(days)
                    .unwrap_or(i64::MAX)
                    .saturating_mul(24 * 60 * 60),
            );
            let before = state.messages.len();
            state
                .messages
                .retain(|_, message| message.is_e2e || message.date >= cutoff);
            stats.deleted_by_age = before.saturating_sub(state.messages.len()) as u64;
        }

        if let Some(limit) = max_messages_per_dialog {
            let mut grouped: HashMap<(i32, i64), Vec<((i32, i64, i64), i64)>> = HashMap::new();
            for (key, message) in &state.messages {
                if message.is_e2e {
                    continue;
                }
                grouped
                    .entry((message.peer_type, message.peer_id))
                    .or_default()
                    .push((*key, message.message_id));
            }
            let mut to_delete = Vec::new();
            for messages in grouped.values_mut() {
                messages.sort_by(|a, b| b.1.cmp(&a.1));
                if limit == 0 {
                    to_delete.extend(messages.iter().map(|(key, _)| *key));
                } else if messages.len() > limit as usize {
                    to_delete.extend(messages.iter().skip(limit as usize).map(|(key, _)| *key));
                }
            }
            for key in &to_delete {
                state.messages.remove(key);
            }
            stats.deleted_by_dialog_cap = to_delete.len() as u64;
        }

        if let Some(limit) = max_total_messages {
            let mut all_non_e2e: Vec<((i32, i64, i64), i64, i64)> = state
                .messages
                .iter()
                .filter_map(|(key, message)| {
                    if message.is_e2e {
                        None
                    } else {
                        Some((*key, message.date, message.message_id))
                    }
                })
                .collect();
            all_non_e2e.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
            let to_delete: Vec<(i32, i64, i64)> = if limit == 0 {
                all_non_e2e.iter().map(|(key, _, _)| *key).collect()
            } else if all_non_e2e.len() > limit as usize {
                all_non_e2e
                    .iter()
                    .skip(limit as usize)
                    .map(|(key, _, _)| *key)
                    .collect()
            } else {
                Vec::new()
            };
            for key in &to_delete {
                state.messages.remove(key);
            }
            stats.deleted_by_total_cap = to_delete.len() as u64;
        }

        let before_ttl = state.messages.len();
        state.messages.retain(|_, message| {
            let Some(ttl_period) = message.ttl_period else {
                return true;
            };
            if ttl_period <= 0 {
                return true;
            }
            message.date.saturating_add(i64::from(ttl_period)) > now_ts
        });
        stats.deleted_by_ttl = before_ttl.saturating_sub(state.messages.len()) as u64;

        let dialogs_keys: Vec<(i64, i32, i64)> = state.dialogs.keys().copied().collect();
        for (app_id, peer_type, peer_id) in dialogs_keys {
            let top_message = state
                .messages
                .iter()
                .filter_map(|(_, message)| {
                    if message.peer_type == peer_type && message.peer_id == peer_id {
                        Some(message.message_id)
                    } else {
                        None
                    }
                })
                .max()
                .unwrap_or(0);
            if let Some(dialog) = state.dialogs.get_mut(&(app_id, peer_type, peer_id)) {
                dialog.top_message = top_message;
                dialog.updated_at = now_seconds();
            }
        }

        stats.integrity_ok = true;
        let should_vacuum = if vacuum_interval_secs <= 0 {
            true
        } else {
            match state.last_vacuum_at {
                Some(last) => now_ts.saturating_sub(last) >= vacuum_interval_secs,
                None => true,
            }
        };
        if should_vacuum {
            state.last_vacuum_at = Some(now_ts);
            stats.vacuum_executed = true;
        }

        stats.database_size_bytes = self.state_size_bytes(&state);
        self.persist_locked(&state)?;
        Ok(stats)
    }

    async fn get_database_size_bytes(&self) -> Result<u64> {
        let state = self.state.lock();
        Ok(self.state_size_bytes(&state))
    }

    async fn get_storage_stats(&self) -> Result<UpdatesStorageStats> {
        let state = self.state.lock();
        Ok(UpdatesStorageStats {
            database_size_bytes: self.state_size_bytes(&state),
            message_count: state.messages.len() as u64,
            dialog_count: state.dialogs.len() as u64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        WasmStorageState, WasmUpdatesStorage, WASM_UPDATES_SCHEMA_LATEST, WASM_UPDATES_SCHEMA_V1,
    };

    #[test]
    fn migrate_state_to_latest_upgrades_zero_to_latest() {
        let mut state = WasmStorageState {
            schema_version: 0,
            ..WasmStorageState::default()
        };
        WasmUpdatesStorage::migrate_state_to_latest(&mut state);
        assert_eq!(state.schema_version, WASM_UPDATES_SCHEMA_LATEST);
    }

    #[test]
    fn migrate_state_to_latest_caps_future_version() {
        let mut state = WasmStorageState {
            schema_version: WASM_UPDATES_SCHEMA_LATEST + 5,
            ..WasmStorageState::default()
        };
        WasmUpdatesStorage::migrate_state_to_latest(&mut state);
        assert_eq!(state.schema_version, WASM_UPDATES_SCHEMA_LATEST);
    }

    #[test]
    fn migrate_state_to_latest_keeps_latest() {
        let mut state = WasmStorageState {
            schema_version: WASM_UPDATES_SCHEMA_V1,
            ..WasmStorageState::default()
        };
        WasmUpdatesStorage::migrate_state_to_latest(&mut state);
        assert_eq!(state.schema_version, WASM_UPDATES_SCHEMA_LATEST);
    }
}

#[cfg(feature = "sqlite")]
fn normalized_db_name(db_name: &str) -> String {
    let name = db_name.trim();
    if name.is_empty() {
        DEFAULT_DB_NAME.to_string()
    } else {
        name.to_string()
    }
}

fn now_seconds() -> i64 {
    (crate::utils::current_timestamp_ms() / 1000) as i64
}

fn pending_update_type_name(update_type: PendingUpdateType) -> &'static str {
    match update_type {
        PendingUpdateType::Pts => "pts",
        PendingUpdateType::Qts => "qts",
        PendingUpdateType::Seq => "seq",
        PendingUpdateType::ChannelPts => "channel_pts",
    }
}

fn normalize_app_id(app_id: i64) -> i64 {
    if app_id > 0 {
        app_id
    } else {
        0
    }
}

fn scoped_db_name(db_name: &str, app_id: i64) -> String {
    #[cfg(feature = "sqlite")]
    let base = normalized_db_name(db_name);

    #[cfg(not(feature = "sqlite"))]
    let base = {
        let trimmed = db_name.trim();
        if trimmed.is_empty() {
            "memory".to_string()
        } else {
            trimmed.to_string()
        }
    };

    let isolated_app_id = normalize_app_id(app_id);
    if isolated_app_id == 0 {
        base
    } else {
        format!("{base}.app_{isolated_app_id}")
    }
}

fn close_holes(holes: &mut Vec<MessageHole>, min_id: i64, max_id: i64) {
    let (min_id, max_id) = if min_id <= max_id {
        (min_id, max_id)
    } else {
        (max_id, min_id)
    };
    let mut next_holes = Vec::new();
    for hole in holes.drain(..) {
        if max_id < hole.hole_start || min_id > hole.hole_end {
            next_holes.push(hole);
            continue;
        }

        if min_id > hole.hole_start {
            next_holes.push(MessageHole {
                peer_type: hole.peer_type,
                peer_id: hole.peer_id,
                hole_start: hole.hole_start,
                hole_end: min_id.saturating_sub(1),
            });
        }
        if max_id < hole.hole_end {
            next_holes.push(MessageHole {
                peer_type: hole.peer_type,
                peer_id: hole.peer_id,
                hole_start: max_id.saturating_add(1),
                hole_end: hole.hole_end,
            });
        }
    }
    *holes = next_holes;
}
