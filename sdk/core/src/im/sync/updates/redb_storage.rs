//! Redb 后端下的 Updates 存储实现。
//!
//! Updates 子系统依赖 SQL schema（50+ 方法），而 Redb 主存储不直接承载该 schema。
//! 这里提供 `RedbUpdatesStorage` 作为完整 `UpdatesStorage` 实现入口：
//! - 保留 Redb 配置语义与路径约定
//! - 自动派生 `<redb_path>.updates.sqlite` 作为可选 sidecar（仅兜底/兼容路径）
//! - 主要能力优先走 Redb 原生表；`":memory:"` 配置映射到临时 Redb 文件

use super::storage::{
    decode_envelope_dialog_record, decode_envelope_state_entry, Result, UpdatesStorage,
    UpdatesWriteBatch,
};
use super::types::*;
use crate::errors::SdkError;
use crate::wire2_config::EnvelopeSyncScope;
use async_trait::async_trait;
use futures::FutureExt;
use im_protocol::protocol::StateEntry;
use prost::Message;
use redb::{Database, TableDefinition, WriteTransaction};
use send_wrapper::SendWrapper;
use serde::{de::DeserializeOwned, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

mod transaction;
use transaction::DatabaseAccess;

const REDB_UPDATES_STATE_TABLE: TableDefinition<i64, &[u8]> =
    TableDefinition::new("updates_state_v1");
const REDB_ENVELOPE_SYNC_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("envelope_sync_state_v1");
const REDB_ENVELOPE_ACKED_QTS: TableDefinition<&[u8], i64> =
    TableDefinition::new("envelope_acked_qts_v1");
const REDB_ENVELOPE_STATE_ENTRIES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("envelope_state_entries_v1");
const REDB_ENVELOPE_DIALOGS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("envelope_dialog_records_v1");
const REDB_ENVELOPE_HISTORY: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("envelope_history_records_v1");
// The original bincode row held one i64 app id followed by four i32 positions.
const REDB_LEGACY_CURSOR_BYTES: usize = size_of::<i64>() + 4 * size_of::<i32>();
const REDB_CHANNEL_PTS_TABLE: TableDefinition<&str, i32> = TableDefinition::new("channel_pts_v1");
const REDB_PENDING_REQUESTS_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("pending_requests_v1");
const REDB_PENDING_UPDATES_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("pending_updates_v1");
const REDB_META_I64_TABLE: TableDefinition<&str, i64> = TableDefinition::new("meta_i64_v1");
const REDB_SCHEMA_VERSION_LATEST: i32 = 2;
const REDB_MESSAGES_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("messages_v1");
const REDB_MESSAGE_LOCAL_REQ_INDEX_TABLE: TableDefinition<&str, &str> =
    TableDefinition::new("message_local_req_index_v1");
const REDB_MESSAGE_HOLES_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("message_holes_v1");
const REDB_MEDIA_HOLES_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("media_holes_v1");
const REDB_DIALOGS_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("dialogs_v1");
const REDB_USERS_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("users_v1");
const REDB_CONTACTS_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("contacts_v1");
const REDB_CHATS_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("chats_v1");
const REDB_CHANNELS_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("channels_v1");

/// 从 Redb 主存储路径派生 Updates sidecar SQLite 路径。
pub fn derive_updates_sidecar_sqlite_path(redb_path: &str) -> String {
    if redb_path == ":memory:" {
        return ":memory:".to_string();
    }
    format!("{redb_path}.updates.sqlite")
}

/// Redb 模式下的 Updates 存储。
///
/// 当前实现优先使用 Redb 原生表；sidecar SQLite 仅保留兼容入口（正常路径不依赖）。
pub type RedbUpdatesStorage = RedbUpdatesStorageScope<'static, 'static>;

/// The storage operations shared by the public store and its private transaction view.
#[doc(hidden)]
pub struct RedbUpdatesStorageScope<'batch, 'db: 'batch> {
    db: Arc<Database>,
    redb_path: String,
    sidecar_sqlite_path: String,
    app_id: i64,
    batch: Option<&'batch SendWrapper<WriteTransaction<'db>>>,
}

impl<'batch, 'db: 'batch> RedbUpdatesStorageScope<'batch, 'db> {
    fn in_memory_redb_path(app_id: i64) -> String {
        let ts_nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id();
        let file_name = format!("mp_updates_redb_mem_{pid}_{app_id}_{ts_nanos}.redb");
        std::env::temp_dir()
            .join(file_name)
            .to_string_lossy()
            .to_string()
    }

    fn open_redb_database(open_path: &str) -> Result<Arc<Database>> {
        let db = Database::create(open_path)
            .map_err(|err| redb_err(format!("failed to open redb: {err}")))?;
        let write_txn = db
            .begin_write()
            .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
        write_txn
            .open_table(REDB_UPDATES_STATE_TABLE)
            .map_err(|err| redb_err(format!("failed to open updates state table: {err}")))?;
        write_txn
            .open_table(REDB_ENVELOPE_SYNC_TABLE)
            .map_err(|err| redb_err(format!("failed to open envelope sync state table: {err}")))?;
        write_txn
            .open_table(REDB_ENVELOPE_ACKED_QTS)
            .map_err(|err| redb_err(err.to_string()))?;
        write_txn
            .open_table(REDB_ENVELOPE_STATE_ENTRIES)
            .map_err(|err| redb_err(format!("failed to open envelope state entries: {err}")))?;
        write_txn
            .open_table(REDB_ENVELOPE_DIALOGS)
            .map_err(|err| redb_err(err.to_string()))?;
        write_txn
            .open_table(REDB_ENVELOPE_HISTORY)
            .map_err(|err| redb_err(err.to_string()))?;
        write_txn
            .open_table(REDB_CHANNEL_PTS_TABLE)
            .map_err(|err| redb_err(format!("failed to open channel pts table: {err}")))?;
        write_txn
            .open_table(REDB_PENDING_REQUESTS_TABLE)
            .map_err(|err| redb_err(format!("failed to open pending requests table: {err}")))?;
        write_txn
            .open_table(REDB_PENDING_UPDATES_TABLE)
            .map_err(|err| redb_err(format!("failed to open pending updates table: {err}")))?;
        write_txn
            .open_table(REDB_META_I64_TABLE)
            .map_err(|err| redb_err(format!("failed to open meta table: {err}")))?;
        write_txn
            .open_table(REDB_MESSAGES_TABLE)
            .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
        write_txn
            .open_table(REDB_MESSAGE_LOCAL_REQ_INDEX_TABLE)
            .map_err(|err| {
                redb_err(format!(
                    "failed to open message local req index table: {err}"
                ))
            })?;
        write_txn
            .open_table(REDB_MESSAGE_HOLES_TABLE)
            .map_err(|err| redb_err(format!("failed to open message holes table: {err}")))?;
        write_txn
            .open_table(REDB_MEDIA_HOLES_TABLE)
            .map_err(|err| redb_err(format!("failed to open media holes table: {err}")))?;
        write_txn
            .open_table(REDB_DIALOGS_TABLE)
            .map_err(|err| redb_err(format!("failed to open dialogs table: {err}")))?;
        write_txn
            .open_table(REDB_USERS_TABLE)
            .map_err(|err| redb_err(format!("failed to open users table: {err}")))?;
        write_txn
            .open_table(REDB_CONTACTS_TABLE)
            .map_err(|err| redb_err(format!("failed to open contacts table: {err}")))?;
        write_txn
            .open_table(REDB_CHATS_TABLE)
            .map_err(|err| redb_err(format!("failed to open chats table: {err}")))?;
        write_txn
            .open_table(REDB_CHANNELS_TABLE)
            .map_err(|err| redb_err(format!("failed to open channels table: {err}")))?;
        write_txn
            .commit()
            .map_err(|err| redb_err(format!("failed to commit redb schema init: {err}")))?;
        Ok(Arc::new(db))
    }

    /// 以 Redb 路径打开（默认 app_id=0）。
    pub fn open(redb_path: &str) -> Result<Self> {
        Self::open_with_app_id(redb_path, 0)
    }

    /// 以 Redb 路径打开（绑定 app_id 隔离域）。
    pub fn open_with_app_id(redb_path: &str, app_id: i64) -> Result<Self> {
        let open_path = if redb_path == ":memory:" {
            Self::in_memory_redb_path(app_id)
        } else {
            redb_path.to_string()
        };
        let db = Self::open_redb_database(open_path.as_str())?;

        let sidecar_sqlite_path = derive_updates_sidecar_sqlite_path(redb_path);
        Ok(Self {
            db,
            redb_path: redb_path.to_string(),
            sidecar_sqlite_path,
            app_id,
            batch: None,
        })
    }

    /// Redb 主存储路径。
    pub fn redb_path(&self) -> &str {
        self.redb_path.as_str()
    }

    /// Updates sidecar SQLite 路径。
    pub fn sidecar_sqlite_path(&self) -> &str {
        self.sidecar_sqlite_path.as_str()
    }

    /// 当前 app_id 隔离域。
    pub fn app_id(&self) -> i64 {
        self.app_id
    }

    fn channel_pts_key(&self, channel_id: i64) -> String {
        format!("cp:{}:{}", self.app_id, channel_id)
    }

    fn message_app_prefix(&self) -> String {
        format!("m:{}:", self.app_id)
    }

    fn message_peer_prefix(&self, peer_type: i32, peer_id: i64) -> String {
        format!("m:{}:{}:{}:", self.app_id, peer_type, peer_id)
    }

    fn message_key(&self, peer_type: i32, peer_id: i64, message_id: i64) -> String {
        format!("m:{}:{}:{}:{}", self.app_id, peer_type, peer_id, message_id)
    }

    fn message_local_req_key(&self, local_request_id: i64) -> String {
        format!("mlr:{}:{}", self.app_id, local_request_id)
    }

    fn message_holes_key(&self, peer_type: i32, peer_id: i64) -> String {
        format!("mh:{}:{}:{}", self.app_id, peer_type, peer_id)
    }

    fn message_holes_prefix(&self) -> String {
        format!("mh:{}:", self.app_id)
    }

    fn media_holes_key(&self, peer_type: i32, peer_id: i64, media_type: i32) -> String {
        format!(
            "medh:{}:{}:{}:{}",
            self.app_id, peer_type, peer_id, media_type
        )
    }

    fn media_holes_peer_prefix(&self, peer_type: i32, peer_id: i64) -> String {
        format!("medh:{}:{}:{}:", self.app_id, peer_type, peer_id)
    }

    fn media_holes_prefix(&self) -> String {
        format!("medh:{}:", self.app_id)
    }

    fn dialog_key(&self, peer_type: i32, peer_id: i64) -> String {
        format!("d:{}:{}:{}", self.app_id, peer_type, peer_id)
    }

    fn dialog_prefix(&self) -> String {
        format!("d:{}:", self.app_id)
    }

    fn user_key(&self, user_id: i64) -> String {
        format!("u:{}:{}", self.app_id, user_id)
    }

    fn contact_key(&self, user_id: i64) -> String {
        format!("c:{}:{}", self.app_id, user_id)
    }

    fn contact_prefix(&self) -> String {
        format!("c:{}:", self.app_id)
    }

    fn chat_key(&self, chat_id: i64) -> String {
        format!("ch:{}:{}", self.app_id, chat_id)
    }

    fn channel_key(&self, channel_id: i64) -> String {
        format!("cn:{}:{}", self.app_id, channel_id)
    }

    fn parse_message_key(key: &str) -> Option<(i64, i32, i64, i64)> {
        let mut parts = key.split(':');
        let kind = parts.next()?;
        if kind != "m" {
            return None;
        }
        let app_id = parts.next()?.parse::<i64>().ok()?;
        let peer_type = parts.next()?.parse::<i32>().ok()?;
        let peer_id = parts.next()?.parse::<i64>().ok()?;
        let message_id = parts.next()?.parse::<i64>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some((app_id, peer_type, peer_id, message_id))
    }

    fn recompute_dialog_after_message_delete(&self, peer_type: i32, peer_id: i64) -> Result<()> {
        let db = self.db_ref();
        let message_prefix = self.message_peer_prefix(peer_type, peer_id);
        let dialog_key = self.dialog_key(peer_type, peer_id);
        let write_txn = db
            .begin_write()
            .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
        {
            let messages_table = write_txn
                .open_table(REDB_MESSAGES_TABLE)
                .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
            let mut dialogs_table = write_txn
                .open_table(REDB_DIALOGS_TABLE)
                .map_err(|err| redb_err(format!("failed to open dialogs table: {err}")))?;
            let existing_dialog = dialogs_table
                .get(dialog_key.as_str())
                .map_err(|err| redb_err(format!("failed to read dialog: {err}")))?
                .map(|guard| guard.value().to_vec());

            let Some(blob) = existing_dialog else {
                drop(dialogs_table);
                drop(messages_table);
                return Ok(());
            };

            let mut dialog = Self::decode::<LocalDialog>(blob.as_slice())?;
            let mut latest_message: Option<LocalMessage> = None;
            let mut unread_count: i32 = 0;
            for item in messages_table
                .iter()
                .map_err(|err| redb_err(format!("failed to iterate messages: {err}")))?
            {
                let (key, value) =
                    item.map_err(|err| redb_err(format!("failed to read message row: {err}")))?;
                let key_str = key.value();
                if !key_str.starts_with(message_prefix.as_str()) {
                    continue;
                }
                let message = Self::decode::<LocalMessage>(value.value())?;
                if !message.is_outgoing && message.message_id > dialog.read_inbox_max {
                    unread_count = unread_count.saturating_add(1);
                }
                if latest_message
                    .as_ref()
                    .map(|latest| message.message_id > latest.message_id)
                    .unwrap_or(true)
                {
                    latest_message = Some(message);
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
            dialog.app_id = self.app_id;
            let payload = Self::encode(&dialog)?;
            dialogs_table
                .insert(dialog_key.as_str(), payload.as_slice())
                .map_err(|err| redb_err(format!("failed to update dialog snapshot: {err}")))?;
        }
        write_txn
            .commit()
            .map_err(|err| redb_err(format!("failed to commit dialog recompute: {err}")))?;
        Ok(())
    }

    fn pending_request_key(&self, local_request_id: i64) -> String {
        format!("pr:{}:{}", self.app_id, local_request_id)
    }

    fn pending_request_prefix(&self) -> String {
        format!("pr:{}:", self.app_id)
    }

    fn pending_request_seq_key(&self) -> String {
        format!("pending_request_seq:{}", self.app_id)
    }

    fn pending_update_key(&self, update_id: i64) -> String {
        format!("pu:{}:{}", self.app_id, update_id)
    }

    fn pending_update_prefix(&self) -> String {
        format!("pu:{}:", self.app_id)
    }

    fn pending_update_seq_key(&self) -> String {
        format!("pending_update_seq:{}", self.app_id)
    }

    fn schema_version_key(&self) -> String {
        format!("schema_version:{}", self.app_id)
    }

    fn parse_pending_update_key(key: &str) -> Option<(i64, i64)> {
        let mut parts = key.split(':');
        let kind = parts.next()?;
        if kind != "pu" {
            return None;
        }
        let app_id = parts.next()?.parse::<i64>().ok()?;
        let update_id = parts.next()?.parse::<i64>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some((app_id, update_id))
    }

    /// Gets transaction access for the current store view.
    fn db_ref(&self) -> DatabaseAccess<'_, 'db> {
        DatabaseAccess {
            database: &self.db,
            batch: self.batch,
        }
    }

    fn storage_files_size_bytes(&self) -> Result<u64> {
        if self.redb_path == ":memory:" {
            return Ok(0);
        }
        let mut total = 0u64;
        for path in [self.redb_path.as_str(), self.sidecar_sqlite_path.as_str()] {
            if path == ":memory:" {
                continue;
            }
            match std::fs::metadata(path) {
                Ok(meta) => {
                    total = total.saturating_add(meta.len());
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(redb_err(format!(
                        "failed to read storage file metadata ({path}): {err}"
                    )));
                }
            }
        }
        Ok(total)
    }

    fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
        bincode::serialize(value)
            .map_err(|err| redb_err(format!("failed to serialize redb value: {err}")))
    }

    fn decode<T: DeserializeOwned>(blob: &[u8]) -> Result<T> {
        bincode::deserialize(blob)
            .map_err(|err| redb_err(format!("failed to deserialize redb value: {err}")))
    }

    fn load_message_holes_redb(&self, peer_type: i32, peer_id: i64) -> Result<Vec<MessageHole>> {
        let db = self.db_ref();
        let key = self.message_holes_key(peer_type, peer_id);
        let read_txn = db
            .begin_read()
            .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
        let table = read_txn
            .open_table(REDB_MESSAGE_HOLES_TABLE)
            .map_err(|err| redb_err(format!("failed to open message holes table: {err}")))?;
        if let Some(blob) = table
            .get(key.as_str())
            .map_err(|err| redb_err(format!("failed to read message holes: {err}")))?
        {
            return Self::decode::<Vec<MessageHole>>(blob.value());
        }
        Ok(Vec::new())
    }

    fn replace_message_holes_redb(
        &self,
        peer_type: i32,
        peer_id: i64,
        holes: &[MessageHole],
    ) -> Result<()> {
        let db = self.db_ref();
        let key = self.message_holes_key(peer_type, peer_id);
        let write_txn = db
            .begin_write()
            .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
        {
            let mut table = write_txn
                .open_table(REDB_MESSAGE_HOLES_TABLE)
                .map_err(|err| redb_err(format!("failed to open message holes table: {err}")))?;
            if holes.is_empty() {
                table
                    .remove(key.as_str())
                    .map_err(|err| redb_err(format!("failed to remove message holes: {err}")))?;
            } else {
                let payload = Self::encode(&holes)?;
                table
                    .insert(key.as_str(), payload.as_slice())
                    .map_err(|err| redb_err(format!("failed to write message holes: {err}")))?;
            }
        }
        write_txn
            .commit()
            .map_err(|err| redb_err(format!("failed to commit message holes: {err}")))?;
        Ok(())
    }

    fn load_media_holes_redb(
        &self,
        peer_type: i32,
        peer_id: i64,
        media_type: i32,
    ) -> Result<Vec<MediaHole>> {
        let db = self.db_ref();
        let key = self.media_holes_key(peer_type, peer_id, media_type);
        let read_txn = db
            .begin_read()
            .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
        let table = read_txn
            .open_table(REDB_MEDIA_HOLES_TABLE)
            .map_err(|err| redb_err(format!("failed to open media holes table: {err}")))?;
        if let Some(blob) = table
            .get(key.as_str())
            .map_err(|err| redb_err(format!("failed to read media holes: {err}")))?
        {
            return Self::decode::<Vec<MediaHole>>(blob.value());
        }
        Ok(Vec::new())
    }

    fn replace_media_holes_redb(
        &self,
        peer_type: i32,
        peer_id: i64,
        media_type: i32,
        holes: &[MediaHole],
    ) -> Result<()> {
        let db = self.db_ref();
        let key = self.media_holes_key(peer_type, peer_id, media_type);
        let write_txn = db
            .begin_write()
            .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
        {
            let mut table = write_txn
                .open_table(REDB_MEDIA_HOLES_TABLE)
                .map_err(|err| redb_err(format!("failed to open media holes table: {err}")))?;
            if holes.is_empty() {
                table
                    .remove(key.as_str())
                    .map_err(|err| redb_err(format!("failed to remove media holes: {err}")))?;
            } else {
                let payload = Self::encode(&holes)?;
                table
                    .insert(key.as_str(), payload.as_slice())
                    .map_err(|err| redb_err(format!("failed to write media holes: {err}")))?;
            }
        }
        write_txn
            .commit()
            .map_err(|err| redb_err(format!("failed to commit media holes: {err}")))?;
        Ok(())
    }
}

fn redb_err(message: String) -> crate::errors::SdkError {
    crate::errors::SdkError::StorageError(message)
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn pending_request_status_from_i32(status: i32) -> PendingRequestStatus {
    match status {
        0 => PendingRequestStatus::Pending,
        1 => PendingRequestStatus::Sending,
        2 => PendingRequestStatus::Success,
        3 => PendingRequestStatus::Failed,
        5 => PendingRequestStatus::Expired,
        _ => PendingRequestStatus::Failed,
    }
}

fn pending_update_type_name(update_type: PendingUpdateType) -> &'static str {
    match update_type {
        PendingUpdateType::Pts => "pts",
        PendingUpdateType::Qts => "qts",
        PendingUpdateType::Seq => "seq",
        PendingUpdateType::ChannelPts => "channel_pts",
    }
}

#[async_trait]
impl UpdatesStorage for RedbUpdatesStorageScope<'_, '_> {
    /// Executes the store-local operations on a single writer before one durable commit.
    async fn try_commit_batch(&self, batch: &mut dyn UpdatesWriteBatch) -> Result<bool> {
        if self.batch.is_some() {
            return Err(redb_err("nested redb updates batch".into()));
        }
        let writer = SendWrapper::new(
            self.db
                .begin_write()
                .map_err(|error| redb_err(format!("failed to begin updates batch: {error}")))?,
        );
        {
            let scoped = RedbUpdatesStorageScope {
                db: self.db.clone(),
                redb_path: self.redb_path.clone(),
                sidecar_sqlite_path: self.sidecar_sqlite_path.clone(),
                app_id: self.app_id,
                batch: Some(&writer),
            };
            // redb owns a thread-bound writer. Drop any future that tries to suspend.
            batch.apply(&scoped).now_or_never().ok_or_else(|| {
                redb_err("redb updates batch suspended before committing".into())
            })??;
        }
        writer
            .take()
            .commit()
            .map_err(|error| redb_err(format!("failed to commit updates batch: {error}")))?;
        tracing::debug!(app_id = self.app_id, "committed redb updates batch");
        Ok(true)
    }

    fn app_id(&self) -> i64 {
        self.app_id
    }

    async fn get_updates_state(&self) -> Result<LocalUpdatesState> {
        {
            let db = self.db_ref();
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_UPDATES_STATE_TABLE)
                .map_err(|err| redb_err(format!("failed to open updates state table: {err}")))?;
            if let Some(blob) = table
                .get(self.app_id)
                .map_err(|err| redb_err(format!("failed to read updates state: {err}")))?
            {
                let payload = blob.value();
                let mut state = if payload.len() == REDB_LEGACY_CURSOR_BYTES {
                    LocalUpdatesState::from(Self::decode::<LegacyLocalUpdatesState>(payload)?)
                } else {
                    Self::decode::<LocalUpdatesState>(payload)?
                };
                if state.app_id == 0 {
                    state.app_id = self.app_id;
                }
                return Ok(state);
            }
            return Ok(LocalUpdatesState {
                app_id: self.app_id,
                ..LocalUpdatesState::default()
            });
        }
    }

    async fn save_updates_state(&self, state: &LocalUpdatesState) -> Result<()> {
        {
            let db = self.db_ref();
            let mut scoped_state = *state;
            scoped_state.app_id = self.app_id;
            let payload = Self::encode(&scoped_state)?;
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table = write_txn
                    .open_table(REDB_UPDATES_STATE_TABLE)
                    .map_err(|err| {
                        redb_err(format!("failed to open updates state table: {err}"))
                    })?;
                table
                    .insert(self.app_id, payload.as_slice())
                    .map_err(|err| redb_err(format!("failed to write updates state: {err}")))?;
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit updates state: {err}")))?;
            return Ok(());
        }
    }

    /// Reads a cursor in the app, account and device keyspace.
    async fn get_envelope_sync_state(
        &self,
        scope: &EnvelopeSyncScope,
    ) -> Result<Option<LocalUpdatesState>> {
        scope.validate(self.app_id)?;
        let key = Self::encode(scope)?;
        let txn = self
            .db_ref()
            .begin_read()
            .map_err(|err| redb_err(format!("failed to begin envelope sync read: {err}")))?;
        let table = txn
            .open_table(REDB_ENVELOPE_SYNC_TABLE)
            .map_err(|err| redb_err(format!("failed to open envelope sync table: {err}")))?;
        let cursor = table
            .get(key.as_slice())
            .map_err(|err| redb_err(format!("failed to read envelope sync cursor: {err}")))?;
        cursor.map(|blob| Self::decode(blob.value())).transpose()
    }

    /// Saves a device cursor through the same writer as the associated page, if present.
    async fn save_envelope_sync_state(
        &self,
        scope: &EnvelopeSyncScope,
        state: &LocalUpdatesState,
    ) -> Result<()> {
        scope.validate(self.app_id)?;
        let key = Self::encode(scope)?;
        let payload = Self::encode(&LocalUpdatesState {
            app_id: self.app_id,
            ..*state
        })?;
        let txn = self
            .db_ref()
            .begin_write()
            .map_err(|err| redb_err(format!("failed to begin envelope sync write: {err}")))?;
        {
            let mut table = txn
                .open_table(REDB_ENVELOPE_SYNC_TABLE)
                .map_err(|err| redb_err(format!("failed to open envelope sync table: {err}")))?;
            table
                .insert(key.as_slice(), payload.as_slice())
                .map_err(|err| redb_err(format!("failed to write envelope sync cursor: {err}")))?;
        }
        txn.commit()
            .map_err(|err| redb_err(format!("failed to commit envelope sync cursor: {err}")))
    }

    /// Reads an authenticated device's inbox acknowledgment independently of its cursor.
    async fn get_envelope_acked_qts(&self, scope: &EnvelopeSyncScope) -> Result<Option<i64>> {
        scope.validate(self.app_id)?;
        let key = Self::encode(scope)?;
        let txn = self
            .db_ref()
            .begin_read()
            .map_err(|err| redb_err(err.to_string()))?;
        let table = txn
            .open_table(REDB_ENVELOPE_ACKED_QTS)
            .map_err(|err| redb_err(err.to_string()))?;
        let value = table
            .get(key.as_slice())
            .map_err(|err| redb_err(err.to_string()))?;
        Ok(value.map(|qts| qts.value()))
    }

    /// Stores the acknowledgment under the current batch writer when available.
    async fn save_envelope_acked_qts(&self, scope: &EnvelopeSyncScope, qts: i64) -> Result<()> {
        scope.validate(self.app_id)?;
        if qts < 0 {
            return Err(SdkError::invalid_input(
                "confirmed inbox QTS must be non-negative",
            ));
        }
        let key = Self::encode(scope)?;
        let txn = self
            .db_ref()
            .begin_write()
            .map_err(|err| redb_err(err.to_string()))?;
        {
            let mut table = txn
                .open_table(REDB_ENVELOPE_ACKED_QTS)
                .map_err(|err| redb_err(err.to_string()))?;
            let qts = table
                .get(key.as_slice())
                .map_err(|err| redb_err(err.to_string()))?
                .map_or(qts, |old| old.value().max(qts));
            table
                .insert(key.as_slice(), qts)
                .map_err(|err| redb_err(err.to_string()))?;
        }
        txn.commit().map_err(|err| redb_err(err.to_string()))
    }

    /// Removes one device receipt from the current redb batch writer.
    async fn clear_envelope_acked_qts(&self, scope: &EnvelopeSyncScope) -> Result<()> {
        scope.validate(self.app_id)?;
        let key = Self::encode(scope)?;
        let txn = self
            .db_ref()
            .begin_write()
            .map_err(|err| redb_err(err.to_string()))?;
        {
            let mut table = txn
                .open_table(REDB_ENVELOPE_ACKED_QTS)
                .map_err(|err| redb_err(err.to_string()))?;
            table
                .remove(key.as_slice())
                .map_err(|err| redb_err(err.to_string()))?;
        }
        txn.commit().map_err(|err| redb_err(err.to_string()))
    }

    /// Reads the canonical entry in the authenticated device's keyspace.
    async fn get_envelope_state_entry(
        &self,
        scope: &EnvelopeSyncScope,
        entity_key: &str,
    ) -> Result<Option<StateEntry>> {
        scope.validate(self.app_id)?;
        let key = Self::encode(&(scope, entity_key))?;
        let txn = self
            .db_ref()
            .begin_read()
            .map_err(|err| redb_err(err.to_string()))?;
        let table = txn
            .open_table(REDB_ENVELOPE_STATE_ENTRIES)
            .map_err(|err| redb_err(err.to_string()))?;
        let payload = table
            .get(key.as_slice())
            .map_err(|err| redb_err(err.to_string()))?;
        payload
            .map(|value| decode_envelope_state_entry(value.value()))
            .transpose()
    }

    /// Scans the authenticated device's contiguous state key range.
    async fn get_envelope_dm_pin_entries(
        &self,
        scope: &EnvelopeSyncScope,
    ) -> Result<Vec<StateEntry>> {
        scope.validate(self.app_id)?;
        let prefix = Self::encode(scope)?;
        let txn = self
            .db_ref()
            .begin_read()
            .map_err(|err| redb_err(err.to_string()))?;
        let table = txn
            .open_table(REDB_ENVELOPE_STATE_ENTRIES)
            .map_err(|err| redb_err(err.to_string()))?;
        let mut entries = Vec::new();
        for row in table
            .range(prefix.as_slice()..)
            .map_err(|err| redb_err(err.to_string()))?
        {
            let (key, value) = row.map_err(|err| redb_err(err.to_string()))?;
            if !key.value().starts_with(&prefix) {
                break;
            }
            let entry = decode_envelope_state_entry(value.value())?;
            if entry
                .entity_key
                .starts_with(super::dialog_pin::DM_STATE_PREFIX)
            {
                entries.push(entry);
            }
        }
        Ok(entries)
    }

    /// Applies a newer state entry through the current write transaction.
    async fn save_envelope_state_entry(
        &self,
        scope: &EnvelopeSyncScope,
        entry: &StateEntry,
    ) -> Result<()> {
        scope.validate(self.app_id)?;
        let key = Self::encode(&(scope, entry.entity_key.as_str()))?;
        let txn = self
            .db_ref()
            .begin_write()
            .map_err(|err| redb_err(err.to_string()))?;
        {
            let mut table = txn
                .open_table(REDB_ENVELOPE_STATE_ENTRIES)
                .map_err(|err| redb_err(err.to_string()))?;
            let previous = table
                .get(key.as_slice())
                .map_err(|err| redb_err(err.to_string()))?
                .map(|value| decode_envelope_state_entry(value.value()))
                .transpose()?;
            if previous.as_ref().is_none_or(|old| old.seq < entry.seq) {
                table
                    .insert(key.as_slice(), entry.encode_to_vec().as_slice())
                    .map_err(|err| redb_err(err.to_string()))?;
            }
        }
        txn.commit().map_err(|err| redb_err(err.to_string()))
    }

    /// Redb keeps the scoped cache in its own table and joins the account transaction.
    fn supports_envelope_dialogs(&self) -> bool {
        true
    }

    /// Reads one dialog or the bootstrap progress for this authenticated scope.
    async fn get_envelope_dialog_record(
        &self,
        scope: &EnvelopeSyncScope,
        peer_id: i64,
    ) -> Result<Option<EnvelopeDialogRecord>> {
        scope.validate(self.app_id)?;
        let key = Self::encode(&(scope, peer_id))?;
        let txn = self
            .db_ref()
            .begin_read()
            .map_err(|err| redb_err(err.to_string()))?;
        let table = txn
            .open_table(REDB_ENVELOPE_DIALOGS)
            .map_err(|err| redb_err(err.to_string()))?;
        let payload = table
            .get(key.as_slice())
            .map_err(|err| redb_err(err.to_string()))?;
        payload
            .map(|data| decode_envelope_dialog_record(data.value()))
            .transpose()
    }

    /// Scans the authenticated key prefix and skips the progress record at key zero.
    async fn list_envelope_dialog_records(
        &self,
        scope: &EnvelopeSyncScope,
    ) -> Result<Vec<EnvelopeDialogRecord>> {
        scope.validate(self.app_id)?;
        let prefix = Self::encode(scope)?;
        let progress_key = Self::encode(&(scope, 0_i64))?;
        let txn = self
            .db_ref()
            .begin_read()
            .map_err(|err| redb_err(err.to_string()))?;
        let table = txn
            .open_table(REDB_ENVELOPE_DIALOGS)
            .map_err(|err| redb_err(err.to_string()))?;
        let mut records = Vec::new();
        for row in table
            .range(prefix.as_slice()..)
            .map_err(|err| redb_err(err.to_string()))?
        {
            let (key, value) = row.map_err(|err| redb_err(err.to_string()))?;
            if !key.value().starts_with(&prefix) {
                break;
            }
            if key.value() != progress_key.as_slice() {
                records.push(decode_envelope_dialog_record(value.value())?);
            }
        }
        Ok(records)
    }

    /// Persists a record through the current scoped write transaction.
    async fn save_envelope_dialog_record(
        &self,
        scope: &EnvelopeSyncScope,
        peer_id: i64,
        record: &EnvelopeDialogRecord,
    ) -> Result<()> {
        scope.validate(self.app_id)?;
        let key = Self::encode(&(scope, peer_id))?;
        let txn = self
            .db_ref()
            .begin_write()
            .map_err(|err| redb_err(err.to_string()))?;
        {
            let mut table = txn
                .open_table(REDB_ENVELOPE_DIALOGS)
                .map_err(|err| redb_err(err.to_string()))?;
            table
                .insert(key.as_slice(), record.encode_to_vec().as_slice())
                .map_err(|err| redb_err(err.to_string()))?;
        }
        txn.commit().map_err(|err| redb_err(err.to_string()))
    }

    /// Deletes the scope's key prefixes through the current reset transaction.
    async fn invalidate_envelope_plain_cache(&self, scope: &EnvelopeSyncScope) -> Result<()> {
        scope.validate(self.app_id)?;
        if self.batch.is_none() {
            return Err(crate::errors::SdkError::Config(
                "Wire2 cache rebuild requires a batch".into(),
            ));
        }
        let prefix = Self::encode(scope)?;
        let txn = self
            .db_ref()
            .begin_write()
            .map_err(|error| redb_err(error.to_string()))?;
        for definition in [
            REDB_ENVELOPE_HISTORY,
            REDB_ENVELOPE_DIALOGS,
            REDB_ENVELOPE_STATE_ENTRIES,
        ] {
            let keys = {
                let read = self
                    .db_ref()
                    .begin_read()
                    .map_err(|error| redb_err(error.to_string()))?;
                let table = read
                    .open_table(definition)
                    .map_err(|error| redb_err(error.to_string()))?;
                let mut keys = Vec::new();
                for row in table
                    .range(prefix.as_slice()..)
                    .map_err(|error| redb_err(error.to_string()))?
                {
                    let (key, _) = row.map_err(|error| redb_err(error.to_string()))?;
                    if !key.value().starts_with(&prefix) {
                        break;
                    }
                    keys.push(key.value().to_vec());
                }
                keys
            };
            let mut table = txn
                .open_table(definition)
                .map_err(|error| redb_err(error.to_string()))?;
            for key in keys {
                table
                    .remove(key.as_slice())
                    .map_err(|error| redb_err(error.to_string()))?;
            }
        }
        txn.commit().map_err(|error| redb_err(error.to_string()))
    }

    /// Stores canonical history independently of legacy message rows.
    fn supports_envelope_history(&self) -> bool {
        true
    }

    /// Reads a bounded canonical range in numeric sequence order.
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
        let mut first = Self::encode(&(scope, peer_id))?;
        let mut last = first.clone();
        first.extend_from_slice(&positions.start().to_be_bytes());
        last.extend_from_slice(&positions.end().to_be_bytes());
        let txn = self
            .db_ref()
            .begin_read()
            .map_err(|err| redb_err(err.to_string()))?;
        let table = txn
            .open_table(REDB_ENVELOPE_HISTORY)
            .map_err(|err| redb_err(err.to_string()))?;
        let rows = table
            .range(first.as_slice()..=last.as_slice())
            .map_err(|err| redb_err(err.to_string()))?;
        let decode =
            |row: std::result::Result<(_, redb::AccessGuard<'_, &[u8]>), redb::StorageError>| {
                row.map(|(_, value)| value.value().to_vec())
                    .map_err(|err| redb_err(err.to_string()))
            };
        if ascending {
            rows.take(limit).map(decode).collect()
        } else {
            rows.rev().take(limit).map(decode).collect()
        }
    }

    /// Appends a big-endian sequence to the encoded identity prefix for ordered range scans.
    async fn save_envelope_history_record(
        &self,
        scope: &EnvelopeSyncScope,
        peer_id: i64,
        position: i64,
        payload: &[u8],
    ) -> Result<()> {
        scope.validate(self.app_id)?;
        let mut key = Self::encode(&(scope, peer_id))?;
        key.extend_from_slice(&position.to_be_bytes());
        let txn = self
            .db_ref()
            .begin_write()
            .map_err(|err| redb_err(err.to_string()))?;
        {
            let mut table = txn
                .open_table(REDB_ENVELOPE_HISTORY)
                .map_err(|err| redb_err(err.to_string()))?;
            table
                .insert(key.as_slice(), payload)
                .map_err(|err| redb_err(err.to_string()))?;
        }
        txn.commit().map_err(|err| redb_err(err.to_string()))
    }

    async fn get_channel_pts(&self, channel_id: i64) -> Result<i32> {
        {
            let db = self.db_ref();
            let key = self.channel_pts_key(channel_id);
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_CHANNEL_PTS_TABLE)
                .map_err(|err| redb_err(format!("failed to open channel pts table: {err}")))?;
            let value = table
                .get(key.as_str())
                .map_err(|err| redb_err(format!("failed to read channel pts: {err}")))?;
            return Ok(value.map(|v| v.value()).unwrap_or(0));
        }
    }

    async fn save_channel_pts(&self, channel_id: i64, pts: i32) -> Result<()> {
        {
            let db = self.db_ref();
            let key = self.channel_pts_key(channel_id);
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table = write_txn
                    .open_table(REDB_CHANNEL_PTS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open channel pts table: {err}")))?;
                table
                    .insert(key.as_str(), pts.max(0))
                    .map_err(|err| redb_err(format!("failed to write channel pts: {err}")))?;
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit channel pts: {err}")))?;
            return Ok(());
        }
    }

    async fn delete_all_channel_pts(&self) -> Result<()> {
        {
            let db = self.db_ref();
            let prefix = format!("cp:{}:", self.app_id);
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table = write_txn
                    .open_table(REDB_CHANNEL_PTS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open channel pts table: {err}")))?;
                let keys: Vec<String> = table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate channel pts table: {err}")))?
                    .filter_map(|entry| entry.ok())
                    .map(|(k, _)| k.value().to_string())
                    .filter(|k| k.starts_with(prefix.as_str()))
                    .collect();
                for key in keys {
                    table.remove(key.as_str()).map_err(|err| {
                        redb_err(format!("failed to remove channel pts key: {err}"))
                    })?;
                }
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit channel pts cleanup: {err}")))?;
            return Ok(());
        }
    }

    async fn upsert_message(&self, message: &LocalMessage) -> Result<()> {
        {
            let db = self.db_ref();
            let key = self.message_key(message.peer_type, message.peer_id, message.message_id);
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut messages_table = write_txn
                    .open_table(REDB_MESSAGES_TABLE)
                    .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
                let mut local_req_table = write_txn
                    .open_table(REDB_MESSAGE_LOCAL_REQ_INDEX_TABLE)
                    .map_err(|err| {
                        redb_err(format!("failed to open local req index table: {err}"))
                    })?;

                let old_blob = messages_table
                    .get(key.as_str())
                    .map_err(|err| redb_err(format!("failed to read existing message: {err}")))?
                    .map(|guard| guard.value().to_vec());
                if let Some(blob) = old_blob {
                    if let Ok(old_message) = Self::decode::<LocalMessage>(blob.as_slice()) {
                        if old_message.local_request_id != message.local_request_id {
                            if let Some(old_req_id) = old_message.local_request_id {
                                let old_req_key = self.message_local_req_key(old_req_id);
                                local_req_table
                                    .remove(old_req_key.as_str())
                                    .map_err(|err| {
                                        redb_err(format!(
                                            "failed to remove old local req index: {err}"
                                        ))
                                    })?;
                            }
                        }
                    }
                }

                let payload = Self::encode(message)?;
                messages_table
                    .insert(key.as_str(), payload.as_slice())
                    .map_err(|err| redb_err(format!("failed to write message: {err}")))?;

                if let Some(local_request_id) = message.local_request_id {
                    let local_req_key = self.message_local_req_key(local_request_id);
                    local_req_table
                        .insert(local_req_key.as_str(), key.as_str())
                        .map_err(|err| {
                            redb_err(format!("failed to update local req index: {err}"))
                        })?;
                }
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit message upsert: {err}")))?;
            return Ok(());
        }
    }

    async fn upsert_messages(&self, messages: &[LocalMessage]) -> Result<()> {
        if messages.is_empty() {
            return Ok(());
        }

        {
            let db = self.db_ref();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut messages_table = write_txn
                    .open_table(REDB_MESSAGES_TABLE)
                    .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
                let mut local_req_table = write_txn
                    .open_table(REDB_MESSAGE_LOCAL_REQ_INDEX_TABLE)
                    .map_err(|err| {
                        redb_err(format!("failed to open local req index table: {err}"))
                    })?;

                for message in messages {
                    let key =
                        self.message_key(message.peer_type, message.peer_id, message.message_id);
                    let old_blob = messages_table
                        .get(key.as_str())
                        .map_err(|err| redb_err(format!("failed to read existing message: {err}")))?
                        .map(|guard| guard.value().to_vec());
                    if let Some(blob) = old_blob {
                        if let Ok(old_message) = Self::decode::<LocalMessage>(blob.as_slice()) {
                            if old_message.local_request_id != message.local_request_id {
                                if let Some(old_req_id) = old_message.local_request_id {
                                    let old_req_key = self.message_local_req_key(old_req_id);
                                    local_req_table.remove(old_req_key.as_str()).map_err(
                                        |err| {
                                            redb_err(format!(
                                                "failed to remove old local req index: {err}"
                                            ))
                                        },
                                    )?;
                                }
                            }
                        }
                    }

                    let payload = Self::encode(message)?;
                    messages_table
                        .insert(key.as_str(), payload.as_slice())
                        .map_err(|err| redb_err(format!("failed to write message: {err}")))?;

                    if let Some(local_request_id) = message.local_request_id {
                        let local_req_key = self.message_local_req_key(local_request_id);
                        local_req_table
                            .insert(local_req_key.as_str(), key.as_str())
                            .map_err(|err| {
                                redb_err(format!("failed to update local req index: {err}"))
                            })?;
                    }
                }
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit messages upsert: {err}")))?;
            return Ok(());
        }
    }

    async fn delete_messages(
        &self,
        peer_type: i32,
        peer_id: i64,
        message_ids: &[i64],
    ) -> Result<()> {
        if message_ids.is_empty() {
            return Ok(());
        }
        {
            let db = self.db_ref();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut messages_table = write_txn
                    .open_table(REDB_MESSAGES_TABLE)
                    .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
                let mut local_req_table = write_txn
                    .open_table(REDB_MESSAGE_LOCAL_REQ_INDEX_TABLE)
                    .map_err(|err| {
                        redb_err(format!("failed to open local req index table: {err}"))
                    })?;

                for message_id in message_ids {
                    let key = self.message_key(peer_type, peer_id, *message_id);
                    let old_blob = messages_table
                        .get(key.as_str())
                        .map_err(|err| redb_err(format!("failed to read existing message: {err}")))?
                        .map(|guard| guard.value().to_vec());
                    if let Some(blob) = old_blob {
                        if let Ok(old_message) = Self::decode::<LocalMessage>(blob.as_slice()) {
                            if let Some(old_req_id) = old_message.local_request_id {
                                let old_req_key = self.message_local_req_key(old_req_id);
                                local_req_table
                                    .remove(old_req_key.as_str())
                                    .map_err(|err| {
                                        redb_err(format!("failed to remove local req index: {err}"))
                                    })?;
                            }
                        }
                    }
                    messages_table
                        .remove(key.as_str())
                        .map_err(|err| redb_err(format!("failed to delete message: {err}")))?;
                }
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit message delete: {err}")))?;
            self.recompute_dialog_after_message_delete(peer_type, peer_id)?;
            return Ok(());
        }
    }

    async fn lookup_message_coords_by_ids(
        &self,
        message_ids: &[i64],
    ) -> Result<Vec<(i32, i64, i64)>> {
        if message_ids.is_empty() {
            return Ok(Vec::new());
        }
        {
            let db = self.db_ref();
            let message_id_set: HashSet<i64> = message_ids.iter().copied().collect();
            let app_prefix = self.message_app_prefix();
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_MESSAGES_TABLE)
                .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
            let mut result = Vec::new();
            for item in table
                .iter()
                .map_err(|err| redb_err(format!("failed to iterate messages: {err}")))?
            {
                let (key, _) =
                    item.map_err(|err| redb_err(format!("failed to read message row: {err}")))?;
                let key_str = key.value();
                if !key_str.starts_with(app_prefix.as_str()) {
                    continue;
                }
                if let Some((_, peer_type, peer_id, message_id)) = Self::parse_message_key(key_str)
                {
                    if message_id_set.contains(&message_id) {
                        result.push((peer_type, peer_id, message_id));
                    }
                }
            }
            return Ok(result);
        }
    }

    async fn delete_messages_by_peer(&self, peer_type: i32, peer_id: i64) -> Result<()> {
        {
            let db = self.db_ref();
            let prefix = self.message_peer_prefix(peer_type, peer_id);
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut messages_table = write_txn
                    .open_table(REDB_MESSAGES_TABLE)
                    .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
                let mut local_req_table = write_txn
                    .open_table(REDB_MESSAGE_LOCAL_REQ_INDEX_TABLE)
                    .map_err(|err| {
                        redb_err(format!("failed to open local req index table: {err}"))
                    })?;

                let mut delete_keys = Vec::new();
                let mut delete_local_req_keys = Vec::new();
                for item in messages_table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate messages: {err}")))?
                {
                    let (key, value) =
                        item.map_err(|err| redb_err(format!("failed to read message row: {err}")))?;
                    let key_str = key.value().to_string();
                    if !key_str.starts_with(prefix.as_str()) {
                        continue;
                    }
                    if let Ok(message) = Self::decode::<LocalMessage>(value.value()) {
                        if let Some(local_request_id) = message.local_request_id {
                            delete_local_req_keys
                                .push(self.message_local_req_key(local_request_id));
                        }
                    }
                    delete_keys.push(key_str);
                }

                for local_req_key in delete_local_req_keys {
                    local_req_table
                        .remove(local_req_key.as_str())
                        .map_err(|err| {
                            redb_err(format!("failed to delete local req index: {err}"))
                        })?;
                }
                for key in delete_keys {
                    messages_table.remove(key.as_str()).map_err(|err| {
                        redb_err(format!("failed to delete message by peer: {err}"))
                    })?;
                }
            }
            write_txn.commit().map_err(|err| {
                redb_err(format!("failed to commit delete messages by peer: {err}"))
            })?;
            self.recompute_dialog_after_message_delete(peer_type, peer_id)?;
            return Ok(());
        }
    }

    async fn delete_all_non_e2e_messages(&self) -> Result<()> {
        {
            let db = self.db_ref();
            let app_prefix = self.message_app_prefix();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut messages_table = write_txn
                    .open_table(REDB_MESSAGES_TABLE)
                    .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
                let mut local_req_table = write_txn
                    .open_table(REDB_MESSAGE_LOCAL_REQ_INDEX_TABLE)
                    .map_err(|err| {
                        redb_err(format!("failed to open local req index table: {err}"))
                    })?;

                let mut delete_keys = Vec::new();
                let mut delete_local_req_keys = Vec::new();
                for item in messages_table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate messages: {err}")))?
                {
                    let (key, value) =
                        item.map_err(|err| redb_err(format!("failed to read message row: {err}")))?;
                    let key_str = key.value().to_string();
                    if !key_str.starts_with(app_prefix.as_str()) {
                        continue;
                    }
                    if let Ok(message) = Self::decode::<LocalMessage>(value.value()) {
                        if message.is_e2e {
                            continue;
                        }
                        if let Some(local_request_id) = message.local_request_id {
                            delete_local_req_keys
                                .push(self.message_local_req_key(local_request_id));
                        }
                    }
                    delete_keys.push(key_str);
                }

                for local_req_key in delete_local_req_keys {
                    local_req_table
                        .remove(local_req_key.as_str())
                        .map_err(|err| {
                            redb_err(format!("failed to delete local req index: {err}"))
                        })?;
                }
                for key in delete_keys {
                    messages_table.remove(key.as_str()).map_err(|err| {
                        redb_err(format!("failed to delete non-e2e message: {err}"))
                    })?;
                }
            }
            write_txn.commit().map_err(|err| {
                redb_err(format!("failed to commit delete non-e2e messages: {err}"))
            })?;
            return Ok(());
        }
    }

    async fn message_exists(&self, peer_type: i32, peer_id: i64, message_id: i64) -> Result<bool> {
        {
            let db = self.db_ref();
            let key = self.message_key(peer_type, peer_id, message_id);
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_MESSAGES_TABLE)
                .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
            return Ok(table
                .get(key.as_str())
                .map_err(|err| redb_err(format!("failed to read message: {err}")))?
                .is_some());
        }
    }

    async fn get_message_by_local_request_id(
        &self,
        local_request_id: i64,
    ) -> Result<Option<LocalMessage>> {
        {
            let db = self.db_ref();
            let local_req_key = self.message_local_req_key(local_request_id);
            let app_prefix = self.message_app_prefix();
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let local_req_table = read_txn
                .open_table(REDB_MESSAGE_LOCAL_REQ_INDEX_TABLE)
                .map_err(|err| redb_err(format!("failed to open local req index table: {err}")))?;
            let messages_table = read_txn
                .open_table(REDB_MESSAGES_TABLE)
                .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;

            if let Some(message_key) = local_req_table
                .get(local_req_key.as_str())
                .map_err(|err| redb_err(format!("failed to read local req index: {err}")))?
            {
                if let Some(blob) = messages_table.get(message_key.value()).map_err(|err| {
                    redb_err(format!("failed to read message by local req: {err}"))
                })? {
                    return Self::decode::<LocalMessage>(blob.value()).map(Some);
                }
            }

            let mut latest: Option<LocalMessage> = None;
            for item in messages_table
                .iter()
                .map_err(|err| redb_err(format!("failed to iterate messages: {err}")))?
            {
                let (key, value) =
                    item.map_err(|err| redb_err(format!("failed to read message row: {err}")))?;
                if !key.value().starts_with(app_prefix.as_str()) {
                    continue;
                }
                let message = Self::decode::<LocalMessage>(value.value())?;
                if message.local_request_id != Some(local_request_id) {
                    continue;
                }
                let take = latest
                    .as_ref()
                    .map(|current| message.created_at > current.created_at)
                    .unwrap_or(true);
                if take {
                    latest = Some(message);
                }
            }
            return Ok(latest);
        }
    }

    async fn get_messages_backward(
        &self,
        peer_type: i32,
        peer_id: i64,
        before_id: i64,
        limit: usize,
    ) -> Result<Vec<LocalMessage>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        {
            let db = self.db_ref();
            let prefix = self.message_peer_prefix(peer_type, peer_id);
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_MESSAGES_TABLE)
                .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
            let mut messages = Vec::new();
            for item in table
                .iter()
                .map_err(|err| redb_err(format!("failed to iterate messages: {err}")))?
            {
                let (key, value) =
                    item.map_err(|err| redb_err(format!("failed to read message row: {err}")))?;
                let key_str = key.value();
                if !key_str.starts_with(prefix.as_str()) {
                    continue;
                }
                let Some((_, _, _, message_id)) = Self::parse_message_key(key_str) else {
                    continue;
                };
                if message_id >= before_id {
                    continue;
                }
                messages.push(Self::decode::<LocalMessage>(value.value())?);
            }
            messages.sort_by(|a, b| b.message_id.cmp(&a.message_id));
            messages.truncate(limit);
            return Ok(messages);
        }
    }

    async fn get_messages_forward(
        &self,
        peer_type: i32,
        peer_id: i64,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<LocalMessage>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        {
            let db = self.db_ref();
            let prefix = self.message_peer_prefix(peer_type, peer_id);
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_MESSAGES_TABLE)
                .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
            let mut messages = Vec::new();
            for item in table
                .iter()
                .map_err(|err| redb_err(format!("failed to iterate messages: {err}")))?
            {
                let (key, value) =
                    item.map_err(|err| redb_err(format!("failed to read message row: {err}")))?;
                let key_str = key.value();
                if !key_str.starts_with(prefix.as_str()) {
                    continue;
                }
                let Some((_, _, _, message_id)) = Self::parse_message_key(key_str) else {
                    continue;
                };
                if message_id <= after_id {
                    continue;
                }
                messages.push(Self::decode::<LocalMessage>(value.value())?);
            }
            messages.sort_by(|a, b| a.message_id.cmp(&b.message_id));
            messages.truncate(limit);
            return Ok(messages);
        }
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
        {
            let db = self.db_ref();
            let prefix = self.message_peer_prefix(peer_type, peer_id);
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_MESSAGES_TABLE)
                .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
            let mut max_id: Option<i64> = None;
            for item in table
                .iter()
                .map_err(|err| redb_err(format!("failed to iterate messages: {err}")))?
            {
                let (key, _) =
                    item.map_err(|err| redb_err(format!("failed to read message row: {err}")))?;
                let key_str = key.value();
                if !key_str.starts_with(prefix.as_str()) {
                    continue;
                }
                let Some((_, _, _, message_id)) = Self::parse_message_key(key_str) else {
                    continue;
                };
                max_id = Some(
                    max_id
                        .map(|curr| curr.max(message_id))
                        .unwrap_or(message_id),
                );
            }
            return Ok(max_id);
        }
    }

    async fn search_messages(&self, query: &str, limit: usize) -> Result<Vec<LocalMessage>> {
        let trimmed = query.trim();
        if trimmed.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        {
            let db = self.db_ref();
            let app_prefix = self.message_app_prefix();
            let query_lower = trimmed.to_lowercase();
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_MESSAGES_TABLE)
                .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
            let mut messages = Vec::new();
            for item in table
                .iter()
                .map_err(|err| redb_err(format!("failed to iterate messages: {err}")))?
            {
                let (key, value) =
                    item.map_err(|err| redb_err(format!("failed to read message row: {err}")))?;
                if !key.value().starts_with(app_prefix.as_str()) {
                    continue;
                }
                let message = Self::decode::<LocalMessage>(value.value())?;
                let Some(text) = message.message_text.as_ref() else {
                    continue;
                };
                if text.to_lowercase().contains(query_lower.as_str()) {
                    messages.push(message);
                }
            }
            messages.sort_by(|a, b| {
                b.date
                    .cmp(&a.date)
                    .then_with(|| b.message_id.cmp(&a.message_id))
            });
            messages.truncate(limit);
            return Ok(messages);
        }
    }

    async fn upsert_dialog(&self, dialog: &LocalDialog) -> Result<()> {
        {
            let db = self.db_ref();
            let key = self.dialog_key(dialog.peer_type, dialog.peer_id);
            let mut record = dialog.clone();
            record.app_id = self.app_id;
            let payload = Self::encode(&record)?;
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table = write_txn
                    .open_table(REDB_DIALOGS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open dialogs table: {err}")))?;
                table
                    .insert(key.as_str(), payload.as_slice())
                    .map_err(|err| redb_err(format!("failed to upsert dialog: {err}")))?;
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit dialog upsert: {err}")))?;
            return Ok(());
        }
    }

    async fn update_dialog_top_message(
        &self,
        peer_type: i32,
        peer_id: i64,
        top_message: i64,
        date: i64,
    ) -> Result<()> {
        {
            let db = self.db_ref();
            let key = self.dialog_key(peer_type, peer_id);
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table = write_txn
                    .open_table(REDB_DIALOGS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open dialogs table: {err}")))?;
                let existing = table
                    .get(key.as_str())
                    .map_err(|err| redb_err(format!("failed to read dialog: {err}")))?
                    .map(|guard| guard.value().to_vec());
                if let Some(blob) = existing {
                    let mut dialog = Self::decode::<LocalDialog>(blob.as_slice())?;
                    dialog.top_message = top_message;
                    dialog.updated_at = date;
                    dialog.app_id = self.app_id;
                    let payload = Self::encode(&dialog)?;
                    table
                        .insert(key.as_str(), payload.as_slice())
                        .map_err(|err| {
                            redb_err(format!("failed to update dialog top message: {err}"))
                        })?;
                }
            }
            write_txn.commit().map_err(|err| {
                redb_err(format!("failed to commit dialog top message update: {err}"))
            })?;
            return Ok(());
        }
    }

    async fn update_dialog_read_state(
        &self,
        peer_type: i32,
        peer_id: i64,
        read_inbox_max: Option<i64>,
        read_outbox_max: Option<i64>,
        unread_count: Option<i32>,
    ) -> Result<()> {
        if read_inbox_max.is_none() && read_outbox_max.is_none() && unread_count.is_none() {
            return Ok(());
        }
        {
            let db = self.db_ref();
            let key = self.dialog_key(peer_type, peer_id);
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table = write_txn
                    .open_table(REDB_DIALOGS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open dialogs table: {err}")))?;
                let existing = table
                    .get(key.as_str())
                    .map_err(|err| redb_err(format!("failed to read dialog: {err}")))?
                    .map(|guard| guard.value().to_vec());
                if let Some(blob) = existing {
                    let mut dialog = Self::decode::<LocalDialog>(blob.as_slice())?;
                    if let Some(value) = read_inbox_max {
                        dialog.read_inbox_max = value;
                    }
                    if let Some(value) = read_outbox_max {
                        dialog.read_outbox_max = value;
                    }
                    if let Some(value) = unread_count {
                        dialog.unread_count = value;
                    }
                    dialog.updated_at = now_seconds();
                    dialog.app_id = self.app_id;
                    let payload = Self::encode(&dialog)?;
                    table
                        .insert(key.as_str(), payload.as_slice())
                        .map_err(|err| {
                            redb_err(format!("failed to update dialog read state: {err}"))
                        })?;
                }
            }
            write_txn.commit().map_err(|err| {
                redb_err(format!("failed to commit dialog read state update: {err}"))
            })?;
            return Ok(());
        }
    }

    async fn get_dialog(&self, peer_type: i32, peer_id: i64) -> Result<Option<LocalDialog>> {
        {
            let db = self.db_ref();
            let key = self.dialog_key(peer_type, peer_id);
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_DIALOGS_TABLE)
                .map_err(|err| redb_err(format!("failed to open dialogs table: {err}")))?;
            let value = table
                .get(key.as_str())
                .map_err(|err| redb_err(format!("failed to read dialog: {err}")))?;
            if let Some(blob) = value {
                return Self::decode::<LocalDialog>(blob.value()).map(Some);
            }
            return Ok(None);
        }
    }

    async fn get_dialogs(
        &self,
        folder_id: i32,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<LocalDialog>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        {
            let db = self.db_ref();
            let prefix = self.dialog_prefix();
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_DIALOGS_TABLE)
                .map_err(|err| redb_err(format!("failed to open dialogs table: {err}")))?;
            let mut dialogs = Vec::new();
            for item in table
                .iter()
                .map_err(|err| redb_err(format!("failed to iterate dialogs: {err}")))?
            {
                let (key, value) =
                    item.map_err(|err| redb_err(format!("failed to read dialog row: {err}")))?;
                if !key.value().starts_with(prefix.as_str()) {
                    continue;
                }
                let dialog = Self::decode::<LocalDialog>(value.value())?;
                if dialog.folder_id == folder_id {
                    dialogs.push(dialog);
                }
            }
            dialogs.sort_by(super::dialog_pin::compare_dialogs);
            if offset >= dialogs.len() {
                return Ok(Vec::new());
            }
            return Ok(dialogs.into_iter().skip(offset).take(limit).collect());
        }
    }

    async fn delete_all_dialogs(&self) -> Result<()> {
        {
            let db = self.db_ref();
            let prefix = self.dialog_prefix();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table = write_txn
                    .open_table(REDB_DIALOGS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open dialogs table: {err}")))?;
                let keys: Vec<String> = table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate dialogs table: {err}")))?
                    .filter_map(|entry| entry.ok())
                    .map(|(k, _)| k.value().to_string())
                    .filter(|key| key.starts_with(prefix.as_str()))
                    .collect();
                for key in keys {
                    table
                        .remove(key.as_str())
                        .map_err(|err| redb_err(format!("failed to remove dialog key: {err}")))?;
                }
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit delete dialogs: {err}")))?;
            return Ok(());
        }
    }

    async fn upsert_users(&self, users: &[LocalUser]) -> Result<()> {
        if users.is_empty() {
            return Ok(());
        }
        {
            let db = self.db_ref();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table = write_txn
                    .open_table(REDB_USERS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open users table: {err}")))?;
                for user in users {
                    let key = self.user_key(user.user_id);
                    let mut record = user.clone();
                    record.app_id = self.app_id;
                    let payload = Self::encode(&record)?;
                    table
                        .insert(key.as_str(), payload.as_slice())
                        .map_err(|err| redb_err(format!("failed to upsert user: {err}")))?;
                }
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit user upsert: {err}")))?;
            return Ok(());
        }
    }

    async fn get_user(&self, user_id: i64) -> Result<Option<LocalUser>> {
        {
            let db = self.db_ref();
            let key = self.user_key(user_id);
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_USERS_TABLE)
                .map_err(|err| redb_err(format!("failed to open users table: {err}")))?;
            let value = table
                .get(key.as_str())
                .map_err(|err| redb_err(format!("failed to read user: {err}")))?;
            if let Some(blob) = value {
                return Self::decode::<LocalUser>(blob.value()).map(Some);
            }
            return Ok(None);
        }
    }

    async fn user_exists(&self, user_id: i64) -> Result<bool> {
        {
            let db = self.db_ref();
            let key = self.user_key(user_id);
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_USERS_TABLE)
                .map_err(|err| redb_err(format!("failed to open users table: {err}")))?;
            return Ok(table
                .get(key.as_str())
                .map_err(|err| redb_err(format!("failed to read user: {err}")))?
                .is_some());
        }
    }

    async fn upsert_contacts(&self, contacts: &[LocalContact]) -> Result<()> {
        if contacts.is_empty() {
            return Ok(());
        }
        {
            let db = self.db_ref();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table = write_txn
                    .open_table(REDB_CONTACTS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open contacts table: {err}")))?;
                for contact in contacts {
                    let key = self.contact_key(contact.user_id);
                    let mut record = contact.clone();
                    record.app_id = self.app_id;
                    let payload = Self::encode(&record)?;
                    table
                        .insert(key.as_str(), payload.as_slice())
                        .map_err(|err| redb_err(format!("failed to upsert contact: {err}")))?;
                }
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit contacts upsert: {err}")))?;
            return Ok(());
        }
    }

    async fn get_contacts(&self) -> Result<Vec<LocalContact>> {
        {
            let db = self.db_ref();
            let prefix = self.contact_prefix();
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_CONTACTS_TABLE)
                .map_err(|err| redb_err(format!("failed to open contacts table: {err}")))?;
            let mut contacts = Vec::new();
            for item in table
                .iter()
                .map_err(|err| redb_err(format!("failed to iterate contacts: {err}")))?
            {
                let (key, value) =
                    item.map_err(|err| redb_err(format!("failed to read contact row: {err}")))?;
                if !key.value().starts_with(prefix.as_str()) {
                    continue;
                }
                contacts.push(Self::decode::<LocalContact>(value.value())?);
            }
            contacts.sort_by(|a, b| {
                b.added_at
                    .cmp(&a.added_at)
                    .then_with(|| a.user_id.cmp(&b.user_id))
            });
            return Ok(contacts);
        }
    }

    async fn delete_contact(&self, user_id: i64) -> Result<()> {
        {
            let db = self.db_ref();
            let key = self.contact_key(user_id);
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table = write_txn
                    .open_table(REDB_CONTACTS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open contacts table: {err}")))?;
                table
                    .remove(key.as_str())
                    .map_err(|err| redb_err(format!("failed to delete contact: {err}")))?;
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit delete contact: {err}")))?;
            return Ok(());
        }
    }

    async fn clear_contacts(&self) -> Result<()> {
        {
            let db = self.db_ref();
            let prefix = self.contact_prefix();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table = write_txn
                    .open_table(REDB_CONTACTS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open contacts table: {err}")))?;
                let keys: Vec<String> = table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate contacts table: {err}")))?
                    .filter_map(|entry| entry.ok())
                    .map(|(k, _)| k.value().to_string())
                    .filter(|key| key.starts_with(prefix.as_str()))
                    .collect();
                for key in keys {
                    table
                        .remove(key.as_str())
                        .map_err(|err| redb_err(format!("failed to clear contact: {err}")))?;
                }
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit clear contacts: {err}")))?;
            return Ok(());
        }
    }

    async fn upsert_chats(&self, chats: &[LocalChat]) -> Result<()> {
        if chats.is_empty() {
            return Ok(());
        }
        {
            let db = self.db_ref();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table = write_txn
                    .open_table(REDB_CHATS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open chats table: {err}")))?;
                for chat in chats {
                    let key = self.chat_key(chat.chat_id);
                    let mut record = chat.clone();
                    record.app_id = self.app_id;
                    let payload = Self::encode(&record)?;
                    table
                        .insert(key.as_str(), payload.as_slice())
                        .map_err(|err| redb_err(format!("failed to upsert chat: {err}")))?;
                }
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit chats upsert: {err}")))?;
            return Ok(());
        }
    }

    async fn get_chat(&self, chat_id: i64) -> Result<Option<LocalChat>> {
        {
            let db = self.db_ref();
            let key = self.chat_key(chat_id);
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_CHATS_TABLE)
                .map_err(|err| redb_err(format!("failed to open chats table: {err}")))?;
            let value = table
                .get(key.as_str())
                .map_err(|err| redb_err(format!("failed to read chat: {err}")))?;
            if let Some(blob) = value {
                return Self::decode::<LocalChat>(blob.value()).map(Some);
            }
            return Ok(None);
        }
    }

    async fn upsert_channels(&self, channels: &[LocalChannel]) -> Result<()> {
        if channels.is_empty() {
            return Ok(());
        }
        {
            let db = self.db_ref();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table = write_txn
                    .open_table(REDB_CHANNELS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open channels table: {err}")))?;
                for channel in channels {
                    let key = self.channel_key(channel.channel_id);
                    let mut record = channel.clone();
                    record.app_id = self.app_id;
                    let payload = Self::encode(&record)?;
                    table
                        .insert(key.as_str(), payload.as_slice())
                        .map_err(|err| redb_err(format!("failed to upsert channel: {err}")))?;
                }
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit channels upsert: {err}")))?;
            return Ok(());
        }
    }

    async fn get_channel(&self, channel_id: i64) -> Result<Option<LocalChannel>> {
        {
            let db = self.db_ref();
            let key = self.channel_key(channel_id);
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_CHANNELS_TABLE)
                .map_err(|err| redb_err(format!("failed to open channels table: {err}")))?;
            let value = table
                .get(key.as_str())
                .map_err(|err| redb_err(format!("failed to read channel: {err}")))?;
            if let Some(blob) = value {
                return Self::decode::<LocalChannel>(blob.value()).map(Some);
            }
            return Ok(None);
        }
    }

    async fn chat_exists(&self, chat_type: i32, chat_id: i64) -> Result<bool> {
        {
            let db = self.db_ref();
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            if chat_type == 3 {
                let key = self.channel_key(chat_id);
                let table = read_txn
                    .open_table(REDB_CHANNELS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open channels table: {err}")))?;
                return Ok(table
                    .get(key.as_str())
                    .map_err(|err| redb_err(format!("failed to read channel key: {err}")))?
                    .is_some());
            }
            let key = self.chat_key(chat_id);
            let table = read_txn
                .open_table(REDB_CHATS_TABLE)
                .map_err(|err| redb_err(format!("failed to open chats table: {err}")))?;
            return Ok(table
                .get(key.as_str())
                .map_err(|err| redb_err(format!("failed to read chat key: {err}")))?
                .is_some());
        }
    }

    async fn create_first_holes(
        &self,
        peer_type: i32,
        peer_id: i64,
        top_message_id: i64,
    ) -> Result<()> {
        if top_message_id <= 1 {
            return Ok(());
        }
        if self.has_holes(peer_type, peer_id).await? {
            return Ok(());
        }
        let holes = vec![MessageHole {
            peer_type,
            peer_id,
            hole_start: 1,
            hole_end: top_message_id.saturating_sub(1),
        }];
        self.replace_message_holes_redb(peer_type, peer_id, holes.as_slice())
    }

    async fn close_holes_in_table(
        &self,
        peer_type: i32,
        peer_id: i64,
        min_id: i64,
        max_id: i64,
    ) -> Result<()> {
        let mut holes = self.load_message_holes_redb(peer_type, peer_id)?;
        close_holes(&mut holes, min_id, max_id);
        self.replace_message_holes_redb(peer_type, peer_id, holes.as_slice())
    }

    async fn close_holes_in_media(
        &self,
        peer_type: i32,
        peer_id: i64,
        media_type: i32,
        min_id: i64,
        max_id: i64,
    ) -> Result<()> {
        let mut holes = self.load_media_holes_redb(peer_type, peer_id, media_type)?;
        close_media_holes(&mut holes, min_id, max_id);
        self.replace_media_holes_redb(peer_type, peer_id, media_type, holes.as_slice())
    }

    async fn done_holes_in_table(&self, peer_type: i32, peer_id: i64, max_id: i64) -> Result<()> {
        let holes = self.load_message_holes_redb(peer_type, peer_id)?;
        let mut next_holes = Vec::with_capacity(holes.len());
        for hole in holes {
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
        self.replace_message_holes_redb(peer_type, peer_id, next_holes.as_slice())
    }

    async fn get_holes(&self, peer_type: i32, peer_id: i64) -> Result<Vec<MessageHole>> {
        self.load_message_holes_redb(peer_type, peer_id)
    }

    async fn delete_all_holes(&self, peer_type: i32, peer_id: i64) -> Result<()> {
        {
            let db = self.db_ref();
            let message_holes_key = self.message_holes_key(peer_type, peer_id);
            let media_prefix = self.media_holes_peer_prefix(peer_type, peer_id);
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut message_holes_table = write_txn
                    .open_table(REDB_MESSAGE_HOLES_TABLE)
                    .map_err(|err| {
                        redb_err(format!("failed to open message holes table: {err}"))
                    })?;
                let mut media_holes_table = write_txn
                    .open_table(REDB_MEDIA_HOLES_TABLE)
                    .map_err(|err| redb_err(format!("failed to open media holes table: {err}")))?;
                message_holes_table
                    .remove(message_holes_key.as_str())
                    .map_err(|err| redb_err(format!("failed to remove message holes: {err}")))?;
                let media_keys: Vec<String> = media_holes_table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate media holes table: {err}")))?
                    .filter_map(|entry| entry.ok())
                    .map(|(k, _)| k.value().to_string())
                    .filter(|k| k.starts_with(media_prefix.as_str()))
                    .collect();
                for key in media_keys {
                    media_holes_table.remove(key.as_str()).map_err(|err| {
                        redb_err(format!("failed to remove media holes key: {err}"))
                    })?;
                }
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit delete holes: {err}")))?;
            return Ok(());
        }
    }

    async fn delete_all_holes_global(&self) -> Result<()> {
        {
            let db = self.db_ref();
            let message_prefix = self.message_holes_prefix();
            let media_prefix = self.media_holes_prefix();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut message_holes_table = write_txn
                    .open_table(REDB_MESSAGE_HOLES_TABLE)
                    .map_err(|err| {
                        redb_err(format!("failed to open message holes table: {err}"))
                    })?;
                let mut media_holes_table = write_txn
                    .open_table(REDB_MEDIA_HOLES_TABLE)
                    .map_err(|err| redb_err(format!("failed to open media holes table: {err}")))?;

                let message_keys: Vec<String> = message_holes_table
                    .iter()
                    .map_err(|err| {
                        redb_err(format!("failed to iterate message holes table: {err}"))
                    })?
                    .filter_map(|entry| entry.ok())
                    .map(|(k, _)| k.value().to_string())
                    .filter(|k| k.starts_with(message_prefix.as_str()))
                    .collect();
                for key in message_keys {
                    message_holes_table.remove(key.as_str()).map_err(|err| {
                        redb_err(format!("failed to remove message holes key: {err}"))
                    })?;
                }

                let media_keys: Vec<String> = media_holes_table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate media holes table: {err}")))?
                    .filter_map(|entry| entry.ok())
                    .map(|(k, _)| k.value().to_string())
                    .filter(|k| k.starts_with(media_prefix.as_str()))
                    .collect();
                for key in media_keys {
                    media_holes_table.remove(key.as_str()).map_err(|err| {
                        redb_err(format!("failed to remove media holes key: {err}"))
                    })?;
                }
            }
            write_txn.commit().map_err(|err| {
                redb_err(format!("failed to commit delete all holes global: {err}"))
            })?;
            return Ok(());
        }
    }

    async fn has_holes(&self, peer_type: i32, peer_id: i64) -> Result<bool> {
        let holes = self.load_message_holes_redb(peer_type, peer_id)?;
        Ok(!holes.is_empty())
    }

    async fn cleanup_for_too_long(&self) -> Result<()> {
        {
            let db = self.db_ref();
            let channel_pts_prefix = format!("cp:{}:", self.app_id);
            let messages_prefix = self.message_app_prefix();
            let local_req_prefix = format!("mlr:{}:", self.app_id);
            let dialogs_prefix = self.dialog_prefix();
            let message_holes_prefix = self.message_holes_prefix();
            let media_holes_prefix = self.media_holes_prefix();
            let pending_updates_prefix = self.pending_update_prefix();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut channel_pts_table = write_txn
                    .open_table(REDB_CHANNEL_PTS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open channel pts table: {err}")))?;
                let mut messages_table = write_txn
                    .open_table(REDB_MESSAGES_TABLE)
                    .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
                let mut local_req_table = write_txn
                    .open_table(REDB_MESSAGE_LOCAL_REQ_INDEX_TABLE)
                    .map_err(|err| {
                        redb_err(format!("failed to open local req index table: {err}"))
                    })?;
                let mut dialogs_table = write_txn
                    .open_table(REDB_DIALOGS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open dialogs table: {err}")))?;
                let mut message_holes_table = write_txn
                    .open_table(REDB_MESSAGE_HOLES_TABLE)
                    .map_err(|err| {
                        redb_err(format!("failed to open message holes table: {err}"))
                    })?;
                let mut media_holes_table = write_txn
                    .open_table(REDB_MEDIA_HOLES_TABLE)
                    .map_err(|err| redb_err(format!("failed to open media holes table: {err}")))?;
                let mut pending_updates_table = write_txn
                    .open_table(REDB_PENDING_UPDATES_TABLE)
                    .map_err(|err| {
                        redb_err(format!("failed to open pending updates table: {err}"))
                    })?;

                let channel_pts_keys: Vec<String> = channel_pts_table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate channel pts table: {err}")))?
                    .filter_map(|entry| entry.ok())
                    .map(|(k, _)| k.value().to_string())
                    .filter(|k| k.starts_with(channel_pts_prefix.as_str()))
                    .collect();
                for key in channel_pts_keys {
                    channel_pts_table.remove(key.as_str()).map_err(|err| {
                        redb_err(format!("failed to remove channel pts key: {err}"))
                    })?;
                }

                let message_keys: Vec<String> = messages_table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate messages table: {err}")))?
                    .filter_map(|entry| entry.ok())
                    .map(|(k, _)| k.value().to_string())
                    .filter(|k| k.starts_with(messages_prefix.as_str()))
                    .collect();
                for key in message_keys {
                    messages_table
                        .remove(key.as_str())
                        .map_err(|err| redb_err(format!("failed to remove message key: {err}")))?;
                }

                let local_req_keys: Vec<String> = local_req_table
                    .iter()
                    .map_err(|err| {
                        redb_err(format!("failed to iterate local req index table: {err}"))
                    })?
                    .filter_map(|entry| entry.ok())
                    .map(|(k, _)| k.value().to_string())
                    .filter(|k| k.starts_with(local_req_prefix.as_str()))
                    .collect();
                for key in local_req_keys {
                    local_req_table.remove(key.as_str()).map_err(|err| {
                        redb_err(format!("failed to remove local req key: {err}"))
                    })?;
                }

                let dialog_keys: Vec<String> = dialogs_table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate dialogs table: {err}")))?
                    .filter_map(|entry| entry.ok())
                    .map(|(k, _)| k.value().to_string())
                    .filter(|k| k.starts_with(dialogs_prefix.as_str()))
                    .collect();
                for key in dialog_keys {
                    dialogs_table
                        .remove(key.as_str())
                        .map_err(|err| redb_err(format!("failed to remove dialog key: {err}")))?;
                }

                let message_hole_keys: Vec<String> = message_holes_table
                    .iter()
                    .map_err(|err| {
                        redb_err(format!("failed to iterate message holes table: {err}"))
                    })?
                    .filter_map(|entry| entry.ok())
                    .map(|(k, _)| k.value().to_string())
                    .filter(|k| k.starts_with(message_holes_prefix.as_str()))
                    .collect();
                for key in message_hole_keys {
                    message_holes_table.remove(key.as_str()).map_err(|err| {
                        redb_err(format!("failed to remove message holes key: {err}"))
                    })?;
                }

                let media_hole_keys: Vec<String> = media_holes_table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate media holes table: {err}")))?
                    .filter_map(|entry| entry.ok())
                    .map(|(k, _)| k.value().to_string())
                    .filter(|k| k.starts_with(media_holes_prefix.as_str()))
                    .collect();
                for key in media_hole_keys {
                    media_holes_table.remove(key.as_str()).map_err(|err| {
                        redb_err(format!("failed to remove media holes key: {err}"))
                    })?;
                }

                let pending_update_keys: Vec<String> = pending_updates_table
                    .iter()
                    .map_err(|err| {
                        redb_err(format!("failed to iterate pending updates table: {err}"))
                    })?
                    .filter_map(|entry| entry.ok())
                    .map(|(k, _)| k.value().to_string())
                    .filter(|k| k.starts_with(pending_updates_prefix.as_str()))
                    .collect();
                for key in pending_update_keys {
                    pending_updates_table.remove(key.as_str()).map_err(|err| {
                        redb_err(format!("failed to remove pending update key: {err}"))
                    })?;
                }
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit cleanup_for_too_long: {err}")))?;
            return Ok(());
        }
    }

    async fn cleanup_channel_for_too_long(&self, channel_id: i64) -> Result<()> {
        {
            let db = self.db_ref();
            let channel_pts_key = self.channel_pts_key(channel_id);
            let message_prefix = self.message_peer_prefix(3, channel_id);
            let dialog_key = self.dialog_key(3, channel_id);
            let message_holes_key = self.message_holes_key(3, channel_id);
            let media_holes_prefix = self.media_holes_peer_prefix(3, channel_id);
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut channel_pts_table = write_txn
                    .open_table(REDB_CHANNEL_PTS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open channel pts table: {err}")))?;
                let mut messages_table = write_txn
                    .open_table(REDB_MESSAGES_TABLE)
                    .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
                let mut local_req_table = write_txn
                    .open_table(REDB_MESSAGE_LOCAL_REQ_INDEX_TABLE)
                    .map_err(|err| {
                        redb_err(format!("failed to open local req index table: {err}"))
                    })?;
                let mut dialogs_table = write_txn
                    .open_table(REDB_DIALOGS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open dialogs table: {err}")))?;
                let mut message_holes_table = write_txn
                    .open_table(REDB_MESSAGE_HOLES_TABLE)
                    .map_err(|err| {
                        redb_err(format!("failed to open message holes table: {err}"))
                    })?;
                let mut media_holes_table = write_txn
                    .open_table(REDB_MEDIA_HOLES_TABLE)
                    .map_err(|err| redb_err(format!("failed to open media holes table: {err}")))?;

                channel_pts_table
                    .remove(channel_pts_key.as_str())
                    .map_err(|err| redb_err(format!("failed to remove channel pts key: {err}")))?;

                let mut delete_message_keys = Vec::new();
                let mut delete_local_req_keys = Vec::new();
                for item in messages_table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate messages table: {err}")))?
                {
                    let (key, value) =
                        item.map_err(|err| redb_err(format!("failed to read message row: {err}")))?;
                    let key_str = key.value().to_string();
                    if !key_str.starts_with(message_prefix.as_str()) {
                        continue;
                    }
                    if let Ok(message) = Self::decode::<LocalMessage>(value.value()) {
                        if let Some(local_request_id) = message.local_request_id {
                            delete_local_req_keys
                                .push(self.message_local_req_key(local_request_id));
                        }
                    }
                    delete_message_keys.push(key_str);
                }
                for local_req_key in delete_local_req_keys {
                    local_req_table
                        .remove(local_req_key.as_str())
                        .map_err(|err| {
                            redb_err(format!("failed to remove local req key: {err}"))
                        })?;
                }
                for key in delete_message_keys {
                    messages_table
                        .remove(key.as_str())
                        .map_err(|err| redb_err(format!("failed to remove message key: {err}")))?;
                }

                dialogs_table
                    .remove(dialog_key.as_str())
                    .map_err(|err| redb_err(format!("failed to remove dialog key: {err}")))?;

                message_holes_table
                    .remove(message_holes_key.as_str())
                    .map_err(|err| {
                        redb_err(format!("failed to remove message holes key: {err}"))
                    })?;

                let media_keys: Vec<String> = media_holes_table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate media holes table: {err}")))?
                    .filter_map(|entry| entry.ok())
                    .map(|(k, _)| k.value().to_string())
                    .filter(|k| k.starts_with(media_holes_prefix.as_str()))
                    .collect();
                for key in media_keys {
                    media_holes_table.remove(key.as_str()).map_err(|err| {
                        redb_err(format!("failed to remove media holes key: {err}"))
                    })?;
                }
            }
            write_txn.commit().map_err(|err| {
                redb_err(format!(
                    "failed to commit cleanup_channel_for_too_long: {err}"
                ))
            })?;
            return Ok(());
        }
    }

    async fn store_pending_update(&self, pending: &PendingUpdate) -> Result<()> {
        {
            let db = self.db_ref();
            let seq_key = self.pending_update_seq_key();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            let update_id = {
                let mut meta_table = write_txn
                    .open_table(REDB_META_I64_TABLE)
                    .map_err(|err| redb_err(format!("failed to open meta table: {err}")))?;
                let current = meta_table
                    .get(seq_key.as_str())
                    .map_err(|err| redb_err(format!("failed to read pending update seq: {err}")))?
                    .map(|v| v.value())
                    .unwrap_or(0);
                let next = current + 1;
                meta_table.insert(seq_key.as_str(), next).map_err(|err| {
                    redb_err(format!("failed to update pending update seq: {err}"))
                })?;
                next
            };
            let key = self.pending_update_key(update_id);
            let payload = Self::encode(pending)?;
            {
                let mut table =
                    write_txn
                        .open_table(REDB_PENDING_UPDATES_TABLE)
                        .map_err(|err| {
                            redb_err(format!("failed to open pending updates table: {err}"))
                        })?;
                table
                    .insert(key.as_str(), payload.as_slice())
                    .map_err(|err| redb_err(format!("failed to write pending update: {err}")))?;
            }
            write_txn.commit().map_err(|err| {
                redb_err(format!("failed to commit pending update insert: {err}"))
            })?;
            return Ok(());
        }
    }

    async fn drain_applicable_pending_updates(
        &self,
        update_type: &str,
        up_to_seq: i64,
    ) -> Result<Vec<PendingUpdate>> {
        {
            let db = self.db_ref();
            let prefix = self.pending_update_prefix();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            let mut matches: Vec<(String, i64, PendingUpdate)> = Vec::new();
            {
                let mut table =
                    write_txn
                        .open_table(REDB_PENDING_UPDATES_TABLE)
                        .map_err(|err| {
                            redb_err(format!("failed to open pending updates table: {err}"))
                        })?;
                for item in table.iter().map_err(|err| {
                    redb_err(format!("failed to iterate pending updates table: {err}"))
                })? {
                    let (key, value) = item.map_err(|err| {
                        redb_err(format!("failed to read pending update row: {err}"))
                    })?;
                    let key_str = key.value().to_string();
                    if !key_str.starts_with(prefix.as_str()) {
                        continue;
                    }
                    let Some((_, update_id)) = Self::parse_pending_update_key(key_str.as_str())
                    else {
                        continue;
                    };
                    let pending = Self::decode::<PendingUpdate>(value.value())?;
                    if pending_update_type_name(pending.update_type) != update_type {
                        continue;
                    }
                    if pending.sequence_value > up_to_seq {
                        continue;
                    }
                    matches.push((key_str, update_id, pending));
                }

                matches.sort_by(|a, b| {
                    a.2.sequence_value
                        .cmp(&b.2.sequence_value)
                        .then_with(|| a.2.received_at.cmp(&b.2.received_at))
                        .then_with(|| a.1.cmp(&b.1))
                });

                for (key, _, _) in &matches {
                    table.remove(key.as_str()).map_err(|err| {
                        redb_err(format!("failed to remove pending update key: {err}"))
                    })?;
                }
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit pending update drain: {err}")))?;
            return Ok(matches.into_iter().map(|(_, _, pending)| pending).collect());
        }
    }

    async fn cleanup_expired_pending_updates(&self) -> Result<()> {
        {
            let db = self.db_ref();
            let prefix = self.pending_update_prefix();
            let now = now_seconds();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table =
                    write_txn
                        .open_table(REDB_PENDING_UPDATES_TABLE)
                        .map_err(|err| {
                            redb_err(format!("failed to open pending updates table: {err}"))
                        })?;
                let mut delete_keys = Vec::new();
                for item in table.iter().map_err(|err| {
                    redb_err(format!("failed to iterate pending updates table: {err}"))
                })? {
                    let (key, value) = item.map_err(|err| {
                        redb_err(format!("failed to read pending update row: {err}"))
                    })?;
                    let key_str = key.value().to_string();
                    if !key_str.starts_with(prefix.as_str()) {
                        continue;
                    }
                    let pending = Self::decode::<PendingUpdate>(value.value())?;
                    if pending.expires_at <= now {
                        delete_keys.push(key_str);
                    }
                }
                for key in delete_keys {
                    table.remove(key.as_str()).map_err(|err| {
                        redb_err(format!("failed to remove expired pending update: {err}"))
                    })?;
                }
            }
            write_txn.commit().map_err(|err| {
                redb_err(format!("failed to commit pending updates cleanup: {err}"))
            })?;
            return Ok(());
        }
    }

    async fn insert_pending_request(
        &self,
        method_id: i32,
        method_name: &str,
        params: &[u8],
        priority: i32,
        depends_on: Option<i64>,
    ) -> Result<i64> {
        {
            let db = self.db_ref();
            let seq_key = self.pending_request_seq_key();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;

            let local_request_id = {
                let mut meta_table = write_txn
                    .open_table(REDB_META_I64_TABLE)
                    .map_err(|err| redb_err(format!("failed to open meta table: {err}")))?;
                let current = meta_table
                    .get(seq_key.as_str())
                    .map_err(|err| redb_err(format!("failed to read pending request seq: {err}")))?
                    .map(|v| v.value())
                    .unwrap_or(0);
                let next = current + 1;
                meta_table.insert(seq_key.as_str(), next).map_err(|err| {
                    redb_err(format!("failed to update pending request seq: {err}"))
                })?;
                next
            };

            let request = PendingRequest {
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
            };
            let key = self.pending_request_key(local_request_id);
            let payload = Self::encode(&request)?;

            {
                let mut table =
                    write_txn
                        .open_table(REDB_PENDING_REQUESTS_TABLE)
                        .map_err(|err| {
                            redb_err(format!("failed to open pending requests table: {err}"))
                        })?;
                table
                    .insert(key.as_str(), payload.as_slice())
                    .map_err(|err| redb_err(format!("failed to insert pending request: {err}")))?;
            }

            write_txn.commit().map_err(|err| {
                redb_err(format!("failed to commit pending request insert: {err}"))
            })?;
            return Ok(local_request_id);
        }
    }

    async fn get_pending_requests(&self) -> Result<Vec<PendingRequest>> {
        {
            let db = self.db_ref();
            let prefix = self.pending_request_prefix();
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_PENDING_REQUESTS_TABLE)
                .map_err(|err| redb_err(format!("failed to open pending requests table: {err}")))?;
            let mut requests = Vec::new();
            for item in table
                .iter()
                .map_err(|err| redb_err(format!("failed to iterate pending requests: {err}")))?
            {
                let (key, value) = item.map_err(|err| {
                    redb_err(format!("failed to read pending request row: {err}"))
                })?;
                if !key.value().starts_with(prefix.as_str()) {
                    continue;
                }
                let request = Self::decode::<PendingRequest>(value.value())?;
                requests.push(request);
            }

            requests.sort_by(|a, b| {
                b.priority
                    .cmp(&a.priority)
                    .then_with(|| a.created_at.cmp(&b.created_at))
                    .then_with(|| a.local_request_id.cmp(&b.local_request_id))
            });
            return Ok(requests);
        }
    }

    async fn update_pending_status(&self, local_request_id: i64, status: i32) -> Result<()> {
        {
            let db = self.db_ref();
            let key = self.pending_request_key(local_request_id);
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table =
                    write_txn
                        .open_table(REDB_PENDING_REQUESTS_TABLE)
                        .map_err(|err| {
                            redb_err(format!("failed to open pending requests table: {err}"))
                        })?;
                let existing_blob = table
                    .get(key.as_str())
                    .map_err(|err| redb_err(format!("failed to read pending request: {err}")))?
                    .map(|guard| guard.value().to_vec());
                if let Some(blob) = existing_blob {
                    let mut request = Self::decode::<PendingRequest>(blob.as_slice())?;
                    request.status = pending_request_status_from_i32(status);
                    if status == PendingRequestStatus::Failed as i32 {
                        request.retry_count += 1;
                    }
                    let payload = Self::encode(&request)?;
                    table
                        .insert(key.as_str(), payload.as_slice())
                        .map_err(|err| {
                            redb_err(format!("failed to update pending request status: {err}"))
                        })?;
                }
            }
            write_txn.commit().map_err(|err| {
                redb_err(format!(
                    "failed to commit pending request status update: {err}"
                ))
            })?;
            return Ok(());
        }
    }

    async fn reset_sending_requests_to_pending(&self) -> Result<()> {
        {
            let db = self.db_ref();
            let prefix = self.pending_request_prefix();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table =
                    write_txn
                        .open_table(REDB_PENDING_REQUESTS_TABLE)
                        .map_err(|err| {
                            redb_err(format!("failed to open pending requests table: {err}"))
                        })?;
                let mut updates = Vec::new();
                for item in table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate pending requests: {err}")))?
                {
                    let (key, value) = item.map_err(|err| {
                        redb_err(format!("failed to read pending request row: {err}"))
                    })?;
                    if !key.value().starts_with(prefix.as_str()) {
                        continue;
                    }
                    let mut request = Self::decode::<PendingRequest>(value.value())?;
                    if request.status == PendingRequestStatus::Sending {
                        request.status = PendingRequestStatus::Pending;
                        updates.push((key.value().to_string(), request));
                    }
                }
                for (key, request) in updates {
                    let payload = Self::encode(&request)?;
                    table
                        .insert(key.as_str(), payload.as_slice())
                        .map_err(|err| {
                            redb_err(format!("failed to reset sending request: {err}"))
                        })?;
                }
            }
            write_txn
                .commit()
                .map_err(|err| redb_err(format!("failed to commit sending reset: {err}")))?;
            return Ok(());
        }
    }

    async fn delete_pending_request(&self, local_request_id: i64) -> Result<()> {
        {
            let db = self.db_ref();
            let key = self.pending_request_key(local_request_id);
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table =
                    write_txn
                        .open_table(REDB_PENDING_REQUESTS_TABLE)
                        .map_err(|err| {
                            redb_err(format!("failed to open pending requests table: {err}"))
                        })?;
                table
                    .remove(key.as_str())
                    .map_err(|err| redb_err(format!("failed to delete pending request: {err}")))?;
            }
            write_txn.commit().map_err(|err| {
                redb_err(format!("failed to commit pending request delete: {err}"))
            })?;
            return Ok(());
        }
    }
    async fn get_schema_version(&self) -> Result<i32> {
        {
            let db = self.db_ref();
            let key = self.schema_version_key();
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let table = read_txn
                .open_table(REDB_META_I64_TABLE)
                .map_err(|err| redb_err(format!("failed to open meta table: {err}")))?;
            let value = table
                .get(key.as_str())
                .map_err(|err| redb_err(format!("failed to read schema version: {err}")))?
                .map(|guard| guard.value())
                .unwrap_or(0);
            return Ok(value.clamp(0, i64::from(i32::MAX)) as i32);
        }
    }
    async fn migrate_to_latest(&self) -> Result<()> {
        {
            let db = self.db_ref();
            let key = self.schema_version_key();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut table = write_txn
                    .open_table(REDB_META_I64_TABLE)
                    .map_err(|err| redb_err(format!("failed to open meta table: {err}")))?;
                let current = table
                    .get(key.as_str())
                    .map_err(|err| redb_err(format!("failed to read schema version: {err}")))?
                    .map(|guard| guard.value())
                    .unwrap_or(0);
                let target = current.max(i64::from(REDB_SCHEMA_VERSION_LATEST));
                table
                    .insert(key.as_str(), target)
                    .map_err(|err| redb_err(format!("failed to write schema version: {err}")))?;
            }
            write_txn.commit().map_err(|err| {
                redb_err(format!("failed to commit schema migration marker: {err}"))
            })?;
            return Ok(());
        }
    }
    async fn run_data_retention_cleanup(
        &self,
        max_message_age_days: Option<u64>,
        max_messages_per_dialog: Option<u64>,
        max_total_messages: Option<u64>,
        now_ts: i64,
        vacuum_interval_secs: i64,
    ) -> Result<UpdatesDataCleanupStats> {
        {
            let db = self.db_ref();
            let mut stats = UpdatesDataCleanupStats::default();
            let messages_prefix = self.message_app_prefix();
            let dialogs_prefix = self.dialog_prefix();
            let (message_rows, dialog_rows) = {
                let read_txn = db
                    .begin_read()
                    .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
                let messages_table = read_txn
                    .open_table(REDB_MESSAGES_TABLE)
                    .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
                let dialogs_table = read_txn
                    .open_table(REDB_DIALOGS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open dialogs table: {err}")))?;

                let mut messages = Vec::new();
                for item in messages_table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate messages table: {err}")))?
                {
                    let (key, value) =
                        item.map_err(|err| redb_err(format!("failed to read message row: {err}")))?;
                    let key_str = key.value().to_string();
                    if !key_str.starts_with(messages_prefix.as_str()) {
                        continue;
                    }
                    let message = Self::decode::<LocalMessage>(value.value()).map_err(|err| {
                        redb_err(format!(
                            "failed to decode message during retention cleanup (key={key_str}): {err}"
                        ))
                    })?;
                    messages.push((key_str, message));
                }

                let mut dialogs = Vec::new();
                for item in dialogs_table
                    .iter()
                    .map_err(|err| redb_err(format!("failed to iterate dialogs table: {err}")))?
                {
                    let (key, value) =
                        item.map_err(|err| redb_err(format!("failed to read dialog row: {err}")))?;
                    let key_str = key.value().to_string();
                    if !key_str.starts_with(dialogs_prefix.as_str()) {
                        continue;
                    }
                    let dialog = Self::decode::<LocalDialog>(value.value()).map_err(|err| {
                        redb_err(format!(
                            "failed to decode dialog during retention cleanup (key={key_str}): {err}"
                        ))
                    })?;
                    dialogs.push((key_str, dialog));
                }
                (messages, dialogs)
            };

            let local_request_by_message_key: HashMap<String, Option<i64>> = message_rows
                .iter()
                .map(|(key, message)| (key.clone(), message.local_request_id))
                .collect();

            let mut to_delete: HashSet<String> = HashSet::new();

            if let Some(days) = max_message_age_days {
                let cutoff = now_ts.saturating_sub(
                    i64::try_from(days)
                        .unwrap_or(i64::MAX)
                        .saturating_mul(24 * 60 * 60),
                );
                let mut deleted = 0u64;
                for (key, message) in &message_rows {
                    if message.is_e2e {
                        continue;
                    }
                    if message.date < cutoff && to_delete.insert(key.clone()) {
                        deleted = deleted.saturating_add(1);
                    }
                }
                stats.deleted_by_age = deleted;
            }

            if let Some(limit_raw) = max_messages_per_dialog {
                let mut deleted = 0u64;
                if limit_raw == 0 {
                    for (key, message) in &message_rows {
                        if message.is_e2e {
                            continue;
                        }
                        if to_delete.insert(key.clone()) {
                            deleted = deleted.saturating_add(1);
                        }
                    }
                } else {
                    let limit = usize::try_from(limit_raw).unwrap_or(usize::MAX);
                    let mut rows_by_peer: HashMap<(i32, i64), Vec<(String, i64)>> = HashMap::new();
                    for (key, message) in &message_rows {
                        if message.is_e2e || to_delete.contains(key) {
                            continue;
                        }
                        rows_by_peer
                            .entry((message.peer_type, message.peer_id))
                            .or_default()
                            .push((key.clone(), message.message_id));
                    }
                    for rows in rows_by_peer.values_mut() {
                        rows.sort_by(|a, b| b.1.cmp(&a.1));
                        if rows.len() <= limit {
                            continue;
                        }
                        for (key, _) in rows.iter().skip(limit) {
                            if to_delete.insert(key.clone()) {
                                deleted = deleted.saturating_add(1);
                            }
                        }
                    }
                }
                stats.deleted_by_dialog_cap = deleted;
            }

            if let Some(limit_raw) = max_total_messages {
                let mut deleted = 0u64;
                if limit_raw == 0 {
                    for (key, message) in &message_rows {
                        if message.is_e2e {
                            continue;
                        }
                        if to_delete.insert(key.clone()) {
                            deleted = deleted.saturating_add(1);
                        }
                    }
                } else {
                    let limit = usize::try_from(limit_raw).unwrap_or(usize::MAX);
                    let mut ranked = Vec::new();
                    for (key, message) in &message_rows {
                        if message.is_e2e || to_delete.contains(key) {
                            continue;
                        }
                        ranked.push((key.clone(), message.date, message.message_id));
                    }
                    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
                    if ranked.len() > limit {
                        for (key, _, _) in ranked.iter().skip(limit) {
                            if to_delete.insert(key.clone()) {
                                deleted = deleted.saturating_add(1);
                            }
                        }
                    }
                }
                stats.deleted_by_total_cap = deleted;
            }

            let mut deleted_by_ttl = 0u64;
            for (key, message) in &message_rows {
                if to_delete.contains(key) {
                    continue;
                }
                let Some(ttl_period) = message.ttl_period else {
                    continue;
                };
                if ttl_period <= 0 {
                    continue;
                }
                if message.date.saturating_add(i64::from(ttl_period)) <= now_ts
                    && to_delete.insert(key.clone())
                {
                    deleted_by_ttl = deleted_by_ttl.saturating_add(1);
                }
            }
            stats.deleted_by_ttl = deleted_by_ttl;

            let mut max_message_by_peer: HashMap<(i32, i64), i64> = HashMap::new();
            for (key, message) in &message_rows {
                if to_delete.contains(key) {
                    continue;
                }
                max_message_by_peer
                    .entry((message.peer_type, message.peer_id))
                    .and_modify(|current| {
                        if message.message_id > *current {
                            *current = message.message_id;
                        }
                    })
                    .or_insert(message.message_id);
            }

            let dialog_refresh_ts = now_seconds();
            let write_txn = db
                .begin_write()
                .map_err(|err| redb_err(format!("failed to begin write txn: {err}")))?;
            {
                let mut messages_table = write_txn
                    .open_table(REDB_MESSAGES_TABLE)
                    .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
                let mut local_req_table = write_txn
                    .open_table(REDB_MESSAGE_LOCAL_REQ_INDEX_TABLE)
                    .map_err(|err| {
                        redb_err(format!("failed to open local req index table: {err}"))
                    })?;
                let mut dialogs_table = write_txn
                    .open_table(REDB_DIALOGS_TABLE)
                    .map_err(|err| redb_err(format!("failed to open dialogs table: {err}")))?;

                for key in &to_delete {
                    if let Some(Some(local_request_id)) = local_request_by_message_key.get(key) {
                        let local_req_key = self.message_local_req_key(*local_request_id);
                        local_req_table
                            .remove(local_req_key.as_str())
                            .map_err(|err| {
                                redb_err(format!("failed to remove local req key: {err}"))
                            })?;
                    }
                    messages_table
                        .remove(key.as_str())
                        .map_err(|err| redb_err(format!("failed to remove message key: {err}")))?;
                }

                for (dialog_key, mut dialog) in dialog_rows {
                    dialog.top_message = max_message_by_peer
                        .get(&(dialog.peer_type, dialog.peer_id))
                        .copied()
                        .unwrap_or(0);
                    dialog.updated_at = dialog_refresh_ts;
                    dialog.app_id = self.app_id;
                    let payload = Self::encode(&dialog)?;
                    dialogs_table
                        .insert(dialog_key.as_str(), payload.as_slice())
                        .map_err(|err| redb_err(format!("failed to update dialog row: {err}")))?;
                }
            }

            write_txn.commit().map_err(|err| {
                redb_err(format!("failed to commit retention cleanup txn: {err}"))
            })?;
            stats.integrity_ok = true;
            stats.vacuum_executed = false;
            let _ = vacuum_interval_secs;
            stats.database_size_bytes = self.storage_files_size_bytes()?;
            return Ok(stats);
        }
    }
    async fn get_database_size_bytes(&self) -> Result<u64> {
        self.storage_files_size_bytes()
    }
    async fn get_storage_stats(&self) -> Result<UpdatesStorageStats> {
        {
            let db = self.db_ref();
            let messages_prefix = self.message_app_prefix();
            let dialogs_prefix = self.dialog_prefix();
            let read_txn = db
                .begin_read()
                .map_err(|err| redb_err(format!("failed to begin read txn: {err}")))?;
            let messages_table = read_txn
                .open_table(REDB_MESSAGES_TABLE)
                .map_err(|err| redb_err(format!("failed to open messages table: {err}")))?;
            let dialogs_table = read_txn
                .open_table(REDB_DIALOGS_TABLE)
                .map_err(|err| redb_err(format!("failed to open dialogs table: {err}")))?;

            let message_count = messages_table
                .iter()
                .map_err(|err| redb_err(format!("failed to iterate messages table: {err}")))?
                .filter_map(|entry| entry.ok())
                .map(|(key, _)| key.value().to_string())
                .filter(|key| key.starts_with(messages_prefix.as_str()))
                .count() as u64;
            let dialog_count = dialogs_table
                .iter()
                .map_err(|err| redb_err(format!("failed to iterate dialogs table: {err}")))?
                .filter_map(|entry| entry.ok())
                .map(|(key, _)| key.value().to_string())
                .filter(|key| key.starts_with(dialogs_prefix.as_str()))
                .count() as u64;

            return Ok(UpdatesStorageStats {
                database_size_bytes: self.storage_files_size_bytes()?,
                message_count,
                dialog_count,
            });
        }
    }
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
struct MediaHole {
    peer_type: i32,
    peer_id: i64,
    media_type: i32,
    hole_start: i64,
    hole_end: i64,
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

fn close_media_holes(holes: &mut Vec<MediaHole>, min_id: i64, max_id: i64) {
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
            next_holes.push(MediaHole {
                peer_type: hole.peer_type,
                peer_id: hole.peer_id,
                media_type: hole.media_type,
                hole_start: hole.hole_start,
                hole_end: min_id.saturating_sub(1),
            });
        }
        if max_id < hole.hole_end {
            next_holes.push(MediaHole {
                peer_type: hole.peer_type,
                peer_id: hole.peer_id,
                media_type: hole.media_type,
                hole_start: max_id.saturating_add(1),
                hole_end: hole.hole_end,
            });
        }
    }
    *holes = next_holes;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::storage::UpdatesStorage;
    use crate::updates::sync_manager::tests::{
        encode_difference_response_with_message, short_message_update, MockRpcTransport,
    };
    use crate::updates::types::{
        LocalChannel, LocalChat, LocalContact, LocalDialog, LocalMessage, LocalUpdatesState,
        LocalUser, PendingRequestStatus, PendingUpdate, PendingUpdateType, UserStatus,
    };
    use tempfile::tempdir;

    /// Reopens independent account/device cursors in the default native storage backend.
    #[tokio::test]
    async fn should_reopen_separate_envelope_cursors_for_each_account_and_device() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("scoped-updates.redb");
        let path = file.to_str().unwrap();
        let storage = RedbUpdatesStorage::open_with_app_id(path, 91).unwrap();
        let first = EnvelopeSyncScope {
            app_id: 91,
            account_ref: "account-1".into(),
            device_ref: "device-1".into(),
        };
        let second = EnvelopeSyncScope {
            account_ref: "account-2".into(),
            ..first.clone()
        };
        let another_device = EnvelopeSyncScope {
            device_ref: "device-2".into(),
            ..first.clone()
        };
        let legacy = LocalUpdatesState {
            app_id: 91,
            pts: 18,
            ..Default::default()
        };
        let first_state = LocalUpdatesState {
            app_id: 91,
            qts: (1_i64 << 53) + 11,
            ..Default::default()
        };
        let second_state = LocalUpdatesState {
            qts: first_state.qts + 12,
            ..first_state
        };
        storage.save_updates_state(&legacy).await.unwrap();
        storage
            .save_envelope_sync_state(&first, &first_state)
            .await
            .unwrap();
        storage
            .save_envelope_sync_state(&second, &second_state)
            .await
            .unwrap();
        storage
            .save_envelope_acked_qts(&first, first_state.qts - 2)
            .await
            .unwrap();
        storage
            .save_envelope_acked_qts(&first, first_state.qts - 3)
            .await
            .unwrap();
        drop(storage);

        let reopened = RedbUpdatesStorage::open_with_app_id(path, 91).unwrap();
        assert_eq!(
            reopened.get_envelope_sync_state(&first).await.unwrap(),
            Some(first_state)
        );
        assert_eq!(
            reopened.get_envelope_sync_state(&second).await.unwrap(),
            Some(second_state)
        );
        assert_eq!(
            reopened
                .get_envelope_sync_state(&another_device)
                .await
                .unwrap(),
            None
        );
        assert_eq!(reopened.get_updates_state().await.unwrap(), legacy);
        assert_eq!(
            reopened.get_envelope_acked_qts(&first).await.unwrap(),
            Some(first_state.qts - 2)
        );
        assert_eq!(
            reopened.get_envelope_acked_qts(&second).await.unwrap(),
            None
        );
        assert_eq!(
            reopened
                .get_envelope_acked_qts(&another_device)
                .await
                .unwrap(),
            None
        );
        let reset_cursor = LocalUpdatesState {
            qts: first_state.qts - 4,
            ..first_state
        };
        assert!(reopened
            .try_commit_owned_batch(Box::new(super::super::envelope_reset::ResetInboxPosition {
                scope: first.clone(),
                cursor: reset_cursor,
            }))
            .await
            .unwrap());
        drop(reopened);

        let reopened = RedbUpdatesStorage::open_with_app_id(path, 91).unwrap();
        assert_eq!(
            reopened.get_envelope_sync_state(&first).await.unwrap(),
            Some(reset_cursor)
        );
        assert_eq!(
            reopened.get_envelope_acked_qts(&first).await.unwrap(),
            Some(reset_cursor.qts)
        );
        assert_eq!(
            reopened.get_envelope_sync_state(&second).await.unwrap(),
            Some(second_state)
        );
        let wrong_app = EnvelopeSyncScope {
            app_id: 92,
            ..first
        };
        assert!(reopened.get_envelope_sync_state(&wrong_app).await.is_err());
    }

    /// Writes or removes the intentionally invalid dialog row used by rollback tests.
    fn set_invalid_dialog(storage: &RedbUpdatesStorage, key: &str, present: bool) {
        let txn = storage.db_ref().begin_write().unwrap();
        let mut table = txn.open_table(REDB_DIALOGS_TABLE).unwrap();
        if present {
            table.insert(key, &[0_u8][..]).unwrap();
        } else {
            table.remove(key).unwrap();
        }
        drop(table);
        txn.commit().unwrap();
    }

    /// Exercises the SDK difference path against a real redb decode error after a message write.
    #[tokio::test]
    async fn should_rollback_a_redb_difference_when_a_later_read_fails() {
        use crate::updates::{UpdatesConfig, UpdatesSyncManager};

        let dir = tempdir().unwrap();
        let path = dir.path().join("updates.redb");
        let path = path.to_str().unwrap();
        let app_id = 91;
        let storage = Arc::new(RedbUpdatesStorage::open_with_app_id(path, app_id).unwrap());
        storage
            .save_updates_state(&LocalUpdatesState {
                app_id,
                pts: 1,
                date: 122,
                seq: 6,
                ..Default::default()
            })
            .await
            .unwrap();
        storage.create_first_holes(1, 8801, 602).await.unwrap();
        let dialog_key = storage.dialog_key(1, 8801);
        set_invalid_dialog(&storage, &dialog_key, true);
        let page = encode_difference_response_with_message(8801, 601, "welcome", 2, 0, 123, 7);
        let rpc = Arc::new(MockRpcTransport::with_responses(vec![page.clone(), page]));
        let manager = UpdatesSyncManager::new(
            storage.clone(),
            rpc,
            UpdatesConfig {
                reconnect_get_difference: false,
                ..Default::default()
            },
        );
        manager.initialize().await.unwrap();

        let error = manager.trigger_get_difference().await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("failed to deserialize redb value"),
            "{error}"
        );
        assert!(!storage.message_exists(1, 8801, 601).await.unwrap());
        assert_eq!(storage.get_updates_state().await.unwrap().pts, 1);
        assert_eq!(manager.state_snapshot().pts, 1);
        assert_eq!(storage.get_holes(1, 8801).await.unwrap()[0].hole_end, 601);

        set_invalid_dialog(&storage, &dialog_key, false);
        let summary = manager.trigger_get_difference_with_summary().await.unwrap();
        assert_eq!(summary.new_messages_applied, 1);
        drop(manager);
        drop(storage);

        let reopened = RedbUpdatesStorage::open_with_app_id(path, app_id).unwrap();
        assert_eq!(reopened.get_updates_state().await.unwrap().pts, 2);
        assert!(reopened.message_exists(1, 8801, 601).await.unwrap());
        let dialog = reopened.get_dialog(1, 8801).await.unwrap().unwrap();
        assert_eq!((dialog.top_message, dialog.unread_count), (601, 1));
        assert_eq!(reopened.get_holes(1, 8801).await.unwrap()[0].hole_end, 600);
    }

    /// A live short message uses the default redb batch and can be retried after a storage error.
    #[tokio::test]
    async fn should_rollback_a_redb_live_packet_when_its_dialog_cannot_be_read() {
        use crate::updates::{UpdatesConfig, UpdatesSyncManager};

        let dir = tempdir().unwrap();
        let path = dir.path().join("updates.redb");
        let path = path.to_str().unwrap();
        let storage = Arc::new(RedbUpdatesStorage::open_with_app_id(path, 91).unwrap());
        let dialog_key = storage.dialog_key(1, 8801);
        set_invalid_dialog(&storage, &dialog_key, true);
        let manager = UpdatesSyncManager::new(
            storage.clone(),
            Arc::new(MockRpcTransport::with_responses(Vec::new())),
            UpdatesConfig::default(),
        );
        let push = short_message_update(8801, 601, "welcome", 1, 1, 123);

        let error = manager.handle_updates(&push).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("failed to deserialize redb value"),
            "{error}"
        );
        assert!(!storage.message_exists(1, 8801, 601).await.unwrap());
        assert_eq!(storage.get_updates_state().await.unwrap().pts, 0);
        assert_eq!(manager.state_snapshot().pts, 0);

        set_invalid_dialog(&storage, &dialog_key, false);
        manager.handle_updates(&push).await.unwrap();
        drop(manager);
        drop(storage);

        let reopened = RedbUpdatesStorage::open_with_app_id(path, 91).unwrap();
        assert_eq!(reopened.get_updates_state().await.unwrap().pts, 1);
        assert!(reopened.message_exists(1, 8801, 601).await.unwrap());
        let dialog = reopened.get_dialog(1, 8801).await.unwrap().unwrap();
        assert_eq!((dialog.top_message, dialog.unread_count), (601, 1));
    }

    fn sample_dialog(
        peer_type: i32,
        peer_id: i64,
        folder_id: i32,
        pinned_order: i32,
        updated_at: i64,
    ) -> LocalDialog {
        LocalDialog {
            app_id: 0,
            peer_type,
            peer_id,
            top_message: 10,
            read_inbox_max: 3,
            read_outbox_max: 4,
            unread_count: 5,
            unread_mentions: 0,
            unread_reactions: 0,
            pts: 100,
            folder_id,
            ttl_period: None,
            has_draft: false,
            pinned_order,
            is_pinned: pinned_order > 0,
            is_unread_mark: false,
            notify_mute_until: None,
            notify_settings: None,
            updated_at,
        }
    }

    fn sample_user(user_id: i64, first_name: &str) -> LocalUser {
        LocalUser {
            app_id: 0,
            user_id,
            access_hash: 1,
            first_name: first_name.to_string(),
            last_name: String::new(),
            username: Some(format!("user_{user_id}")),
            phone: None,
            photo_id: None,
            photo_stripped: None,
            status: UserStatus::Online {
                expires: 1_700_000_000,
            },
            is_bot: false,
            is_verified: false,
            is_premium: false,
            is_scam: false,
            is_fake: false,
            is_deleted: false,
            is_restricted: false,
            raw_data: None,
            updated_at: 1_700_000_000,
        }
    }

    fn sample_contact(user_id: i64, added_at: i64) -> LocalContact {
        LocalContact {
            app_id: 0,
            user_id,
            is_mutual: true,
            is_close_friend: false,
            added_at,
        }
    }

    fn sample_chat(chat_id: i64, title: &str) -> LocalChat {
        LocalChat {
            app_id: 0,
            chat_id,
            title: title.to_string(),
            photo_id: None,
            photo_stripped: None,
            participants_count: 3,
            date: 1_700_000_000,
            version: 1,
            is_creator: false,
            is_left: false,
            is_deactivated: false,
            admin_rights: 0,
            default_banned_rights: 0,
            raw_data: None,
            updated_at: 1_700_000_100,
        }
    }

    fn sample_channel(channel_id: i64, title: &str) -> LocalChannel {
        LocalChannel {
            app_id: 0,
            channel_id,
            access_hash: 9,
            title: title.to_string(),
            username: Some(format!("channel_{channel_id}")),
            photo_id: None,
            photo_stripped: None,
            date: 1_700_000_000,
            participants_count: Some(100),
            is_broadcast: false,
            is_megagroup: true,
            is_gigagroup: false,
            is_forum: false,
            is_creator: false,
            is_left: false,
            is_verified: false,
            is_restricted: false,
            admin_rights: 0,
            banned_rights: 0,
            default_banned_rights: 0,
            raw_data: None,
            updated_at: 1_700_000_200,
        }
    }

    fn sample_message(
        peer_type: i32,
        peer_id: i64,
        message_id: i64,
        date: i64,
        is_e2e: bool,
        ttl_period: Option<i32>,
    ) -> LocalMessage {
        LocalMessage {
            app_id: 0,
            message_id,
            peer_type,
            peer_id,
            from_id_type: 1,
            from_id: 42,
            date,
            message_text: Some(format!("msg-{message_id}")),
            media_type: 0,
            media_data: None,
            reply_to_msg_id: None,
            reply_to_peer_id: None,
            reply_to_type: None,
            fwd_from_data: None,
            entities_data: None,
            reply_markup_data: None,
            is_outgoing: false,
            is_mentioned: false,
            is_media_unread: false,
            is_silent: false,
            is_post: false,
            is_pinned: false,
            is_e2e,
            is_pending: false,
            is_service: false,
            edit_date: None,
            views: None,
            forwards: None,
            grouped_id: None,
            post_author: None,
            via_bot_id: None,
            ttl_period,
            reactions_data: None,
            replies_data: None,
            action_type: None,
            action_data: None,
            local_request_id: None,
            pending_request_status: None,
            raw_data: None,
            created_at: date,
        }
    }

    #[test]
    fn test_derive_updates_sidecar_sqlite_path() {
        assert_eq!(
            derive_updates_sidecar_sqlite_path("sdk.redb"),
            "sdk.redb.updates.sqlite"
        );
        assert_eq!(derive_updates_sidecar_sqlite_path(":memory:"), ":memory:");
    }

    #[test]
    fn test_memory_redb_path_uses_native_redb_without_sidecar_fallback() {
        let storage = RedbUpdatesStorage::open_with_app_id(":memory:", 2026).expect("open storage");
        let _db = storage.db_ref();
        assert_eq!(storage.sidecar_sqlite_path(), ":memory:");

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");
        runtime.block_on(async {
            storage
                .save_updates_state(&LocalUpdatesState {
                    app_id: 2026,
                    pts: 11,
                    qts: 22,
                    date: 33,
                    seq: 44,
                })
                .await
                .expect("save updates state");
            let loaded = storage
                .get_updates_state()
                .await
                .expect("load updates state");
            assert_eq!(loaded.pts, 11);
            assert_eq!(loaded.qts, 22);
            assert_eq!(loaded.date, 33);
            assert_eq!(loaded.seq, 44);
            assert_eq!(loaded.app_id, 2026);
        });
    }

    #[test]
    fn test_open_with_app_id_roundtrip_state_without_eager_sidecar_creation() {
        let dir = tempdir().expect("create tempdir");
        let redb_path = dir.path().join("sdk_data.redb");
        let storage =
            RedbUpdatesStorage::open_with_app_id(redb_path.to_string_lossy().as_ref(), 2026)
                .expect("open storage");

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");

        runtime.block_on(async {
            let state = LocalUpdatesState {
                app_id: 2026,
                pts: 7,
                qts: 8,
                date: 9,
                seq: 10,
            };
            storage
                .save_updates_state(&state)
                .await
                .expect("save updates state");
            let loaded = storage
                .get_updates_state()
                .await
                .expect("load updates state");
            assert_eq!(loaded.pts, 7);
            assert_eq!(loaded.qts, 8);
            assert_eq!(loaded.date, 9);
            assert_eq!(loaded.seq, 10);
            assert_eq!(loaded.app_id, 2026);
        });

        assert!(
            !std::path::Path::new(storage.sidecar_sqlite_path()).exists(),
            "updates sidecar sqlite should not be created eagerly for redb backend"
        );
        assert_eq!(storage.app_id(), 2026);
        assert_eq!(storage.redb_path(), redb_path.to_string_lossy().as_ref());
    }

    /// A redb cursor can be rewritten at full width after loading an earlier encoding.
    #[tokio::test]
    async fn should_upgrade_a_legacy_redb_cursor_when_saving_full_width_positions() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("updates.redb");
        let path = path.to_str().unwrap();
        let app_id = 91_i64;
        {
            let storage = RedbUpdatesStorage::open_with_app_id(path, app_id).unwrap();
            let bytes = bincode::serialize(&(app_id, 7_i32, 8_i32, 9_i32, 10_i32)).unwrap();
            let tx = storage.db_ref().begin_write().unwrap();
            tx.open_table(REDB_UPDATES_STATE_TABLE)
                .unwrap()
                .insert(app_id, bytes.as_slice())
                .unwrap();
            tx.commit().unwrap();
        }

        let storage = RedbUpdatesStorage::open_with_app_id(path, app_id).unwrap();
        let legacy = storage
            .get_updates_state()
            .await
            .expect("load earlier cursor encoding");
        assert_eq!(
            (
                legacy.app_id,
                legacy.pts,
                legacy.qts,
                legacy.date,
                legacy.seq
            ),
            (app_id, 7, 8, 9, 10)
        );
        let wide = LocalUpdatesState {
            pts: i64::from(i32::MAX) + 7,
            qts: (1_i64 << 53) + 1,
            date: i64::from(i32::MAX) + 19,
            seq: i64::MAX - 1,
            ..legacy
        };
        storage.save_updates_state(&wide).await.unwrap();
        drop(storage);

        let reopened = RedbUpdatesStorage::open_with_app_id(path, app_id).unwrap();
        let restored = reopened.get_updates_state().await.unwrap();
        assert_eq!(
            (
                restored.app_id,
                restored.pts,
                restored.qts,
                restored.date,
                restored.seq
            ),
            (app_id, wide.pts, wide.qts, wide.date, wide.seq)
        );
    }

    #[test]
    fn test_updates_state_persists_in_redb_after_sidecar_recreated() {
        let dir = tempdir().expect("create tempdir");
        let redb_path = dir.path().join("updates_state.redb");
        let redb_path_str = redb_path.to_string_lossy().to_string();

        let sidecar_path = {
            let storage = RedbUpdatesStorage::open_with_app_id(redb_path_str.as_str(), 2026)
                .expect("open storage");
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build tokio runtime");
            runtime.block_on(async {
                storage
                    .save_updates_state(&LocalUpdatesState {
                        app_id: 2026,
                        pts: 88,
                        qts: 99,
                        date: 111,
                        seq: 222,
                    })
                    .await
                    .expect("save updates state");
            });
            storage.sidecar_sqlite_path().to_string()
        };

        let _ = std::fs::remove_file(sidecar_path.as_str());

        let reopened =
            RedbUpdatesStorage::open_with_app_id(redb_path_str.as_str(), 2026).expect("reopen");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");
        runtime.block_on(async {
            let state = reopened
                .get_updates_state()
                .await
                .expect("load updates state");
            assert_eq!(state.pts, 88);
            assert_eq!(state.qts, 99);
            assert_eq!(state.date, 111);
            assert_eq!(state.seq, 222);
            assert_eq!(state.app_id, 2026);
        });
    }

    #[test]
    fn test_pending_requests_persist_in_redb_after_sidecar_recreated() {
        let dir = tempdir().expect("create tempdir");
        let redb_path = dir.path().join("pending_requests.redb");
        let redb_path_str = redb_path.to_string_lossy().to_string();

        let sidecar_path = {
            let storage = RedbUpdatesStorage::open_with_app_id(redb_path_str.as_str(), 2026)
                .expect("open storage");
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build tokio runtime");
            runtime.block_on(async {
                let request_id = storage
                    .insert_pending_request(3001, "messages.sendMessage", &[1, 2, 3], 9, None)
                    .await
                    .expect("insert pending request");
                storage
                    .update_pending_status(request_id, PendingRequestStatus::Failed as i32)
                    .await
                    .expect("mark failed");
            });
            storage.sidecar_sqlite_path().to_string()
        };

        let _ = std::fs::remove_file(sidecar_path.as_str());

        let reopened =
            RedbUpdatesStorage::open_with_app_id(redb_path_str.as_str(), 2026).expect("reopen");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");
        runtime.block_on(async {
            let requests = reopened
                .get_pending_requests()
                .await
                .expect("load pending requests");
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].method_id, 3001);
            assert_eq!(requests[0].retry_count, 1);
            assert_eq!(requests[0].status, PendingRequestStatus::Failed);
        });
    }

    #[test]
    fn test_dialog_user_contacts_chat_channel_persist_in_redb_after_sidecar_recreated() {
        let dir = tempdir().expect("create tempdir");
        let redb_path = dir.path().join("peer_entities.redb");
        let redb_path_str = redb_path.to_string_lossy().to_string();

        let sidecar_path = {
            let storage = RedbUpdatesStorage::open_with_app_id(redb_path_str.as_str(), 2026)
                .expect("open storage");
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build tokio runtime");
            runtime.block_on(async {
                storage
                    .upsert_dialog(&sample_dialog(1, 1001, 7, 0, 1_700_000_000))
                    .await
                    .expect("upsert dialog 1001");
                storage
                    .upsert_dialog(&sample_dialog(1, 1002, 7, 2, 1_700_000_100))
                    .await
                    .expect("upsert dialog 1002");
                storage
                    .update_dialog_top_message(1, 1001, 77, 1_700_000_300)
                    .await
                    .expect("update dialog top message");
                storage
                    .update_dialog_read_state(1, 1001, Some(55), None, Some(1))
                    .await
                    .expect("update dialog read state");

                storage
                    .upsert_users(&[sample_user(11, "alice"), sample_user(12, "bob")])
                    .await
                    .expect("upsert users");
                storage
                    .upsert_contacts(&[sample_contact(11, 100), sample_contact(12, 120)])
                    .await
                    .expect("upsert contacts");
                storage
                    .upsert_chats(&[sample_chat(501, "dev-chat")])
                    .await
                    .expect("upsert chats");
                storage
                    .upsert_channels(&[sample_channel(9001, "dev-channel")])
                    .await
                    .expect("upsert channels");

                let dialog = storage
                    .get_dialog(1, 1001)
                    .await
                    .expect("get dialog 1001")
                    .expect("dialog 1001 exists");
                assert_eq!(dialog.top_message, 77);
                assert_eq!(dialog.read_inbox_max, 55);
                assert_eq!(dialog.unread_count, 1);
                assert_eq!(dialog.app_id, 2026);

                let dialogs = storage.get_dialogs(7, 10, 0).await.expect("get dialogs");
                assert_eq!(dialogs.len(), 2);
                assert_eq!(dialogs[0].peer_id, 1002);

                assert!(storage.user_exists(11).await.expect("user 11 exists"));
                assert!(storage.get_user(11).await.expect("get user 11").is_some());
                let contacts = storage.get_contacts().await.expect("get contacts");
                assert_eq!(contacts.len(), 2);
                assert_eq!(contacts[0].user_id, 12);
                assert_eq!(contacts[1].user_id, 11);
                assert!(storage.get_chat(501).await.expect("get chat").is_some());
                assert!(storage
                    .get_channel(9001)
                    .await
                    .expect("get channel")
                    .is_some());
                assert!(storage.chat_exists(2, 501).await.expect("chat 501 exists"));
                assert!(storage
                    .chat_exists(3, 9001)
                    .await
                    .expect("channel 9001 exists"));
            });
            storage.sidecar_sqlite_path().to_string()
        };

        let _ = std::fs::remove_file(sidecar_path.as_str());

        let reopened =
            RedbUpdatesStorage::open_with_app_id(redb_path_str.as_str(), 2026).expect("reopen");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");
        runtime.block_on(async {
            assert!(reopened
                .get_dialog(1, 1001)
                .await
                .expect("get dialog 1001")
                .is_some());
            assert!(reopened.get_user(11).await.expect("get user 11").is_some());
            assert!(reopened
                .chat_exists(3, 9001)
                .await
                .expect("channel exists after reopen"));

            reopened
                .delete_contact(11)
                .await
                .expect("delete contact 11");
            assert_eq!(
                reopened
                    .get_contacts()
                    .await
                    .expect("get contacts after delete")
                    .len(),
                1
            );
            reopened.clear_contacts().await.expect("clear contacts");
            assert!(reopened
                .get_contacts()
                .await
                .expect("get contacts after clear")
                .is_empty());

            reopened
                .delete_all_dialogs()
                .await
                .expect("delete all dialogs");
            assert!(reopened
                .get_dialog(1, 1001)
                .await
                .expect("dialog 1001 after delete")
                .is_none());
            assert!(reopened
                .get_dialog(1, 1002)
                .await
                .expect("dialog 1002 after delete")
                .is_none());
        });
    }

    #[test]
    fn test_cleanup_channel_and_global_too_long_clear_redb_dialogs_and_pts() {
        let dir = tempdir().expect("create tempdir");
        let redb_path = dir.path().join("cleanup_channel.redb");
        let storage =
            RedbUpdatesStorage::open_with_app_id(redb_path.to_string_lossy().as_ref(), 2026)
                .expect("open storage");

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");

        runtime.block_on(async {
            storage
                .upsert_dialog(&sample_dialog(3, 9001, 0, 0, 1_700_000_000))
                .await
                .expect("upsert channel dialog");
            storage
                .upsert_dialog(&sample_dialog(1, 1001, 0, 0, 1_700_000_001))
                .await
                .expect("upsert user dialog");
            storage
                .save_channel_pts(9001, 88)
                .await
                .expect("save channel pts");

            storage
                .cleanup_channel_for_too_long(9001)
                .await
                .expect("cleanup channel for too long");
            assert!(storage
                .get_dialog(3, 9001)
                .await
                .expect("get channel dialog")
                .is_none());
            assert_eq!(storage.get_channel_pts(9001).await.expect("channel pts"), 0);
            assert!(storage
                .get_dialog(1, 1001)
                .await
                .expect("get user dialog")
                .is_some());

            storage
                .cleanup_for_too_long()
                .await
                .expect("cleanup global too long");
            assert!(storage
                .get_dialog(1, 1001)
                .await
                .expect("get user dialog after global cleanup")
                .is_none());
        });
    }

    #[test]
    fn test_retention_cleanup_and_stats_use_redb_tables() {
        let dir = tempdir().expect("create tempdir");
        let redb_path = dir.path().join("retention.redb");
        let storage =
            RedbUpdatesStorage::open_with_app_id(redb_path.to_string_lossy().as_ref(), 2026)
                .expect("open storage");

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");

        runtime.block_on(async {
            storage
                .upsert_dialog(&sample_dialog(1, 1001, 0, 0, 1_700_000_000))
                .await
                .expect("upsert dialog 1001");
            storage
                .upsert_dialog(&sample_dialog(1, 2001, 0, 0, 1_700_000_001))
                .await
                .expect("upsert dialog 2001");

            let now_ts = 1_700_000_000_i64;
            storage
                .upsert_messages(&[
                    sample_message(1, 1001, 1, now_ts - 20 * 24 * 60 * 60, false, None),
                    sample_message(1, 1001, 2, now_ts - 1_000, false, None),
                    sample_message(1, 1001, 3, now_ts - 900, false, None),
                    sample_message(1, 1001, 4, now_ts - 800, true, Some(10)),
                    sample_message(1, 2001, 5, now_ts - 700, false, None),
                    sample_message(1, 2001, 6, now_ts - 600, false, None),
                ])
                .await
                .expect("upsert messages");

            let cleanup = storage
                .run_data_retention_cleanup(Some(5), Some(1), Some(1), now_ts, 3600)
                .await
                .expect("run retention cleanup");
            assert_eq!(cleanup.deleted_by_age, 1);
            assert_eq!(cleanup.deleted_by_dialog_cap, 2);
            assert_eq!(cleanup.deleted_by_total_cap, 1);
            assert_eq!(cleanup.deleted_by_ttl, 1);
            assert!(cleanup.integrity_ok);
            assert!(!cleanup.vacuum_executed);
            assert!(cleanup.database_size_bytes > 0);

            assert!(!storage
                .message_exists(1, 1001, 1)
                .await
                .expect("message 1 deleted by age"));
            assert!(!storage
                .message_exists(1, 1001, 2)
                .await
                .expect("message 2 deleted by dialog cap"));
            assert!(!storage
                .message_exists(1, 1001, 3)
                .await
                .expect("message 3 deleted by total cap"));
            assert!(!storage
                .message_exists(1, 1001, 4)
                .await
                .expect("message 4 deleted by ttl"));
            assert!(!storage
                .message_exists(1, 2001, 5)
                .await
                .expect("message 5 deleted by dialog cap"));
            assert!(storage
                .message_exists(1, 2001, 6)
                .await
                .expect("message 6 should be kept"));

            let dialog_1001 = storage
                .get_dialog(1, 1001)
                .await
                .expect("load dialog 1001")
                .expect("dialog 1001 exists");
            assert_eq!(dialog_1001.top_message, 0);
            let dialog_2001 = storage
                .get_dialog(1, 2001)
                .await
                .expect("load dialog 2001")
                .expect("dialog 2001 exists");
            assert_eq!(dialog_2001.top_message, 6);

            let stats = storage
                .get_storage_stats()
                .await
                .expect("load storage stats");
            assert_eq!(stats.message_count, 1);
            assert_eq!(stats.dialog_count, 2);
            assert!(stats.database_size_bytes > 0);

            let db_size = storage
                .get_database_size_bytes()
                .await
                .expect("get database size");
            assert!(db_size > 0);
        });
    }

    #[test]
    fn test_local_message_bincode_roundtrip_with_none_pending_status() {
        let message = sample_message(1, 1001, 1, 1_700_000_000, false, None);
        let payload = RedbUpdatesStorage::encode(&message).expect("encode local message");
        let decoded = RedbUpdatesStorage::decode::<LocalMessage>(payload.as_slice())
            .expect("decode local message");
        assert_eq!(decoded.message_id, 1);
        assert_eq!(decoded.peer_id, 1001);
        assert_eq!(decoded.pending_request_status, None);
    }

    #[test]
    fn test_schema_version_persists_in_redb_after_sidecar_recreated() {
        let dir = tempdir().expect("create tempdir");
        let redb_path = dir.path().join("schema_version.redb");
        let redb_path_str = redb_path.to_string_lossy().to_string();

        let sidecar_path = {
            let storage = RedbUpdatesStorage::open_with_app_id(redb_path_str.as_str(), 2026)
                .expect("open storage");
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build tokio runtime");
            runtime.block_on(async {
                let initial_version = storage
                    .get_schema_version()
                    .await
                    .expect("get initial schema version");
                assert_eq!(initial_version, 0);
                storage
                    .migrate_to_latest()
                    .await
                    .expect("migrate to latest");
                let version_after = storage
                    .get_schema_version()
                    .await
                    .expect("get schema version after migrate");
                assert_eq!(version_after, 2);
            });
            storage.sidecar_sqlite_path().to_string()
        };

        let _ = std::fs::remove_file(sidecar_path.as_str());

        let reopened =
            RedbUpdatesStorage::open_with_app_id(redb_path_str.as_str(), 2026).expect("reopen");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");
        runtime.block_on(async {
            let version = reopened
                .get_schema_version()
                .await
                .expect("get schema version after reopen");
            assert_eq!(version, 2);
        });
    }

    #[test]
    fn test_pending_updates_redb_store_drain_and_cleanup() {
        let dir = tempdir().expect("create tempdir");
        let redb_path = dir.path().join("pending_updates.redb");
        let storage =
            RedbUpdatesStorage::open_with_app_id(redb_path.to_string_lossy().as_ref(), 2026)
                .expect("open storage");

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");

        runtime.block_on(async {
            storage
                .store_pending_update(&PendingUpdate {
                    update_type: PendingUpdateType::Pts,
                    sequence_value: 5,
                    pts_count: 1,
                    channel_id: None,
                    raw_data: vec![1, 2, 3],
                    received_at: 100,
                    expires_at: now_seconds() + 3600,
                })
                .await
                .expect("store pending update pts seq=5");
            storage
                .store_pending_update(&PendingUpdate {
                    update_type: PendingUpdateType::Pts,
                    sequence_value: 3,
                    pts_count: 2,
                    channel_id: None,
                    raw_data: vec![4, 5, 6],
                    received_at: 90,
                    expires_at: now_seconds() + 3600,
                })
                .await
                .expect("store pending update pts seq=3");
            storage
                .store_pending_update(&PendingUpdate {
                    update_type: PendingUpdateType::Seq,
                    sequence_value: 4,
                    pts_count: 0,
                    channel_id: None,
                    raw_data: vec![7],
                    received_at: 80,
                    expires_at: now_seconds() + 3600,
                })
                .await
                .expect("store pending update seq");

            let drained = storage
                .drain_applicable_pending_updates("pts", 4)
                .await
                .expect("drain applicable pending updates");
            assert_eq!(drained.len(), 1);
            assert_eq!(drained[0].sequence_value, 3);
            assert_eq!(drained[0].pts_count, 2);

            storage
                .store_pending_update(&PendingUpdate {
                    update_type: PendingUpdateType::Pts,
                    sequence_value: 6,
                    pts_count: 1,
                    channel_id: None,
                    raw_data: vec![8],
                    received_at: 110,
                    expires_at: now_seconds() - 1,
                })
                .await
                .expect("store expired pending update");
            storage
                .cleanup_expired_pending_updates()
                .await
                .expect("cleanup expired pending updates");

            let drained_after_cleanup = storage
                .drain_applicable_pending_updates("pts", 10)
                .await
                .expect("drain remaining pts pending updates");
            assert_eq!(drained_after_cleanup.len(), 1);
            assert_eq!(drained_after_cleanup[0].sequence_value, 5);
        });
    }
}
