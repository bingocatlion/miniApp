//! Rusqlite storage implementation for Native platforms

use super::traits::{SdkStorage, SdkStorageStats};
#[cfg(all(feature = "store", feature = "updates"))]
use crate::app_store::{
    quota::{StoreCheckpoint, StoreQuota, StoreWrite, UsageScan, STORE_VALUE_PREFIX},
    StoreInfo,
};
use crate::errors::{Result, SdkError};
#[cfg(feature = "im")]
use crate::messaging_client::{ClientDeviceInfo, Message};
#[cfg(feature = "p2p")]
use crate::p2p::storage::{P2pCallStore, P2pMailboxCursorStore, P2pMessageStore};
#[cfg(feature = "p2p")]
use crate::p2p::{
    P2pCallSignalRecord, P2pCallSignalType, P2pCallState, P2pCallStateRecord,
    P2pConversationSummary, P2pMailboxCursor, P2pMessageRecord, P2pPeerType,
};
use async_trait::async_trait;
use rusqlite::{params, Connection, OptionalExtension};
use std::sync::Arc;
use tokio::sync::Mutex;

const SDK_STORAGE_SCHEMA_VERSION: i64 = 5;

pub struct RusqliteSdkStorage {
    app_id: i64,
    conn: Arc<Mutex<Connection>>,
}

impl RusqliteSdkStorage {
    /// Checks and writes the Store values and optional checkpoint in one SQLite transaction.
    #[cfg(all(feature = "store", feature = "updates"))]
    pub(crate) async fn update_store_rows(
        &self,
        checkpoint: Option<StoreCheckpoint>,
        writes: Vec<StoreWrite>,
        quota: Option<StoreQuota>,
    ) -> Result<bool> {
        self.with_connection(move |conn, app_id| {
            let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate).map_err(store_transaction_error)?;
            if let Some(checkpoint) = checkpoint {
                let current = tx.query_row(
                    "SELECT value FROM session_data WHERE app_id = ?1 AND key = ?2",
                    params![app_id, checkpoint.key], |row| row.get::<_, Vec<u8>>(0),
                ).optional().map_err(store_transaction_error)?;
                if current != checkpoint.expected { return Ok(false); }
            }
            if let Some(quota) = quota {
                let mut scan = quota.scan(&writes);
                if scan.requires_check() {
                    scan_store_usage(&tx, app_id, &mut scan)?;
                    scan.check()?;
                }
            }
            for (key, data) in writes {
                if let Some(data) = data {
                    tx.execute("INSERT OR REPLACE INTO session_data (app_id, key, value) VALUES (?1, ?2, ?3)", params![app_id, key, data]).map_err(store_transaction_error)?;
                } else {
                    tx.execute("DELETE FROM session_data WHERE app_id = ?1 AND key = ?2", params![app_id, key]).map_err(store_transaction_error)?;
                }
            }
            tx.commit().map_err(store_transaction_error)?;
            Ok(true)
        }).await
    }

    /// Reports usage from a single SQLite read snapshot.
    #[cfg(all(feature = "store", feature = "updates"))]
    pub(crate) async fn store_info(&self, quota: StoreQuota) -> Result<StoreInfo> {
        self.with_connection(move |conn, app_id| {
            let mut scan = quota.scan(&[]);
            scan_store_usage(conn, app_id, &mut scan)?;
            Ok(scan.info())
        })
        .await
    }

    /// Deletes only the application Store namespace with one atomic SQL statement.
    #[cfg(all(feature = "store", feature = "updates"))]
    pub(crate) async fn clear_store_rows(&self, prefix: &str) -> Result<u64> {
        let upper = store_prefix_end(prefix)?;
        let prefix = prefix.to_owned();
        self.with_connection(move |conn, app_id| {
            let removed = conn
                .execute(
                    "DELETE FROM session_data WHERE app_id = ?1 AND key >= ?2 AND key < ?3",
                    params![app_id, prefix, upper],
                )
                .map_err(|e| SdkError::StorageError(format!("clear Store rows: {e}")))?;
            Ok(removed as u64)
        })
        .await
    }

    /// Reads one ordered batch using the session-data primary key and a literal prefix range.
    #[cfg(all(feature = "store", feature = "updates"))]
    pub(crate) async fn scan_store_rows(
        &self,
        prefix: &str,
        after: Option<&str>,
        limit: u32,
    ) -> Result<Vec<(String, Vec<u8>)>> {
        let upper = store_prefix_end(prefix)?;
        let lower = after.unwrap_or(prefix).to_owned();
        let exclude_lower = after.is_some();
        self.with_connection(move |conn, app_id| {
            let mut statement = conn
                .prepare(
                    "SELECT key, value FROM session_data
                 WHERE app_id = ?1 AND key >= ?2 AND key < ?3 AND (NOT ?4 OR key != ?2)
                 ORDER BY key LIMIT ?5",
                )
                .map_err(|e| SdkError::StorageError(format!("prepare Store page: {e}")))?;
            let rows = statement
                .query_map(params![app_id, lower, upper, exclude_lower, limit], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .map_err(|e| SdkError::StorageError(format!("query Store page: {e}")))?;
            rows.collect::<rusqlite::Result<_>>()
                .map_err(|e| SdkError::StorageError(format!("read Store page: {e}")))
        })
        .await
    }

    pub async fn new(path: &str) -> Result<Self> {
        Self::new_with_app_id(path, 0).await
    }

    /// Opens the database and applies migrations on a blocking worker.
    pub async fn new_with_app_id(path: &str, app_id: i64) -> Result<Self> {
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || Self::open_with_app_id(&path, app_id))
            .await
            .map_err(|error| {
                SdkError::StorageError(format!("SQLite initialization task failed: {error}"))
            })?
    }

    /// Runs SQL off the async executor and serializes access to this connection.
    async fn with_connection<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Connection, i64) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let conn = self.conn.clone().lock_owned().await;
        let app_id = self.app_id;
        tokio::task::spawn_blocking(move || operation(&conn, app_id))
            .await
            .map_err(|error| SdkError::StorageError(format!("SQLite task failed: {error}")))?
    }

    /// Opens (and migrates) the database synchronously.
    ///
    /// Same as [`Self::new_with_app_id`] without the `async` wrapper; used by the
    /// synchronous native `create_storage_manager` factory of non-IM builds.
    pub fn open_with_app_id(path: impl AsRef<std::path::Path>, app_id: i64) -> Result<Self> {
        tracing::debug!(app_id, "RusqliteSdkStorage::open_with_app_id");
        let conn = Connection::open(path)
            .map_err(|e| SdkError::StorageError(format!("Failed to open database: {}", e)))?;
        Self::initialize(conn, app_id)
    }

    /// Opens a private in-memory database with the same schema and transaction rules.
    #[cfg(all(feature = "store", feature = "updates"))]
    pub(crate) fn open_ephemeral_store() -> Result<Self> {
        tracing::debug!("opening an in-memory application Store");
        let conn = Connection::open_in_memory().map_err(store_transaction_error)?;
        conn.pragma_update(None, "temp_store", "MEMORY")
            .map_err(store_transaction_error)?;
        Self::initialize(conn, 0)
    }

    /// Initializes the storage schema for either connection type.
    fn initialize(conn: Connection, app_id: i64) -> Result<Self> {
        conn.execute(
            "CREATE TABLE IF NOT EXISTS sdk_storage_schema_version (
                version INTEGER PRIMARY KEY
            )",
            [],
        )
        .map_err(|e| {
            SdkError::StorageError(format!("Failed to create schema version table: {}", e))
        })?;

        Self::migrate_schema_if_needed(&conn)?;

        Ok(Self {
            app_id: app_id.max(0),
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn table_exists(conn: &Connection, table: &str) -> Result<bool> {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(1) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                params![table],
                |row| row.get(0),
            )
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to check table existence: {}", e))
            })?;
        Ok(count > 0)
    }

    fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
        if !Self::table_exists(conn, table)? {
            return Ok(false);
        }

        let pragma = format!("PRAGMA table_info({})", table);
        let mut stmt = conn.prepare(&pragma).map_err(|e| {
            SdkError::StorageError(format!("Failed to prepare table_info pragma: {}", e))
        })?;
        let mut rows = stmt.query([]).map_err(|e| {
            SdkError::StorageError(format!("Failed to query table_info pragma: {}", e))
        })?;

        while let Some(row) = rows.next().map_err(|e| {
            SdkError::StorageError(format!("Failed to iterate table_info pragma: {}", e))
        })? {
            let name: String = row.get(1).map_err(|e| {
                SdkError::StorageError(format!("Failed to read table_info column: {}", e))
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
    ) -> Result<()> {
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

        conn.execute_batch(&migration_sql).map_err(|e| {
            SdkError::StorageError(format!("Failed to migrate table {}: {}", table, e))
        })
    }

    fn migrate_schema_if_needed(conn: &Connection) -> Result<()> {
        let mut current = Self::read_schema_version(conn)?;
        if current < 1 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS messages (
                    app_id INTEGER NOT NULL,
                    id INTEGER NOT NULL,
                    from_user INTEGER NOT NULL,
                    to_user INTEGER NOT NULL,
                    content TEXT NOT NULL,
                    timestamp INTEGER NOT NULL,
                    message_type INTEGER,
                    is_read INTEGER DEFAULT 0,
                    PRIMARY KEY (app_id, id)
                );
                CREATE TABLE IF NOT EXISTS device_info (
                    app_id INTEGER PRIMARY KEY,
                    device_id INTEGER NOT NULL,
                    user_id INTEGER,
                    device_name TEXT,
                    platform TEXT,
                    is_active INTEGER DEFAULT 1,
                    last_seen INTEGER
                );
                CREATE TABLE IF NOT EXISTS session_data (
                    app_id INTEGER NOT NULL,
                    key TEXT NOT NULL,
                    value BLOB NOT NULL,
                    PRIMARY KEY (app_id, key)
                );",
            )
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to initialize schema v1: {}", e))
            })?;
            current = 1;
            Self::set_schema_version(conn, current)?;
        }

        if current < 2 {
            Self::migrate_table_to_app_id(
            conn,
            "messages",
            "CREATE TABLE messages (
                app_id INTEGER NOT NULL,
                id INTEGER NOT NULL,
                from_user INTEGER NOT NULL,
                to_user INTEGER NOT NULL,
                content TEXT NOT NULL,
                timestamp INTEGER NOT NULL,
                message_type INTEGER,
                is_read INTEGER DEFAULT 0,
                PRIMARY KEY (app_id, id)
            )",
            "INSERT INTO messages (app_id, id, from_user, to_user, content, timestamp, message_type, is_read)
             SELECT 0, id, from_user, to_user, content, timestamp, message_type, is_read FROM {legacy}",
        )?;

            Self::migrate_table_to_app_id(
            conn,
            "device_info",
            "CREATE TABLE device_info (
                app_id INTEGER PRIMARY KEY,
                device_id INTEGER NOT NULL,
                user_id INTEGER,
                device_name TEXT,
                platform TEXT,
                is_active INTEGER DEFAULT 1,
                last_seen INTEGER
            )",
            "INSERT INTO device_info (app_id, device_id, user_id, device_name, platform, is_active, last_seen)
             SELECT 0, device_id, user_id, device_name, platform, is_active, last_seen FROM {legacy}",
        )?;

            Self::migrate_table_to_app_id(
                conn,
                "session_data",
                "CREATE TABLE session_data (
                app_id INTEGER NOT NULL,
                key TEXT NOT NULL,
                value BLOB NOT NULL,
                PRIMARY KEY (app_id, key)
            )",
                "INSERT INTO session_data (app_id, key, value)
             SELECT 0, key, value FROM {legacy}",
            )?;
            current = 2;
            Self::set_schema_version(conn, current)?;
        }

        if current < 3 {
            Self::create_p2p_tables(conn)?;
            current = 3;
            Self::set_schema_version(conn, current)?;
        }

        if current < 4 {
            Self::create_p2p_mailbox_cursor_table(conn)?;
            current = 4;
            Self::set_schema_version(conn, current)?;
        }

        if current < 5 {
            Self::create_p2p_call_tables(conn)?;
            current = 5;
            Self::set_schema_version(conn, current)?;
        }

        // Keep this sync as defensive repair for any inconsistent/partial state.
        if current < SDK_STORAGE_SCHEMA_VERSION {
            Self::set_schema_version(conn, SDK_STORAGE_SCHEMA_VERSION)?;
        }
        Ok(())
    }

    fn read_schema_version(conn: &Connection) -> Result<i64> {
        let exists = Self::table_exists(conn, "sdk_storage_schema_version")?;
        if !exists {
            return Ok(0);
        }
        let version: Option<i64> = conn
            .query_row(
                "SELECT MAX(version) FROM sdk_storage_schema_version",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to read schema version row: {}", e))
            })?
            .flatten();
        Ok(version.unwrap_or(0))
    }

    fn set_schema_version(conn: &Connection, version: i64) -> Result<()> {
        conn.execute("DELETE FROM sdk_storage_schema_version", [])
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to clear schema version: {}", e))
            })?;
        conn.execute(
            "INSERT INTO sdk_storage_schema_version (version) VALUES (?1)",
            params![version],
        )
        .map_err(|e| SdkError::StorageError(format!("Failed to set schema version: {}", e)))?;
        conn.pragma_update(None, "user_version", version)
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to set PRAGMA user_version: {}", e))
            })?;
        Ok(())
    }

    fn create_p2p_tables(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS p2p_messages (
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
                ON p2p_conversations(app_id, account_id, updated_at DESC);",
        )
        .map_err(|e| SdkError::StorageError(format!("Failed to create p2p schema: {}", e)))
    }

    fn create_p2p_mailbox_cursor_table(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS p2p_mailbox_cursors (
                app_id INTEGER NOT NULL,
                account_id INTEGER NOT NULL,
                device_id INTEGER NOT NULL,
                pulled_count INTEGER NOT NULL,
                acked_count INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (app_id, account_id, device_id)
            );
            CREATE INDEX IF NOT EXISTS idx_p2p_mailbox_cursors_app_account_updated
                ON p2p_mailbox_cursors(app_id, account_id, updated_at DESC);",
        )
        .map_err(|e| {
            SdkError::StorageError(format!("Failed to create p2p mailbox cursor schema: {}", e))
        })
    }

    fn create_p2p_call_tables(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS p2p_call_states (
                app_id INTEGER NOT NULL,
                call_id TEXT NOT NULL,
                state TEXT NOT NULL,
                targets_json TEXT NOT NULL,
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
                signal_type TEXT NOT NULL,
                encrypted_signal BLOB NOT NULL,
                created_at INTEGER NOT NULL,
                PRIMARY KEY (
                    app_id,
                    call_id,
                    created_at,
                    sender_account_id,
                    sender_device_id
                )
            );
            CREATE INDEX IF NOT EXISTS idx_p2p_call_signals_app_call_created
                ON p2p_call_signals(app_id, call_id, created_at ASC);",
        )
        .map_err(|e| SdkError::StorageError(format!("Failed to create p2p call schema: {}", e)))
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
                "Unknown p2p peer type: {}",
                value
            ))),
        }
    }

    #[cfg(feature = "p2p")]
    fn validate_call_state_record(&self, record: &P2pCallStateRecord) -> Result<()> {
        if record.app_id != self.app_id || record.call_id.trim().is_empty() {
            return Err(SdkError::invalid_input(
                "p2p call state app scope or call id is invalid",
            ));
        }
        if record.updated_at > i64::MAX as u64 {
            return Err(SdkError::invalid_input(
                "p2p call state updated_at exceeds sqlite integer range",
            ));
        }
        Ok(())
    }

    #[cfg(feature = "p2p")]
    fn validate_call_signal_record(&self, record: &P2pCallSignalRecord) -> Result<()> {
        if record.app_id != self.app_id
            || record.call_id.trim().is_empty()
            || record.sender_account_id <= 0
            || record.sender_device_id <= 0
            || record.target_account_id <= 0
            || record.target_device_id <= 0
            || record.encrypted_signal.is_empty()
        {
            return Err(SdkError::invalid_input(
                "p2p call signal app scope or payload is invalid",
            ));
        }
        if record.created_at > i64::MAX as u64 {
            return Err(SdkError::invalid_input(
                "p2p call signal created_at exceeds sqlite integer range",
            ));
        }
        Ok(())
    }
}

/// Streams application values within the caller's SQLite snapshot or write transaction.
#[cfg(all(feature = "store", feature = "updates"))]
fn scan_store_usage(conn: &Connection, app_id: i64, scan: &mut UsageScan<'_>) -> Result<()> {
    let upper = store_prefix_end(STORE_VALUE_PREFIX)?;
    let mut select = conn
        .prepare("SELECT key, value FROM session_data WHERE app_id = ?1 AND key >= ?2 AND key < ?3")
        .map_err(store_transaction_error)?;
    let mut rows = select
        .query(params![app_id, STORE_VALUE_PREFIX, upper])
        .map_err(store_transaction_error)?;
    while let Some(row) = rows.next().map_err(store_transaction_error)? {
        let key: String = row.get(0).map_err(store_transaction_error)?;
        let value: Vec<u8> = row.get(1).map_err(store_transaction_error)?;
        scan.observe(&key, &value)?;
    }
    Ok(())
}

/// Reports a Store transaction failure without logging row contents.
#[cfg(all(feature = "store", feature = "updates"))]
fn store_transaction_error(error: rusqlite::Error) -> SdkError {
    SdkError::StorageError(format!("Store transaction: {error}"))
}

/// Finds the exclusive end of the literal range in SQLite's binary UTF-8 order.
#[cfg(all(feature = "store", feature = "updates"))]
fn store_prefix_end(prefix: &str) -> Result<String> {
    let (index, next) = prefix
        .char_indices()
        .rev()
        .find_map(|(index, scalar)| {
            let value = scalar as u32;
            let next = if value == 0xd7ff { 0xe000 } else { value + 1 };
            char::from_u32(next).map(|next| (index, next))
        })
        .ok_or_else(|| SdkError::StorageError("missing Store namespace prefix".into()))?;
    let mut upper = prefix[..index].to_owned();
    upper.push(next);
    Ok(upper)
}

#[async_trait]
impl SdkStorage for RusqliteSdkStorage {
    fn app_id(&self) -> i64 {
        self.app_id
    }

    #[cfg(feature = "im")]
    async fn store_message(&self, message: &Message) -> Result<()> {
        let message = message.clone();
        self.with_connection(move |conn, app_id| {
            conn.execute(
                "INSERT OR REPLACE INTO messages (app_id, id, from_user, to_user, content, timestamp, message_type, is_read)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    app_id,
                    message.id,
                    message.from_user,
                    message.to_user,
                    message.content,
                    message.timestamp,
                    &message.message_type,
                    if message.is_read { 1 } else { 0 }
                ],
            )
            .map_err(|e| SdkError::StorageError(format!("Failed to store message: {}", e)))?;
            Ok(())
        })
        .await
    }

    #[cfg(feature = "im")]
    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        self.with_connection(move |conn, app_id| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, from_user, to_user, content, timestamp, message_type, is_read
                     FROM messages
                     WHERE app_id = ?1 AND (from_user = ?2 OR to_user = ?2)
                     ORDER BY timestamp DESC
                     LIMIT ?3",
                )
                .map_err(|e| SdkError::StorageError(format!("Failed to prepare query: {}", e)))?;

            let messages = stmt
                .query_map(params![app_id, user_id, limit as i64], |row| {
                    Ok(Message {
                        id: row.get(0)?,
                        from_user: row.get(1)?,
                        to_user: row.get(2)?,
                        content: row.get(3)?,
                        timestamp: row.get(4)?,
                        message_type: row.get(5)?,
                        is_read: row.get::<_, i32>(6)? != 0,
                    })
                })
                .map_err(|e| SdkError::StorageError(format!("Failed to query messages: {}", e)))?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|e| {
                    SdkError::StorageError(format!("Failed to collect messages: {}", e))
                })?;

            Ok(messages)
        })
        .await
    }

    #[cfg(feature = "im")]
    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        let device = device.clone();
        self.with_connection(move |conn, app_id| {
            conn.execute(
                "INSERT OR REPLACE INTO device_info (app_id, device_id, user_id, device_name, platform, is_active, last_seen)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    app_id,
                    device.device_id,
                    device.user_id,
                    &device.device_name,
                    &device.platform,
                    if device.is_active { 1 } else { 0 },
                    device.last_seen
                ],
            )
            .map_err(|e| SdkError::StorageError(format!("Failed to store device info: {}", e)))?;
            Ok(())
        })
        .await
    }

    #[cfg(feature = "im")]
    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        self.with_connection(move |conn, app_id| {
            let mut stmt = conn
                .prepare("SELECT device_id, user_id, device_name, platform, is_active, last_seen FROM device_info WHERE app_id = ?1")
                .map_err(|e| SdkError::StorageError(format!("Failed to prepare query: {}", e)))?;

            let result = stmt
                .query_row(params![app_id], |row| {
                    Ok(ClientDeviceInfo {
                        device_id: row.get(0)?,
                        user_id: row.get(1)?,
                        device_name: row.get(2)?,
                        platform: row.get(3)?,
                        is_active: row.get::<_, i32>(4)? != 0,
                        last_seen: row.get(5)?,
                    })
                })
                .optional()
                .map_err(|e| SdkError::StorageError(format!("Failed to load device info: {}", e)))?;

            Ok(result)
        })
        .await
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        let key = key.to_owned();
        let data = data.to_vec();
        self.with_connection(move |conn, app_id| {
            conn.execute(
                "INSERT OR REPLACE INTO session_data (app_id, key, value) VALUES (?1, ?2, ?3)",
                params![app_id, key, data],
            )
            .map_err(|e| SdkError::StorageError(format!("Failed to store session data: {}", e)))?;
            Ok(())
        })
        .await
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let key = key.to_owned();
        self.with_connection(move |conn, app_id| {
            let mut stmt = conn
                .prepare("SELECT value FROM session_data WHERE app_id = ?1 AND key = ?2")
                .map_err(|e| SdkError::StorageError(format!("Failed to prepare query: {}", e)))?;

            let result = stmt
                .query_row(params![app_id, key], |row| row.get::<_, Vec<u8>>(0))
                .optional()
                .map_err(|e| {
                    SdkError::StorageError(format!("Failed to load session data: {}", e))
                })?;

            Ok(result)
        })
        .await
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        let key = key.to_owned();
        self.with_connection(move |conn, app_id| {
            conn.execute(
                "DELETE FROM session_data WHERE app_id = ?1 AND key = ?2",
                params![app_id, key],
            )
            .map_err(|e| SdkError::StorageError(format!("Failed to delete session data: {}", e)))?;
            Ok(())
        })
        .await
    }

    async fn get_stats(&self) -> Result<SdkStorageStats> {
        self.with_connection(move |conn, app_id| {
            let message_count: usize = conn
                .query_row(
                    "SELECT COUNT(*) FROM messages WHERE app_id = ?1",
                    params![app_id],
                    |row| row.get(0),
                )
                .unwrap_or(0);

            let device_info_count: usize = conn
                .query_row(
                    "SELECT COUNT(*) FROM device_info WHERE app_id = ?1",
                    params![app_id],
                    |row| row.get(0),
                )
                .unwrap_or(0);

            let session_data_count: usize = conn
                .query_row(
                    "SELECT COUNT(*) FROM session_data WHERE app_id = ?1",
                    params![app_id],
                    |row| row.get(0),
                )
                .unwrap_or(0);

            Ok(SdkStorageStats {
                message_count,
                device_info_count,
                session_data_count,
                total_size_bytes: None,
            })
        })
        .await
    }

    async fn clear_all(&self) -> Result<()> {
        self.with_connection(move |conn, app_id| {
            conn.execute("DELETE FROM messages WHERE app_id = ?1", params![app_id])
                .map_err(|e| SdkError::StorageError(format!("Failed to clear messages: {}", e)))?;
            conn.execute("DELETE FROM device_info WHERE app_id = ?1", params![app_id])
                .map_err(|e| {
                    SdkError::StorageError(format!("Failed to clear device_info: {}", e))
                })?;
            conn.execute(
                "DELETE FROM session_data WHERE app_id = ?1",
                params![app_id],
            )
            .map_err(|e| SdkError::StorageError(format!("Failed to clear session_data: {}", e)))?;
            conn.execute(
                "DELETE FROM p2p_messages WHERE app_id = ?1",
                params![app_id],
            )
            .map_err(|e| SdkError::StorageError(format!("Failed to clear p2p_messages: {}", e)))?;
            conn.execute(
                "DELETE FROM p2p_conversations WHERE app_id = ?1",
                params![app_id],
            )
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to clear p2p_conversations: {}", e))
            })?;
            conn.execute(
                "DELETE FROM p2p_mailbox_cursors WHERE app_id = ?1",
                params![app_id],
            )
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to clear p2p_mailbox_cursors: {}", e))
            })?;
            Ok(())
        })
        .await
    }
}

#[cfg(feature = "p2p")]
#[async_trait]
impl P2pMessageStore for RusqliteSdkStorage {
    async fn store_p2p_message(&self, record: P2pMessageRecord) -> Result<()> {
        if record.app_id != self.app_id {
            return Err(SdkError::invalid_input(
                "p2p message record app id does not match storage scope",
            ));
        }
        let encrypted_file_refs = serde_json::to_string(&record.encrypted_file_refs)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;
        self.with_connection(move |conn, app_id| {
            conn.execute(
                "INSERT OR REPLACE INTO p2p_messages (
                    app_id, trace_id, conversation_id, peer_type,
                    sender_account_id, sender_device_id, target_account_id, target_device_id,
                    payload_type, route, encrypted_payload, encrypted_file_refs,
                    created_at, received_at, ttl_seconds
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    app_id,
                    record.trace_id,
                    record.conversation_id,
                    Self::encode_peer_type(record.peer_type),
                    record.sender_account_id,
                    record.sender_device_id,
                    record.target_account_id,
                    record.target_device_id,
                    record.payload_type,
                    record.route,
                    record.encrypted_payload,
                    encrypted_file_refs,
                    record.created_at,
                    record.received_at,
                    record.ttl_seconds,
                ],
            )
            .map_err(|e| SdkError::StorageError(format!("Failed to store p2p message: {}", e)))?;
            Ok(())
        })
        .await
    }

    async fn list_p2p_messages_by_conversation(
        &self,
        account_id: i64,
        conversation_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pMessageRecord>> {
        let conversation_id = conversation_id.to_owned();
        self.with_connection(move |conn, app_id| {
            let sql = if limit > 0 {
                "SELECT app_id, conversation_id, peer_type, trace_id,
                        sender_account_id, sender_device_id, target_account_id, target_device_id,
                        payload_type, route, encrypted_payload, encrypted_file_refs,
                        created_at, received_at, ttl_seconds
                 FROM p2p_messages
                 WHERE app_id = ?1 AND conversation_id = ?2
                   AND (sender_account_id = ?3 OR target_account_id = ?3)
                 ORDER BY created_at DESC, trace_id DESC
                 LIMIT ?4"
            } else {
                "SELECT app_id, conversation_id, peer_type, trace_id,
                        sender_account_id, sender_device_id, target_account_id, target_device_id,
                        payload_type, route, encrypted_payload, encrypted_file_refs,
                        created_at, received_at, ttl_seconds
                 FROM p2p_messages
                 WHERE app_id = ?1 AND conversation_id = ?2
                   AND (sender_account_id = ?3 OR target_account_id = ?3)
                 ORDER BY created_at DESC, trace_id DESC"
            };
            let mut stmt = conn.prepare(sql).map_err(|e| {
                SdkError::StorageError(format!("Failed to prepare p2p query: {}", e))
            })?;
            let read_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<P2pMessageRecord> {
                let file_refs_json: String = row.get(11)?;
                let file_refs = serde_json::from_str(&file_refs_json).unwrap_or_default();
                Ok(P2pMessageRecord {
                    app_id: row.get(0)?,
                    conversation_id: row.get(1)?,
                    peer_type: Self::decode_peer_type(row.get(2)?).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            2,
                            rusqlite::types::Type::Integer,
                            Box::new(e),
                        )
                    })?,
                    trace_id: row.get(3)?,
                    sender_account_id: row.get(4)?,
                    sender_device_id: row.get(5)?,
                    target_account_id: row.get(6)?,
                    target_device_id: row.get(7)?,
                    payload_type: row.get(8)?,
                    route: row.get(9)?,
                    encrypted_payload: row.get(10)?,
                    encrypted_file_refs: file_refs,
                    created_at: row.get(12)?,
                    received_at: row.get(13)?,
                    ttl_seconds: row.get(14)?,
                })
            };

            let rows = if limit > 0 {
                stmt.query_map(
                    params![app_id, conversation_id, account_id, limit as i64],
                    read_row,
                )
            } else {
                stmt.query_map(params![app_id, conversation_id, account_id], read_row)
            }
            .map_err(|e| SdkError::StorageError(format!("Failed to query p2p messages: {}", e)))?;

            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|e| {
                    SdkError::StorageError(format!("Failed to collect p2p messages: {}", e))
                })
        })
        .await
    }

    async fn upsert_p2p_conversation(&self, summary: P2pConversationSummary) -> Result<()> {
        if summary.app_id != self.app_id {
            return Err(SdkError::invalid_input(
                "p2p conversation summary app id does not match storage scope",
            ));
        }
        self.with_connection(move |conn, app_id| {
            conn.execute(
                "INSERT INTO p2p_conversations (
                    app_id, account_id, conversation_id, peer_type, peer_account_id,
                    latest_trace_id, latest_created_at, updated_at, unread_count
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(app_id, account_id, conversation_id) DO UPDATE SET
                    peer_type = excluded.peer_type,
                    peer_account_id = excluded.peer_account_id,
                    latest_trace_id = excluded.latest_trace_id,
                    latest_created_at = excluded.latest_created_at,
                    updated_at = excluded.updated_at,
                    unread_count = p2p_conversations.unread_count + excluded.unread_count",
                params![
                    app_id,
                    summary.account_id,
                    summary.conversation_id,
                    Self::encode_peer_type(summary.peer_type),
                    summary.peer_account_id,
                    summary.latest_trace_id,
                    summary.latest_created_at,
                    summary.updated_at,
                    i64::from(summary.unread_count),
                ],
            )
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to upsert p2p conversation: {}", e))
            })?;
            Ok(())
        })
        .await
    }

    async fn list_p2p_conversations(
        &self,
        account_id: i64,
        peer_type: Option<P2pPeerType>,
    ) -> Result<Vec<P2pConversationSummary>> {
        self.with_connection(move |conn, app_id| {
            let sql = if peer_type.is_some() {
                "SELECT app_id, account_id, conversation_id, peer_type, peer_account_id,
                        latest_trace_id, latest_created_at, updated_at, unread_count
                 FROM p2p_conversations
                 WHERE app_id = ?1 AND account_id = ?2 AND peer_type = ?3
                 ORDER BY updated_at DESC, latest_trace_id DESC"
            } else {
                "SELECT app_id, account_id, conversation_id, peer_type, peer_account_id,
                        latest_trace_id, latest_created_at, updated_at, unread_count
                 FROM p2p_conversations
                 WHERE app_id = ?1 AND account_id = ?2
                 ORDER BY updated_at DESC, latest_trace_id DESC"
            };
            let mut stmt = conn.prepare(sql).map_err(|e| {
                SdkError::StorageError(format!("Failed to prepare p2p conversation query: {}", e))
            })?;
            let read_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<P2pConversationSummary> {
                Ok(P2pConversationSummary {
                    app_id: row.get(0)?,
                    account_id: row.get(1)?,
                    conversation_id: row.get(2)?,
                    peer_type: Self::decode_peer_type(row.get(3)?).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            3,
                            rusqlite::types::Type::Integer,
                            Box::new(e),
                        )
                    })?,
                    peer_account_id: row.get(4)?,
                    latest_trace_id: row.get(5)?,
                    latest_created_at: row.get(6)?,
                    updated_at: row.get(7)?,
                    unread_count: row.get::<_, i64>(8)?.max(0) as u32,
                })
            };
            let rows = if let Some(peer_type) = peer_type {
                stmt.query_map(
                    params![app_id, account_id, Self::encode_peer_type(peer_type)],
                    read_row,
                )
            } else {
                stmt.query_map(params![app_id, account_id], read_row)
            }
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to query p2p conversations: {}", e))
            })?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|e| {
                    SdkError::StorageError(format!("Failed to collect p2p conversations: {}", e))
                })
        })
        .await
    }
}

#[cfg(feature = "p2p")]
#[async_trait]
impl P2pMailboxCursorStore for RusqliteSdkStorage {
    async fn upsert_mailbox_cursor(&self, cursor: P2pMailboxCursor) -> Result<()> {
        self.validate_mailbox_cursor(&cursor)?;
        self.with_connection(move |conn, app_id| {
            conn.execute(
                "INSERT OR REPLACE INTO p2p_mailbox_cursors (
                    app_id, account_id, device_id, pulled_count, acked_count, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    app_id,
                    cursor.account_id,
                    cursor.device_id,
                    cursor.pulled_count as i64,
                    cursor.acked_count as i64,
                    cursor.updated_at as i64,
                ],
            )
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to upsert p2p mailbox cursor: {}", e))
            })?;
            Ok(())
        })
        .await
    }

    async fn get_mailbox_cursor(
        &self,
        account_id: i64,
        device_id: i64,
    ) -> Result<Option<P2pMailboxCursor>> {
        self.with_connection(move |conn, app_id| {
            conn.query_row(
                "SELECT app_id, account_id, device_id, pulled_count, acked_count, updated_at
                 FROM p2p_mailbox_cursors
                 WHERE app_id = ?1 AND account_id = ?2 AND device_id = ?3
                 LIMIT 1",
                params![app_id, account_id, device_id],
                |row| {
                    Ok(P2pMailboxCursor {
                        app_id: row.get(0)?,
                        account_id: row.get(1)?,
                        device_id: row.get(2)?,
                        pulled_count: row.get::<_, i64>(3)?.max(0) as u64,
                        acked_count: row.get::<_, i64>(4)?.max(0) as u64,
                        updated_at: row.get::<_, i64>(5)?.max(0) as u64,
                    })
                },
            )
            .optional()
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to read p2p mailbox cursor: {}", e))
            })
        })
        .await
    }
}

#[cfg(feature = "p2p")]
#[async_trait]
impl P2pCallStore for RusqliteSdkStorage {
    async fn upsert_call_state(&self, record: P2pCallStateRecord) -> Result<()> {
        self.validate_call_state_record(&record)?;
        let targets_json = serde_json::to_string(&record.targets).map_err(|e| {
            SdkError::StorageError(format!("Failed to serialize p2p call targets: {}", e))
        })?;
        let state_json = serde_json::to_string(&record.state).map_err(|e| {
            SdkError::StorageError(format!("Failed to serialize p2p call state: {}", e))
        })?;
        self.with_connection(move |conn, app_id| {
            conn.execute(
                "INSERT OR REPLACE INTO p2p_call_states (
                    app_id, call_id, state, targets_json, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    app_id,
                    record.call_id,
                    state_json,
                    targets_json,
                    record.updated_at as i64,
                ],
            )
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to upsert p2p call state: {}", e))
            })?;
            Ok(())
        })
        .await
    }

    async fn get_call_state(&self, call_id: &str) -> Result<Option<P2pCallStateRecord>> {
        let call_id = call_id.to_owned();
        self.with_connection(move |conn, app_id| {
            conn.query_row(
                "SELECT app_id, call_id, state, targets_json, updated_at
                 FROM p2p_call_states
                 WHERE app_id = ?1 AND call_id = ?2
                 LIMIT 1",
                params![app_id, call_id],
                |row| {
                    let state_json: String = row.get(2)?;
                    let targets_json: String = row.get(3)?;
                    let state: P2pCallState = serde_json::from_str(&state_json).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            2,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    })?;
                    let targets = serde_json::from_str(&targets_json).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            3,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    })?;
                    Ok(P2pCallStateRecord {
                        app_id: row.get(0)?,
                        call_id: row.get(1)?,
                        state,
                        targets,
                        updated_at: row.get::<_, i64>(4)?.max(0) as u64,
                    })
                },
            )
            .optional()
            .map_err(|e| SdkError::StorageError(format!("Failed to read p2p call state: {}", e)))
        })
        .await
    }

    async fn store_call_signal(&self, record: P2pCallSignalRecord) -> Result<()> {
        self.validate_call_signal_record(&record)?;
        let signal_type_json = serde_json::to_string(&record.signal_type).map_err(|e| {
            SdkError::StorageError(format!("Failed to serialize p2p call signal type: {}", e))
        })?;
        self.with_connection(move |conn, app_id| {
            conn.execute(
                "INSERT OR REPLACE INTO p2p_call_signals (
                    app_id, call_id, sender_account_id, sender_device_id,
                    target_account_id, target_device_id, signal_type,
                    encrypted_signal, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    app_id,
                    record.call_id,
                    record.sender_account_id,
                    record.sender_device_id,
                    record.target_account_id,
                    record.target_device_id,
                    signal_type_json,
                    record.encrypted_signal,
                    record.created_at as i64,
                ],
            )
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to store p2p call signal: {}", e))
            })?;
            Ok(())
        })
        .await
    }

    async fn list_call_signals(
        &self,
        call_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pCallSignalRecord>> {
        let call_id = call_id.to_owned();
        self.with_connection(move |conn, app_id| {
            let sql = if limit > 0 {
                "SELECT app_id, call_id, sender_account_id, sender_device_id,
                        target_account_id, target_device_id, signal_type,
                        encrypted_signal, created_at
                 FROM p2p_call_signals
                 WHERE app_id = ?1 AND call_id = ?2
                 ORDER BY created_at ASC, sender_account_id ASC, sender_device_id ASC
                 LIMIT ?3"
            } else {
                "SELECT app_id, call_id, sender_account_id, sender_device_id,
                        target_account_id, target_device_id, signal_type,
                        encrypted_signal, created_at
                 FROM p2p_call_signals
                 WHERE app_id = ?1 AND call_id = ?2
                 ORDER BY created_at ASC, sender_account_id ASC, sender_device_id ASC"
            };
            let mut stmt = conn.prepare(sql).map_err(|e| {
                SdkError::StorageError(format!("Failed to prepare p2p call signal query: {}", e))
            })?;
            let read_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<P2pCallSignalRecord> {
                let signal_type_json: String = row.get(6)?;
                let signal_type: P2pCallSignalType = serde_json::from_str(&signal_type_json)
                    .map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            6,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    })?;
                Ok(P2pCallSignalRecord {
                    app_id: row.get(0)?,
                    call_id: row.get(1)?,
                    sender_account_id: row.get(2)?,
                    sender_device_id: row.get(3)?,
                    target_account_id: row.get(4)?,
                    target_device_id: row.get(5)?,
                    signal_type,
                    encrypted_signal: row.get(7)?,
                    created_at: row.get::<_, i64>(8)?.max(0) as u64,
                })
            };
            let rows = if limit > 0 {
                stmt.query_map(params![app_id, call_id, limit as i64], read_row)
            } else {
                stmt.query_map(params![app_id, call_id], read_row)
            }
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to query p2p call signals: {}", e))
            })?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|e| {
                    SdkError::StorageError(format!("Failed to collect p2p call signals: {}", e))
                })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "im")]
    use rusqlite::Connection;
    use tempfile::tempdir;

    /// A held SQLite write lock must leave a current-thread executor available.
    #[tokio::test]
    async fn should_yield_while_session_write_waits_for_sqlite_lock() {
        // given
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("contended.db");
        let storage = RusqliteSdkStorage::new(db_path.to_str().unwrap())
            .await
            .unwrap();
        let holder = Connection::open(&db_path).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (release, wait) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            // A timeout also releases the old implementation's synchronous write in RED.
            let _ = wait.recv_timeout(std::time::Duration::from_secs(1));
            holder.execute_batch("ROLLBACK").unwrap();
        });

        // when
        let mut write = std::pin::pin!(storage.store_session_data("state", b"persisted"));
        tokio::select! {
            biased;
            result = &mut write => panic!("SQLite write returned before the executor could yield: {result:?}"),
            _ = tokio::task::yield_now() => release.send(()).unwrap(),
        }

        // then
        write.await.unwrap();
        holder.join().unwrap();
        assert_eq!(
            storage.load_session_data("state").await.unwrap().as_deref(),
            Some(b"persisted".as_slice())
        );
    }

    #[cfg(feature = "im")]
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

    #[cfg(feature = "im")]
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

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_rusqlite_store_and_load_messages() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let storage = RusqliteSdkStorage::new(db_path.to_str().unwrap())
            .await
            .unwrap();

        let msg1 = create_test_message(1, 100, 200);
        let msg2 = create_test_message(2, 100, 300);

        storage.store_message(&msg1).await.unwrap();
        storage.store_message(&msg2).await.unwrap();

        let messages = storage.load_messages(100, 10).await.unwrap();
        assert_eq!(messages.len(), 2);
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_rusqlite_device_info() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let storage = RusqliteSdkStorage::new(db_path.to_str().unwrap())
            .await
            .unwrap();

        let device = create_test_device();
        storage.store_device_info(&device).await.unwrap();

        let loaded = storage.load_device_info().await.unwrap();
        assert!(loaded.is_some());
        assert_eq!(loaded.unwrap().device_id, 123);
    }

    #[tokio::test]
    async fn test_rusqlite_session_data() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let storage = RusqliteSdkStorage::new(db_path.to_str().unwrap())
            .await
            .unwrap();

        let data = b"test session data";
        storage.store_session_data("key1", data).await.unwrap();

        let loaded = storage.load_session_data("key1").await.unwrap();
        assert!(loaded.is_some());
        assert_eq!(loaded.unwrap(), data);

        storage.delete_session_data("key1").await.unwrap();
        let deleted = storage.load_session_data("key1").await.unwrap();
        assert!(deleted.is_none());
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_rusqlite_clear_all() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let storage = RusqliteSdkStorage::new(db_path.to_str().unwrap())
            .await
            .unwrap();

        let msg = create_test_message(1, 100, 200);
        storage.store_message(&msg).await.unwrap();
        storage.store_session_data("key1", b"data").await.unwrap();

        storage.clear_all().await.unwrap();

        let stats = storage.get_stats().await.unwrap();
        assert_eq!(stats.message_count, 0);
        assert_eq!(stats.session_data_count, 0);
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_rusqlite_app_id_isolation_same_db() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_app_isolation.db");

        let storage_app1 = RusqliteSdkStorage::new_with_app_id(db_path.to_str().unwrap(), 1)
            .await
            .unwrap();
        let storage_app2 = RusqliteSdkStorage::new_with_app_id(db_path.to_str().unwrap(), 2)
            .await
            .unwrap();

        let mut message1 = create_test_message(1, 100, 200);
        message1.content = "app1-message".to_string();
        let mut message2 = create_test_message(1, 100, 200);
        message2.content = "app2-message".to_string();

        storage_app1.store_message(&message1).await.unwrap();
        storage_app2.store_message(&message2).await.unwrap();

        storage_app1
            .store_session_data("shared_key", b"app1")
            .await
            .unwrap();
        storage_app2
            .store_session_data("shared_key", b"app2")
            .await
            .unwrap();

        let loaded1 = storage_app1.load_messages(100, 10).await.unwrap();
        let loaded2 = storage_app2.load_messages(100, 10).await.unwrap();
        assert_eq!(loaded1.len(), 1);
        assert_eq!(loaded2.len(), 1);
        assert_eq!(loaded1[0].content, "app1-message");
        assert_eq!(loaded2[0].content, "app2-message");

        assert_eq!(
            storage_app1.load_session_data("shared_key").await.unwrap(),
            Some(b"app1".to_vec())
        );
        assert_eq!(
            storage_app2.load_session_data("shared_key").await.unwrap(),
            Some(b"app2".to_vec())
        );

        storage_app1.clear_all().await.unwrap();
        assert!(storage_app1
            .load_messages(100, 10)
            .await
            .unwrap()
            .is_empty());
        assert!(storage_app1
            .load_session_data("shared_key")
            .await
            .unwrap()
            .is_none());

        let remaining_app2 = storage_app2.load_messages(100, 10).await.unwrap();
        assert_eq!(remaining_app2.len(), 1);
        assert_eq!(remaining_app2[0].content, "app2-message");
        assert_eq!(
            storage_app2.load_session_data("shared_key").await.unwrap(),
            Some(b"app2".to_vec())
        );
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_rusqlite_migrates_legacy_schema_to_app_id() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_legacy_schema.db");

        {
            let legacy = Connection::open(&db_path).unwrap();
            legacy
                .execute_batch(
                    "CREATE TABLE messages (
                        id INTEGER PRIMARY KEY,
                        from_user INTEGER NOT NULL,
                        to_user INTEGER NOT NULL,
                        content TEXT NOT NULL,
                        timestamp INTEGER NOT NULL,
                        message_type INTEGER,
                        is_read INTEGER DEFAULT 0
                     );
                     CREATE TABLE device_info (
                        device_id INTEGER PRIMARY KEY,
                        user_id INTEGER,
                        device_name TEXT,
                        platform TEXT,
                        is_active INTEGER DEFAULT 1,
                        last_seen INTEGER
                     );
                     CREATE TABLE session_data (
                        key TEXT PRIMARY KEY,
                        value BLOB NOT NULL
                     );
                     CREATE TABLE sdk_storage_schema_version (
                        version INTEGER PRIMARY KEY
                     );
                     INSERT INTO sdk_storage_schema_version (version) VALUES (1);",
                )
                .unwrap();

            legacy
                .execute(
                    "INSERT INTO messages (id, from_user, to_user, content, timestamp, message_type, is_read)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![1i64, 100i64, 200i64, "legacy-msg", 1234i64, 0i32, 0i64],
                )
                .unwrap();
        }

        let storage_app0 = RusqliteSdkStorage::new_with_app_id(db_path.to_str().unwrap(), 0)
            .await
            .unwrap();
        let loaded = storage_app0.load_messages(100, 10).await.unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].content, "legacy-msg");

        let storage_app1 = RusqliteSdkStorage::new_with_app_id(db_path.to_str().unwrap(), 1)
            .await
            .unwrap();
        assert!(storage_app1
            .load_messages(100, 10)
            .await
            .unwrap()
            .is_empty());

        let verify = Connection::open(&db_path).unwrap();
        let mut stmt = verify.prepare("PRAGMA table_info(messages)").unwrap();
        let names: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert!(names.iter().any(|name| name == "app_id"));

        let version: i64 = verify
            .query_row(
                "SELECT MAX(version) FROM sdk_storage_schema_version",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, SDK_STORAGE_SCHEMA_VERSION);

        let pragma_user_version: i64 = verify
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(pragma_user_version, SDK_STORAGE_SCHEMA_VERSION);
    }
}
