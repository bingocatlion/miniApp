//! IndexedDB storage implementation for WASM platforms.
//!
//! This backend provides real persistent storage with schema version tracking
//! and incremental migration for app upgrades.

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
    P2pCallSignalRecord, P2pCallStateRecord, P2pConversationSummary, P2pMailboxCursor,
    P2pMessageRecord, P2pPeerType,
};
use async_trait::async_trait;
use rexie::{ObjectStore, Rexie, TransactionMode};
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsValue;

const STORAGE_SCHEMA_VERSION: i64 = 5;
const STORE_META: &str = "meta";
const STORE_MESSAGES: &str = "messages";
const STORE_DEVICE_INFO: &str = "device_info";
const STORE_SESSION_DATA: &str = "session_data";
const STORE_P2P_MESSAGES: &str = "p2p_messages";
const STORE_P2P_CONVERSATIONS: &str = "p2p_conversations";
const STORE_P2P_MAILBOX_CURSORS: &str = "p2p_mailbox_cursors";
const STORE_P2P_CALL_STATES: &str = "p2p_call_states";
const STORE_P2P_CALL_SIGNALS: &str = "p2p_call_signals";
const META_KEY_SCHEMA_VERSION: &str = "schema_version";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MetaRecord {
    key: String,
    value: i64,
}

/// Payload of a `messages` row. Builds without `im` never write messages; they only count and
/// clear rows an `im` build wrote, so they read the payload as untyped JSON.
#[cfg(feature = "im")]
type StoredMessage = Message;
#[cfg(not(feature = "im"))]
type StoredMessage = serde_json::Value;

/// Payload of a `device_info` row (see [`StoredMessage`]).
#[cfg(feature = "im")]
type StoredDeviceInfo = ClientDeviceInfo;
#[cfg(not(feature = "im"))]
type StoredDeviceInfo = serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MessageRecord {
    id: String,
    app_id: i64,
    message: StoredMessage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(not(feature = "im"), allow(dead_code))]
struct DeviceInfoRecord {
    id: String,
    app_id: i64,
    device: StoredDeviceInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionDataRecord {
    id: String,
    app_id: i64,
    key: String,
    value: Vec<u8>,
}

#[cfg(feature = "p2p")]
#[derive(Debug, Clone, Serialize, Deserialize)]
struct P2pMessageIndexedRecord {
    id: String,
    record: P2pMessageRecord,
}

#[cfg(feature = "p2p")]
#[derive(Debug, Clone, Serialize, Deserialize)]
struct P2pConversationIndexedRecord {
    id: String,
    summary: P2pConversationSummary,
}

#[cfg(feature = "p2p")]
#[derive(Debug, Clone, Serialize, Deserialize)]
struct P2pMailboxCursorIndexedRecord {
    id: String,
    cursor: P2pMailboxCursor,
}

#[cfg(feature = "p2p")]
#[derive(Debug, Clone, Serialize, Deserialize)]
struct P2pCallStateIndexedRecord {
    id: String,
    record: P2pCallStateRecord,
}

#[cfg(feature = "p2p")]
#[derive(Debug, Clone, Serialize, Deserialize)]
struct P2pCallSignalIndexedRecord {
    id: String,
    record: P2pCallSignalRecord,
}

pub struct IndexedDbSdkStorage {
    db_name: String,
    app_id: i64,
}

impl IndexedDbSdkStorage {
    /// Checks quota and commits values and their checkpoint in one IndexedDB transaction.
    #[cfg(all(feature = "store", feature = "updates"))]
    pub(crate) async fn update_store_rows(
        &self,
        checkpoint: Option<StoreCheckpoint>,
        writes: Vec<StoreWrite>,
        quota: Option<StoreQuota>,
    ) -> Result<bool> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let error = |error| SdkError::StorageError(format!("Store transaction: {error}"));
        let tx = db
            .transaction(&[STORE_SESSION_DATA], TransactionMode::ReadWrite)
            .map_err(error)?;
        let result = async {
            let store = tx.store(STORE_SESSION_DATA).map_err(error)?;
            if let Some(checkpoint) = checkpoint {
                let id = JsValue::from_str(&Self::session_record_id(self.app_id, &checkpoint.key));
                let current = store.get(id).await.map_err(error)?;
                let current = current
                    .map(serde_wasm_bindgen::from_value::<SessionDataRecord>)
                    .transpose()
                    .map_err(|e| SdkError::Serialization(e.to_string()))?
                    .map(|record| record.value);
                if current != checkpoint.expected {
                    return Ok(false);
                }
            }
            if let Some(quota) = quota {
                let mut scan = quota.scan(&writes);
                if scan.requires_check() {
                    self.scan_store_usage(&store, &mut scan).await?;
                    scan.check()?;
                }
            }
            for (key, value) in writes {
                let id = Self::session_record_id(self.app_id, &key);
                if let Some(value) = value {
                    let value = serde_wasm_bindgen::to_value(&SessionDataRecord {
                        id,
                        app_id: self.app_id,
                        key,
                        value,
                    })
                    .map_err(|error| SdkError::Serialization(error.to_string()))?;
                    store.put(&value, None).await.map_err(error)?;
                } else {
                    store.delete(JsValue::from_str(&id)).await.map_err(error)?;
                }
            }
            Ok(true)
        }
        .await;
        match result {
            Ok(changed) => {
                tx.done().await.map_err(error)?;
                Ok(changed)
            }
            Err(error) => {
                let _ = tx.abort().await;
                Err(error)
            }
        }
    }

    /// Reports usage from a single IndexedDB read snapshot.
    #[cfg(all(feature = "store", feature = "updates"))]
    pub(crate) async fn store_info(&self, quota: StoreQuota) -> Result<StoreInfo> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let error = |error| SdkError::StorageError(format!("read Store usage: {error}"));
        let tx = db
            .transaction(&[STORE_SESSION_DATA], TransactionMode::ReadOnly)
            .map_err(error)?;
        let store = tx.store(STORE_SESSION_DATA).map_err(error)?;
        let mut scan = quota.scan(&[]);
        self.scan_store_usage(&store, &mut scan).await?;
        tx.done().await.map_err(error)?;
        Ok(scan.info())
    }

    /// Reads bounded batches from the caller's transaction without loading the whole database.
    #[cfg(all(feature = "store", feature = "updates"))]
    async fn scan_store_usage(&self, store: &rexie::Store, scan: &mut UsageScan<'_>) -> Result<()> {
        const BATCH_SIZE: u32 = 64;
        let mut after: Option<String> = None;
        loop {
            let range = self.store_key_range(STORE_VALUE_PREFIX, after.as_deref())?;
            let batch = store
                .get_all(Some(range), Some(BATCH_SIZE))
                .await
                .map_err(|error| SdkError::storage(format!("read Store usage: {error}")))?;
            let finished = batch.len() < BATCH_SIZE as usize;
            for value in batch {
                let record: SessionDataRecord = serde_wasm_bindgen::from_value(value)
                    .map_err(|error| SdkError::storage(format!("decode Store row: {error}")))?;
                if record.app_id != self.app_id
                    || !record.key.starts_with(STORE_VALUE_PREFIX)
                    || record.id != Self::session_record_id(self.app_id, &record.key)
                {
                    return Err(SdkError::storage("Store row does not match its key range"));
                }
                scan.observe(&record.key, &record.value)?;
                after = Some(record.key);
            }
            if finished {
                return Ok(());
            }
        }
    }

    /// Counts and deletes only the application Store namespace in one transaction.
    #[cfg(all(feature = "store", feature = "updates"))]
    pub(crate) async fn clear_store_rows(&self, prefix: &str) -> Result<u64> {
        let range = self.store_key_range(prefix, None)?;
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_SESSION_DATA], TransactionMode::ReadWrite)
            .map_err(|e| SdkError::StorageError(format!("start Store clear: {e}")))?;
        let store = tx
            .store(STORE_SESSION_DATA)
            .map_err(|e| SdkError::StorageError(format!("open Store clear: {e}")))?;
        let count = store
            .count(Some(range.clone()))
            .await
            .map_err(|e| SdkError::StorageError(format!("count Store rows: {e}")))?;
        store
            .delete(range.into())
            .await
            .map_err(|e| SdkError::StorageError(format!("clear Store rows: {e}")))?;
        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("commit Store clear: {e}")))?;
        Ok(u64::from(count))
    }

    /// Reads one ordered batch using the bounded IndexedDB session-data key range.
    #[cfg(all(feature = "store", feature = "updates"))]
    pub(crate) async fn scan_store_rows(
        &self,
        prefix: &str,
        after: Option<&str>,
        limit: u32,
    ) -> Result<Vec<(String, Vec<u8>)>> {
        let range = self.store_key_range(prefix, after)?;
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_SESSION_DATA], TransactionMode::ReadOnly)
            .map_err(|e| SdkError::StorageError(format!("start Store query: {e}")))?;
        let store = tx
            .store(STORE_SESSION_DATA)
            .map_err(|e| SdkError::StorageError(format!("open Store query: {e}")))?;
        let records = store
            .get_all(Some(range), Some(limit))
            .await
            .map_err(|e| SdkError::StorageError(format!("read Store page: {e}")))?;
        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("finish Store query: {e}")))?;
        records
            .into_iter()
            .map(|value| {
                let record: SessionDataRecord = serde_wasm_bindgen::from_value(value)
                    .map_err(|e| SdkError::StorageError(format!("decode Store row: {e}")))?;
                if record.app_id != self.app_id || !record.key.starts_with(prefix) {
                    return Err(SdkError::StorageError(
                        "Store row does not match its key range".into(),
                    ));
                }
                Ok((record.key, record.value))
            })
            .collect()
    }

    /// Builds a literal prefix bound in JavaScript's UTF-16 key order.
    #[cfg(all(feature = "store", feature = "updates"))]
    fn store_key_range(&self, prefix: &str, after: Option<&str>) -> Result<rexie::KeyRange> {
        let start = Self::session_record_id(self.app_id, after.unwrap_or(prefix));
        let mut end: Vec<u16> = Self::session_record_id(self.app_id, prefix)
            .encode_utf16()
            .collect();
        while end.last() == Some(&u16::MAX) {
            end.pop();
        }
        let last = end
            .last_mut()
            .ok_or_else(|| SdkError::StorageError("missing Store namespace prefix".into()))?;
        *last += 1;
        let end = js_sys::JsString::from_char_code(&end);
        rexie::KeyRange::bound(
            &JsValue::from_str(&start),
            &end,
            Some(after.is_some()),
            Some(true),
        )
        .map_err(|e| SdkError::StorageError(format!("invalid Store key range: {e}")))
    }

    pub async fn new(database_name: &str) -> Result<Self> {
        Self::new_with_app_id(database_name, 0).await
    }

    pub async fn new_with_app_id(database_name: &str, app_id: i64) -> Result<Self> {
        let storage = Self {
            db_name: if database_name.is_empty() {
                "mp_sdk_storage".to_string()
            } else {
                database_name.to_string()
            },
            app_id: app_id.max(0),
        };
        storage.ensure_schema().await?;
        Ok(storage)
    }

    async fn open_db(&self) -> Result<Rexie> {
        Rexie::builder(&self.db_name)
            .version(STORAGE_SCHEMA_VERSION as u32)
            .add_object_store(ObjectStore::new(STORE_META).key_path("key"))
            .add_object_store(ObjectStore::new(STORE_MESSAGES).key_path("id"))
            .add_object_store(ObjectStore::new(STORE_DEVICE_INFO).key_path("id"))
            .add_object_store(ObjectStore::new(STORE_SESSION_DATA).key_path("id"))
            .add_object_store(ObjectStore::new(STORE_P2P_MESSAGES).key_path("id"))
            .add_object_store(ObjectStore::new(STORE_P2P_CONVERSATIONS).key_path("id"))
            .add_object_store(ObjectStore::new(STORE_P2P_MAILBOX_CURSORS).key_path("id"))
            .add_object_store(ObjectStore::new(STORE_P2P_CALL_STATES).key_path("id"))
            .add_object_store(ObjectStore::new(STORE_P2P_CALL_SIGNALS).key_path("id"))
            .build()
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to open IndexedDB: {}", e)))
    }

    #[cfg(feature = "im")]
    fn message_record_id(app_id: i64, message_id: i64) -> String {
        format!("{}:{}", app_id, message_id)
    }

    fn device_record_id(app_id: i64) -> String {
        format!("{}:device", app_id)
    }

    fn session_record_id(app_id: i64, key: &str) -> String {
        format!("{}:{}", app_id, key)
    }

    #[cfg(feature = "p2p")]
    fn p2p_message_record_id(app_id: i64, trace_id: &str) -> String {
        format!("{}:{}", app_id, trace_id)
    }

    #[cfg(feature = "p2p")]
    fn p2p_conversation_record_id(app_id: i64, account_id: i64, conversation_id: &str) -> String {
        format!("{}:{}:{}", app_id, account_id, conversation_id)
    }

    #[cfg(feature = "p2p")]
    fn p2p_mailbox_cursor_record_id(app_id: i64, account_id: i64, device_id: i64) -> String {
        format!("{}:{}:{}", app_id, account_id, device_id)
    }

    #[cfg(feature = "p2p")]
    fn p2p_call_state_record_id(app_id: i64, call_id: &str) -> String {
        format!("{}:{}", app_id, call_id)
    }

    #[cfg(feature = "p2p")]
    fn p2p_call_signal_record_id(app_id: i64, signal: &P2pCallSignalRecord) -> String {
        format!(
            "{}:{}:{}:{}:{}:{}",
            app_id,
            signal.call_id,
            signal.created_at,
            signal.sender_account_id,
            signal.sender_device_id,
            signal.target_device_id
        )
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
        Ok(())
    }

    async fn read_schema_version(&self, db: &Rexie) -> Result<i64> {
        let tx = db
            .transaction(&[STORE_META], TransactionMode::ReadOnly)
            .map_err(|e| SdkError::StorageError(format!("failed to start read tx: {}", e)))?;
        let store = tx
            .store(STORE_META)
            .map_err(|e| SdkError::StorageError(format!("failed to open meta store: {}", e)))?;
        let key = JsValue::from_str(META_KEY_SCHEMA_VERSION);
        let value = store
            .get(key)
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to read schema version: {}", e)))?;
        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to finish read tx: {}", e)))
            .map(|_| ())?;

        let Some(js) = value else {
            return Ok(0);
        };
        if js.is_null() || js.is_undefined() {
            return Ok(0);
        }
        let meta: MetaRecord = serde_wasm_bindgen::from_value(js)
            .map_err(|e| SdkError::StorageError(format!("invalid schema meta record: {}", e)))?;
        Ok(meta.value.max(0))
    }

    async fn write_schema_version(&self, db: &Rexie, version: i64) -> Result<()> {
        let tx = db
            .transaction(
                &[
                    STORE_META,
                    STORE_MESSAGES,
                    STORE_DEVICE_INFO,
                    STORE_SESSION_DATA,
                    STORE_P2P_MESSAGES,
                    STORE_P2P_CONVERSATIONS,
                    STORE_P2P_MAILBOX_CURSORS,
                    STORE_P2P_CALL_STATES,
                    STORE_P2P_CALL_SIGNALS,
                ],
                TransactionMode::ReadWrite,
            )
            .map_err(|e| SdkError::StorageError(format!("failed to start write tx: {}", e)))?;
        let meta_store = tx
            .store(STORE_META)
            .map_err(|e| SdkError::StorageError(format!("failed to open meta store: {}", e)))?;
        let record = MetaRecord {
            key: META_KEY_SCHEMA_VERSION.to_string(),
            value: version,
        };
        let js = serde_wasm_bindgen::to_value(&record)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;
        meta_store.put(&js, None).await.map_err(|e| {
            SdkError::StorageError(format!("failed to persist schema version: {}", e))
        })?;
        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to commit schema tx: {}", e)))
            .map(|_| ())
    }

    async fn migrate_v0_to_v1(&self, db: &Rexie) -> Result<()> {
        self.write_schema_version(db, 1).await
    }

    async fn migrate_v1_to_v2(&self, db: &Rexie) -> Result<()> {
        // v2 keeps the same stores but formalizes app_id-scoped record ids.
        // Existing v1 records are already app_id-scoped in this implementation.
        self.write_schema_version(db, 2).await
    }

    async fn migrate_v2_to_v3(&self, db: &Rexie) -> Result<()> {
        // v3 adds P2P message and conversation stores. The object stores are
        // present in the current Rexie builder; this records the logical schema.
        self.write_schema_version(db, 3).await
    }

    async fn migrate_v3_to_v4(&self, db: &Rexie) -> Result<()> {
        // v4 adds P2P mailbox cursor storage for offline mailbox sync state.
        self.write_schema_version(db, 4).await
    }

    async fn migrate_v4_to_v5(&self, db: &Rexie) -> Result<()> {
        // v5 adds P2P call state and call signal stores used by mailbox sync.
        self.write_schema_version(db, 5).await
    }

    async fn ensure_schema(&self) -> Result<()> {
        let db = self.open_db().await?;
        let mut current = self.read_schema_version(&db).await?;
        while current < STORAGE_SCHEMA_VERSION {
            match current {
                0 => {
                    self.migrate_v0_to_v1(&db).await?;
                    current = 1;
                }
                1 => {
                    self.migrate_v1_to_v2(&db).await?;
                    current = 2;
                }
                2 => {
                    self.migrate_v2_to_v3(&db).await?;
                    current = 3;
                }
                3 => {
                    self.migrate_v3_to_v4(&db).await?;
                    current = 4;
                }
                4 => {
                    self.migrate_v4_to_v5(&db).await?;
                    current = 5;
                }
                _ => {
                    return Err(SdkError::StorageError(format!(
                        "unsupported IndexedDB schema version: {}",
                        current
                    )));
                }
            }
        }
        Ok(())
    }

    async fn list_messages_for_app(&self, db: &Rexie) -> Result<Vec<StoredMessage>> {
        let tx = db
            .transaction(&[STORE_MESSAGES], TransactionMode::ReadOnly)
            .map_err(|e| SdkError::StorageError(format!("failed to start read tx: {}", e)))?;
        let store = tx
            .store(STORE_MESSAGES)
            .map_err(|e| SdkError::StorageError(format!("failed to open messages store: {}", e)))?;
        let values = store
            .get_all(None, None)
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to read messages: {}", e)))?;
        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to finish read tx: {}", e)))
            .map(|_| ())?;

        let mut out = Vec::new();
        for value in values {
            let record: MessageRecord = serde_wasm_bindgen::from_value(value)
                .map_err(|e| SdkError::StorageError(format!("invalid message record: {}", e)))?;
            if record.app_id == self.app_id {
                out.push(record.message);
            }
        }
        Ok(out)
    }
}

#[cfg(feature = "p2p")]
#[async_trait(?Send)]
impl P2pMessageStore for IndexedDbSdkStorage {
    async fn store_p2p_message(&self, record: P2pMessageRecord) -> Result<()> {
        if record.app_id != self.app_id {
            return Err(SdkError::invalid_input(
                "p2p message record app id does not match storage scope",
            ));
        }
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_P2P_MESSAGES], TransactionMode::ReadWrite)
            .map_err(|e| SdkError::StorageError(format!("failed to start p2p write tx: {}", e)))?;
        let store = tx.store(STORE_P2P_MESSAGES).map_err(|e| {
            SdkError::StorageError(format!("failed to open p2p message store: {}", e))
        })?;
        let indexed = P2pMessageIndexedRecord {
            id: Self::p2p_message_record_id(self.app_id, &record.trace_id),
            record,
        };
        let js = serde_wasm_bindgen::to_value(&indexed)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;
        store
            .put(&js, None)
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to save p2p message: {}", e)))?;
        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to commit p2p write tx: {}", e)))
            .map(|_| ())
    }

    async fn list_p2p_messages_by_conversation(
        &self,
        account_id: i64,
        conversation_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pMessageRecord>> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_P2P_MESSAGES], TransactionMode::ReadOnly)
            .map_err(|e| SdkError::StorageError(format!("failed to start p2p read tx: {}", e)))?;
        let store = tx.store(STORE_P2P_MESSAGES).map_err(|e| {
            SdkError::StorageError(format!("failed to open p2p message store: {}", e))
        })?;
        let values = store
            .get_all(None, None)
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to read p2p messages: {}", e)))?;
        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to finish p2p read tx: {}", e)))
            .map(|_| ())?;

        let mut messages = Vec::new();
        for value in values {
            let indexed: P2pMessageIndexedRecord = serde_wasm_bindgen::from_value(value)
                .map_err(|e| SdkError::StorageError(format!("invalid p2p message: {}", e)))?;
            let record = indexed.record;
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
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_P2P_CONVERSATIONS], TransactionMode::ReadWrite)
            .map_err(|e| {
                SdkError::StorageError(format!("failed to start p2p conversation tx: {}", e))
            })?;
        let store = tx.store(STORE_P2P_CONVERSATIONS).map_err(|e| {
            SdkError::StorageError(format!("failed to open p2p conversation store: {}", e))
        })?;
        let id = Self::p2p_conversation_record_id(
            self.app_id,
            summary.account_id,
            &summary.conversation_id,
        );
        let existing = store.get(JsValue::from_str(&id)).await.map_err(|e| {
            SdkError::StorageError(format!("failed to read p2p conversation: {}", e))
        })?;
        let next = if let Some(value) = existing {
            if value.is_null() || value.is_undefined() {
                summary
            } else {
                let previous: P2pConversationIndexedRecord = serde_wasm_bindgen::from_value(value)
                    .map_err(|e| {
                        SdkError::StorageError(format!("invalid p2p conversation: {}", e))
                    })?;
                P2pConversationSummary {
                    unread_count: previous
                        .summary
                        .unread_count
                        .saturating_add(summary.unread_count),
                    ..summary
                }
            }
        } else {
            summary
        };
        let indexed = P2pConversationIndexedRecord { id, summary: next };
        let js = serde_wasm_bindgen::to_value(&indexed)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;
        store.put(&js, None).await.map_err(|e| {
            SdkError::StorageError(format!("failed to save p2p conversation: {}", e))
        })?;
        tx.done()
            .await
            .map_err(|e| {
                SdkError::StorageError(format!("failed to commit p2p conversation tx: {}", e))
            })
            .map(|_| ())
    }

    async fn list_p2p_conversations(
        &self,
        account_id: i64,
        peer_type: Option<P2pPeerType>,
    ) -> Result<Vec<P2pConversationSummary>> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_P2P_CONVERSATIONS], TransactionMode::ReadOnly)
            .map_err(|e| {
                SdkError::StorageError(format!("failed to start p2p conversation read tx: {}", e))
            })?;
        let store = tx.store(STORE_P2P_CONVERSATIONS).map_err(|e| {
            SdkError::StorageError(format!("failed to open p2p conversation store: {}", e))
        })?;
        let values = store.get_all(None, None).await.map_err(|e| {
            SdkError::StorageError(format!("failed to read p2p conversations: {}", e))
        })?;
        tx.done()
            .await
            .map_err(|e| {
                SdkError::StorageError(format!("failed to finish p2p conversation read tx: {}", e))
            })
            .map(|_| ())?;

        let mut conversations = Vec::new();
        for value in values {
            let indexed: P2pConversationIndexedRecord = serde_wasm_bindgen::from_value(value)
                .map_err(|e| SdkError::StorageError(format!("invalid p2p conversation: {}", e)))?;
            let summary = indexed.summary;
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
#[async_trait(?Send)]
impl P2pMailboxCursorStore for IndexedDbSdkStorage {
    async fn upsert_mailbox_cursor(&self, cursor: P2pMailboxCursor) -> Result<()> {
        self.validate_mailbox_cursor(&cursor)?;
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_P2P_MAILBOX_CURSORS], TransactionMode::ReadWrite)
            .map_err(|e| {
                SdkError::StorageError(format!("failed to start p2p mailbox cursor tx: {}", e))
            })?;
        let store = tx.store(STORE_P2P_MAILBOX_CURSORS).map_err(|e| {
            SdkError::StorageError(format!("failed to open p2p mailbox cursor store: {}", e))
        })?;
        let indexed = P2pMailboxCursorIndexedRecord {
            id: Self::p2p_mailbox_cursor_record_id(
                self.app_id,
                cursor.account_id,
                cursor.device_id,
            ),
            cursor,
        };
        let js = serde_wasm_bindgen::to_value(&indexed)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;
        store.put(&js, None).await.map_err(|e| {
            SdkError::StorageError(format!("failed to save p2p mailbox cursor: {}", e))
        })?;
        tx.done()
            .await
            .map_err(|e| {
                SdkError::StorageError(format!("failed to commit p2p mailbox cursor tx: {}", e))
            })
            .map(|_| ())
    }

    async fn get_mailbox_cursor(
        &self,
        account_id: i64,
        device_id: i64,
    ) -> Result<Option<P2pMailboxCursor>> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_P2P_MAILBOX_CURSORS], TransactionMode::ReadOnly)
            .map_err(|e| {
                SdkError::StorageError(format!("failed to start p2p mailbox cursor read tx: {}", e))
            })?;
        let store = tx.store(STORE_P2P_MAILBOX_CURSORS).map_err(|e| {
            SdkError::StorageError(format!("failed to open p2p mailbox cursor store: {}", e))
        })?;
        let id = Self::p2p_mailbox_cursor_record_id(self.app_id, account_id, device_id);
        let value = store.get(JsValue::from_str(&id)).await.map_err(|e| {
            SdkError::StorageError(format!("failed to read p2p mailbox cursor: {}", e))
        })?;
        tx.done()
            .await
            .map_err(|e| {
                SdkError::StorageError(format!(
                    "failed to finish p2p mailbox cursor read tx: {}",
                    e
                ))
            })
            .map(|_| ())?;

        let Some(js) = value else {
            return Ok(None);
        };
        if js.is_null() || js.is_undefined() {
            return Ok(None);
        }
        let indexed: P2pMailboxCursorIndexedRecord = serde_wasm_bindgen::from_value(js)
            .map_err(|e| SdkError::StorageError(format!("invalid p2p mailbox cursor: {}", e)))?;
        if indexed.cursor.app_id == self.app_id {
            Ok(Some(indexed.cursor))
        } else {
            Ok(None)
        }
    }
}

#[cfg(feature = "p2p")]
#[async_trait(?Send)]
impl P2pCallStore for IndexedDbSdkStorage {
    async fn upsert_call_state(&self, record: P2pCallStateRecord) -> Result<()> {
        self.validate_call_state(&record)?;
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_P2P_CALL_STATES], TransactionMode::ReadWrite)
            .map_err(|e| {
                SdkError::StorageError(format!("failed to start p2p call state tx: {}", e))
            })?;
        let store = tx.store(STORE_P2P_CALL_STATES).map_err(|e| {
            SdkError::StorageError(format!("failed to open p2p call state store: {}", e))
        })?;
        let indexed = P2pCallStateIndexedRecord {
            id: Self::p2p_call_state_record_id(self.app_id, &record.call_id),
            record,
        };
        let js = serde_wasm_bindgen::to_value(&indexed)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;
        store
            .put(&js, None)
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to save p2p call state: {}", e)))?;
        tx.done()
            .await
            .map_err(|e| {
                SdkError::StorageError(format!("failed to commit p2p call state tx: {}", e))
            })
            .map(|_| ())
    }

    async fn get_call_state(&self, call_id: &str) -> Result<Option<P2pCallStateRecord>> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_P2P_CALL_STATES], TransactionMode::ReadOnly)
            .map_err(|e| {
                SdkError::StorageError(format!("failed to start p2p call state read tx: {}", e))
            })?;
        let store = tx.store(STORE_P2P_CALL_STATES).map_err(|e| {
            SdkError::StorageError(format!("failed to open p2p call state store: {}", e))
        })?;
        let id = Self::p2p_call_state_record_id(self.app_id, call_id);
        let value = store
            .get(JsValue::from_str(&id))
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to read p2p call state: {}", e)))?;
        tx.done()
            .await
            .map_err(|e| {
                SdkError::StorageError(format!("failed to finish p2p call state read tx: {}", e))
            })
            .map(|_| ())?;

        let Some(js) = value else {
            return Ok(None);
        };
        if js.is_null() || js.is_undefined() {
            return Ok(None);
        }
        let indexed: P2pCallStateIndexedRecord = serde_wasm_bindgen::from_value(js)
            .map_err(|e| SdkError::StorageError(format!("invalid p2p call state: {}", e)))?;
        if indexed.record.app_id == self.app_id {
            Ok(Some(indexed.record))
        } else {
            Ok(None)
        }
    }

    async fn store_call_signal(&self, record: P2pCallSignalRecord) -> Result<()> {
        self.validate_call_signal(&record)?;
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_P2P_CALL_SIGNALS], TransactionMode::ReadWrite)
            .map_err(|e| {
                SdkError::StorageError(format!("failed to start p2p call signal tx: {}", e))
            })?;
        let store = tx.store(STORE_P2P_CALL_SIGNALS).map_err(|e| {
            SdkError::StorageError(format!("failed to open p2p call signal store: {}", e))
        })?;
        let indexed = P2pCallSignalIndexedRecord {
            id: Self::p2p_call_signal_record_id(self.app_id, &record),
            record,
        };
        let js = serde_wasm_bindgen::to_value(&indexed)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;
        store.put(&js, None).await.map_err(|e| {
            SdkError::StorageError(format!("failed to save p2p call signal: {}", e))
        })?;
        tx.done()
            .await
            .map_err(|e| {
                SdkError::StorageError(format!("failed to commit p2p call signal tx: {}", e))
            })
            .map(|_| ())
    }

    async fn list_call_signals(
        &self,
        call_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pCallSignalRecord>> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_P2P_CALL_SIGNALS], TransactionMode::ReadOnly)
            .map_err(|e| {
                SdkError::StorageError(format!("failed to start p2p call signal read tx: {}", e))
            })?;
        let store = tx.store(STORE_P2P_CALL_SIGNALS).map_err(|e| {
            SdkError::StorageError(format!("failed to open p2p call signal store: {}", e))
        })?;
        let values = store.get_all(None, None).await.map_err(|e| {
            SdkError::StorageError(format!("failed to read p2p call signals: {}", e))
        })?;
        tx.done()
            .await
            .map_err(|e| {
                SdkError::StorageError(format!("failed to finish p2p call signal read tx: {}", e))
            })
            .map(|_| ())?;

        let mut signals = Vec::new();
        for value in values {
            let indexed: P2pCallSignalIndexedRecord = serde_wasm_bindgen::from_value(value)
                .map_err(|e| SdkError::StorageError(format!("invalid p2p call signal: {}", e)))?;
            let record = indexed.record;
            if record.app_id == self.app_id && record.call_id == call_id {
                signals.push(record);
            }
        }
        signals.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.sender_account_id.cmp(&right.sender_account_id))
                .then_with(|| left.sender_device_id.cmp(&right.sender_device_id))
        });
        if limit > 0 {
            signals.truncate(limit);
        }
        Ok(signals)
    }
}

#[async_trait(?Send)]
impl SdkStorage for IndexedDbSdkStorage {
    fn app_id(&self) -> i64 {
        self.app_id
    }

    #[cfg(feature = "im")]
    async fn store_message(&self, message: &Message) -> Result<()> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_MESSAGES], TransactionMode::ReadWrite)
            .map_err(|e| SdkError::StorageError(format!("failed to start write tx: {}", e)))?;
        let store = tx
            .store(STORE_MESSAGES)
            .map_err(|e| SdkError::StorageError(format!("failed to open messages store: {}", e)))?;
        let record = MessageRecord {
            id: Self::message_record_id(self.app_id, message.id),
            app_id: self.app_id,
            message: message.clone(),
        };
        let js = serde_wasm_bindgen::to_value(&record)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;
        store
            .put(&js, None)
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to save message: {}", e)))?;
        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to commit write tx: {}", e)))
            .map(|_| ())
    }

    #[cfg(feature = "im")]
    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let mut messages = self.list_messages_for_app(&db).await?;
        messages.retain(|m| m.from_user == user_id || m.to_user == user_id);
        messages.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        messages.truncate(limit);
        Ok(messages)
    }

    #[cfg(feature = "im")]
    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_DEVICE_INFO], TransactionMode::ReadWrite)
            .map_err(|e| SdkError::StorageError(format!("failed to start write tx: {}", e)))?;
        let store = tx
            .store(STORE_DEVICE_INFO)
            .map_err(|e| SdkError::StorageError(format!("failed to open device store: {}", e)))?;
        let record = DeviceInfoRecord {
            id: Self::device_record_id(self.app_id),
            app_id: self.app_id,
            device: device.clone(),
        };
        let js = serde_wasm_bindgen::to_value(&record)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;
        store
            .put(&js, None)
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to save device info: {}", e)))?;
        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to commit write tx: {}", e)))
            .map(|_| ())
    }

    #[cfg(feature = "im")]
    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_DEVICE_INFO], TransactionMode::ReadOnly)
            .map_err(|e| SdkError::StorageError(format!("failed to start read tx: {}", e)))?;
        let store = tx
            .store(STORE_DEVICE_INFO)
            .map_err(|e| SdkError::StorageError(format!("failed to open device store: {}", e)))?;
        let key = JsValue::from_str(&Self::device_record_id(self.app_id));
        let value = store
            .get(key)
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to load device info: {}", e)))?;
        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to finish read tx: {}", e)))
            .map(|_| ())?;

        let Some(js) = value else {
            return Ok(None);
        };
        if js.is_null() || js.is_undefined() {
            return Ok(None);
        }
        let record: DeviceInfoRecord = serde_wasm_bindgen::from_value(js)
            .map_err(|e| SdkError::StorageError(format!("invalid device record: {}", e)))?;
        Ok(Some(record.device))
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_SESSION_DATA], TransactionMode::ReadWrite)
            .map_err(|e| SdkError::StorageError(format!("failed to start write tx: {}", e)))?;
        let store = tx
            .store(STORE_SESSION_DATA)
            .map_err(|e| SdkError::StorageError(format!("failed to open session store: {}", e)))?;
        let record = SessionDataRecord {
            id: Self::session_record_id(self.app_id, key),
            app_id: self.app_id,
            key: key.to_string(),
            value: data.to_vec(),
        };
        let js = serde_wasm_bindgen::to_value(&record)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;
        store
            .put(&js, None)
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to save session data: {}", e)))?;
        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to commit write tx: {}", e)))
            .map(|_| ())
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_SESSION_DATA], TransactionMode::ReadOnly)
            .map_err(|e| SdkError::StorageError(format!("failed to start read tx: {}", e)))?;
        let store = tx
            .store(STORE_SESSION_DATA)
            .map_err(|e| SdkError::StorageError(format!("failed to open session store: {}", e)))?;
        let record_id = Self::session_record_id(self.app_id, key);
        let value = store
            .get(JsValue::from_str(&record_id))
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to load session data: {}", e)))?;
        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to finish read tx: {}", e)))
            .map(|_| ())?;

        let Some(js) = value else {
            return Ok(None);
        };
        if js.is_null() || js.is_undefined() {
            return Ok(None);
        }
        let record: SessionDataRecord = serde_wasm_bindgen::from_value(js)
            .map_err(|e| SdkError::StorageError(format!("invalid session record: {}", e)))?;
        Ok(Some(record.value))
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;
        let tx = db
            .transaction(&[STORE_SESSION_DATA], TransactionMode::ReadWrite)
            .map_err(|e| SdkError::StorageError(format!("failed to start write tx: {}", e)))?;
        let store = tx
            .store(STORE_SESSION_DATA)
            .map_err(|e| SdkError::StorageError(format!("failed to open session store: {}", e)))?;
        let record_id = Self::session_record_id(self.app_id, key);
        store
            .delete(JsValue::from_str(&record_id))
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to delete session data: {}", e)))?;
        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to commit write tx: {}", e)))
            .map(|_| ())
    }

    async fn get_stats(&self) -> Result<SdkStorageStats> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;

        let messages = self.list_messages_for_app(&db).await?;
        let message_count = messages.len();

        let tx = db
            .transaction(
                &[STORE_DEVICE_INFO, STORE_SESSION_DATA],
                TransactionMode::ReadOnly,
            )
            .map_err(|e| SdkError::StorageError(format!("failed to start read tx: {}", e)))?;
        let device_store = tx
            .store(STORE_DEVICE_INFO)
            .map_err(|e| SdkError::StorageError(format!("failed to open device store: {}", e)))?;
        let session_store = tx
            .store(STORE_SESSION_DATA)
            .map_err(|e| SdkError::StorageError(format!("failed to open session store: {}", e)))?;

        let device_value = device_store
            .get(JsValue::from_str(&Self::device_record_id(self.app_id)))
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to load device info: {}", e)))?;
        let device_info_count = if let Some(value) = device_value {
            if value.is_null() || value.is_undefined() {
                0
            } else {
                1
            }
        } else {
            0
        };

        let all_sessions = session_store
            .get_all(None, None)
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to read session data: {}", e)))?;
        let mut session_data_count = 0usize;
        for value in all_sessions {
            let record: SessionDataRecord = serde_wasm_bindgen::from_value(value)
                .map_err(|e| SdkError::StorageError(format!("invalid session record: {}", e)))?;
            if record.app_id == self.app_id {
                session_data_count += 1;
            }
        }
        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to finish read tx: {}", e)))
            .map(|_| ())?;

        Ok(SdkStorageStats {
            message_count,
            device_info_count,
            session_data_count,
            total_size_bytes: None,
        })
    }

    async fn clear_all(&self) -> Result<()> {
        self.ensure_schema().await?;
        let db = self.open_db().await?;

        let tx = db
            .transaction(
                &[
                    STORE_MESSAGES,
                    STORE_DEVICE_INFO,
                    STORE_SESSION_DATA,
                    STORE_P2P_MESSAGES,
                    STORE_P2P_CONVERSATIONS,
                    STORE_P2P_MAILBOX_CURSORS,
                    STORE_P2P_CALL_STATES,
                    STORE_P2P_CALL_SIGNALS,
                ],
                TransactionMode::ReadWrite,
            )
            .map_err(|e| SdkError::StorageError(format!("failed to start write tx: {}", e)))?;

        let messages_store = tx
            .store(STORE_MESSAGES)
            .map_err(|e| SdkError::StorageError(format!("failed to open messages store: {}", e)))?;
        let message_values = messages_store
            .get_all(None, None)
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to read messages: {}", e)))?;
        for value in message_values {
            let record: MessageRecord = serde_wasm_bindgen::from_value(value)
                .map_err(|e| SdkError::StorageError(format!("invalid message record: {}", e)))?;
            if record.app_id == self.app_id {
                messages_store
                    .delete(JsValue::from_str(&record.id))
                    .await
                    .map_err(|e| {
                        SdkError::StorageError(format!("failed to delete message: {}", e))
                    })?;
            }
        }

        let device_store = tx
            .store(STORE_DEVICE_INFO)
            .map_err(|e| SdkError::StorageError(format!("failed to open device store: {}", e)))?;
        device_store
            .delete(JsValue::from_str(&Self::device_record_id(self.app_id)))
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to delete device info: {}", e)))?;

        let session_store = tx
            .store(STORE_SESSION_DATA)
            .map_err(|e| SdkError::StorageError(format!("failed to open session store: {}", e)))?;
        let session_values = session_store
            .get_all(None, None)
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to read session data: {}", e)))?;
        for value in session_values {
            let record: SessionDataRecord = serde_wasm_bindgen::from_value(value)
                .map_err(|e| SdkError::StorageError(format!("invalid session record: {}", e)))?;
            if record.app_id == self.app_id {
                session_store
                    .delete(JsValue::from_str(&record.id))
                    .await
                    .map_err(|e| {
                        SdkError::StorageError(format!("failed to delete session data: {}", e))
                    })?;
            }
        }

        // P2P stores are cleared only when the `p2p` feature is compiled in (typed records).
        #[cfg(feature = "p2p")]
        {
            let p2p_message_store = tx.store(STORE_P2P_MESSAGES).map_err(|e| {
                SdkError::StorageError(format!("failed to open p2p message store: {}", e))
            })?;
            let p2p_message_values = p2p_message_store.get_all(None, None).await.map_err(|e| {
                SdkError::StorageError(format!("failed to read p2p messages: {}", e))
            })?;
            for value in p2p_message_values {
                let record: P2pMessageIndexedRecord = serde_wasm_bindgen::from_value(value)
                    .map_err(|e| SdkError::StorageError(format!("invalid p2p message: {}", e)))?;
                if record.record.app_id == self.app_id {
                    p2p_message_store
                        .delete(JsValue::from_str(&record.id))
                        .await
                        .map_err(|e| {
                            SdkError::StorageError(format!("failed to delete p2p message: {}", e))
                        })?;
                }
            }

            let p2p_conversation_store = tx.store(STORE_P2P_CONVERSATIONS).map_err(|e| {
                SdkError::StorageError(format!("failed to open p2p conversation store: {}", e))
            })?;
            let p2p_conversation_values = p2p_conversation_store
                .get_all(None, None)
                .await
                .map_err(|e| {
                    SdkError::StorageError(format!("failed to read p2p conversations: {}", e))
                })?;
            for value in p2p_conversation_values {
                let record: P2pConversationIndexedRecord = serde_wasm_bindgen::from_value(value)
                    .map_err(|e| {
                        SdkError::StorageError(format!("invalid p2p conversation: {}", e))
                    })?;
                if record.summary.app_id == self.app_id {
                    p2p_conversation_store
                        .delete(JsValue::from_str(&record.id))
                        .await
                        .map_err(|e| {
                            SdkError::StorageError(format!(
                                "failed to delete p2p conversation: {}",
                                e
                            ))
                        })?;
                }
            }

            let p2p_mailbox_cursor_store = tx.store(STORE_P2P_MAILBOX_CURSORS).map_err(|e| {
                SdkError::StorageError(format!("failed to open p2p mailbox cursor store: {}", e))
            })?;
            let p2p_mailbox_cursor_values = p2p_mailbox_cursor_store
                .get_all(None, None)
                .await
                .map_err(|e| {
                    SdkError::StorageError(format!("failed to read p2p mailbox cursors: {}", e))
                })?;
            for value in p2p_mailbox_cursor_values {
                let record: P2pMailboxCursorIndexedRecord = serde_wasm_bindgen::from_value(value)
                    .map_err(|e| {
                    SdkError::StorageError(format!("invalid p2p mailbox cursor: {}", e))
                })?;
                if record.cursor.app_id == self.app_id {
                    p2p_mailbox_cursor_store
                        .delete(JsValue::from_str(&record.id))
                        .await
                        .map_err(|e| {
                            SdkError::StorageError(format!(
                                "failed to delete p2p mailbox cursor: {}",
                                e
                            ))
                        })?;
                }
            }

            let p2p_call_state_store = tx.store(STORE_P2P_CALL_STATES).map_err(|e| {
                SdkError::StorageError(format!("failed to open p2p call state store: {}", e))
            })?;
            let p2p_call_state_values =
                p2p_call_state_store
                    .get_all(None, None)
                    .await
                    .map_err(|e| {
                        SdkError::StorageError(format!("failed to read p2p call states: {}", e))
                    })?;
            for value in p2p_call_state_values {
                let record: P2pCallStateIndexedRecord = serde_wasm_bindgen::from_value(value)
                    .map_err(|e| {
                        SdkError::StorageError(format!("invalid p2p call state: {}", e))
                    })?;
                if record.record.app_id == self.app_id {
                    p2p_call_state_store
                        .delete(JsValue::from_str(&record.id))
                        .await
                        .map_err(|e| {
                            SdkError::StorageError(format!(
                                "failed to delete p2p call state: {}",
                                e
                            ))
                        })?;
                }
            }

            let p2p_call_signal_store = tx.store(STORE_P2P_CALL_SIGNALS).map_err(|e| {
                SdkError::StorageError(format!("failed to open p2p call signal store: {}", e))
            })?;
            let p2p_call_signal_values =
                p2p_call_signal_store
                    .get_all(None, None)
                    .await
                    .map_err(|e| {
                        SdkError::StorageError(format!("failed to read p2p call signals: {}", e))
                    })?;
            for value in p2p_call_signal_values {
                let record: P2pCallSignalIndexedRecord = serde_wasm_bindgen::from_value(value)
                    .map_err(|e| {
                        SdkError::StorageError(format!("invalid p2p call signal: {}", e))
                    })?;
                if record.record.app_id == self.app_id {
                    p2p_call_signal_store
                        .delete(JsValue::from_str(&record.id))
                        .await
                        .map_err(|e| {
                            SdkError::StorageError(format!(
                                "failed to delete p2p call signal: {}",
                                e
                            ))
                        })?;
                }
            }
        }

        tx.done()
            .await
            .map_err(|e| SdkError::StorageError(format!("failed to commit write tx: {}", e)))
            .map(|_| ())
    }
}

#[cfg(all(test, target_arch = "wasm32", feature = "indexeddb", feature = "p2p"))]
mod tests {
    use super::IndexedDbSdkStorage;
    use crate::p2p::storage::{P2pCallStore, P2pMessageStore};
    use crate::p2p::{
        P2pCallSignalRecord, P2pCallSignalType, P2pCallState, P2pCallStateRecord, P2pCallTarget,
        P2pConversationSummary, P2pMessageRecord, P2pPeerType,
    };

    wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

    fn unique_db_name(prefix: &str) -> String {
        format!("{}_{}", prefix, uuid::Uuid::new_v4())
    }

    #[cfg(feature = "im")]
    fn sample_message(app_id: i64, trace_id: &str, created_at: i64) -> P2pMessageRecord {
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
    async fn indexeddb_p2p_message_store_roundtrip() {
        let storage = IndexedDbSdkStorage::new_with_app_id(&unique_db_name("sdk_p2p_indexeddb"), 7)
            .await
            .expect("create indexeddb storage");

        storage
            .store_p2p_message(sample_message(7, "trace-old", 100))
            .await
            .expect("store old p2p message");
        storage
            .store_p2p_message(sample_message(7, "trace-new", 300))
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
    async fn indexeddb_p2p_call_store_roundtrip() {
        let storage =
            IndexedDbSdkStorage::new_with_app_id(&unique_db_name("sdk_p2p_call_indexeddb"), 7)
                .await
                .expect("create indexeddb storage");

        storage
            .upsert_call_state(P2pCallStateRecord {
                app_id: 7,
                call_id: "call-1".to_string(),
                state: P2pCallState::Ringing,
                targets: vec![P2pCallTarget {
                    account_id: 200,
                    device_id: 2001,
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
            .expect("store first call signal");
        storage
            .store_call_signal(P2pCallSignalRecord {
                app_id: 7,
                call_id: "call-1".to_string(),
                sender_account_id: 100,
                sender_device_id: 1002,
                target_account_id: 200,
                target_device_id: 2001,
                signal_type: P2pCallSignalType::Ice,
                encrypted_signal: vec![4, 5, 6],
                created_at: 201,
            })
            .await
            .expect("store second call signal");

        let state = storage
            .get_call_state("call-1")
            .await
            .expect("load call state")
            .expect("call state exists");
        assert_eq!(state.state, P2pCallState::Ringing);
        assert_eq!(state.targets.len(), 1);

        let signals = storage
            .list_call_signals("call-1", 1)
            .await
            .expect("list call signals");
        assert_eq!(signals.len(), 1);
        assert_eq!(signals[0].signal_type, P2pCallSignalType::Offer);
    }
}
