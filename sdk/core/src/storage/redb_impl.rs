//! Redb storage implementation for Native platforms (simplified)

use super::traits::{SdkStorage, SdkStorageStats};
use crate::errors::{Result, SdkError};
#[cfg(feature = "im")]
use crate::messaging_client::{ClientDeviceInfo, Message};
#[cfg(feature = "p2p")]
use crate::p2p::storage::{P2pCallStore, P2pMailboxCursorStore, P2pMessageStore};
#[cfg(feature = "p2p")]
use crate::p2p::{
    P2pCallSignalRecord, P2pCallStateRecord, P2pConversationSummary, P2pMailboxCursor,
    P2pMessageRecord, P2pPeerType,
};
use async_trait::async_trait;
use redb::{Database, ReadableTable, TableDefinition};
use std::sync::Arc;

const MESSAGES_TABLE: TableDefinition<u128, &[u8]> = TableDefinition::new("messages");
const DEVICE_INFO_TABLE: TableDefinition<i64, &[u8]> = TableDefinition::new("device_info");
const SESSION_DATA_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("session_data");
const P2P_MESSAGES_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("p2p_messages");
const P2P_CONVERSATIONS_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("p2p_conversations");
const P2P_MAILBOX_CURSORS_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("p2p_mailbox_cursors");
const P2P_CALL_STATES_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("p2p_call_states");
const P2P_CALL_SIGNALS_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("p2p_call_signals");
const STORAGE_META_TABLE: TableDefinition<&str, u64> = TableDefinition::new("sdk_storage_meta");
const STORAGE_SCHEMA_VERSION_KEY: &str = "schema_version";
const STORAGE_SCHEMA_VERSION: u64 = 4;

pub struct RedbSdkStorage {
    app_id: i64,
    db: Arc<Database>,
}

impl RedbSdkStorage {
    pub fn new(path: &str) -> Result<Self> {
        Self::new_with_app_id(path, 0)
    }

    pub fn new_with_app_id(path: &str, app_id: i64) -> Result<Self> {
        let normalized_app_id = app_id.max(0);
        let db = Database::create(path)
            .map_err(|e| SdkError::StorageError(format!("Failed to create database: {}", e)))?;

        Self::run_migrations(&db)?;

        Ok(Self {
            app_id: normalized_app_id,
            db: Arc::new(db),
        })
    }

    const I64_SIGN_MASK: u64 = 1 << 63;

    fn encode_i64(value: i64) -> u64 {
        (value as u64) ^ Self::I64_SIGN_MASK
    }

    #[cfg(feature = "im")]
    fn scoped_message_key(&self, message_id: i64) -> u128 {
        ((Self::encode_i64(self.app_id) as u128) << 64) | (Self::encode_i64(message_id) as u128)
    }

    fn scoped_session_key(&self, key: &str) -> String {
        format!("{}:{}", self.app_id, key)
    }

    fn session_key_prefix(&self) -> String {
        format!("{}:", self.app_id)
    }

    #[cfg(feature = "p2p")]
    fn p2p_message_key(&self, trace_id: &str) -> String {
        format!("{}:{}", self.app_id, trace_id)
    }

    fn p2p_message_key_prefix(&self) -> String {
        format!("{}:", self.app_id)
    }

    #[cfg(feature = "p2p")]
    fn p2p_conversation_key(&self, account_id: i64, conversation_id: &str) -> String {
        format!("{}:{}:{}", self.app_id, account_id, conversation_id)
    }

    #[cfg(feature = "p2p")]
    fn p2p_conversation_key_prefix(&self, account_id: i64) -> String {
        format!("{}:{}:", self.app_id, account_id)
    }

    #[cfg(feature = "p2p")]
    fn p2p_mailbox_cursor_key(&self, account_id: i64, device_id: i64) -> String {
        format!("{}:{}:{}", self.app_id, account_id, device_id)
    }

    fn p2p_mailbox_cursor_key_prefix(&self) -> String {
        format!("{}:", self.app_id)
    }

    #[cfg(feature = "p2p")]
    fn p2p_call_state_key(&self, call_id: &str) -> String {
        format!("{}:{}", self.app_id, call_id)
    }

    #[cfg(feature = "p2p")]
    #[cfg(feature = "p2p")]
    fn p2p_call_signal_key(&self, signal: &P2pCallSignalRecord) -> String {
        format!(
            "{}:{}:{}:{}:{}",
            self.app_id,
            signal.call_id,
            signal.created_at,
            signal.sender_account_id,
            signal.sender_device_id
        )
    }

    #[cfg(feature = "p2p")]
    fn p2p_call_signal_key_prefix(&self, call_id: &str) -> String {
        format!("{}:{}:", self.app_id, call_id)
    }

    fn p2p_call_key_prefix(&self) -> String {
        format!("{}:", self.app_id)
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
        Ok(())
    }

    #[cfg(feature = "p2p")]
    fn validate_call_state_record(&self, record: &P2pCallStateRecord) -> Result<()> {
        if record.app_id != self.app_id || record.call_id.trim().is_empty() {
            return Err(SdkError::invalid_input(
                "p2p call state app scope or call id is invalid",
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
        Ok(())
    }

    fn run_migrations(db: &Database) -> Result<()> {
        let write_txn = db
            .begin_write()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin transaction: {}", e)))?;

        write_txn
            .open_table(MESSAGES_TABLE)
            .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;
        write_txn
            .open_table(DEVICE_INFO_TABLE)
            .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;
        write_txn
            .open_table(SESSION_DATA_TABLE)
            .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;
        write_txn.open_table(P2P_MESSAGES_TABLE).map_err(|e| {
            SdkError::StorageError(format!("Failed to open p2p message table: {}", e))
        })?;
        write_txn.open_table(P2P_CONVERSATIONS_TABLE).map_err(|e| {
            SdkError::StorageError(format!("Failed to open p2p conversation table: {}", e))
        })?;
        write_txn
            .open_table(P2P_MAILBOX_CURSORS_TABLE)
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to open p2p mailbox cursor table: {}", e))
            })?;
        write_txn.open_table(P2P_CALL_STATES_TABLE).map_err(|e| {
            SdkError::StorageError(format!("Failed to open p2p call state table: {}", e))
        })?;
        write_txn.open_table(P2P_CALL_SIGNALS_TABLE).map_err(|e| {
            SdkError::StorageError(format!("Failed to open p2p call signal table: {}", e))
        })?;

        let current_version = {
            let meta = write_txn
                .open_table(STORAGE_META_TABLE)
                .map_err(|e| SdkError::StorageError(format!("Failed to open meta table: {}", e)))?;
            let value = meta
                .get(STORAGE_SCHEMA_VERSION_KEY)
                .map_err(|e| {
                    SdkError::StorageError(format!("Failed to read schema version: {}", e))
                })?
                .map(|v| v.value())
                .unwrap_or(0);
            value
        };

        if current_version < STORAGE_SCHEMA_VERSION {
            let mut meta = write_txn
                .open_table(STORAGE_META_TABLE)
                .map_err(|e| SdkError::StorageError(format!("Failed to open meta table: {}", e)))?;
            meta.insert(STORAGE_SCHEMA_VERSION_KEY, STORAGE_SCHEMA_VERSION)
                .map_err(|e| {
                    SdkError::StorageError(format!("Failed to write schema version: {}", e))
                })?;
        }

        write_txn
            .commit()
            .map_err(|e| SdkError::StorageError(format!("Failed to commit: {}", e)))?;
        Ok(())
    }
}

#[async_trait]
impl SdkStorage for RedbSdkStorage {
    fn app_id(&self) -> i64 {
        self.app_id
    }

    #[cfg(feature = "im")]
    async fn store_message(&self, message: &Message) -> Result<()> {
        let data = serde_json::to_vec(message)
            .map_err(|e| SdkError::StorageError(format!("Serialization failed: {}", e)))?;

        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin write: {}", e)))?;

        {
            let mut table = write_txn
                .open_table(MESSAGES_TABLE)
                .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;
            table
                .insert(self.scoped_message_key(message.id), data.as_slice())
                .map_err(|e| SdkError::StorageError(format!("Failed to insert: {}", e)))?;
        }

        write_txn
            .commit()
            .map_err(|e| SdkError::StorageError(format!("Failed to commit: {}", e)))?;

        Ok(())
    }

    #[cfg(feature = "im")]
    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin read: {}", e)))?;

        let table = read_txn
            .open_table(MESSAGES_TABLE)
            .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;

        let mut messages = Vec::new();
        let iter = table
            .iter()
            .map_err(|e| SdkError::StorageError(format!("Failed to iterate: {}", e)))?;

        for item in iter {
            let (key, value) =
                item.map_err(|e| SdkError::StorageError(format!("Failed to read: {}", e)))?;
            if ((key.value() >> 64) as u64) != Self::encode_i64(self.app_id) {
                continue;
            }
            let message: Message = serde_json::from_slice(value.value())
                .map_err(|e| SdkError::StorageError(format!("Deserialization failed: {}", e)))?;

            if message.from_user == user_id || message.to_user == user_id {
                messages.push(message);
            }
        }

        messages.sort_by_key(|message| std::cmp::Reverse(message.timestamp));
        messages.truncate(limit);

        Ok(messages)
    }

    #[cfg(feature = "im")]
    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        let data = serde_json::to_vec(device)
            .map_err(|e| SdkError::StorageError(format!("Serialization failed: {}", e)))?;

        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin write: {}", e)))?;

        {
            let mut table = write_txn
                .open_table(DEVICE_INFO_TABLE)
                .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;
            table
                .insert(self.app_id, data.as_slice())
                .map_err(|e| SdkError::StorageError(format!("Failed to insert: {}", e)))?;
        }

        write_txn
            .commit()
            .map_err(|e| SdkError::StorageError(format!("Failed to commit: {}", e)))?;

        Ok(())
    }

    #[cfg(feature = "im")]
    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin read: {}", e)))?;

        let table = read_txn
            .open_table(DEVICE_INFO_TABLE)
            .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;

        let device = match table.get(self.app_id) {
            Ok(Some(value)) => {
                let device: ClientDeviceInfo =
                    serde_json::from_slice(value.value()).map_err(|e| {
                        SdkError::StorageError(format!("Deserialization failed: {}", e))
                    })?;
                Ok(Some(device))
            }
            Ok(None) => Ok(None),
            Err(e) => Err(SdkError::StorageError(format!("Failed to get: {}", e))),
        }?;

        Ok(device)
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        let scoped_key = self.scoped_session_key(key);
        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin write: {}", e)))?;

        {
            let mut table = write_txn
                .open_table(SESSION_DATA_TABLE)
                .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;
            table
                .insert(scoped_key.as_str(), data)
                .map_err(|e| SdkError::StorageError(format!("Failed to insert: {}", e)))?;
        }

        write_txn
            .commit()
            .map_err(|e| SdkError::StorageError(format!("Failed to commit: {}", e)))?;

        Ok(())
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let scoped_key = self.scoped_session_key(key);
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin read: {}", e)))?;

        let table = read_txn
            .open_table(SESSION_DATA_TABLE)
            .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;

        let value = match table.get(scoped_key.as_str()) {
            Ok(Some(value)) => Ok(Some(value.value().to_vec())),
            Ok(None) => Ok(None),
            Err(e) => Err(SdkError::StorageError(format!("Failed to get: {}", e))),
        }?;

        Ok(value)
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        let scoped_key = self.scoped_session_key(key);
        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin write: {}", e)))?;

        {
            let mut table = write_txn
                .open_table(SESSION_DATA_TABLE)
                .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;
            table
                .remove(scoped_key.as_str())
                .map_err(|e| SdkError::StorageError(format!("Failed to remove: {}", e)))?;
        }

        write_txn
            .commit()
            .map_err(|e| SdkError::StorageError(format!("Failed to commit: {}", e)))?;

        Ok(())
    }

    async fn get_stats(&self) -> Result<SdkStorageStats> {
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin read: {}", e)))?;

        let messages_table = read_txn
            .open_table(MESSAGES_TABLE)
            .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;
        let device_info_table = read_txn
            .open_table(DEVICE_INFO_TABLE)
            .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;
        let session_data_table = read_txn
            .open_table(SESSION_DATA_TABLE)
            .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;

        let message_count = messages_table
            .iter()
            .map_err(|e| SdkError::StorageError(format!("Failed to iterate: {}", e)))?
            .filter_map(|item| item.ok().map(|(k, _)| k.value()))
            .filter(|key| ((*key >> 64) as u64) == Self::encode_i64(self.app_id))
            .count();

        let device_info_count = usize::from(
            device_info_table
                .get(self.app_id)
                .map_err(|e| SdkError::StorageError(format!("Failed to get device: {}", e)))?
                .is_some(),
        );

        let key_prefix = self.session_key_prefix();
        let session_data_count = session_data_table
            .iter()
            .map_err(|e| SdkError::StorageError(format!("Failed to iterate: {}", e)))?
            .filter_map(|item| item.ok().map(|(k, _)| k.value().to_string()))
            .filter(|key| key.starts_with(&key_prefix))
            .count();

        Ok(SdkStorageStats {
            message_count,
            device_info_count,
            session_data_count,
            total_size_bytes: None,
        })
    }

    async fn clear_all(&self) -> Result<()> {
        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin write: {}", e)))?;

        {
            let mut messages_table = write_txn
                .open_table(MESSAGES_TABLE)
                .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;
            let mut device_info_table = write_txn
                .open_table(DEVICE_INFO_TABLE)
                .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;
            let mut session_data_table = write_txn
                .open_table(SESSION_DATA_TABLE)
                .map_err(|e| SdkError::StorageError(format!("Failed to open table: {}", e)))?;
            let mut p2p_messages_table = write_txn.open_table(P2P_MESSAGES_TABLE).map_err(|e| {
                SdkError::StorageError(format!("Failed to open p2p message table: {}", e))
            })?;
            let mut p2p_conversations_table =
                write_txn.open_table(P2P_CONVERSATIONS_TABLE).map_err(|e| {
                    SdkError::StorageError(format!("Failed to open p2p conversation table: {}", e))
                })?;
            let mut p2p_mailbox_cursors_table = write_txn
                .open_table(P2P_MAILBOX_CURSORS_TABLE)
                .map_err(|e| {
                    SdkError::StorageError(format!(
                        "Failed to open p2p mailbox cursor table: {}",
                        e
                    ))
                })?;
            let mut p2p_call_states_table =
                write_txn.open_table(P2P_CALL_STATES_TABLE).map_err(|e| {
                    SdkError::StorageError(format!("Failed to open p2p call state table: {}", e))
                })?;
            let mut p2p_call_signals_table =
                write_txn.open_table(P2P_CALL_SIGNALS_TABLE).map_err(|e| {
                    SdkError::StorageError(format!("Failed to open p2p call signal table: {}", e))
                })?;

            // Collect keys first to avoid borrow issues
            let message_keys: Vec<u128> = messages_table
                .iter()
                .map_err(|e| SdkError::StorageError(format!("Failed to iterate: {}", e)))?
                .filter_map(|item| item.ok().map(|(k, _)| k.value()))
                .filter(|key| ((*key >> 64) as u64) == Self::encode_i64(self.app_id))
                .collect();

            for key in message_keys {
                messages_table.remove(key).ok();
            }

            device_info_table.remove(self.app_id).ok();

            let session_keys: Vec<String> = session_data_table
                .iter()
                .map_err(|e| SdkError::StorageError(format!("Failed to iterate: {}", e)))?
                .filter_map(|item| item.ok().map(|(k, _)| k.value().to_string()))
                .filter(|key| key.starts_with(&self.session_key_prefix()))
                .collect();

            for key in session_keys {
                session_data_table.remove(key.as_str()).ok();
            }

            let p2p_message_prefix = self.p2p_message_key_prefix();
            let p2p_message_keys: Vec<String> = p2p_messages_table
                .iter()
                .map_err(|e| {
                    SdkError::StorageError(format!("Failed to iterate p2p messages: {}", e))
                })?
                .filter_map(|item| item.ok().map(|(k, _)| k.value().to_string()))
                .filter(|key| key.starts_with(&p2p_message_prefix))
                .collect();
            for key in p2p_message_keys {
                p2p_messages_table.remove(key.as_str()).ok();
            }

            let p2p_conversation_prefix = format!("{}:", self.app_id);
            let p2p_conversation_keys: Vec<String> = p2p_conversations_table
                .iter()
                .map_err(|e| {
                    SdkError::StorageError(format!("Failed to iterate p2p conversations: {}", e))
                })?
                .filter_map(|item| item.ok().map(|(k, _)| k.value().to_string()))
                .filter(|key| key.starts_with(&p2p_conversation_prefix))
                .collect();
            for key in p2p_conversation_keys {
                p2p_conversations_table.remove(key.as_str()).ok();
            }

            let p2p_mailbox_cursor_prefix = self.p2p_mailbox_cursor_key_prefix();
            let p2p_mailbox_cursor_keys: Vec<String> = p2p_mailbox_cursors_table
                .iter()
                .map_err(|e| {
                    SdkError::StorageError(format!("Failed to iterate p2p mailbox cursors: {}", e))
                })?
                .filter_map(|item| item.ok().map(|(k, _)| k.value().to_string()))
                .filter(|key| key.starts_with(&p2p_mailbox_cursor_prefix))
                .collect();
            for key in p2p_mailbox_cursor_keys {
                p2p_mailbox_cursors_table.remove(key.as_str()).ok();
            }

            let p2p_call_prefix = self.p2p_call_key_prefix();
            let p2p_call_state_keys: Vec<String> = p2p_call_states_table
                .iter()
                .map_err(|e| {
                    SdkError::StorageError(format!("Failed to iterate p2p call states: {}", e))
                })?
                .filter_map(|item| item.ok().map(|(k, _)| k.value().to_string()))
                .filter(|key| key.starts_with(&p2p_call_prefix))
                .collect();
            for key in p2p_call_state_keys {
                p2p_call_states_table.remove(key.as_str()).ok();
            }

            let p2p_call_signal_keys: Vec<String> = p2p_call_signals_table
                .iter()
                .map_err(|e| {
                    SdkError::StorageError(format!("Failed to iterate p2p call signals: {}", e))
                })?
                .filter_map(|item| item.ok().map(|(k, _)| k.value().to_string()))
                .filter(|key| key.starts_with(&p2p_call_prefix))
                .collect();
            for key in p2p_call_signal_keys {
                p2p_call_signals_table.remove(key.as_str()).ok();
            }
        }

        write_txn
            .commit()
            .map_err(|e| SdkError::StorageError(format!("Failed to commit: {}", e)))?;

        Ok(())
    }
}

#[cfg(feature = "p2p")]
#[async_trait]
impl P2pMessageStore for RedbSdkStorage {
    async fn store_p2p_message(&self, record: P2pMessageRecord) -> Result<()> {
        if record.app_id != self.app_id {
            return Err(SdkError::invalid_input(
                "p2p message record app id does not match storage scope",
            ));
        }
        let key = self.p2p_message_key(&record.trace_id);
        let data = serde_json::to_vec(&record)
            .map_err(|e| SdkError::StorageError(format!("Serialization failed: {}", e)))?;
        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin write: {}", e)))?;
        {
            let mut table = write_txn.open_table(P2P_MESSAGES_TABLE).map_err(|e| {
                SdkError::StorageError(format!("Failed to open p2p message table: {}", e))
            })?;
            table.insert(key.as_str(), data.as_slice()).map_err(|e| {
                SdkError::StorageError(format!("Failed to insert p2p message: {}", e))
            })?;
        }
        write_txn
            .commit()
            .map_err(|e| SdkError::StorageError(format!("Failed to commit: {}", e)))?;
        Ok(())
    }

    async fn list_p2p_messages_by_conversation(
        &self,
        account_id: i64,
        conversation_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pMessageRecord>> {
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin read: {}", e)))?;
        let table = read_txn.open_table(P2P_MESSAGES_TABLE).map_err(|e| {
            SdkError::StorageError(format!("Failed to open p2p message table: {}", e))
        })?;
        let prefix = self.p2p_message_key_prefix();
        let mut messages = Vec::new();
        for item in table
            .iter()
            .map_err(|e| SdkError::StorageError(format!("Failed to iterate p2p messages: {}", e)))?
        {
            let (key, value) = item.map_err(|e| {
                SdkError::StorageError(format!("Failed to read p2p message: {}", e))
            })?;
            if !key.value().starts_with(&prefix) {
                continue;
            }
            let record: P2pMessageRecord = serde_json::from_slice(value.value())
                .map_err(|e| SdkError::StorageError(format!("Deserialization failed: {}", e)))?;
            if record.app_id == self.app_id
                && record.conversation_id == conversation_id
                && (record.sender_account_id == account_id
                    || record.target_account_id == account_id)
            {
                messages.push(record);
            }
        }
        messages.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.trace_id.cmp(&left.trace_id))
        });
        if limit > 0 {
            messages.truncate(limit);
        }
        Ok(messages)
    }

    async fn upsert_p2p_conversation(&self, summary: P2pConversationSummary) -> Result<()> {
        if summary.app_id != self.app_id {
            return Err(SdkError::invalid_input(
                "p2p conversation summary app id does not match storage scope",
            ));
        }
        let key = self.p2p_conversation_key(summary.account_id, &summary.conversation_id);
        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin write: {}", e)))?;
        {
            let mut table = write_txn.open_table(P2P_CONVERSATIONS_TABLE).map_err(|e| {
                SdkError::StorageError(format!("Failed to open p2p conversation table: {}", e))
            })?;
            let next = match table.get(key.as_str()).map_err(|e| {
                SdkError::StorageError(format!("Failed to read p2p conversation: {}", e))
            })? {
                Some(existing) => {
                    let previous: P2pConversationSummary = serde_json::from_slice(existing.value())
                        .map_err(|e| {
                            SdkError::StorageError(format!("Deserialization failed: {}", e))
                        })?;
                    P2pConversationSummary {
                        unread_count: previous.unread_count.saturating_add(summary.unread_count),
                        ..summary
                    }
                }
                None => summary,
            };
            let data = serde_json::to_vec(&next)
                .map_err(|e| SdkError::StorageError(format!("Serialization failed: {}", e)))?;
            table.insert(key.as_str(), data.as_slice()).map_err(|e| {
                SdkError::StorageError(format!("Failed to insert p2p conversation: {}", e))
            })?;
        }
        write_txn
            .commit()
            .map_err(|e| SdkError::StorageError(format!("Failed to commit: {}", e)))?;
        Ok(())
    }

    async fn list_p2p_conversations(
        &self,
        account_id: i64,
        peer_type: Option<P2pPeerType>,
    ) -> Result<Vec<P2pConversationSummary>> {
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin read: {}", e)))?;
        let table = read_txn.open_table(P2P_CONVERSATIONS_TABLE).map_err(|e| {
            SdkError::StorageError(format!("Failed to open p2p conversation table: {}", e))
        })?;
        let prefix = self.p2p_conversation_key_prefix(account_id);
        let mut conversations = Vec::new();
        for item in table.iter().map_err(|e| {
            SdkError::StorageError(format!("Failed to iterate p2p conversations: {}", e))
        })? {
            let (key, value) = item.map_err(|e| {
                SdkError::StorageError(format!("Failed to read p2p conversation: {}", e))
            })?;
            if !key.value().starts_with(&prefix) {
                continue;
            }
            let summary: P2pConversationSummary = serde_json::from_slice(value.value())
                .map_err(|e| SdkError::StorageError(format!("Deserialization failed: {}", e)))?;
            if summary.app_id == self.app_id
                && summary.account_id == account_id
                && peer_type
                    .map(|expected| summary.peer_type == expected)
                    .unwrap_or(true)
            {
                conversations.push(summary);
            }
        }
        conversations.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.latest_trace_id.cmp(&left.latest_trace_id))
        });
        Ok(conversations)
    }
}

#[cfg(feature = "p2p")]
#[async_trait]
impl P2pMailboxCursorStore for RedbSdkStorage {
    async fn upsert_mailbox_cursor(&self, cursor: P2pMailboxCursor) -> Result<()> {
        self.validate_mailbox_cursor(&cursor)?;
        let key = self.p2p_mailbox_cursor_key(cursor.account_id, cursor.device_id);
        let data = serde_json::to_vec(&cursor)
            .map_err(|e| SdkError::StorageError(format!("Serialization failed: {}", e)))?;
        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin write: {}", e)))?;
        {
            let mut table = write_txn
                .open_table(P2P_MAILBOX_CURSORS_TABLE)
                .map_err(|e| {
                    SdkError::StorageError(format!(
                        "Failed to open p2p mailbox cursor table: {}",
                        e
                    ))
                })?;
            table.insert(key.as_str(), data.as_slice()).map_err(|e| {
                SdkError::StorageError(format!("Failed to insert p2p mailbox cursor: {}", e))
            })?;
        }
        write_txn
            .commit()
            .map_err(|e| SdkError::StorageError(format!("Failed to commit: {}", e)))?;
        Ok(())
    }

    async fn get_mailbox_cursor(
        &self,
        account_id: i64,
        device_id: i64,
    ) -> Result<Option<P2pMailboxCursor>> {
        let key = self.p2p_mailbox_cursor_key(account_id, device_id);
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin read: {}", e)))?;
        let table = read_txn
            .open_table(P2P_MAILBOX_CURSORS_TABLE)
            .map_err(|e| {
                SdkError::StorageError(format!("Failed to open p2p mailbox cursor table: {}", e))
            })?;
        let Some(value) = table.get(key.as_str()).map_err(|e| {
            SdkError::StorageError(format!("Failed to read p2p mailbox cursor: {}", e))
        })?
        else {
            return Ok(None);
        };
        let cursor: P2pMailboxCursor = serde_json::from_slice(value.value())
            .map_err(|e| SdkError::StorageError(format!("Deserialization failed: {}", e)))?;
        if cursor.app_id == self.app_id {
            Ok(Some(cursor))
        } else {
            Ok(None)
        }
    }
}

#[cfg(feature = "p2p")]
#[async_trait]
impl P2pCallStore for RedbSdkStorage {
    async fn upsert_call_state(&self, record: P2pCallStateRecord) -> Result<()> {
        self.validate_call_state_record(&record)?;
        let key = self.p2p_call_state_key(&record.call_id);
        let data = serde_json::to_vec(&record)
            .map_err(|e| SdkError::StorageError(format!("Serialization failed: {}", e)))?;
        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin write: {}", e)))?;
        {
            let mut table = write_txn.open_table(P2P_CALL_STATES_TABLE).map_err(|e| {
                SdkError::StorageError(format!("Failed to open p2p call state table: {}", e))
            })?;
            table.insert(key.as_str(), data.as_slice()).map_err(|e| {
                SdkError::StorageError(format!("Failed to insert p2p call state: {}", e))
            })?;
        }
        write_txn
            .commit()
            .map_err(|e| SdkError::StorageError(format!("Failed to commit: {}", e)))?;
        Ok(())
    }

    async fn get_call_state(&self, call_id: &str) -> Result<Option<P2pCallStateRecord>> {
        let key = self.p2p_call_state_key(call_id);
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin read: {}", e)))?;
        let table = read_txn.open_table(P2P_CALL_STATES_TABLE).map_err(|e| {
            SdkError::StorageError(format!("Failed to open p2p call state table: {}", e))
        })?;
        let Some(value) = table
            .get(key.as_str())
            .map_err(|e| SdkError::StorageError(format!("Failed to read p2p call state: {}", e)))?
        else {
            return Ok(None);
        };
        let record: P2pCallStateRecord = serde_json::from_slice(value.value())
            .map_err(|e| SdkError::StorageError(format!("Deserialization failed: {}", e)))?;
        if record.app_id == self.app_id {
            Ok(Some(record))
        } else {
            Ok(None)
        }
    }

    async fn store_call_signal(&self, record: P2pCallSignalRecord) -> Result<()> {
        self.validate_call_signal_record(&record)?;
        let key = self.p2p_call_signal_key(&record);
        let data = serde_json::to_vec(&record)
            .map_err(|e| SdkError::StorageError(format!("Serialization failed: {}", e)))?;
        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin write: {}", e)))?;
        {
            let mut table = write_txn.open_table(P2P_CALL_SIGNALS_TABLE).map_err(|e| {
                SdkError::StorageError(format!("Failed to open p2p call signal table: {}", e))
            })?;
            table.insert(key.as_str(), data.as_slice()).map_err(|e| {
                SdkError::StorageError(format!("Failed to insert p2p call signal: {}", e))
            })?;
        }
        write_txn
            .commit()
            .map_err(|e| SdkError::StorageError(format!("Failed to commit: {}", e)))?;
        Ok(())
    }

    async fn list_call_signals(
        &self,
        call_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pCallSignalRecord>> {
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| SdkError::StorageError(format!("Failed to begin read: {}", e)))?;
        let table = read_txn.open_table(P2P_CALL_SIGNALS_TABLE).map_err(|e| {
            SdkError::StorageError(format!("Failed to open p2p call signal table: {}", e))
        })?;
        let prefix = self.p2p_call_signal_key_prefix(call_id);
        let mut signals = Vec::new();
        for item in table.iter().map_err(|e| {
            SdkError::StorageError(format!("Failed to iterate p2p call signals: {}", e))
        })? {
            let (key, value) = item.map_err(|e| {
                SdkError::StorageError(format!("Failed to read p2p call signal: {}", e))
            })?;
            if !key.value().starts_with(&prefix) {
                continue;
            }
            let signal: P2pCallSignalRecord = serde_json::from_slice(value.value())
                .map_err(|e| SdkError::StorageError(format!("Deserialization failed: {}", e)))?;
            if signal.app_id == self.app_id && signal.call_id == call_id {
                signals.push(signal);
            }
        }
        signals.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.sender_account_id.cmp(&right.sender_account_id))
                .then_with(|| left.sender_device_id.cmp(&right.sender_device_id))
        });
        if limit > 0 && signals.len() > limit {
            signals.truncate(limit);
        }
        Ok(signals)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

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
    fn create_test_message_with_timestamp(id: i64, from: i64, to: i64, timestamp: i64) -> Message {
        Message {
            id,
            from_user: from,
            to_user: to,
            content: format!("Timed message {}", id),
            timestamp,
            message_type: 1,
            is_read: false,
        }
    }

    #[cfg(feature = "im")]
    fn create_test_device() -> ClientDeviceInfo {
        ClientDeviceInfo {
            device_id: 123,
            user_id: 456,
            device_name: "Redb Device".to_string(),
            platform: "native".to_string(),
            is_active: true,
            last_seen: chrono::Utc::now().timestamp(),
        }
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_redb_store_and_load_messages() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.redb");
        let storage = RedbSdkStorage::new(db_path.to_string_lossy().as_ref()).unwrap();

        storage
            .store_message(&create_test_message(1, 100, 200))
            .await
            .unwrap();
        storage
            .store_message(&create_test_message(2, 300, 100))
            .await
            .unwrap();
        storage
            .store_message(&create_test_message(3, 400, 500))
            .await
            .unwrap();

        let loaded = storage.load_messages(100, 10).await.unwrap();
        assert_eq!(loaded.len(), 2);
        assert!(loaded.iter().any(|m| m.id == 1));
        assert!(loaded.iter().any(|m| m.id == 2));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_redb_device_and_session_crud() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.redb");
        let storage = RedbSdkStorage::new(db_path.to_string_lossy().as_ref()).unwrap();

        let device = create_test_device();
        storage.store_device_info(&device).await.unwrap();
        let loaded_device = storage.load_device_info().await.unwrap();
        assert!(loaded_device.is_some());
        assert_eq!(loaded_device.unwrap().device_id, device.device_id);

        storage
            .store_session_data("session_token", b"token-data")
            .await
            .unwrap();
        let loaded = storage.load_session_data("session_token").await.unwrap();
        assert_eq!(loaded, Some(b"token-data".to_vec()));

        storage.delete_session_data("session_token").await.unwrap();
        let deleted = storage.load_session_data("session_token").await.unwrap();
        assert!(deleted.is_none());
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_redb_load_messages_orders_by_timestamp_desc_with_limit() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.redb");
        let storage = RedbSdkStorage::new(db_path.to_string_lossy().as_ref()).unwrap();

        storage
            .store_message(&create_test_message_with_timestamp(1, 100, 200, 100))
            .await
            .unwrap();
        storage
            .store_message(&create_test_message_with_timestamp(2, 100, 300, 300))
            .await
            .unwrap();
        storage
            .store_message(&create_test_message_with_timestamp(3, 400, 100, 200))
            .await
            .unwrap();

        let loaded = storage.load_messages(100, 2).await.unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].id, 2);
        assert_eq!(loaded[1].id, 3);
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_redb_app_id_isolation_same_db() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_app_scope.redb");

        {
            let storage_app1 =
                RedbSdkStorage::new_with_app_id(db_path.to_string_lossy().as_ref(), 1).unwrap();
            let mut message1 = create_test_message(1, 100, 200);
            message1.content = "app1-redb".to_string();
            storage_app1.store_message(&message1).await.unwrap();
            storage_app1
                .store_session_data("same_key", b"one")
                .await
                .unwrap();
        }

        {
            let storage_app2 =
                RedbSdkStorage::new_with_app_id(db_path.to_string_lossy().as_ref(), 2).unwrap();
            let mut message2 = create_test_message(1, 100, 200);
            message2.content = "app2-redb".to_string();
            storage_app2.store_message(&message2).await.unwrap();
            storage_app2
                .store_session_data("same_key", b"two")
                .await
                .unwrap();
        }

        {
            let storage_app1 =
                RedbSdkStorage::new_with_app_id(db_path.to_string_lossy().as_ref(), 1).unwrap();
            let loaded1 = storage_app1.load_messages(100, 10).await.unwrap();
            assert_eq!(loaded1.len(), 1);
            assert_eq!(loaded1[0].content, "app1-redb");
            assert_eq!(
                storage_app1.load_session_data("same_key").await.unwrap(),
                Some(b"one".to_vec())
            );

            storage_app1.clear_all().await.unwrap();
            assert!(storage_app1
                .load_messages(100, 10)
                .await
                .unwrap()
                .is_empty());
            assert!(storage_app1
                .load_session_data("same_key")
                .await
                .unwrap()
                .is_none());
        }

        {
            let storage_app2 =
                RedbSdkStorage::new_with_app_id(db_path.to_string_lossy().as_ref(), 2).unwrap();
            let remaining_app2 = storage_app2.load_messages(100, 10).await.unwrap();
            assert_eq!(remaining_app2.len(), 1);
            assert_eq!(remaining_app2[0].content, "app2-redb");
            assert_eq!(
                storage_app2.load_session_data("same_key").await.unwrap(),
                Some(b"two".to_vec())
            );
        }
    }

    #[test]
    fn test_redb_schema_version_written_on_init() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_schema_version.redb");
        {
            let _storage = RedbSdkStorage::new(db_path.to_string_lossy().as_ref()).unwrap();
        }

        let db = Database::create(db_path.to_string_lossy().as_ref()).unwrap();
        let read_txn = db.begin_read().unwrap();
        let table = read_txn.open_table(STORAGE_META_TABLE).unwrap();
        let version = table
            .get(STORAGE_SCHEMA_VERSION_KEY)
            .unwrap()
            .map(|v| v.value())
            .unwrap_or(0);
        assert_eq!(version, STORAGE_SCHEMA_VERSION);
    }
}
