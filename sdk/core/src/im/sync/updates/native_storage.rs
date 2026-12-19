//! Native (rusqlite) 实现 UpdatesStorage trait
//!
//! 该实现直接落盘到 SQLite，覆盖 Updates 同步链路所需的状态、消息、会话、空洞、
//! 待处理更新与持久化请求数据。所有写入操作均在本方法内立即提交，确保进程重启后可恢复。

use super::dialog_pin::{DM_STATE_PREFIX, GROUP_STATE_PREFIX};
use super::migration::MigrationManager;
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
use parking_lot::{MappedMutexGuard, MutexGuard};
use prost::Message;
use rusqlite::{params, OptionalExtension};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};
use tokio_util::sync::CancellationToken;

/// Native 平台 Updates 存储（rusqlite）
pub struct RusqliteUpdatesStorage {
    conn: Arc<ConnectionSlot>,
    worker: SqliteWorker,
    app_id: i64,
}

type BatchQuery = Box<dyn FnOnce(&RusqliteUpdatesStorage) + Send>;

/// Determines how a storage view reaches the thread holding its connection.
enum SqliteWorker {
    Pool(Arc<AsyncMutex<()>>),
    Transaction(mpsc::Sender<BatchQuery>),
    Inline,
}

/// Holds a connection or lends ownership to a transaction-scoped store while the outer lock is held.
struct ConnectionSlot(Mutex<Option<rusqlite::Connection>>);

impl ConnectionSlot {
    /// Borrows a live connection for a single storage operation.
    fn lock(&self) -> MappedMutexGuard<'_, rusqlite::Connection> {
        MutexGuard::map(self.0.lock(), |slot| {
            slot.as_mut()
                .expect("updates connection is present while its slot is locked")
        })
    }
}

/// Keeps unrelated operations out of the transaction and restores the connection on every exit.
struct BatchTransaction<'a> {
    slot: MutexGuard<'a, Option<rusqlite::Connection>>,
    storage: RusqliteUpdatesStorage,
}

impl<'a> BatchTransaction<'a> {
    /// Acquires the only connection and begins a write transaction before the first batch read.
    fn begin(storage: &'a RusqliteUpdatesStorage) -> Result<Self> {
        let mut slot = storage.conn.0.lock();
        slot.as_ref()
            .expect("updates connection is present while its slot is locked")
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(sql_err)?;
        let scoped = RusqliteUpdatesStorage {
            app_id: storage.app_id,
            conn: Arc::new(ConnectionSlot(Mutex::new(slot.take()))),
            worker: SqliteWorker::Inline,
        };
        Ok(Self {
            slot,
            storage: scoped,
        })
    }

    /// Publishes all batch writes together.
    fn commit(self) -> Result<()> {
        self.storage
            .conn
            .lock()
            .execute_batch("COMMIT")
            .map_err(sql_err)
    }
}

impl Drop for BatchTransaction<'_> {
    /// Rolls back an open transaction before letting the outer store use its connection again.
    fn drop(&mut self) {
        let mut slot = self.storage.conn.0.lock();
        let conn = slot.take().expect("batch owns the updates connection");
        if !conn.is_autocommit() {
            if let Err(error) = conn.execute_batch("ROLLBACK") {
                tracing::error!(%error, "updates batch rollback failed");
            }
        }
        *self.slot = Some(conn);
    }
}

impl RusqliteUpdatesStorage {
    /// 打开或创建 Updates 数据库
    pub fn open(path: &str) -> Result<Self> {
        Self::open_with_app_id(path, 0)
    }

    /// 打开或创建 Updates 数据库（绑定 app_id 隔离域）
    pub fn open_with_app_id(path: &str, app_id: i64) -> Result<Self> {
        let conn = rusqlite::Connection::open(path)
            .map_err(|err| SdkError::InternalError(format!("Failed to open database: {}", err)))?;

        conn.execute_batch("PRAGMA journal_mode=WAL;")
            .map_err(|err| SdkError::InternalError(err.to_string()))?;
        conn.execute_batch("PRAGMA synchronous=NORMAL;")
            .map_err(|err| SdkError::InternalError(err.to_string()))?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")
            .map_err(|err| SdkError::InternalError(err.to_string()))?;

        let storage = Self {
            conn: Arc::new(ConnectionSlot(Mutex::new(Some(conn)))),
            worker: SqliteWorker::Pool(Arc::new(AsyncMutex::new(()))),
            app_id,
        };

        storage.run_pending_migrations()?;
        Ok(storage)
    }

    /// Sends reads and writes to the blocking worker responsible for the connection.
    async fn on_worker<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Self) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let gate = match &self.worker {
            SqliteWorker::Inline => return operation(self),
            SqliteWorker::Pool(gate) => gate,
            SqliteWorker::Transaction(queries) => {
                let (result, receive) = oneshot::channel();
                let query: BatchQuery = Box::new(move |storage| {
                    drop(result.send(operation(storage)));
                });
                queries.send(query).await.map_err(|_| {
                    SdkError::StorageError("IM SQLite transaction worker stopped".into())
                })?;
                return receive.await.map_err(sql_worker_err)?;
            }
        };
        let permit = gate.clone().lock_owned().await;
        let storage = Self {
            conn: Arc::clone(&self.conn),
            worker: SqliteWorker::Inline,
            app_id: self.app_id,
        };
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            operation(&storage)
        })
        .await
        .map_err(sql_worker_err)?
    }

    /// Keeps a borrowed callback on the caller while a worker owns the SQL transaction.
    async fn commit_borrowed_batch(
        &self,
        gate: &Arc<AsyncMutex<()>>,
        batch: &mut dyn UpdatesWriteBatch,
    ) -> Result<bool> {
        let permit = gate.clone().lock_owned().await;
        let cancellation = CancellationToken::new();
        let _cancel_on_drop = cancellation.clone().drop_guard();
        let connection = RusqliteUpdatesStorage {
            conn: Arc::clone(&self.conn),
            worker: SqliteWorker::Inline,
            app_id: self.app_id,
        };
        let (send_queries, mut queries) = mpsc::channel::<BatchQuery>(1);
        let (ready, started) = oneshot::channel();
        let (complete, applied) = oneshot::channel::<Result<()>>();
        let worker = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            if cancellation.is_cancelled() {
                return Err(crate::SdkError::operation_cancelled());
            }
            let transaction = BatchTransaction::begin(&connection)?;
            ready
                .send(())
                .map_err(|_| crate::SdkError::operation_cancelled())?;
            while let Some(query) = queries.blocking_recv() {
                if cancellation.is_cancelled() {
                    return Err(crate::SdkError::operation_cancelled());
                }
                query(&transaction.storage);
            }
            applied
                .blocking_recv()
                .map_err(|_| crate::SdkError::operation_cancelled())??;
            if cancellation.is_cancelled() {
                return Err(crate::SdkError::operation_cancelled());
            }
            transaction.commit()?;
            tracing::debug!(
                app_id = connection.app_id,
                "committed borrowed SQLite updates batch"
            );
            Ok(true)
        });

        if started.await.is_ok() {
            let view = Self {
                conn: Arc::clone(&self.conn),
                worker: SqliteWorker::Transaction(send_queries),
                app_id: self.app_id,
            };
            // The worker reports apply errors after rolling back. Dropping the view closes
            // its query channel so it can finish the transaction without another SQL command.
            drop(complete.send(batch.apply(&view).await));
            drop(view);
        }
        worker.await.map_err(sql_worker_err)?
    }

    /// Applies storage-only operations to one connection and rolls back on every early exit.
    fn commit_batch(
        &self,
        batch: &mut dyn UpdatesWriteBatch,
        cancellation: &CancellationToken,
    ) -> Result<bool> {
        if cancellation.is_cancelled() {
            return Err(crate::SdkError::operation_cancelled());
        }
        let transaction = BatchTransaction::begin(self)?;
        if cancellation.is_cancelled() {
            return Err(crate::SdkError::operation_cancelled());
        }
        // SQLite operations complete synchronously on the transaction view. A pending
        // future depends on something external, so drop it and roll back the transaction.
        batch
            .apply(&transaction.storage)
            .now_or_never()
            .ok_or_else(|| {
                SdkError::InternalError(
                    "SQLite updates batch suspended outside its transaction".into(),
                )
            })??;
        if cancellation.is_cancelled() {
            return Err(crate::SdkError::operation_cancelled());
        }
        transaction.commit()?;
        tracing::debug!(app_id = self.app_id, "committed SQLite updates batch");
        Ok(true)
    }

    fn run_pending_migrations(&self) -> Result<()> {
        let conn = self.conn.lock();
        run_pending_migrations_with_conn(&conn)
    }

    fn load_message_holes(&self, peer_type: i32, peer_id: i64) -> Result<Vec<MessageHole>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT peer_type, peer_id, hole_start, hole_end
                 FROM messages_holes
                 WHERE peer_type = ?1 AND peer_id = ?2 AND app_id = ?3
                 ORDER BY hole_start ASC",
            )
            .map_err(sql_err)?;

        let rows = stmt
            .query_map(params![peer_type, peer_id, self.app_id], |row| {
                Ok(MessageHole {
                    peer_type: row.get(0)?,
                    peer_id: row.get(1)?,
                    hole_start: row.get(2)?,
                    hole_end: row.get(3)?,
                })
            })
            .map_err(sql_err)?;

        collect_rows(rows)
    }

    fn replace_message_holes(
        &self,
        peer_type: i32,
        peer_id: i64,
        holes: &[MessageHole],
    ) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.savepoint().map_err(sql_err)?;
        tx.execute(
            "DELETE FROM messages_holes WHERE peer_type = ?1 AND peer_id = ?2 AND app_id = ?3",
            params![peer_type, peer_id, self.app_id],
        )
        .map_err(sql_err)?;

        if !holes.is_empty() {
            let mut insert_stmt = tx
                .prepare(
                    "INSERT INTO messages_holes (peer_type, peer_id, hole_start, hole_end, app_id)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .map_err(sql_err)?;
            for hole in holes {
                insert_stmt
                    .execute(params![
                        hole.peer_type,
                        hole.peer_id,
                        hole.hole_start,
                        hole.hole_end,
                        self.app_id,
                    ])
                    .map_err(sql_err)?;
            }
        }

        tx.commit().map_err(sql_err)?;
        Ok(())
    }

    fn load_media_holes(
        &self,
        peer_type: i32,
        peer_id: i64,
        media_type: i32,
    ) -> Result<Vec<MediaHole>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT peer_type, peer_id, media_type, hole_start, hole_end
                 FROM media_holes
                 WHERE peer_type = ?1 AND peer_id = ?2 AND media_type = ?3 AND app_id = ?4
                 ORDER BY hole_start ASC",
            )
            .map_err(sql_err)?;

        let rows = stmt
            .query_map(
                params![peer_type, peer_id, media_type, self.app_id],
                |row| {
                    Ok(MediaHole {
                        peer_type: row.get(0)?,
                        peer_id: row.get(1)?,
                        media_type: row.get(2)?,
                        hole_start: row.get(3)?,
                        hole_end: row.get(4)?,
                    })
                },
            )
            .map_err(sql_err)?;

        collect_rows(rows)
    }

    fn replace_media_holes(
        &self,
        peer_type: i32,
        peer_id: i64,
        media_type: i32,
        holes: &[MediaHole],
    ) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.savepoint().map_err(sql_err)?;
        tx.execute(
            "DELETE FROM media_holes WHERE peer_type = ?1 AND peer_id = ?2 AND media_type = ?3 AND app_id = ?4",
            params![peer_type, peer_id, media_type, self.app_id],
        )
        .map_err(sql_err)?;

        if !holes.is_empty() {
            let mut insert_stmt = tx
                .prepare(
                    "INSERT INTO media_holes (peer_type, peer_id, media_type, hole_start, hole_end, app_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )
                .map_err(sql_err)?;
            for hole in holes {
                insert_stmt
                    .execute(params![
                        hole.peer_type,
                        hole.peer_id,
                        hole.media_type,
                        hole.hole_start,
                        hole.hole_end,
                        self.app_id,
                    ])
                    .map_err(sql_err)?;
            }
        }

        tx.commit().map_err(sql_err)?;
        Ok(())
    }

    fn recompute_dialog_after_message_delete(&self, peer_type: i32, peer_id: i64) -> Result<()> {
        let conn = self.conn.lock();
        let read_inbox_max = conn
            .query_row(
                "SELECT read_inbox_max
                 FROM dialogs
                 WHERE app_id = ?1 AND peer_type = ?2 AND peer_id = ?3",
                params![self.app_id, peer_type, peer_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(sql_err)?;

        let Some(read_inbox_max) = read_inbox_max else {
            return Ok(());
        };

        let latest = conn
            .query_row(
                "SELECT message_id, date
                 FROM messages
                 WHERE app_id = ?1 AND peer_type = ?2 AND peer_id = ?3
                 ORDER BY message_id DESC
                 LIMIT 1",
                params![self.app_id, peer_type, peer_id],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()
            .map_err(sql_err)?;

        let unread_count = conn
            .query_row(
                "SELECT COUNT(*)
                 FROM messages
                 WHERE app_id = ?1
                   AND peer_type = ?2
                   AND peer_id = ?3
                   AND message_id > ?4
                   AND is_outgoing = 0",
                params![self.app_id, peer_type, peer_id, read_inbox_max],
                |row| row.get::<_, i64>(0),
            )
            .map_err(sql_err)?
            .min(i64::from(i32::MAX)) as i32;

        let (top_message, updated_at, unread_count) = latest
            .map(|(message_id, date)| (message_id, date, unread_count))
            .unwrap_or((0, 0, 0));

        conn.execute(
            "UPDATE dialogs
             SET top_message = ?4,
                 unread_count = ?5,
                 updated_at = ?6
             WHERE app_id = ?1 AND peer_type = ?2 AND peer_id = ?3",
            params![
                self.app_id,
                peer_type,
                peer_id,
                top_message,
                unread_count,
                updated_at,
            ],
        )
        .map_err(sql_err)?;

        Ok(())
    }
}

#[async_trait]
impl UpdatesStorage for RusqliteUpdatesStorage {
    /// Runs a database-local batch on the worker holding its SQLite write transaction.
    async fn try_commit_batch(&self, batch: &mut dyn UpdatesWriteBatch) -> Result<bool> {
        match &self.worker {
            SqliteWorker::Pool(gate) => self.commit_borrowed_batch(gate, batch).await,
            SqliteWorker::Inline => self.commit_batch(batch, &CancellationToken::new()),
            SqliteWorker::Transaction(_) => Err(SdkError::StorageError(
                "cannot start a nested IM SQLite transaction".into(),
            )),
        }
    }

    /// Runs the complete SQLite transaction on a blocking worker.
    async fn try_commit_owned_batch(&self, mut batch: Box<dyn UpdatesWriteBatch>) -> Result<bool> {
        let cancellation = CancellationToken::new();
        let _cancel_on_drop = cancellation.clone().drop_guard();
        self.on_worker(move |storage| {
            let committed = storage.commit_batch(batch.as_mut(), &cancellation)?;
            batch.on_owned_commit();
            Ok(committed)
        })
        .await
    }

    fn app_id(&self) -> i64 {
        self.app_id
    }

    // 组1: 状态
    async fn get_updates_state(&self) -> Result<LocalUpdatesState> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            let state = conn
                .query_row(
                    "SELECT pts, qts, date, seq FROM updates_state WHERE app_id = ?1",
                    params![storage.app_id],
                    |row| {
                        Ok(LocalUpdatesState {
                            app_id: storage.app_id,
                            pts: row.get(0)?,
                            qts: row.get(1)?,
                            date: row.get(2)?,
                            seq: row.get(3)?,
                        })
                    },
                )
                .optional()
                .map_err(sql_err)?;

            Ok(state.unwrap_or(LocalUpdatesState {
                app_id: storage.app_id,
                ..LocalUpdatesState::default()
            }))
        })
        .await
    }

    async fn save_updates_state(&self, state: &LocalUpdatesState) -> Result<()> {
        let state = *state;
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "INSERT INTO updates_state (app_id, pts, qts, date, seq, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(app_id) DO UPDATE SET
                 pts = excluded.pts,
                 qts = excluded.qts,
                 date = excluded.date,
                 seq = excluded.seq,
                 updated_at = excluded.updated_at",
                params![
                    storage.app_id,
                    state.pts,
                    state.qts,
                    state.date,
                    state.seq,
                    now_seconds()
                ],
            )
            .map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    /// Reads the full-width cursor for this server-confirmed account and device.
    async fn get_envelope_sync_state(
        &self,
        scope: &EnvelopeSyncScope,
    ) -> Result<Option<LocalUpdatesState>> {
        let scope = scope.clone();
        self.on_worker(move |storage| {
            scope.validate(storage.app_id)?;
            storage
                .conn
                .lock()
                .query_row(
                    "SELECT pts, qts, date, seq FROM envelope_sync_state
             WHERE app_id = ?1 AND account_ref = ?2 AND device_ref = ?3",
                    params![storage.app_id, scope.account_ref, scope.device_ref],
                    |row| {
                        Ok(LocalUpdatesState {
                            app_id: storage.app_id,
                            pts: row.get(0)?,
                            qts: row.get(1)?,
                            date: row.get(2)?,
                            seq: row.get(3)?,
                        })
                    },
                )
                .optional()
                .map_err(sql_err)
        })
        .await
    }

    /// Writes one device cursor, participating in the active page transaction when present.
    async fn save_envelope_sync_state(
        &self,
        scope: &EnvelopeSyncScope,
        state: &LocalUpdatesState,
    ) -> Result<()> {
        let scope = scope.clone();
        let state = *state;
        self.on_worker(move |storage| {
            scope.validate(storage.app_id)?;
            storage.conn.lock().execute(
                "INSERT INTO envelope_sync_state (app_id, account_ref, device_ref, pts, qts, date, seq)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(app_id, account_ref, device_ref) DO UPDATE SET
                 pts = excluded.pts, qts = excluded.qts, date = excluded.date, seq = excluded.seq",
                params![storage.app_id, scope.account_ref, scope.device_ref, state.pts, state.qts, state.date, state.seq],
            ).map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    /// Reads the separately persisted confirmation for the authenticated device.
    async fn get_envelope_acked_qts(&self, scope: &EnvelopeSyncScope) -> Result<Option<i64>> {
        let scope = scope.clone();
        self.on_worker(move |storage| {
            scope.validate(storage.app_id)?;
            storage
                .conn
                .lock()
                .query_row(
                    "SELECT qts FROM envelope_acked_qts
             WHERE app_id = ?1 AND account_ref = ?2 AND device_ref = ?3",
                    params![storage.app_id, scope.account_ref, scope.device_ref],
                    |row| row.get(0),
                )
                .optional()
                .map_err(sql_err)
        })
        .await
    }

    /// Stores the server confirmation through the same connection as the cursor batch.
    async fn save_envelope_acked_qts(&self, scope: &EnvelopeSyncScope, qts: i64) -> Result<()> {
        let scope = scope.clone();
        self.on_worker(move |storage| {
            scope.validate(storage.app_id)?;
            if qts < 0 {
                return Err(SdkError::invalid_input(
                    "confirmed inbox QTS must be non-negative",
                ));
            }
            storage
                .conn
                .lock()
                .execute(
                    "INSERT INTO envelope_acked_qts(app_id, account_ref, device_ref, qts)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(app_id, account_ref, device_ref) DO UPDATE SET
                qts = max(envelope_acked_qts.qts, excluded.qts)",
                    params![storage.app_id, scope.account_ref, scope.device_ref, qts],
                )
                .map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    /// Removes one device receipt through the active SQLite connection.
    async fn clear_envelope_acked_qts(&self, scope: &EnvelopeSyncScope) -> Result<()> {
        let scope = scope.clone();
        self.on_worker(move |storage| {
            scope.validate(storage.app_id)?;
            storage.conn.lock().execute(
                "DELETE FROM envelope_acked_qts WHERE app_id = ?1 AND account_ref = ?2 AND device_ref = ?3",
                params![storage.app_id, scope.account_ref, scope.device_ref],
            ).map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    /// Reads an authenticated device's entry by its entity key.
    async fn get_envelope_state_entry(
        &self,
        scope: &EnvelopeSyncScope,
        entity_key: &str,
    ) -> Result<Option<StateEntry>> {
        let scope = scope.clone();
        let entity_key = entity_key.to_owned();
        self.on_worker(move |storage| {
            let entity_key = entity_key.as_str();
            scope.validate(storage.app_id)?;
            let payload: Option<Vec<u8>> = storage
                .conn
                .lock()
                .query_row(
                    "SELECT payload FROM envelope_state_entries
             WHERE app_id = ?1 AND account_ref = ?2 AND device_ref = ?3 AND entity_key = ?4",
                    params![
                        storage.app_id,
                        scope.account_ref,
                        scope.device_ref,
                        entity_key
                    ],
                    |row| row.get(0),
                )
                .optional()
                .map_err(sql_err)?;
            payload
                .as_deref()
                .map(decode_envelope_state_entry)
                .transpose()
        })
        .await
    }

    /// Reads direct-dialog state within the account and device index range.
    async fn get_envelope_dm_pin_entries(
        &self,
        scope: &EnvelopeSyncScope,
    ) -> Result<Vec<StateEntry>> {
        let mut entries = self.get_envelope_dialog_pin_entries(scope).await?;
        entries.retain(|entry| entry.entity_key.starts_with(DM_STATE_PREFIX));
        Ok(entries)
    }

    /// Reads the two conversation key ranges without scanning unrelated account state.
    async fn get_envelope_dialog_pin_entries(
        &self,
        scope: &EnvelopeSyncScope,
    ) -> Result<Vec<StateEntry>> {
        let scope = scope.clone();
        self.on_worker(move |storage| {
            scope.validate(storage.app_id)?;
            let conn = storage.conn.lock();
            let mut stmt = conn
                .prepare_cached(
                    "SELECT payload FROM envelope_state_entries
             WHERE app_id = ?1 AND account_ref = ?2 AND device_ref = ?3
               AND ((entity_key >= ?4 AND entity_key < 'dialog:dm;')
                 OR (entity_key >= ?5 AND entity_key < 'dialog:chat;'))
               AND entity_key LIKE '%:pinned'",
                )
                .map_err(sql_err)?;
            let rows = stmt
                .query_map(
                    params![
                        storage.app_id,
                        scope.account_ref,
                        scope.device_ref,
                        DM_STATE_PREFIX,
                        GROUP_STATE_PREFIX
                    ],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .map_err(sql_err)?;
            rows.map(|row| decode_envelope_state_entry(&row.map_err(sql_err)?))
                .collect()
        })
        .await
    }

    /// Preserves the newest entry for this device and participates in the cursor transaction.
    async fn save_envelope_state_entry(
        &self,
        scope: &EnvelopeSyncScope,
        entry: &StateEntry,
    ) -> Result<()> {
        let scope = scope.clone();
        let entry = entry.clone();
        self.on_worker(move |storage| {
            scope.validate(storage.app_id)?;
            storage.conn.lock().execute(
                "INSERT INTO envelope_state_entries (app_id, account_ref, device_ref, entity_key, seq, payload)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(app_id, account_ref, device_ref, entity_key) DO UPDATE SET
                 seq = excluded.seq, payload = excluded.payload
             WHERE excluded.seq > envelope_state_entries.seq",
                params![storage.app_id, scope.account_ref, scope.device_ref, entry.entity_key, entry.seq, entry.encode_to_vec()],
            ).map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    /// SQLite stores the scoped dialog and progress records alongside update transactions.
    fn supports_envelope_dialogs(&self) -> bool {
        true
    }

    /// Reads one dialog or the saved progress in the authenticated scope.
    async fn get_envelope_dialog_record(
        &self,
        scope: &EnvelopeSyncScope,
        peer_id: i64,
    ) -> Result<Option<EnvelopeDialogRecord>> {
        let scope = scope.clone();
        self.on_worker(move |storage| {
            scope.validate(storage.app_id)?;
            let payload: Option<Vec<u8>> = storage
                .conn
                .lock()
                .query_row(
                    "SELECT payload FROM envelope_dialog_records
              WHERE app_id = ?1 AND account_ref = ?2 AND device_ref = ?3 AND peer_id = ?4",
                    params![storage.app_id, scope.account_ref, scope.device_ref, peer_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(sql_err)?;
            payload
                .as_deref()
                .map(decode_envelope_dialog_record)
                .transpose()
        })
        .await
    }

    /// Scans only the owner's dialog records, omitting the progress key.
    async fn list_envelope_dialog_records(
        &self,
        scope: &EnvelopeSyncScope,
    ) -> Result<Vec<EnvelopeDialogRecord>> {
        let scope = scope.clone();
        self.on_worker(move |storage| {
            scope.validate(storage.app_id)?;
            let conn = storage.conn.lock();
            let mut stmt = conn
                .prepare_cached(
                    "SELECT payload FROM envelope_dialog_records
              WHERE app_id = ?1 AND account_ref = ?2 AND device_ref = ?3 AND peer_id > 0",
                )
                .map_err(sql_err)?;
            let rows = stmt
                .query_map(
                    params![storage.app_id, scope.account_ref, scope.device_ref],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .map_err(sql_err)?;
            rows.map(|row| decode_envelope_dialog_record(&row.map_err(sql_err)?))
                .collect()
        })
        .await
    }

    /// Writes a record inside the active SQLite batch when present.
    async fn save_envelope_dialog_record(
        &self,
        scope: &EnvelopeSyncScope,
        peer_id: i64,
        record: &EnvelopeDialogRecord,
    ) -> Result<()> {
        let scope = scope.clone();
        let record = record.clone();
        self.on_worker(move |storage| {
            scope.validate(storage.app_id)?;
            storage.conn.lock().execute(
                "INSERT INTO envelope_dialog_records (app_id, account_ref, device_ref, peer_id, payload)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(app_id, account_ref, device_ref, peer_id) DO UPDATE SET payload = excluded.payload",
                params![storage.app_id, scope.account_ref, scope.device_ref, peer_id, record.encode_to_vec()],
            ).map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    /// Deletes only the selected scope's canonical rows within the reset transaction.
    async fn invalidate_envelope_plain_cache(&self, scope: &EnvelopeSyncScope) -> Result<()> {
        let scope = scope.clone();
        self.on_worker(move |storage| {
            scope.validate(storage.app_id)?;
            let conn = storage.conn.lock();
            if conn.is_autocommit() {
                return Err(SdkError::Config(
                    "Wire2 cache rebuild requires a batch".into(),
                ));
            }
            for sql in [
                "DELETE FROM envelope_history_records WHERE app_id = ?1 AND account_ref = ?2 AND device_ref = ?3",
                "DELETE FROM envelope_dialog_records WHERE app_id = ?1 AND account_ref = ?2 AND device_ref = ?3",
                "DELETE FROM envelope_state_entries WHERE app_id = ?1 AND account_ref = ?2 AND device_ref = ?3",
            ] {
                conn.execute(sql, params![storage.app_id, scope.account_ref, scope.device_ref]).map_err(sql_err)?;
            }
            Ok(())
        })
        .await
    }

    /// Uses the scoped primary key for ordered history range reads.
    fn supports_envelope_history(&self) -> bool {
        true
    }

    /// Reads a bounded canonical range from the current SQLite transaction view.
    async fn read_envelope_history_records(
        &self,
        scope: &EnvelopeSyncScope,
        peer_id: i64,
        positions: std::ops::RangeInclusive<i64>,
        limit: usize,
        ascending: bool,
    ) -> Result<Vec<Vec<u8>>> {
        let scope = scope.clone();
        self.on_worker(move |storage| {
            scope.validate(storage.app_id)?;
            let order = if ascending { "ASC" } else { "DESC" };
            let sql = format!(
                "SELECT payload FROM envelope_history_records
            WHERE app_id = ?1 AND account_ref = ?2 AND device_ref = ?3 AND peer_id = ?4
            AND conv_seq BETWEEN ?5 AND ?6 ORDER BY conv_seq {order} LIMIT ?7"
            );
            let conn = storage.conn.lock();
            let mut stmt = conn.prepare_cached(&sql).map_err(sql_err)?;
            let rows = stmt
                .query_map(
                    params![
                        storage.app_id,
                        scope.account_ref,
                        scope.device_ref,
                        peer_id,
                        positions.start(),
                        positions.end(),
                        i64::try_from(limit).unwrap_or(i64::MAX)
                    ],
                    |row| row.get(0),
                )
                .map_err(sql_err)?;
            rows.map(|row| row.map_err(sql_err)).collect()
        })
        .await
    }

    /// Writes a message or range metadata through the current SQLite batch.
    async fn save_envelope_history_record(
        &self,
        scope: &EnvelopeSyncScope,
        peer_id: i64,
        position: i64,
        payload: &[u8],
    ) -> Result<()> {
        let scope = scope.clone();
        let payload = payload.to_vec();
        self.on_worker(move |storage| {
            let payload = payload.as_slice();
            scope.validate(storage.app_id)?;
            storage.conn.lock().execute(
                "INSERT INTO envelope_history_records (app_id, account_ref, device_ref, peer_id, conv_seq, payload)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(app_id, account_ref, device_ref, peer_id, conv_seq) DO UPDATE SET payload = excluded.payload",
                params![storage.app_id, scope.account_ref, scope.device_ref, peer_id, position, payload],
            ).map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    /// Uses the signed history key to list only this device's basic groups.
    async fn envelope_group_history_ids(&self, scope: &EnvelopeSyncScope) -> Result<Vec<i64>> {
        let scope = scope.clone();
        self.on_worker(move |storage| {
            scope.validate(storage.app_id)?;
            let conn = storage.conn.lock();
            let mut stmt = conn
                .prepare_cached(
                    "SELECT DISTINCT peer_id FROM envelope_history_records
                     WHERE app_id = ?1 AND account_ref = ?2 AND device_ref = ?3 AND peer_id < 0",
                )
                .map_err(sql_err)?;
            let groups = stmt
                .query_map(
                    params![storage.app_id, scope.account_ref, scope.device_ref],
                    |row| row.get::<_, i64>(0).map(|key| -key),
                )
                .map_err(sql_err)?;
            groups.map(|row| row.map_err(sql_err)).collect()
        })
        .await
    }

    /// Removes exact group payloads without touching a same-numbered private dialog.
    async fn delete_envelope_group_history(
        &self,
        scope: &EnvelopeSyncScope,
        group_id: i64,
    ) -> Result<()> {
        if group_id <= 0 {
            return Err(SdkError::invalid_input("invalid basic-group history ID"));
        }
        let scope = scope.clone();
        self.on_worker(move |storage| {
            scope.validate(storage.app_id)?;
            storage
                .conn
                .lock()
                .execute(
                    "DELETE FROM envelope_history_records
                     WHERE app_id = ?1 AND account_ref = ?2 AND device_ref = ?3
                       AND peer_id = -?4 AND peer_id < 0",
                    params![
                        storage.app_id,
                        scope.account_ref,
                        scope.device_ref,
                        group_id
                    ],
                )
                .map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    async fn get_channel_pts(&self, channel_id: i64) -> Result<i32> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            let pts = conn
                .query_row(
                    "SELECT pts FROM channel_pts_state WHERE channel_id = ?1 AND app_id = ?2",
                    params![channel_id, storage.app_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(sql_err)?;

            Ok(pts.unwrap_or(0))
        })
        .await
    }

    async fn save_channel_pts(&self, channel_id: i64, pts: i32) -> Result<()> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "INSERT INTO channel_pts_state (app_id, channel_id, pts, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(app_id, channel_id) DO UPDATE SET
                 pts = excluded.pts,
                 updated_at = excluded.updated_at",
                params![storage.app_id, channel_id, pts.max(0), now_seconds()],
            )
            .map_err(sql_err)?;

            Ok(())
        })
        .await
    }

    async fn delete_all_channel_pts(&self) -> Result<()> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "DELETE FROM channel_pts_state WHERE app_id = ?1",
                params![storage.app_id],
            )
            .map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    // 组2: 消息
    async fn upsert_message(&self, message: &LocalMessage) -> Result<()> {
        let message = message.clone();
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "INSERT INTO messages (
                message_id, peer_type, peer_id, from_id_type, from_id, date, message_text,
                media_type, media_data, reply_to_msg_id, reply_to_peer_id, reply_to_type,
                fwd_from_data, entities_data, reply_markup_data,
                is_outgoing, is_mentioned, is_media_unread, is_silent, is_post, is_pinned,
                is_e2e, is_pending, is_service,
                edit_date, views, forwards, grouped_id, post_author, via_bot_id, ttl_period,
                reactions_data, replies_data, action_type, action_data, local_request_id,
                raw_data, created_at, app_id
             )
             VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, ?11, ?12,
                ?13, ?14, ?15,
                ?16, ?17, ?18, ?19, ?20, ?21,
                ?22, ?23, ?24,
                ?25, ?26, ?27, ?28, ?29, ?30, ?31,
                ?32, ?33, ?34, ?35, ?36,
                ?37, ?38, ?39
             )
             ON CONFLICT(peer_type, peer_id, message_id) DO UPDATE SET
                from_id_type = excluded.from_id_type,
                from_id = excluded.from_id,
                date = excluded.date,
                message_text = excluded.message_text,
                media_type = excluded.media_type,
                media_data = excluded.media_data,
                reply_to_msg_id = excluded.reply_to_msg_id,
                reply_to_peer_id = excluded.reply_to_peer_id,
                reply_to_type = excluded.reply_to_type,
                fwd_from_data = excluded.fwd_from_data,
                entities_data = excluded.entities_data,
                reply_markup_data = excluded.reply_markup_data,
                is_outgoing = excluded.is_outgoing,
                is_mentioned = excluded.is_mentioned,
                is_media_unread = excluded.is_media_unread,
                is_silent = excluded.is_silent,
                is_post = excluded.is_post,
                is_pinned = excluded.is_pinned,
                is_e2e = excluded.is_e2e,
                is_pending = excluded.is_pending,
                is_service = excluded.is_service,
                edit_date = excluded.edit_date,
                views = excluded.views,
                forwards = excluded.forwards,
                grouped_id = excluded.grouped_id,
                post_author = excluded.post_author,
                via_bot_id = excluded.via_bot_id,
                ttl_period = excluded.ttl_period,
                reactions_data = excluded.reactions_data,
                replies_data = excluded.replies_data,
                action_type = excluded.action_type,
                action_data = excluded.action_data,
                local_request_id = excluded.local_request_id,
                raw_data = excluded.raw_data,
                created_at = excluded.created_at,
                app_id = excluded.app_id",
                params![
                    message.message_id,
                    message.peer_type,
                    message.peer_id,
                    message.from_id_type,
                    message.from_id,
                    message.date,
                    message.message_text,
                    message.media_type,
                    message.media_data,
                    message.reply_to_msg_id,
                    message.reply_to_peer_id,
                    message.reply_to_type,
                    message.fwd_from_data,
                    message.entities_data,
                    message.reply_markup_data,
                    bool_to_i32(message.is_outgoing),
                    bool_to_i32(message.is_mentioned),
                    bool_to_i32(message.is_media_unread),
                    bool_to_i32(message.is_silent),
                    bool_to_i32(message.is_post),
                    bool_to_i32(message.is_pinned),
                    bool_to_i32(message.is_e2e),
                    bool_to_i32(message.is_pending),
                    bool_to_i32(message.is_service),
                    message.edit_date,
                    message.views,
                    message.forwards,
                    message.grouped_id,
                    message.post_author,
                    message.via_bot_id,
                    message.ttl_period,
                    message.reactions_data,
                    message.replies_data,
                    message.action_type,
                    message.action_data,
                    message.local_request_id,
                    message.raw_data,
                    message.created_at,
                    storage.app_id,
                ],
            )
            .map_err(sql_err)?;

            Ok(())
        })
        .await
    }

    async fn upsert_messages(&self, messages: &[LocalMessage]) -> Result<()> {
        let messages = messages.to_vec();
        self.on_worker(move |storage| {
            let messages = messages.as_slice();
            if messages.is_empty() {
                return Ok(());
            }

            let mut conn = storage.conn.lock();
            let tx = conn.savepoint().map_err(sql_err)?;
            {
                let mut stmt = tx
                    .prepare(
                        "INSERT INTO messages (
                        message_id, peer_type, peer_id, from_id_type, from_id, date, message_text,
                        media_type, media_data, reply_to_msg_id, reply_to_peer_id, reply_to_type,
                        fwd_from_data, entities_data, reply_markup_data,
                        is_outgoing, is_mentioned, is_media_unread, is_silent, is_post, is_pinned,
                        is_e2e, is_pending, is_service,
                        edit_date, views, forwards, grouped_id, post_author, via_bot_id, ttl_period,
                        reactions_data, replies_data, action_type, action_data, local_request_id,
                        raw_data, created_at, app_id
                     )
                     VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                        ?8, ?9, ?10, ?11, ?12,
                        ?13, ?14, ?15,
                        ?16, ?17, ?18, ?19, ?20, ?21,
                        ?22, ?23, ?24,
                        ?25, ?26, ?27, ?28, ?29, ?30, ?31,
                        ?32, ?33, ?34, ?35, ?36,
                        ?37, ?38, ?39
                     )
                     ON CONFLICT(peer_type, peer_id, message_id) DO UPDATE SET
                        from_id_type = excluded.from_id_type,
                        from_id = excluded.from_id,
                        date = excluded.date,
                        message_text = excluded.message_text,
                        media_type = excluded.media_type,
                        media_data = excluded.media_data,
                        reply_to_msg_id = excluded.reply_to_msg_id,
                        reply_to_peer_id = excluded.reply_to_peer_id,
                        reply_to_type = excluded.reply_to_type,
                        fwd_from_data = excluded.fwd_from_data,
                        entities_data = excluded.entities_data,
                        reply_markup_data = excluded.reply_markup_data,
                        is_outgoing = excluded.is_outgoing,
                        is_mentioned = excluded.is_mentioned,
                        is_media_unread = excluded.is_media_unread,
                        is_silent = excluded.is_silent,
                        is_post = excluded.is_post,
                        is_pinned = excluded.is_pinned,
                        is_e2e = excluded.is_e2e,
                        is_pending = excluded.is_pending,
                        is_service = excluded.is_service,
                        edit_date = excluded.edit_date,
                        views = excluded.views,
                        forwards = excluded.forwards,
                        grouped_id = excluded.grouped_id,
                        post_author = excluded.post_author,
                        via_bot_id = excluded.via_bot_id,
                        ttl_period = excluded.ttl_period,
                        reactions_data = excluded.reactions_data,
                        replies_data = excluded.replies_data,
                        action_type = excluded.action_type,
                        action_data = excluded.action_data,
                        local_request_id = excluded.local_request_id,
                        raw_data = excluded.raw_data,
                        created_at = excluded.created_at,
                        app_id = excluded.app_id",
                    )
                    .map_err(sql_err)?;

                for message in messages {
                    stmt.execute(params![
                        message.message_id,
                        message.peer_type,
                        message.peer_id,
                        message.from_id_type,
                        message.from_id,
                        message.date,
                        message.message_text,
                        message.media_type,
                        message.media_data,
                        message.reply_to_msg_id,
                        message.reply_to_peer_id,
                        message.reply_to_type,
                        message.fwd_from_data,
                        message.entities_data,
                        message.reply_markup_data,
                        bool_to_i32(message.is_outgoing),
                        bool_to_i32(message.is_mentioned),
                        bool_to_i32(message.is_media_unread),
                        bool_to_i32(message.is_silent),
                        bool_to_i32(message.is_post),
                        bool_to_i32(message.is_pinned),
                        bool_to_i32(message.is_e2e),
                        bool_to_i32(message.is_pending),
                        bool_to_i32(message.is_service),
                        message.edit_date,
                        message.views,
                        message.forwards,
                        message.grouped_id,
                        message.post_author,
                        message.via_bot_id,
                        message.ttl_period,
                        message.reactions_data,
                        message.replies_data,
                        message.action_type,
                        message.action_data,
                        message.local_request_id,
                        message.raw_data,
                        message.created_at,
                        storage.app_id,
                    ])
                    .map_err(sql_err)?;
                }
            }

            tx.commit().map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    async fn delete_messages(
        &self,
        peer_type: i32,
        peer_id: i64,
        message_ids: &[i64],
    ) -> Result<()> {
        let message_ids = message_ids.to_vec();
        self.on_worker(move |storage| {
            let message_ids = message_ids.as_slice();
            if message_ids.is_empty() {
                return Ok(());
            }

            let mut conn = storage.conn.lock();
            let tx = conn.savepoint().map_err(sql_err)?;
            {
                let mut stmt = tx
                    .prepare("DELETE FROM messages WHERE peer_type = ?1 AND peer_id = ?2 AND message_id = ?3 AND app_id = ?4")
                    .map_err(sql_err)?;
                for message_id in message_ids {
                    stmt.execute(params![peer_type, peer_id, message_id, storage.app_id])
                        .map_err(sql_err)?;
                }
            }

            tx.commit().map_err(sql_err)?;
            drop(conn);
            storage.recompute_dialog_after_message_delete(peer_type, peer_id)?;
            Ok(())
        })
        .await
    }

    async fn lookup_message_coords_by_ids(
        &self,
        message_ids: &[i64],
    ) -> Result<Vec<(i32, i64, i64)>> {
        let message_ids = message_ids.to_vec();
        self.on_worker(move |storage| {
            let message_ids = message_ids.as_slice();
            if message_ids.is_empty() {
                return Ok(Vec::new());
            }

            let placeholders = std::iter::repeat_n("?", message_ids.len())
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "SELECT peer_type, peer_id, message_id
             FROM messages
             WHERE message_id IN ({}) AND app_id = ?",
                placeholders
            );

            let conn = storage.conn.lock();
            let mut stmt = conn.prepare(sql.as_str()).map_err(sql_err)?;
            let rows = stmt
                .query_map(
                    rusqlite::params_from_iter(
                        message_ids
                            .iter()
                            .copied()
                            .chain(std::iter::once(storage.app_id)),
                    ),
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .map_err(sql_err)?;

            collect_rows(rows)
        })
        .await
    }

    async fn delete_messages_by_peer(&self, peer_type: i32, peer_id: i64) -> Result<()> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "DELETE FROM messages WHERE peer_type = ?1 AND peer_id = ?2 AND app_id = ?3",
                params![peer_type, peer_id, storage.app_id],
            )
            .map_err(sql_err)?;

            drop(conn);
            storage.recompute_dialog_after_message_delete(peer_type, peer_id)?;

            Ok(())
        })
        .await
    }

    async fn delete_all_non_e2e_messages(&self) -> Result<()> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "DELETE FROM messages WHERE is_e2e = 0 AND app_id = ?1",
                params![storage.app_id],
            )
            .map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    async fn message_exists(&self, peer_type: i32, peer_id: i64, message_id: i64) -> Result<bool> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            let exists = conn
                .query_row(
                    "SELECT EXISTS(
                    SELECT 1 FROM messages
                    WHERE peer_type = ?1 AND peer_id = ?2 AND message_id = ?3 AND app_id = ?4
                )",
                    params![peer_type, peer_id, message_id, storage.app_id],
                    |row| row.get::<_, i32>(0),
                )
                .map_err(sql_err)?;

            Ok(exists != 0)
        })
        .await
    }

    async fn get_message_by_local_request_id(
        &self,
        local_request_id: i64,
    ) -> Result<Option<LocalMessage>> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            let mut stmt = conn
                .prepare(
                    "SELECT
                    message_id, peer_type, peer_id, from_id_type, from_id, date, message_text,
                    media_type, media_data, reply_to_msg_id, reply_to_peer_id, reply_to_type,
                    fwd_from_data, entities_data, reply_markup_data,
                    is_outgoing, is_mentioned, is_media_unread, is_silent, is_post, is_pinned,
                    is_e2e, is_pending, is_service,
                    edit_date, views, forwards, grouped_id, post_author, via_bot_id, ttl_period,
                    reactions_data, replies_data, action_type, action_data, local_request_id,
                    raw_data, created_at, app_id
                 FROM messages
                 WHERE local_request_id = ?1 AND app_id = ?2
                 ORDER BY created_at DESC
                 LIMIT 1",
                )
                .map_err(sql_err)?;

            stmt.query_row(
                params![local_request_id, storage.app_id],
                row_to_local_message,
            )
            .optional()
            .map_err(sql_err)
        })
        .await
    }

    async fn get_messages_backward(
        &self,
        peer_type: i32,
        peer_id: i64,
        before_id: i64,
        limit: usize,
    ) -> Result<Vec<LocalMessage>> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            let mut stmt = conn
                .prepare(
                    "SELECT
                    message_id, peer_type, peer_id, from_id_type, from_id, date, message_text,
                    media_type, media_data, reply_to_msg_id, reply_to_peer_id, reply_to_type,
                    fwd_from_data, entities_data, reply_markup_data,
                    is_outgoing, is_mentioned, is_media_unread, is_silent, is_post, is_pinned,
                    is_e2e, is_pending, is_service,
                    edit_date, views, forwards, grouped_id, post_author, via_bot_id, ttl_period,
                    reactions_data, replies_data, action_type, action_data, local_request_id,
                    raw_data, created_at, app_id
                 FROM messages
                 WHERE peer_type = ?1 AND peer_id = ?2 AND message_id < ?3 AND app_id = ?4
                 ORDER BY message_id DESC
                 LIMIT ?5",
                )
                .map_err(sql_err)?;

            let rows = stmt
                .query_map(
                    params![peer_type, peer_id, before_id, storage.app_id, limit as i64],
                    row_to_local_message,
                )
                .map_err(sql_err)?;

            collect_rows(rows)
        })
        .await
    }

    async fn get_messages_forward(
        &self,
        peer_type: i32,
        peer_id: i64,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<LocalMessage>> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            let mut stmt = conn
                .prepare(
                    "SELECT
                    message_id, peer_type, peer_id, from_id_type, from_id, date, message_text,
                    media_type, media_data, reply_to_msg_id, reply_to_peer_id, reply_to_type,
                    fwd_from_data, entities_data, reply_markup_data,
                    is_outgoing, is_mentioned, is_media_unread, is_silent, is_post, is_pinned,
                    is_e2e, is_pending, is_service,
                    edit_date, views, forwards, grouped_id, post_author, via_bot_id, ttl_period,
                    reactions_data, replies_data, action_type, action_data, local_request_id,
                    raw_data, created_at, app_id
                 FROM messages
                 WHERE peer_type = ?1 AND peer_id = ?2 AND message_id > ?3 AND app_id = ?4
                 ORDER BY message_id ASC
                 LIMIT ?5",
                )
                .map_err(sql_err)?;

            let rows = stmt
                .query_map(
                    params![peer_type, peer_id, after_id, storage.app_id, limit as i64],
                    row_to_local_message,
                )
                .map_err(sql_err)?;

            collect_rows(rows)
        })
        .await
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
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.query_row(
                "SELECT MAX(message_id) FROM messages WHERE peer_type = ?1 AND peer_id = ?2 AND app_id = ?3",
                params![peer_type, peer_id, storage.app_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(sql_err)
        })
        .await
    }

    async fn search_messages(&self, query: &str, limit: usize) -> Result<Vec<LocalMessage>> {
        let query = query.to_owned();
        self.on_worker(move |storage| {
            let query = query.as_str();
            let query = query.trim();
            if query.is_empty() || limit == 0 {
                return Ok(Vec::new());
            }

            let conn = storage.conn.lock();
            let mut stmt = conn
                .prepare(
                    "SELECT
                    message_id, peer_type, peer_id, from_id_type, from_id, date, message_text,
                    media_type, media_data, reply_to_msg_id, reply_to_peer_id, reply_to_type,
                    fwd_from_data, entities_data, reply_markup_data,
                    is_outgoing, is_mentioned, is_media_unread, is_silent, is_post, is_pinned,
                    is_e2e, is_pending, is_service,
                    edit_date, views, forwards, grouped_id, post_author, via_bot_id, ttl_period,
                    reactions_data, replies_data, action_type, action_data, local_request_id,
                    raw_data, created_at, app_id
                 FROM messages
                 WHERE app_id = ?1
                   AND message_text IS NOT NULL
                   AND message_text LIKE '%' || ?2 || '%' COLLATE NOCASE
                 ORDER BY date DESC, message_id DESC
                 LIMIT ?3",
                )
                .map_err(sql_err)?;

            let rows = stmt
                .query_map(
                    params![storage.app_id, query, limit as i64],
                    row_to_local_message,
                )
                .map_err(sql_err)?;

            collect_rows(rows)
        })
        .await
    }

    // 组3: 会话
    async fn upsert_dialog(&self, dialog: &LocalDialog) -> Result<()> {
        let dialog = dialog.clone();
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "INSERT INTO dialogs (
                app_id, peer_type, peer_id, top_message, read_inbox_max, read_outbox_max,
                unread_count, unread_mentions, unread_reactions, pts, folder_id,
                ttl_period, has_draft, pinned_order, is_pinned, is_unread_mark,
                notify_mute_until, notify_settings, updated_at
             )
             VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9, ?10, ?11,
                ?12, ?13, ?14, ?15, ?16,
                ?17, ?18, ?19
             )
             ON CONFLICT(app_id, peer_type, peer_id) DO UPDATE SET
                top_message = excluded.top_message,
                read_inbox_max = excluded.read_inbox_max,
                read_outbox_max = excluded.read_outbox_max,
                unread_count = excluded.unread_count,
                unread_mentions = excluded.unread_mentions,
                unread_reactions = excluded.unread_reactions,
                pts = excluded.pts,
                folder_id = excluded.folder_id,
                ttl_period = excluded.ttl_period,
                has_draft = excluded.has_draft,
                pinned_order = excluded.pinned_order,
                is_pinned = excluded.is_pinned,
                is_unread_mark = excluded.is_unread_mark,
                notify_mute_until = excluded.notify_mute_until,
                notify_settings = excluded.notify_settings,
                updated_at = excluded.updated_at",
                params![
                    storage.app_id,
                    dialog.peer_type,
                    dialog.peer_id,
                    dialog.top_message,
                    dialog.read_inbox_max,
                    dialog.read_outbox_max,
                    dialog.unread_count,
                    dialog.unread_mentions,
                    dialog.unread_reactions,
                    dialog.pts,
                    dialog.folder_id,
                    dialog.ttl_period,
                    bool_to_i32(dialog.has_draft),
                    dialog.pinned_order,
                    bool_to_i32(dialog.is_pinned),
                    bool_to_i32(dialog.is_unread_mark),
                    dialog.notify_mute_until,
                    dialog.notify_settings,
                    dialog.updated_at,
                ],
            )
            .map_err(sql_err)?;

            Ok(())
        })
        .await
    }

    async fn update_dialog_top_message(
        &self,
        peer_type: i32,
        peer_id: i64,
        top_message: i64,
        date: i64,
    ) -> Result<()> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "UPDATE dialogs
             SET top_message = ?4, updated_at = ?5
             WHERE app_id = ?1 AND peer_type = ?2 AND peer_id = ?3",
                params![storage.app_id, peer_type, peer_id, top_message, date],
            )
            .map_err(sql_err)?;

            Ok(())
        })
        .await
    }

    async fn update_dialog_read_state(
        &self,
        peer_type: i32,
        peer_id: i64,
        read_inbox_max: Option<i64>,
        read_outbox_max: Option<i64>,
        unread_count: Option<i32>,
    ) -> Result<()> {
        self.on_worker(move |storage| {
            if read_inbox_max.is_none() && read_outbox_max.is_none() && unread_count.is_none() {
                return Ok(());
            }

            let conn = storage.conn.lock();
            conn.execute(
                "UPDATE dialogs
             SET
                 read_inbox_max = COALESCE(?4, read_inbox_max),
                 read_outbox_max = COALESCE(?5, read_outbox_max),
                 unread_count = COALESCE(?6, unread_count),
                 updated_at = ?7
             WHERE app_id = ?1 AND peer_type = ?2 AND peer_id = ?3",
                params![
                    storage.app_id,
                    peer_type,
                    peer_id,
                    read_inbox_max,
                    read_outbox_max,
                    unread_count,
                    now_seconds(),
                ],
            )
            .map_err(sql_err)?;

            Ok(())
        })
        .await
    }

    async fn get_dialog(&self, peer_type: i32, peer_id: i64) -> Result<Option<LocalDialog>> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.query_row(
                "SELECT
                app_id, peer_type, peer_id, top_message, read_inbox_max, read_outbox_max,
                unread_count, unread_mentions, unread_reactions, pts, folder_id,
                ttl_period, has_draft, pinned_order, is_pinned, is_unread_mark,
                notify_mute_until, notify_settings, updated_at
             FROM dialogs
             WHERE app_id = ?1 AND peer_type = ?2 AND peer_id = ?3",
                params![storage.app_id, peer_type, peer_id],
                row_to_local_dialog,
            )
            .optional()
            .map_err(sql_err)
        })
        .await
    }

    async fn get_dialogs(
        &self,
        folder_id: i32,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<LocalDialog>> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            let mut stmt = conn
                .prepare(
                    "SELECT
                    app_id, peer_type, peer_id, top_message, read_inbox_max, read_outbox_max,
                    unread_count, unread_mentions, unread_reactions, pts, folder_id,
                    ttl_period, has_draft, pinned_order, is_pinned, is_unread_mark,
                    notify_mute_until, notify_settings, updated_at
                 FROM dialogs
                 WHERE app_id = ?1 AND folder_id = ?2
                 ORDER BY pinned_order DESC, updated_at DESC, top_message DESC, peer_type ASC, peer_id ASC
                 LIMIT ?3 OFFSET ?4",
                )
                .map_err(sql_err)?;

            let rows = stmt
                .query_map(
                    params![storage.app_id, folder_id, limit as i64, offset as i64],
                    row_to_local_dialog,
                )
                .map_err(sql_err)?;

            collect_rows(rows)
        })
        .await
    }

    async fn delete_all_dialogs(&self) -> Result<()> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "DELETE FROM dialogs WHERE app_id = ?1",
                params![storage.app_id],
            )
            .map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    // 组4: 用户/群组
    async fn upsert_users(&self, users: &[LocalUser]) -> Result<()> {
        let users = users.to_vec();
        self.on_worker(move |storage| {
            let users = users.as_slice();
            if users.is_empty() {
                return Ok(());
            }

            let mut conn = storage.conn.lock();
            let tx = conn.savepoint().map_err(sql_err)?;
            {
                let mut stmt = tx
                    .prepare(
                        "INSERT INTO users (
                        user_id, access_hash, first_name, last_name, username, phone,
                        photo_id, photo_stripped, status_type, status_expires,
                        is_bot, is_verified, is_premium, is_scam, is_fake,
                        is_deleted, is_restricted, raw_data, updated_at, app_id
                    )
                    VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6,
                        ?7, ?8, ?9, ?10,
                        ?11, ?12, ?13, ?14, ?15,
                        ?16, ?17, ?18, ?19, ?20
                    )
                    ON CONFLICT(user_id) DO UPDATE SET
                        access_hash = excluded.access_hash,
                        first_name = excluded.first_name,
                        last_name = excluded.last_name,
                        username = excluded.username,
                        phone = excluded.phone,
                        photo_id = excluded.photo_id,
                        photo_stripped = excluded.photo_stripped,
                        status_type = excluded.status_type,
                        status_expires = excluded.status_expires,
                        is_bot = excluded.is_bot,
                        is_verified = excluded.is_verified,
                        is_premium = excluded.is_premium,
                        is_scam = excluded.is_scam,
                        is_fake = excluded.is_fake,
                        is_deleted = excluded.is_deleted,
                        is_restricted = excluded.is_restricted,
                        raw_data = excluded.raw_data,
                        updated_at = excluded.updated_at,
                        app_id = excluded.app_id",
                    )
                    .map_err(sql_err)?;

                for user in users {
                    let (status_type, status_expires) = user_status_to_db(&user.status);
                    stmt.execute(params![
                        user.user_id,
                        user.access_hash,
                        user.first_name,
                        user.last_name,
                        user.username,
                        user.phone,
                        user.photo_id,
                        user.photo_stripped,
                        status_type,
                        status_expires,
                        bool_to_i32(user.is_bot),
                        bool_to_i32(user.is_verified),
                        bool_to_i32(user.is_premium),
                        bool_to_i32(user.is_scam),
                        bool_to_i32(user.is_fake),
                        bool_to_i32(user.is_deleted),
                        bool_to_i32(user.is_restricted),
                        user.raw_data,
                        user.updated_at,
                        storage.app_id,
                    ])
                    .map_err(sql_err)?;
                }
            }

            tx.commit().map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    async fn get_user(&self, user_id: i64) -> Result<Option<LocalUser>> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.query_row(
                "SELECT
                user_id, access_hash, first_name, last_name, username, phone,
                photo_id, photo_stripped, status_type, status_expires,
                is_bot, is_verified, is_premium, is_scam, is_fake,
                is_deleted, is_restricted, raw_data, updated_at, app_id
             FROM users
             WHERE user_id = ?1 AND app_id = ?2",
                params![user_id, storage.app_id],
                row_to_local_user,
            )
            .optional()
            .map_err(sql_err)
        })
        .await
    }

    async fn user_exists(&self, user_id: i64) -> Result<bool> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            let exists = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM users WHERE user_id = ?1 AND app_id = ?2)",
                    params![user_id, storage.app_id],
                    |row| row.get::<_, i32>(0),
                )
                .map_err(sql_err)?;

            Ok(exists != 0)
        })
        .await
    }

    async fn upsert_contacts(&self, contacts: &[LocalContact]) -> Result<()> {
        let contacts = contacts.to_vec();
        self.on_worker(move |storage| {
            let contacts = contacts.as_slice();
            if contacts.is_empty() {
                return Ok(());
            }

            let mut conn = storage.conn.lock();
            let tx = conn.savepoint().map_err(sql_err)?;
            {
                let mut stmt = tx
                    .prepare(
                        "INSERT INTO contacts (user_id, is_mutual, is_close_friend, added_at, app_id)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(user_id) DO UPDATE SET
                        is_mutual = excluded.is_mutual,
                        is_close_friend = excluded.is_close_friend,
                        added_at = excluded.added_at,
                        app_id = excluded.app_id",
                    )
                    .map_err(sql_err)?;

                for contact in contacts {
                    stmt.execute(params![
                        contact.user_id,
                        bool_to_i32(contact.is_mutual),
                        bool_to_i32(contact.is_close_friend),
                        contact.added_at,
                        storage.app_id,
                    ])
                    .map_err(sql_err)?;
                }
            }

            tx.commit().map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    async fn get_contacts(&self) -> Result<Vec<LocalContact>> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            let mut stmt = conn
                .prepare(
                    "SELECT user_id, is_mutual, is_close_friend, added_at, app_id
                 FROM contacts
                 WHERE app_id = ?1
                 ORDER BY added_at DESC, user_id ASC",
                )
                .map_err(sql_err)?;

            let rows = stmt
                .query_map(params![storage.app_id], |row| {
                    let is_mutual: i32 = row.get(1)?;
                    let is_close_friend: i32 = row.get(2)?;
                    Ok(LocalContact {
                        app_id: row.get(4)?,
                        user_id: row.get(0)?,
                        is_mutual: is_mutual != 0,
                        is_close_friend: is_close_friend != 0,
                        added_at: row.get(3)?,
                    })
                })
                .map_err(sql_err)?;

            collect_rows(rows)
        })
        .await
    }

    async fn delete_contact(&self, user_id: i64) -> Result<()> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "DELETE FROM contacts WHERE user_id = ?1 AND app_id = ?2",
                params![user_id, storage.app_id],
            )
            .map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    async fn clear_contacts(&self) -> Result<()> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "DELETE FROM contacts WHERE app_id = ?1",
                params![storage.app_id],
            )
            .map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    async fn upsert_chats(&self, chats: &[LocalChat]) -> Result<()> {
        let chats = chats.to_vec();
        self.on_worker(move |storage| {
            let chats = chats.as_slice();
            if chats.is_empty() {
                return Ok(());
            }

            let mut conn = storage.conn.lock();
            let tx = conn.savepoint().map_err(sql_err)?;
            {
                let mut stmt = tx
                    .prepare(
                        "INSERT INTO chats (
                        chat_id, title, photo_id, photo_stripped, participants_count,
                        date, version, is_creator, is_left, is_deactivated,
                        admin_rights, default_banned_rights, raw_data, updated_at, app_id
                    )
                    VALUES (
                        ?1, ?2, ?3, ?4, ?5,
                        ?6, ?7, ?8, ?9, ?10,
                        ?11, ?12, ?13, ?14, ?15
                    )
                    ON CONFLICT(chat_id) DO UPDATE SET
                        title = excluded.title,
                        photo_id = excluded.photo_id,
                        photo_stripped = excluded.photo_stripped,
                        participants_count = excluded.participants_count,
                        date = excluded.date,
                        version = excluded.version,
                        is_creator = excluded.is_creator,
                        is_left = excluded.is_left,
                        is_deactivated = excluded.is_deactivated,
                        admin_rights = excluded.admin_rights,
                        default_banned_rights = excluded.default_banned_rights,
                        raw_data = excluded.raw_data,
                        updated_at = excluded.updated_at,
                        app_id = excluded.app_id",
                    )
                    .map_err(sql_err)?;

                for chat in chats {
                    stmt.execute(params![
                        chat.chat_id,
                        chat.title,
                        chat.photo_id,
                        chat.photo_stripped,
                        chat.participants_count,
                        chat.date,
                        chat.version,
                        bool_to_i32(chat.is_creator),
                        bool_to_i32(chat.is_left),
                        bool_to_i32(chat.is_deactivated),
                        chat.admin_rights,
                        chat.default_banned_rights,
                        chat.raw_data,
                        chat.updated_at,
                        storage.app_id,
                    ])
                    .map_err(sql_err)?;
                }
            }

            tx.commit().map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    async fn get_chat(&self, chat_id: i64) -> Result<Option<LocalChat>> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.query_row(
                "SELECT
                chat_id,
                title,
                photo_id,
                photo_stripped,
                participants_count,
                date,
                version,
                is_creator,
                is_left,
                is_deactivated,
                admin_rights,
                default_banned_rights,
                raw_data,
                updated_at,
                app_id
             FROM chats
             WHERE chat_id = ?1 AND app_id = ?2",
                params![chat_id, storage.app_id],
                |row| {
                    let is_creator: i32 = row.get(7)?;
                    let is_left: i32 = row.get(8)?;
                    let is_deactivated: i32 = row.get(9)?;
                    Ok(LocalChat {
                        chat_id: row.get(0)?,
                        title: row.get(1)?,
                        photo_id: row.get(2)?,
                        photo_stripped: row.get(3)?,
                        participants_count: row.get(4)?,
                        date: row.get(5)?,
                        version: row.get(6)?,
                        is_creator: is_creator != 0,
                        is_left: is_left != 0,
                        is_deactivated: is_deactivated != 0,
                        admin_rights: row.get(10)?,
                        default_banned_rights: row.get(11)?,
                        raw_data: row.get(12)?,
                        updated_at: row.get(13)?,
                        app_id: row.get(14)?,
                    })
                },
            )
            .optional()
            .map_err(sql_err)
        })
        .await
    }

    async fn upsert_channels(&self, channels: &[LocalChannel]) -> Result<()> {
        let channels = channels.to_vec();
        self.on_worker(move |storage| {
            let channels = channels.as_slice();
            if channels.is_empty() {
                return Ok(());
            }

            let mut conn = storage.conn.lock();
            let tx = conn.savepoint().map_err(sql_err)?;
            {
                let mut stmt = tx
                    .prepare(
                        "INSERT INTO channels (
                        channel_id, access_hash, title, username, photo_id, photo_stripped,
                        date, participants_count,
                        is_broadcast, is_megagroup, is_gigagroup, is_forum,
                        is_creator, is_left, is_verified, is_restricted,
                        admin_rights, banned_rights, default_banned_rights,
                        raw_data, updated_at, app_id
                    )
                    VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6,
                        ?7, ?8,
                        ?9, ?10, ?11, ?12,
                        ?13, ?14, ?15, ?16,
                        ?17, ?18, ?19,
                        ?20, ?21, ?22
                    )
                    ON CONFLICT(channel_id) DO UPDATE SET
                        access_hash = excluded.access_hash,
                        title = excluded.title,
                        username = excluded.username,
                        photo_id = excluded.photo_id,
                        photo_stripped = excluded.photo_stripped,
                        date = excluded.date,
                        participants_count = excluded.participants_count,
                        is_broadcast = excluded.is_broadcast,
                        is_megagroup = excluded.is_megagroup,
                        is_gigagroup = excluded.is_gigagroup,
                        is_forum = excluded.is_forum,
                        is_creator = excluded.is_creator,
                        is_left = excluded.is_left,
                        is_verified = excluded.is_verified,
                        is_restricted = excluded.is_restricted,
                        admin_rights = excluded.admin_rights,
                        banned_rights = excluded.banned_rights,
                        default_banned_rights = excluded.default_banned_rights,
                        raw_data = excluded.raw_data,
                        updated_at = excluded.updated_at,
                        app_id = excluded.app_id",
                    )
                    .map_err(sql_err)?;

                for channel in channels {
                    stmt.execute(params![
                        channel.channel_id,
                        channel.access_hash,
                        channel.title,
                        channel.username,
                        channel.photo_id,
                        channel.photo_stripped,
                        channel.date,
                        channel.participants_count,
                        bool_to_i32(channel.is_broadcast),
                        bool_to_i32(channel.is_megagroup),
                        bool_to_i32(channel.is_gigagroup),
                        bool_to_i32(channel.is_forum),
                        bool_to_i32(channel.is_creator),
                        bool_to_i32(channel.is_left),
                        bool_to_i32(channel.is_verified),
                        bool_to_i32(channel.is_restricted),
                        channel.admin_rights,
                        channel.banned_rights,
                        channel.default_banned_rights,
                        channel.raw_data,
                        channel.updated_at,
                        storage.app_id,
                    ])
                    .map_err(sql_err)?;
                }
            }

            tx.commit().map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    async fn get_channel(&self, channel_id: i64) -> Result<Option<LocalChannel>> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.query_row(
                "SELECT
                channel_id,
                access_hash,
                title,
                username,
                photo_id,
                photo_stripped,
                date,
                participants_count,
                is_broadcast,
                is_megagroup,
                is_gigagroup,
                is_forum,
                is_creator,
                is_left,
                is_verified,
                is_restricted,
                admin_rights,
                banned_rights,
                default_banned_rights,
                raw_data,
                updated_at,
                app_id
             FROM channels
             WHERE channel_id = ?1 AND app_id = ?2",
                params![channel_id, storage.app_id],
                |row| {
                    let is_broadcast: i32 = row.get(8)?;
                    let is_megagroup: i32 = row.get(9)?;
                    let is_gigagroup: i32 = row.get(10)?;
                    let is_forum: i32 = row.get(11)?;
                    let is_creator: i32 = row.get(12)?;
                    let is_left: i32 = row.get(13)?;
                    let is_verified: i32 = row.get(14)?;
                    let is_restricted: i32 = row.get(15)?;
                    Ok(LocalChannel {
                        channel_id: row.get(0)?,
                        access_hash: row.get(1)?,
                        title: row.get(2)?,
                        username: row.get(3)?,
                        photo_id: row.get(4)?,
                        photo_stripped: row.get(5)?,
                        date: row.get(6)?,
                        participants_count: row.get(7)?,
                        is_broadcast: is_broadcast != 0,
                        is_megagroup: is_megagroup != 0,
                        is_gigagroup: is_gigagroup != 0,
                        is_forum: is_forum != 0,
                        is_creator: is_creator != 0,
                        is_left: is_left != 0,
                        is_verified: is_verified != 0,
                        is_restricted: is_restricted != 0,
                        admin_rights: row.get(16)?,
                        banned_rights: row.get(17)?,
                        default_banned_rights: row.get(18)?,
                        raw_data: row.get(19)?,
                        updated_at: row.get(20)?,
                        app_id: row.get(21)?,
                    })
                },
            )
            .optional()
            .map_err(sql_err)
        })
        .await
    }

    async fn chat_exists(&self, chat_type: i32, chat_id: i64) -> Result<bool> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            let sql = if chat_type == 3 {
                "SELECT EXISTS(SELECT 1 FROM channels WHERE channel_id = ?1 AND app_id = ?2)"
            } else {
                "SELECT EXISTS(SELECT 1 FROM chats WHERE chat_id = ?1 AND app_id = ?2)"
            };

            let exists = conn
                .query_row(sql, params![chat_id, storage.app_id], |row| {
                    row.get::<_, i32>(0)
                })
                .map_err(sql_err)?;

            Ok(exists != 0)
        })
        .await
    }

    // 组5: 空洞
    async fn create_first_holes(
        &self,
        peer_type: i32,
        peer_id: i64,
        top_message_id: i64,
    ) -> Result<()> {
        self.on_worker(move |storage| {
            if top_message_id <= 1 {
                return Ok(());
            }

            let conn = storage.conn.lock();
            conn.execute(
                "INSERT INTO messages_holes (peer_type, peer_id, hole_start, hole_end, app_id)
             SELECT ?1, ?2, 1, ?3, ?4
             WHERE NOT EXISTS (
                 SELECT 1 FROM messages_holes
                 WHERE peer_type = ?1 AND peer_id = ?2 AND app_id = ?4
             )",
                params![
                    peer_type,
                    peer_id,
                    top_message_id.saturating_sub(1),
                    storage.app_id
                ],
            )
            .map_err(sql_err)?;

            Ok(())
        })
        .await
    }

    async fn close_holes_in_table(
        &self,
        peer_type: i32,
        peer_id: i64,
        min_id: i64,
        max_id: i64,
    ) -> Result<()> {
        self.on_worker(move |storage| {
            let mut holes = storage.load_message_holes(peer_type, peer_id)?;
            close_holes(&mut holes, min_id, max_id);
            storage.replace_message_holes(peer_type, peer_id, &holes)
        })
        .await
    }

    async fn close_holes_in_media(
        &self,
        peer_type: i32,
        peer_id: i64,
        media_type: i32,
        min_id: i64,
        max_id: i64,
    ) -> Result<()> {
        self.on_worker(move |storage| {
            let mut media_holes = storage.load_media_holes(peer_type, peer_id, media_type)?;
            close_media_holes(&mut media_holes, min_id, max_id);
            storage.replace_media_holes(peer_type, peer_id, media_type, &media_holes)
        })
        .await
    }

    async fn done_holes_in_table(&self, peer_type: i32, peer_id: i64, max_id: i64) -> Result<()> {
        self.on_worker(move |storage| {
            let holes = storage.load_message_holes(peer_type, peer_id)?;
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

            storage.replace_message_holes(peer_type, peer_id, &next_holes)
        })
        .await
    }

    async fn get_holes(&self, peer_type: i32, peer_id: i64) -> Result<Vec<MessageHole>> {
        self.on_worker(move |storage| storage.load_message_holes(peer_type, peer_id))
            .await
    }

    async fn delete_all_holes(&self, peer_type: i32, peer_id: i64) -> Result<()> {
        self.on_worker(move |storage| {
            let mut conn = storage.conn.lock();
            let tx = conn.savepoint().map_err(sql_err)?;
            tx.execute(
                "DELETE FROM messages_holes WHERE peer_type = ?1 AND peer_id = ?2 AND app_id = ?3",
                params![peer_type, peer_id, storage.app_id],
            )
            .map_err(sql_err)?;
            tx.execute(
                "DELETE FROM media_holes WHERE peer_type = ?1 AND peer_id = ?2 AND app_id = ?3",
                params![peer_type, peer_id, storage.app_id],
            )
            .map_err(sql_err)?;
            tx.commit().map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    async fn delete_all_holes_global(&self) -> Result<()> {
        self.on_worker(move |storage| {
            let mut conn = storage.conn.lock();
            let tx = conn.savepoint().map_err(sql_err)?;
            tx.execute(
                "DELETE FROM messages_holes WHERE app_id = ?1",
                params![storage.app_id],
            )
            .map_err(sql_err)?;
            tx.execute(
                "DELETE FROM media_holes WHERE app_id = ?1",
                params![storage.app_id],
            )
            .map_err(sql_err)?;
            tx.execute(
                "DELETE FROM topic_holes WHERE app_id = ?1",
                params![storage.app_id],
            )
            .map_err(sql_err)?;
            tx.commit().map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    async fn has_holes(&self, peer_type: i32, peer_id: i64) -> Result<bool> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            let exists = conn
                .query_row(
                    "SELECT EXISTS(
                    SELECT 1 FROM messages_holes
                    WHERE peer_type = ?1 AND peer_id = ?2 AND app_id = ?3
                )",
                    params![peer_type, peer_id, storage.app_id],
                    |row| row.get::<_, i32>(0),
                )
                .map_err(sql_err)?;

            Ok(exists != 0)
        })
        .await
    }

    // 组6: 清理 + 队列
    async fn cleanup_for_too_long(&self) -> Result<()> {
        self.on_worker(move |storage| {
            let mut conn = storage.conn.lock();
            let tx = conn.savepoint().map_err(sql_err)?;
            tx.execute(
                "DELETE FROM messages WHERE app_id = ?1",
                params![storage.app_id],
            )
            .map_err(sql_err)?;
            tx.execute(
                "DELETE FROM dialogs WHERE app_id = ?1",
                params![storage.app_id],
            )
            .map_err(sql_err)?;
            tx.execute(
                "DELETE FROM channel_pts_state WHERE app_id = ?1",
                params![storage.app_id],
            )
            .map_err(sql_err)?;
            tx.execute(
                "DELETE FROM messages_holes WHERE app_id = ?1",
                params![storage.app_id],
            )
            .map_err(sql_err)?;
            tx.execute(
                "DELETE FROM media_holes WHERE app_id = ?1",
                params![storage.app_id],
            )
            .map_err(sql_err)?;
            tx.execute(
                "DELETE FROM topic_holes WHERE app_id = ?1",
                params![storage.app_id],
            )
            .map_err(sql_err)?;
            tx.execute(
                "DELETE FROM pending_updates WHERE app_id = ?1",
                params![storage.app_id],
            )
            .map_err(sql_err)?;
            tx.commit().map_err(sql_err)?;

            Ok(())
        })
        .await
    }

    async fn cleanup_channel_for_too_long(&self, channel_id: i64) -> Result<()> {
        self.on_worker(move |storage| {
            let mut conn = storage.conn.lock();
            let tx = conn.savepoint().map_err(sql_err)?;
            tx.execute(
                "DELETE FROM channel_pts_state WHERE channel_id = ?1 AND app_id = ?2",
                params![channel_id, storage.app_id],
            )
            .map_err(sql_err)?;
            tx.execute(
                "DELETE FROM messages WHERE peer_type = 3 AND peer_id = ?1 AND app_id = ?2",
                params![channel_id, storage.app_id],
            )
            .map_err(sql_err)?;
            tx.execute(
                "DELETE FROM dialogs WHERE peer_type = 3 AND peer_id = ?1 AND app_id = ?2",
                params![channel_id, storage.app_id],
            )
            .map_err(sql_err)?;
            tx.execute(
                "DELETE FROM messages_holes WHERE peer_type = 3 AND peer_id = ?1 AND app_id = ?2",
                params![channel_id, storage.app_id],
            )
            .map_err(sql_err)?;
            tx.execute(
                "DELETE FROM media_holes WHERE peer_type = 3 AND peer_id = ?1 AND app_id = ?2",
                params![channel_id, storage.app_id],
            )
            .map_err(sql_err)?;
            tx.execute(
                "DELETE FROM topic_holes WHERE channel_id = ?1 AND app_id = ?2",
                params![channel_id, storage.app_id],
            )
            .map_err(sql_err)?;
            tx.commit().map_err(sql_err)?;

            Ok(())
        })
        .await
    }

    async fn store_pending_update(&self, pending: &PendingUpdate) -> Result<()> {
        let pending = pending.clone();
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "INSERT INTO pending_updates (
                update_type, sequence_value, channel_id, raw_data, received_at, expires_at, app_id
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    pending_update_type_name(pending.update_type),
                    pending.sequence_value,
                    pending.channel_id,
                    encode_pending_update_raw(&pending),
                    pending.received_at,
                    pending.expires_at,
                    storage.app_id,
                ],
            )
            .map_err(sql_err)?;

            Ok(())
        })
        .await
    }

    async fn drain_applicable_pending_updates(
        &self,
        update_type: &str,
        up_to_seq: i64,
    ) -> Result<Vec<PendingUpdate>> {
        let update_type = update_type.to_owned();
        self.on_worker(move |storage| {
            let update_type = update_type.as_str();
            let mut conn = storage.conn.lock();
            let tx = conn.savepoint().map_err(sql_err)?;

            let mut updates_with_id = Vec::new();
            {
                let mut stmt = tx
                    .prepare(
                        "SELECT id, update_type, sequence_value, channel_id, raw_data, received_at, expires_at
                     FROM pending_updates
                     WHERE update_type = ?1 AND sequence_value <= ?2 AND app_id = ?3
                     ORDER BY sequence_value ASC, received_at ASC, id ASC",
                    )
                    .map_err(sql_err)?;

                let rows = stmt
                    .query_map(params![update_type, up_to_seq, storage.app_id], |row| {
                        let id: i64 = row.get(0)?;
                        let raw_blob: Vec<u8> = row.get(4)?;
                        let (pts_count, raw_data) = decode_pending_update_raw(&raw_blob);
                        let update_type =
                            pending_update_type_from_name(row.get::<_, String>(1)?.as_str())?;
                        Ok((
                            id,
                            PendingUpdate {
                                update_type,
                                sequence_value: row.get(2)?,
                                pts_count,
                                channel_id: row.get(3)?,
                                raw_data,
                                received_at: row.get(5)?,
                                expires_at: row.get(6)?,
                            },
                        ))
                    })
                    .map_err(sql_err)?;

                for row in rows {
                    updates_with_id.push(row.map_err(sql_err)?);
                }
            }

            if !updates_with_id.is_empty() {
                let mut delete_stmt = tx
                    .prepare("DELETE FROM pending_updates WHERE id = ?1 AND app_id = ?2")
                    .map_err(sql_err)?;
                for (id, _) in &updates_with_id {
                    delete_stmt
                        .execute(params![id, storage.app_id])
                        .map_err(sql_err)?;
                }
            }

            tx.commit().map_err(sql_err)?;
            Ok(updates_with_id
                .into_iter()
                .map(|(_, update)| update)
                .collect())
        })
        .await
    }

    async fn cleanup_expired_pending_updates(&self) -> Result<()> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "DELETE FROM pending_updates WHERE expires_at <= ?1 AND app_id = ?2",
                params![now_seconds(), storage.app_id],
            )
            .map_err(sql_err)?;
            Ok(())
        })
        .await
    }

    // 组7: 持久化请求 + 迁移
    async fn insert_pending_request(
        &self,
        method_id: i32,
        method_name: &str,
        params_data: &[u8],
        priority: i32,
        depends_on: Option<i64>,
    ) -> Result<i64> {
        let method_name = method_name.to_owned();
        let params_data = params_data.to_vec();
        self.on_worker(move |storage| {
            let method_name = method_name.as_str();
            let params_data = params_data.as_slice();
            let conn = storage.conn.lock();
            conn.execute(
                "INSERT INTO pending_requests (
                method_id, method_name, params_data, created_at,
                retry_count, max_retries, status, last_error,
                depends_on, priority, extra_data, app_id
             ) VALUES (?1, ?2, ?3, ?4, 0, 3, ?5, NULL, ?6, ?7, NULL, ?8)",
                params![
                    method_id,
                    method_name,
                    params_data,
                    now_seconds(),
                    PendingRequestStatus::Pending as i32,
                    depends_on,
                    priority,
                    storage.app_id,
                ],
            )
            .map_err(sql_err)?;

            Ok(conn.last_insert_rowid())
        })
        .await
    }

    async fn get_pending_requests(&self) -> Result<Vec<PendingRequest>> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            let mut stmt = conn
                .prepare(
                    "SELECT
                    local_request_id, method_id, method_name, params_data, created_at,
                    retry_count, max_retries, status, last_error, depends_on, priority, extra_data
                 FROM pending_requests
                 WHERE app_id = ?1
                 ORDER BY priority DESC, created_at ASC, local_request_id ASC",
                )
                .map_err(sql_err)?;

            let rows = stmt
                .query_map(params![storage.app_id], |row| {
                    let status_raw: i32 = row.get(7)?;
                    Ok(PendingRequest {
                        local_request_id: row.get(0)?,
                        method_id: row.get(1)?,
                        method_name: row.get(2)?,
                        params_data: row.get(3)?,
                        created_at: row.get(4)?,
                        retry_count: row.get(5)?,
                        max_retries: row.get(6)?,
                        status: pending_request_status_from_i32(status_raw),
                        last_error: row.get(8)?,
                        depends_on: row.get(9)?,
                        priority: row.get(10)?,
                        extra_data: row.get(11)?,
                    })
                })
                .map_err(sql_err)?;

            collect_rows(rows)
        })
        .await
    }

    async fn update_pending_status(&self, local_request_id: i64, status: i32) -> Result<()> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            if status == PendingRequestStatus::Failed as i32 {
                conn.execute(
                    "UPDATE pending_requests
                 SET status = ?2,
                     retry_count = retry_count + 1
                 WHERE local_request_id = ?1 AND app_id = ?3",
                    params![local_request_id, status, storage.app_id],
                )
                .map_err(sql_err)?;
            } else {
                conn.execute(
                    "UPDATE pending_requests
                 SET status = ?2
                 WHERE local_request_id = ?1 AND app_id = ?3",
                    params![local_request_id, status, storage.app_id],
                )
                .map_err(sql_err)?;
            }

            Ok(())
        })
        .await
    }

    async fn reset_sending_requests_to_pending(&self) -> Result<()> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "UPDATE pending_requests
             SET status = ?1
             WHERE status = ?2 AND app_id = ?3",
                params![
                    PendingRequestStatus::Pending as i32,
                    PendingRequestStatus::Sending as i32,
                    storage.app_id,
                ],
            )
            .map_err(sql_err)?;

            Ok(())
        })
        .await
    }

    async fn delete_pending_request(&self, local_request_id: i64) -> Result<()> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            conn.execute(
                "DELETE FROM pending_requests WHERE local_request_id = ?1 AND app_id = ?2",
                params![local_request_id, storage.app_id],
            )
            .map_err(sql_err)?;

            Ok(())
        })
        .await
    }

    async fn get_schema_version(&self) -> Result<i32> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            current_schema_version(&conn)
        })
        .await
    }

    async fn migrate_to_latest(&self) -> Result<()> {
        self.on_worker(move |storage| storage.run_pending_migrations())
            .await
    }

    async fn run_data_retention_cleanup(
        &self,
        max_message_age_days: Option<u64>,
        max_messages_per_dialog: Option<u64>,
        max_total_messages: Option<u64>,
        now_ts: i64,
        vacuum_interval_secs: i64,
    ) -> Result<UpdatesDataCleanupStats> {
        self.on_worker(move |storage| {
            let mut conn = storage.conn.lock();
            let mut stats = UpdatesDataCleanupStats::default();

            {
                let tx = conn.savepoint().map_err(sql_err)?;

                if let Some(days) = max_message_age_days {
                    let cutoff = now_ts.saturating_sub(
                        i64::try_from(days)
                            .unwrap_or(i64::MAX)
                            .saturating_mul(24 * 60 * 60),
                    );
                    let deleted = tx
                        .execute(
                            "DELETE FROM messages
                         WHERE is_e2e = 0
                           AND date < ?1
                           AND app_id = ?2",
                            params![cutoff, storage.app_id],
                        )
                        .map_err(sql_err)?;
                    stats.deleted_by_age = deleted as u64;
                }

                if let Some(limit_raw) = max_messages_per_dialog {
                    let deleted = if limit_raw == 0 {
                        tx.execute(
                            "DELETE FROM messages WHERE is_e2e = 0 AND app_id = ?1",
                            params![storage.app_id],
                        )
                        .map_err(sql_err)?
                    } else {
                        let limit = i64::try_from(limit_raw).unwrap_or(i64::MAX);
                        let peers = {
                            let mut stmt = tx
                                .prepare(
                                    "SELECT DISTINCT peer_type, peer_id
                                 FROM messages
                                 WHERE is_e2e = 0 AND app_id = ?1",
                                )
                                .map_err(sql_err)?;
                            let rows = stmt
                                .query_map(params![storage.app_id], |row| {
                                    Ok((row.get::<_, i32>(0)?, row.get::<_, i64>(1)?))
                                })
                                .map_err(sql_err)?;
                            collect_rows(rows)?
                        };

                        let mut deleted_total = 0usize;
                        let mut delete_stmt = tx
                            .prepare(
                                "DELETE FROM messages
                             WHERE rowid IN (
                                 SELECT rowid
                                 FROM messages
                                 WHERE peer_type = ?1 AND peer_id = ?2 AND is_e2e = 0 AND app_id = ?3
                                 ORDER BY message_id DESC
                                 LIMIT -1 OFFSET ?4
                             )",
                            )
                            .map_err(sql_err)?;
                        for (peer_type, peer_id) in peers {
                            deleted_total = deleted_total.saturating_add(
                                delete_stmt
                                    .execute(params![peer_type, peer_id, storage.app_id, limit])
                                    .map_err(sql_err)?,
                            );
                        }
                        deleted_total
                    };
                    stats.deleted_by_dialog_cap = deleted as u64;
                }

                if let Some(limit_raw) = max_total_messages {
                    let deleted = if limit_raw == 0 {
                        tx.execute(
                            "DELETE FROM messages WHERE is_e2e = 0 AND app_id = ?1",
                            params![storage.app_id],
                        )
                        .map_err(sql_err)?
                    } else {
                        let limit = i64::try_from(limit_raw).unwrap_or(i64::MAX);
                        tx.execute(
                            "DELETE FROM messages
                         WHERE rowid IN (
                             SELECT rowid
                             FROM messages
                             WHERE is_e2e = 0 AND app_id = ?1
                             ORDER BY date DESC, message_id DESC
                             LIMIT -1 OFFSET ?2
                         )",
                            params![storage.app_id, limit],
                        )
                        .map_err(sql_err)?
                    };
                    stats.deleted_by_total_cap = deleted as u64;
                }

                tx.commit().map_err(sql_err)?;
            }

            let deleted_by_ttl = conn
                .execute(
                    "DELETE FROM messages
                 WHERE ttl_period IS NOT NULL
                   AND ttl_period > 0
                   AND date + ttl_period <= ?1
                   AND app_id = ?2",
                    params![now_ts, storage.app_id],
                )
                .map_err(sql_err)?;
            stats.deleted_by_ttl = deleted_by_ttl as u64;

            conn.execute(
                "UPDATE dialogs
             SET top_message = COALESCE((
                     SELECT MAX(m.message_id)
                     FROM messages m
                     WHERE m.peer_type = dialogs.peer_type
                       AND m.peer_id = dialogs.peer_id
                       AND m.app_id = dialogs.app_id
                 ), 0),
                 updated_at = ?1
             WHERE dialogs.app_id = ?2",
                params![now_seconds(), storage.app_id],
            )
            .map_err(sql_err)?;

            conn.execute_batch("ANALYZE;").map_err(sql_err)?;
            let integrity: String = conn
                .query_row("PRAGMA integrity_check", [], |row| row.get(0))
                .map_err(sql_err)?;
            stats.integrity_ok = integrity.eq_ignore_ascii_case("ok");

            stats.vacuum_executed = vacuum_if_due(&mut conn, now_ts, vacuum_interval_secs.max(0))?;
            stats.database_size_bytes = database_size_bytes(&conn)?;
            Ok(stats)
        })
        .await
    }

    async fn get_database_size_bytes(&self) -> Result<u64> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            database_size_bytes(&conn)
        })
        .await
    }

    async fn get_storage_stats(&self) -> Result<UpdatesStorageStats> {
        self.on_worker(move |storage| {
            let conn = storage.conn.lock();
            let message_count: i64 = conn
                .query_row(
                    "SELECT COUNT(1) FROM messages WHERE app_id = ?1",
                    params![storage.app_id],
                    |row| row.get(0),
                )
                .map_err(sql_err)?;
            let dialog_count: i64 = conn
                .query_row(
                    "SELECT COUNT(1) FROM dialogs WHERE app_id = ?1",
                    params![storage.app_id],
                    |row| row.get(0),
                )
                .map_err(sql_err)?;

            Ok(UpdatesStorageStats {
                database_size_bytes: database_size_bytes(&conn)?,
                message_count: message_count.max(0) as u64,
                dialog_count: dialog_count.max(0) as u64,
            })
        })
        .await
    }
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

fn sql_err(err: rusqlite::Error) -> SdkError {
    SdkError::InternalError(format!("SQLite operation failed: {}", err))
}

/// Maps worker and reply channel failures to the storage error contract.
fn sql_worker_err(error: impl std::fmt::Display) -> SdkError {
    SdkError::StorageError(format!("IM SQLite task failed: {error}"))
}

fn bool_to_i32(value: bool) -> i32 {
    if value {
        1
    } else {
        0
    }
}

fn user_status_to_db(status: &UserStatus) -> (i32, Option<i64>) {
    match status {
        UserStatus::Empty => (0, None),
        UserStatus::Online { expires } => (1, Some(*expires)),
        UserStatus::Offline { was_online } => (2, Some(*was_online)),
        UserStatus::Recently => (3, None),
        UserStatus::LastWeek => (4, None),
        UserStatus::LastMonth => (5, None),
    }
}

fn user_status_from_db(status_type: i32, status_expires: Option<i64>) -> UserStatus {
    match status_type {
        1 => UserStatus::Online {
            expires: status_expires.unwrap_or_default(),
        },
        2 => UserStatus::Offline {
            was_online: status_expires.unwrap_or_default(),
        },
        3 => UserStatus::Recently,
        4 => UserStatus::LastWeek,
        5 => UserStatus::LastMonth,
        _ => UserStatus::Empty,
    }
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

const STORAGE_MAINTENANCE_KEY_LAST_VACUUM: &str = "last_vacuum_at";

fn ensure_storage_maintenance_meta_table(conn: &rusqlite::Connection) -> Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS storage_maintenance_meta (
            meta_key   TEXT PRIMARY KEY,
            meta_value INTEGER NOT NULL
        )",
        [],
    )
    .map_err(sql_err)?;
    Ok(())
}

fn database_size_bytes(conn: &rusqlite::Connection) -> Result<u64> {
    let page_count: i64 = conn
        .query_row("PRAGMA page_count", [], |row| row.get(0))
        .map_err(sql_err)?;
    let page_size: i64 = conn
        .query_row("PRAGMA page_size", [], |row| row.get(0))
        .map_err(sql_err)?;
    Ok(page_count.saturating_mul(page_size).max(0) as u64)
}

fn vacuum_if_due(
    conn: &mut rusqlite::Connection,
    now_ts: i64,
    vacuum_interval_secs: i64,
) -> Result<bool> {
    ensure_storage_maintenance_meta_table(conn)?;

    let last_vacuum_at: Option<i64> = conn
        .query_row(
            "SELECT meta_value
             FROM storage_maintenance_meta
             WHERE meta_key = ?1",
            params![STORAGE_MAINTENANCE_KEY_LAST_VACUUM],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql_err)?;

    let should_vacuum = if vacuum_interval_secs == 0 {
        true
    } else {
        match last_vacuum_at {
            Some(last) => now_ts.saturating_sub(last) >= vacuum_interval_secs,
            None => true,
        }
    };
    if !should_vacuum {
        return Ok(false);
    }

    conn.execute_batch("VACUUM;").map_err(sql_err)?;
    conn.execute(
        "INSERT INTO storage_maintenance_meta(meta_key, meta_value)
         VALUES (?1, ?2)
         ON CONFLICT(meta_key) DO UPDATE SET meta_value = excluded.meta_value",
        params![STORAGE_MAINTENANCE_KEY_LAST_VACUUM, now_ts],
    )
    .map_err(sql_err)?;
    Ok(true)
}

fn pending_update_type_from_name(
    value: &str,
) -> std::result::Result<PendingUpdateType, rusqlite::Error> {
    match value {
        "pts" => Ok(PendingUpdateType::Pts),
        "qts" => Ok(PendingUpdateType::Qts),
        "seq" => Ok(PendingUpdateType::Seq),
        "channel_pts" => Ok(PendingUpdateType::ChannelPts),
        _ => Err(rusqlite::Error::FromSqlConversionFailure(
            1,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("unknown pending update type: {}", value),
            )),
        )),
    }
}

fn current_schema_version(conn: &rusqlite::Connection) -> Result<i32> {
    let table_exists: i32 = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1
                FROM sqlite_master
                WHERE type = 'table' AND name = 'schema_migrations'
            )",
            [],
            |row| row.get(0),
        )
        .map_err(sql_err)?;

    if table_exists == 0 {
        return Ok(0);
    }

    let max_version: Option<i32> = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .optional()
        .map_err(sql_err)?
        .flatten();

    Ok(max_version.unwrap_or(0))
}

/// Acquires the write reservation before reading and advancing the schema version.
fn run_pending_migrations_with_conn(conn: &rusqlite::Connection) -> Result<()> {
    let transaction =
        rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)
            .map_err(sql_err)?;
    let current_version = current_schema_version(&transaction)?;
    MigrationManager::new().run_pending(&transaction, current_version)?;
    let latest_version = current_schema_version(&transaction)?;
    transaction
        .pragma_update(None, "user_version", latest_version)
        .map_err(sql_err)?;
    transaction.commit().map_err(sql_err)
}

fn row_to_local_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<LocalMessage> {
    let is_outgoing: i32 = row.get(15)?;
    let is_mentioned: i32 = row.get(16)?;
    let is_media_unread: i32 = row.get(17)?;
    let is_silent: i32 = row.get(18)?;
    let is_post: i32 = row.get(19)?;
    let is_pinned: i32 = row.get(20)?;
    let is_e2e: i32 = row.get(21)?;
    let is_pending: i32 = row.get(22)?;
    let is_service: i32 = row.get(23)?;

    Ok(LocalMessage {
        app_id: row.get(38)?,
        message_id: row.get(0)?,
        peer_type: row.get(1)?,
        peer_id: row.get(2)?,
        from_id_type: row.get(3)?,
        from_id: row.get(4)?,
        date: row.get(5)?,
        message_text: row.get(6)?,
        media_type: row.get(7)?,
        media_data: row.get(8)?,
        reply_to_msg_id: row.get(9)?,
        reply_to_peer_id: row.get(10)?,
        reply_to_type: row.get(11)?,
        fwd_from_data: row.get(12)?,
        entities_data: row.get(13)?,
        reply_markup_data: row.get(14)?,
        is_outgoing: is_outgoing != 0,
        is_mentioned: is_mentioned != 0,
        is_media_unread: is_media_unread != 0,
        is_silent: is_silent != 0,
        is_post: is_post != 0,
        is_pinned: is_pinned != 0,
        is_e2e: is_e2e != 0,
        is_pending: is_pending != 0,
        is_service: is_service != 0,
        edit_date: row.get(24)?,
        views: row.get(25)?,
        forwards: row.get(26)?,
        grouped_id: row.get(27)?,
        post_author: row.get(28)?,
        via_bot_id: row.get(29)?,
        ttl_period: row.get(30)?,
        reactions_data: row.get(31)?,
        replies_data: row.get(32)?,
        action_type: row.get(33)?,
        action_data: row.get(34)?,
        local_request_id: row.get(35)?,
        pending_request_status: None,
        raw_data: row.get(36)?,
        created_at: row.get(37)?,
    })
}

fn row_to_local_dialog(row: &rusqlite::Row<'_>) -> rusqlite::Result<LocalDialog> {
    let has_draft: i32 = row.get(12)?;
    let is_pinned: i32 = row.get(14)?;
    let is_unread_mark: i32 = row.get(15)?;

    Ok(LocalDialog {
        app_id: row.get(0)?,
        peer_type: row.get(1)?,
        peer_id: row.get(2)?,
        top_message: row.get(3)?,
        read_inbox_max: row.get(4)?,
        read_outbox_max: row.get(5)?,
        unread_count: row.get(6)?,
        unread_mentions: row.get(7)?,
        unread_reactions: row.get(8)?,
        pts: row.get(9)?,
        folder_id: row.get(10)?,
        ttl_period: row.get(11)?,
        has_draft: has_draft != 0,
        pinned_order: row.get(13)?,
        is_pinned: is_pinned != 0,
        is_unread_mark: is_unread_mark != 0,
        notify_mute_until: row.get(16)?,
        notify_settings: row.get(17)?,
        updated_at: row.get(18)?,
    })
}

fn row_to_local_user(row: &rusqlite::Row<'_>) -> rusqlite::Result<LocalUser> {
    let status_type: i32 = row.get(8)?;
    let status_expires: Option<i64> = row.get(9)?;
    let is_bot: i32 = row.get(10)?;
    let is_verified: i32 = row.get(11)?;
    let is_premium: i32 = row.get(12)?;
    let is_scam: i32 = row.get(13)?;
    let is_fake: i32 = row.get(14)?;
    let is_deleted: i32 = row.get(15)?;
    let is_restricted: i32 = row.get(16)?;

    Ok(LocalUser {
        app_id: row.get(19)?,
        user_id: row.get(0)?,
        access_hash: row.get(1)?,
        first_name: row.get(2)?,
        last_name: row.get(3)?,
        username: row.get(4)?,
        phone: row.get(5)?,
        photo_id: row.get(6)?,
        photo_stripped: row.get(7)?,
        status: user_status_from_db(status_type, status_expires),
        is_bot: is_bot != 0,
        is_verified: is_verified != 0,
        is_premium: is_premium != 0,
        is_scam: is_scam != 0,
        is_fake: is_fake != 0,
        is_deleted: is_deleted != 0,
        is_restricted: is_restricted != 0,
        raw_data: row.get(17)?,
        updated_at: row.get(18)?,
    })
}

fn collect_rows<T>(
    rows: rusqlite::MappedRows<'_, impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>>,
) -> Result<Vec<T>> {
    let mut values = Vec::new();
    for row in rows {
        values.push(row.map_err(sql_err)?);
    }
    Ok(values)
}

const PENDING_UPDATE_HEADER: &[u8; 4] = b"PUV1";

fn encode_pending_update_raw(pending: &PendingUpdate) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(8 + pending.raw_data.len());
    encoded.extend_from_slice(PENDING_UPDATE_HEADER);
    encoded.extend_from_slice(&pending.pts_count.to_le_bytes());
    encoded.extend_from_slice(&pending.raw_data);
    encoded
}

fn decode_pending_update_raw(raw: &[u8]) -> (i32, Vec<u8>) {
    if raw.len() >= 8 && raw[..4] == *PENDING_UPDATE_HEADER {
        let mut pts_bytes = [0u8; 4];
        pts_bytes.copy_from_slice(&raw[4..8]);
        let pts_count = i32::from_le_bytes(pts_bytes);
        return (pts_count, raw[8..].to_vec());
    }

    (0, raw.to_vec())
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

#[derive(Debug, Clone)]
struct MediaHole {
    peer_type: i32,
    peer_id: i64,
    media_type: i32,
    hole_start: i64,
    hole_end: i64,
}

#[cfg(test)]
mod tests {
    use super::RusqliteUpdatesStorage;
    use crate::updates::storage::UpdatesStorage;
    use crate::updates::types::{
        LocalDialog, LocalMessage, LocalUpdatesState, PendingRequestStatus, PendingUpdate,
        PendingUpdateType,
    };
    use std::time::Instant;
    use tempfile::tempdir;

    fn sample_message(message_id: i64, local_request_id: Option<i64>) -> LocalMessage {
        LocalMessage {
            app_id: 0,
            message_id,
            peer_type: 1,
            peer_id: 1001,
            from_id_type: 1,
            from_id: 2001,
            date: 1_700_000_000 + message_id,
            message_text: Some(format!("message-{}", message_id)),
            media_type: 0,
            media_data: None,
            reply_to_msg_id: None,
            reply_to_peer_id: None,
            reply_to_type: None,
            fwd_from_data: None,
            entities_data: None,
            reply_markup_data: None,
            is_outgoing: true,
            is_mentioned: false,
            is_media_unread: false,
            is_silent: false,
            is_post: false,
            is_pinned: false,
            is_e2e: false,
            is_pending: false,
            is_service: false,
            edit_date: None,
            views: None,
            forwards: None,
            grouped_id: None,
            post_author: None,
            via_bot_id: None,
            ttl_period: None,
            reactions_data: None,
            replies_data: None,
            action_type: None,
            action_data: None,
            local_request_id,
            pending_request_status: None,
            raw_data: Some(vec![1, 2, 3]),
            created_at: 1_700_000_000,
        }
    }

    fn sample_dialog() -> LocalDialog {
        LocalDialog {
            app_id: 0,
            peer_type: 1,
            peer_id: 1001,
            top_message: 10,
            read_inbox_max: 5,
            read_outbox_max: 7,
            unread_count: 3,
            unread_mentions: 0,
            unread_reactions: 0,
            pts: 100,
            folder_id: 0,
            ttl_period: None,
            has_draft: false,
            pinned_order: 0,
            is_pinned: false,
            is_unread_mark: false,
            notify_mute_until: None,
            notify_settings: None,
            updated_at: 1_700_000_000,
        }
    }

    fn open_temp_storage() -> (tempfile::TempDir, RusqliteUpdatesStorage) {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage = RusqliteUpdatesStorage::open(db_path.to_str().expect("db path utf-8"))
            .expect("open db");
        (dir, storage)
    }

    /// A database writer on another connection must not stop the current-thread executor.
    #[tokio::test]
    async fn should_yield_during_scoped_sqlite_cursor_write() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("updates.db");
        let storage = RusqliteUpdatesStorage::open_with_app_id(path.to_str().unwrap(), 91).unwrap();
        let scope = crate::wire2_config::EnvelopeSyncScope {
            app_id: 91,
            account_ref: "account:123".into(),
            device_ref: "device:1".into(),
        };
        let state = LocalUpdatesState {
            app_id: 91,
            pts: (1_i64 << 53) + 1,
            ..Default::default()
        };

        let writer = rusqlite::Connection::open(path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (release, wait) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _ = wait.recv_timeout(std::time::Duration::from_secs(2));
            writer.execute_batch("ROLLBACK").unwrap();
        });

        let mut save = std::pin::pin!(storage.save_envelope_sync_state(&scope, &state));
        tokio::select! {
            biased;
            result = &mut save => panic!("cursor write finished before the executor could yield: {result:?}"),
            _ = tokio::task::yield_now() => release.send(()).unwrap(),
        }
        save.await.unwrap();
        holder.join().unwrap();
        let restored = storage
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(restored.pts, state.pts);
    }

    /// Owns the cursor write so SQLite can run the entire transaction on a blocking worker.
    struct CursorBatch {
        scope: crate::wire2_config::EnvelopeSyncScope,
        state: LocalUpdatesState,
    }

    #[async_trait::async_trait]
    impl super::UpdatesWriteBatch for CursorBatch {
        /// Uses the transaction view for both the cursor and acknowledgment position.
        async fn apply(&mut self, storage: &dyn UpdatesStorage) -> super::Result<()> {
            storage
                .save_envelope_sync_state(&self.scope, &self.state)
                .await?;
            storage
                .save_envelope_acked_qts(&self.scope, self.state.qts)
                .await
        }
    }

    /// A borrowed batch can wait for SQLite without blocking the current-thread executor.
    #[tokio::test]
    async fn should_yield_during_a_borrowed_sqlite_transaction() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("updates.db");
        let storage = RusqliteUpdatesStorage::open_with_app_id(path.to_str().unwrap(), 91).unwrap();
        let writer = rusqlite::Connection::open(path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (release, wait) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _ = wait.recv_timeout(std::time::Duration::from_secs(2));
            writer.execute_batch("ROLLBACK").unwrap();
        });
        let scope = crate::wire2_config::EnvelopeSyncScope {
            app_id: 91,
            account_ref: "acct_123".into(),
            device_ref: "device:1".into(),
        };
        let state = LocalUpdatesState {
            app_id: 91,
            pts: (1_i64 << 53) + 1,
            qts: 42,
            ..Default::default()
        };
        let mut batch = CursorBatch {
            scope: scope.clone(),
            state,
        };
        let mut commit = std::pin::pin!(storage.try_commit_batch(&mut batch));
        tokio::select! {
            biased;
            result = &mut commit => panic!("borrowed SQLite batch occupied the executor until lock release: {result:?}"),
            _ = tokio::task::yield_now() => release.send(()).unwrap(),
        }
        assert!(commit.await.unwrap());
        holder.join().unwrap();
        assert_eq!(
            storage.get_envelope_sync_state(&scope).await.unwrap(),
            Some(state)
        );
        assert_eq!(
            storage.get_envelope_acked_qts(&scope).await.unwrap(),
            Some(state.qts)
        );
    }

    /// A dropped borrowed callback rolls back its writes before the connection is reused.
    #[tokio::test]
    async fn should_restore_the_connection_when_a_borrowed_sqlite_batch_is_dropped() {
        struct PausedBatch<'a> {
            cursor: &'a mut CursorBatch,
            wrote: &'a tokio::sync::Notify,
        }

        #[async_trait::async_trait]
        impl super::UpdatesWriteBatch for PausedBatch<'_> {
            /// Waits after issuing both writes so the test can drop the caller mid-transaction.
            async fn apply(&mut self, storage: &dyn UpdatesStorage) -> super::Result<()> {
                self.cursor.apply(storage).await?;
                self.wrote.notify_one();
                std::future::pending().await
            }
        }

        let directory = tempdir().unwrap();
        let path = directory.path().join("updates.db");
        let path = path.to_str().unwrap();
        let storage = RusqliteUpdatesStorage::open_with_app_id(path, 91).unwrap();
        let observer = RusqliteUpdatesStorage::open_with_app_id(path, 91).unwrap();
        let scope = crate::wire2_config::EnvelopeSyncScope {
            app_id: 91,
            account_ref: "acct_123".into(),
            device_ref: "device:1".into(),
        };
        let state = LocalUpdatesState {
            app_id: 91,
            qts: 79,
            ..Default::default()
        };
        let mut batch = CursorBatch {
            scope: scope.clone(),
            state,
        };
        let wrote = tokio::sync::Notify::new();
        let mut paused = PausedBatch {
            cursor: &mut batch,
            wrote: &wrote,
        };
        {
            let mut commit = std::pin::pin!(storage.try_commit_batch(&mut paused));
            tokio::select! {
                biased;
                result = &mut commit => panic!("the borrowed transaction should still be active: {result:?}"),
                _ = wrote.notified() => {}
            }
            assert_eq!(
                observer.get_envelope_sync_state(&scope).await.unwrap(),
                None
            );
            assert_eq!(observer.get_envelope_acked_qts(&scope).await.unwrap(), None);
        }

        // The first operation through the original storage waits for rollback and restoration.
        assert_eq!(storage.get_envelope_sync_state(&scope).await.unwrap(), None);
        assert_eq!(storage.get_envelope_acked_qts(&scope).await.unwrap(), None);
        assert!(storage.try_commit_batch(&mut batch).await.unwrap());
        assert_eq!(
            observer.get_envelope_sync_state(&scope).await.unwrap(),
            Some(state)
        );
        assert_eq!(
            observer.get_envelope_acked_qts(&scope).await.unwrap(),
            Some(state.qts)
        );
    }

    /// Starts a transaction while another SQLite connection is holding the write lock.
    #[tokio::test]
    async fn should_yield_during_an_owned_sqlite_transaction() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("updates.db");
        let storage = RusqliteUpdatesStorage::open_with_app_id(path.to_str().unwrap(), 91).unwrap();
        let scope = crate::wire2_config::EnvelopeSyncScope {
            app_id: 91,
            account_ref: "acct_123".into(),
            device_ref: "device:1".into(),
        };
        let state = LocalUpdatesState {
            app_id: 91,
            pts: (1_i64 << 53) + 1,
            qts: 42,
            ..Default::default()
        };
        let writer = rusqlite::Connection::open(path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (release, wait) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _ = wait.recv_timeout(std::time::Duration::from_secs(2));
            writer.execute_batch("ROLLBACK").unwrap();
        });
        let mut commit = std::pin::pin!(storage.try_commit_owned_batch(Box::new(CursorBatch {
            scope: scope.clone(),
            state,
        })));
        tokio::select! {
            biased;
            result = &mut commit => panic!("batch commit finished before the executor could yield: {result:?}"),
            _ = tokio::task::yield_now() => release.send(()).unwrap(),
        }
        assert!(commit.await.unwrap());
        holder.join().unwrap();
        assert_eq!(
            storage.get_envelope_sync_state(&scope).await.unwrap(),
            Some(state)
        );
        assert_eq!(
            storage.get_envelope_acked_qts(&scope).await.unwrap(),
            Some(state.qts)
        );
    }

    /// Drops a queued transaction before the external SQLite writer releases its lock.
    #[tokio::test]
    async fn should_roll_back_an_owned_sqlite_transaction_cancelled_while_waiting() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("updates.db");
        let storage = RusqliteUpdatesStorage::open_with_app_id(path.to_str().unwrap(), 91).unwrap();
        let scope = crate::wire2_config::EnvelopeSyncScope {
            app_id: 91,
            account_ref: "acct_123".into(),
            device_ref: "device:1".into(),
        };
        let writer = rusqlite::Connection::open(path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let commit = storage.try_commit_owned_batch(Box::new(CursorBatch {
            scope: scope.clone(),
            state: LocalUpdatesState {
                app_id: 91,
                pts: 7,
                qts: 42,
                ..Default::default()
            },
        }));
        assert!(futures::FutureExt::now_or_never(commit).is_none());
        writer.execute_batch("ROLLBACK").unwrap();

        assert_eq!(storage.get_envelope_sync_state(&scope).await.unwrap(), None);
        assert_eq!(storage.get_envelope_acked_qts(&scope).await.unwrap(), None);
    }

    #[tokio::test]
    async fn updates_state_persists_across_reopen() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let db_path_str = db_path.to_str().expect("db path utf-8").to_string();

        {
            let storage = RusqliteUpdatesStorage::open(&db_path_str).expect("open db");
            storage
                .save_updates_state(&LocalUpdatesState {
                    app_id: 0,
                    pts: 10,
                    qts: 20,
                    date: 30,
                    seq: 40,
                })
                .await
                .expect("save state");
            storage
                .save_channel_pts(9001, 88)
                .await
                .expect("save channel pts");
        }

        let reopened = RusqliteUpdatesStorage::open(&db_path_str).expect("reopen db");
        let state = reopened.get_updates_state().await.expect("load state");
        assert_eq!(state.app_id, 0);
        assert_eq!(state.pts, 10);
        assert_eq!(state.qts, 20);
        assert_eq!(state.date, 30);
        assert_eq!(state.seq, 40);

        let channel_pts = reopened
            .get_channel_pts(9001)
            .await
            .expect("load channel pts");
        assert_eq!(channel_pts, 88);
    }

    /// A cursor from the current SQLite schema must keep all bits across an SDK restart.
    #[tokio::test]
    async fn should_restore_full_width_account_positions_when_reopening_sqlite() {
        let dir = tempdir().expect("temporary SDK store");
        let path = dir.path().join("updates.db");
        let path = path.to_str().unwrap();
        let app_id = 91;
        let pts = i64::from(i32::MAX) + 7;
        let qts = (1_i64 << 53) + 1;
        let date = i64::from(i32::MAX) + 19;
        let seq = i64::MAX - 1;

        drop(RusqliteUpdatesStorage::open_with_app_id(path, app_id).unwrap());
        let connection = rusqlite::Connection::open(path).unwrap();
        connection
            .execute(
                "INSERT INTO updates_state (app_id, pts, qts, date, seq, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1)",
                rusqlite::params![app_id, pts, qts, date, seq],
            )
            .expect("seed full-width SQLite values");
        drop(connection);

        let storage = RusqliteUpdatesStorage::open_with_app_id(path, app_id).unwrap();
        let state = storage
            .get_updates_state()
            .await
            .expect("read full-width cursor");
        assert_eq!(state.app_id, app_id);
        assert_eq!(state.pts, pts);
        assert_eq!(state.qts, qts);
        assert_eq!(state.date, date);
        assert_eq!(state.seq, seq);

        let other_app = RusqliteUpdatesStorage::open_with_app_id(path, 92).unwrap();
        assert_eq!(other_app.get_updates_state().await.unwrap().pts, 0);
    }

    #[tokio::test]
    async fn migrate_v1_schema_to_latest_adds_app_id_columns() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates_v1.db");
        let db_path_str = db_path.to_str().expect("db path utf-8").to_string();

        {
            let conn = rusqlite::Connection::open(db_path_str.as_str()).expect("open v1 db");
            conn.execute_batch(include_str!("../migrations/v001_initial.sql"))
                .expect("apply v001 schema");
            conn.execute(
                "INSERT INTO schema_migrations (version, description, applied_at) VALUES (1, 'v001', strftime('%s','now'))",
                [],
            )
            .expect("seed schema version 1");
        }

        let storage = RusqliteUpdatesStorage::open_with_app_id(db_path_str.as_str(), 2026)
            .expect("open storage and run pending migrations");
        let version = storage
            .get_schema_version()
            .await
            .expect("load schema version");
        assert_eq!(version, 10);

        let conn = rusqlite::Connection::open(db_path_str.as_str()).expect("reopen migrated db");
        let pragma_user_version: i32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .expect("check pragma user_version");
        assert_eq!(pragma_user_version, version);
        let has_messages_app_id: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('messages') WHERE name = 'app_id'",
                [],
                |row| row.get(0),
            )
            .expect("check messages.app_id");
        let has_pending_requests_app_id: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('pending_requests') WHERE name = 'app_id'",
                [],
                |row| row.get(0),
            )
            .expect("check pending_requests.app_id");
        let has_updates_state_app_id: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('updates_state') WHERE name = 'app_id'",
                [],
                |row| row.get(0),
            )
            .expect("check updates_state.app_id");
        let has_channel_pts_app_id: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('channel_pts_state') WHERE name = 'app_id'",
                [],
                |row| row.get(0),
            )
            .expect("check channel_pts_state.app_id");
        assert_eq!(has_messages_app_id, 1);
        assert_eq!(has_pending_requests_app_id, 1);
        assert_eq!(has_updates_state_app_id, 1);
        assert_eq!(has_channel_pts_app_id, 1);
    }

    #[tokio::test]
    async fn message_and_dialog_roundtrip_queries_work() {
        let (_dir, storage) = open_temp_storage();

        storage
            .upsert_messages(&[
                sample_message(1, Some(100)),
                sample_message(2, None),
                sample_message(3, None),
            ])
            .await
            .expect("upsert messages");

        storage
            .upsert_dialog(&sample_dialog())
            .await
            .expect("upsert dialog");

        assert!(storage
            .message_exists(1, 1001, 2)
            .await
            .expect("message exists"));

        let by_local = storage
            .get_message_by_local_request_id(100)
            .await
            .expect("query by local request")
            .expect("message with local request id");
        assert_eq!(by_local.message_id, 1);

        let backward = storage
            .get_messages_backward(1, 1001, 4, 2)
            .await
            .expect("backward messages");
        let backward_ids: Vec<i64> = backward.iter().map(|message| message.message_id).collect();
        assert_eq!(backward_ids, vec![3, 2]);

        let forward = storage
            .get_messages_forward(1, 1001, 1, 2)
            .await
            .expect("forward messages");
        let forward_ids: Vec<i64> = forward.iter().map(|message| message.message_id).collect();
        assert_eq!(forward_ids, vec![2, 3]);

        let max_id = storage
            .get_max_message_id(1, 1001)
            .await
            .expect("max id")
            .expect("has max id");
        assert_eq!(max_id, 3);

        let dialog = storage
            .get_dialog(1, 1001)
            .await
            .expect("get dialog")
            .expect("dialog exists");
        assert_eq!(dialog.top_message, 10);
    }

    #[tokio::test]
    async fn holes_close_and_done_behaviour_is_persistent() {
        let (_dir, storage) = open_temp_storage();

        storage
            .create_first_holes(1, 1001, 10)
            .await
            .expect("create first holes");

        storage
            .close_holes_in_table(1, 1001, 3, 5)
            .await
            .expect("close holes");
        let holes = storage.get_holes(1, 1001).await.expect("get holes");
        assert_eq!(holes.len(), 2);
        assert_eq!((holes[0].hole_start, holes[0].hole_end), (1, 2));
        assert_eq!((holes[1].hole_start, holes[1].hole_end), (6, 9));

        storage
            .done_holes_in_table(1, 1001, 6)
            .await
            .expect("done holes");
        let holes = storage
            .get_holes(1, 1001)
            .await
            .expect("get holes after done");
        assert_eq!(holes.len(), 1);
        assert_eq!((holes[0].hole_start, holes[0].hole_end), (7, 9));
    }

    #[tokio::test]
    async fn pending_updates_store_and_drain_keep_pts_count() {
        let (_dir, storage) = open_temp_storage();

        let pending_1 = PendingUpdate {
            update_type: PendingUpdateType::Pts,
            sequence_value: 10,
            pts_count: 2,
            channel_id: None,
            raw_data: vec![10, 20],
            received_at: 100,
            expires_at: i64::MAX,
        };

        let pending_2 = PendingUpdate {
            update_type: PendingUpdateType::Pts,
            sequence_value: 20,
            pts_count: 5,
            channel_id: None,
            raw_data: vec![30, 40],
            received_at: 110,
            expires_at: i64::MAX,
        };

        storage
            .store_pending_update(&pending_1)
            .await
            .expect("store pending 1");
        storage
            .store_pending_update(&pending_2)
            .await
            .expect("store pending 2");

        let drained = storage
            .drain_applicable_pending_updates("pts", 10)
            .await
            .expect("drain pending");
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].sequence_value, 10);
        assert_eq!(drained[0].pts_count, 2);
        assert_eq!(drained[0].raw_data, vec![10, 20]);

        let remaining = storage
            .drain_applicable_pending_updates("pts", 100)
            .await
            .expect("drain remaining");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].sequence_value, 20);
        assert_eq!(remaining[0].pts_count, 5);
    }

    #[tokio::test]
    async fn pending_request_status_flow_and_retry_count_work() {
        let (_dir, storage) = open_temp_storage();

        let request_id = storage
            .insert_pending_request(3001, "messages.sendMessage", &[1, 2, 3], 10, None)
            .await
            .expect("insert request");

        storage
            .update_pending_status(request_id, PendingRequestStatus::Sending as i32)
            .await
            .expect("set sending");
        storage
            .update_pending_status(request_id, PendingRequestStatus::Failed as i32)
            .await
            .expect("set failed");

        let requests = storage
            .get_pending_requests()
            .await
            .expect("get pending requests");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].status, PendingRequestStatus::Failed);
        assert_eq!(requests[0].retry_count, 1);

        storage
            .reset_sending_requests_to_pending()
            .await
            .expect("reset sending");

        storage
            .update_pending_status(request_id, PendingRequestStatus::Sending as i32)
            .await
            .expect("set sending again");
        storage
            .reset_sending_requests_to_pending()
            .await
            .expect("reset sending to pending");

        let requests = storage
            .get_pending_requests()
            .await
            .expect("get requests after reset");
        assert_eq!(requests[0].status, PendingRequestStatus::Pending);
    }

    #[tokio::test]
    async fn app_id_scope_isolates_messages_and_pending_requests() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let db_path_str = db_path.to_str().expect("db path utf-8").to_string();

        let storage_a =
            RusqliteUpdatesStorage::open_with_app_id(&db_path_str, 101).expect("open db app 101");
        let storage_b =
            RusqliteUpdatesStorage::open_with_app_id(&db_path_str, 202).expect("open db app 202");

        storage_a
            .upsert_message(&sample_message(1, None))
            .await
            .expect("app 101 upsert message");
        storage_b
            .upsert_message(&sample_message(2, None))
            .await
            .expect("app 202 upsert message");

        assert!(storage_a
            .message_exists(1, 1001, 1)
            .await
            .expect("app 101 message 1 exists"));
        assert!(!storage_a
            .message_exists(1, 1001, 2)
            .await
            .expect("app 101 message 2 absent"));
        assert!(storage_b
            .message_exists(1, 1001, 2)
            .await
            .expect("app 202 message 2 exists"));
        assert!(!storage_b
            .message_exists(1, 1001, 1)
            .await
            .expect("app 202 message 1 absent"));

        let backward_a = storage_a
            .get_messages_backward(1, 1001, i64::MAX, 10)
            .await
            .expect("app 101 get backward");
        assert_eq!(backward_a.len(), 1);
        assert_eq!(backward_a[0].message_id, 1);
        assert_eq!(backward_a[0].app_id, 101);

        let backward_b = storage_b
            .get_messages_backward(1, 1001, i64::MAX, 10)
            .await
            .expect("app 202 get backward");
        assert_eq!(backward_b.len(), 1);
        assert_eq!(backward_b[0].message_id, 2);
        assert_eq!(backward_b[0].app_id, 202);

        let req_a = storage_a
            .insert_pending_request(7001, "messages.sendMessage", &[1], 1, None)
            .await
            .expect("insert pending app 101");
        let req_b = storage_b
            .insert_pending_request(7002, "messages.sendMessage", &[2], 1, None)
            .await
            .expect("insert pending app 202");
        assert!(req_a > 0);
        assert!(req_b > 0);

        let pending_a = storage_a
            .get_pending_requests()
            .await
            .expect("get pending app 101");
        assert_eq!(pending_a.len(), 1);
        assert_eq!(pending_a[0].method_id, 7001);

        let pending_b = storage_b
            .get_pending_requests()
            .await
            .expect("get pending app 202");
        assert_eq!(pending_b.len(), 1);
        assert_eq!(pending_b[0].method_id, 7002);
    }

    #[tokio::test]
    async fn cleanup_for_too_long_clears_runtime_tables() {
        let (_dir, storage) = open_temp_storage();

        storage
            .upsert_message(&sample_message(1, None))
            .await
            .expect("upsert message");
        storage
            .upsert_dialog(&sample_dialog())
            .await
            .expect("upsert dialog");
        storage
            .save_channel_pts(3001, 99)
            .await
            .expect("save channel pts");
        storage
            .create_first_holes(1, 1001, 10)
            .await
            .expect("create holes");

        storage
            .cleanup_for_too_long()
            .await
            .expect("cleanup too long");

        assert!(!storage
            .message_exists(1, 1001, 1)
            .await
            .expect("message exists"));
        assert!(storage
            .get_dialog(1, 1001)
            .await
            .expect("get dialog")
            .is_none());
        assert_eq!(storage.get_channel_pts(3001).await.expect("channel pts"), 0);
        assert!(storage.get_holes(1, 1001).await.expect("holes").is_empty());
    }

    #[tokio::test]
    async fn search_messages_matches_case_insensitive_keyword() {
        let (_dir, storage) = open_temp_storage();
        storage
            .upsert_messages(&[
                sample_message(1, None),
                LocalMessage {
                    message_id: 2,
                    message_text: Some("HELLO storage".to_string()),
                    ..sample_message(2, None)
                },
                LocalMessage {
                    message_id: 3,
                    message_text: Some("other message".to_string()),
                    ..sample_message(3, None)
                },
            ])
            .await
            .expect("seed messages");

        let result = storage
            .search_messages("hello", 10)
            .await
            .expect("search messages");
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].message_id, 2);
    }

    #[tokio::test]
    async fn get_storage_stats_returns_counts() {
        let (_dir, storage) = open_temp_storage();
        storage
            .upsert_messages(&[sample_message(1, None), sample_message(2, None)])
            .await
            .expect("seed messages");
        storage
            .upsert_dialog(&sample_dialog())
            .await
            .expect("seed dialog");

        let stats = storage
            .get_storage_stats()
            .await
            .expect("load storage stats");
        assert_eq!(stats.message_count, 2);
        assert_eq!(stats.dialog_count, 1);
        assert!(stats.database_size_bytes > 0);
    }

    #[tokio::test]
    async fn batch_write_throughput_reaches_1000_messages_per_second() {
        let (_dir, storage) = open_temp_storage();
        let total_messages: usize = 5_000;
        let batch: Vec<LocalMessage> = (1..=total_messages as i64)
            .map(|message_id| sample_message(message_id, None))
            .collect();

        let started_at = Instant::now();
        storage
            .upsert_messages(batch.as_slice())
            .await
            .expect("batch upsert should succeed");
        let elapsed_secs = started_at.elapsed().as_secs_f64().max(1e-6);
        let throughput = total_messages as f64 / elapsed_secs;

        assert!(
            throughput >= 1_000.0,
            "batch write throughput {:.2} msg/s is below target 1000 msg/s",
            throughput
        );
        let stats = storage
            .get_storage_stats()
            .await
            .expect("load storage stats after batch write");
        assert_eq!(stats.message_count, total_messages as u64);
    }

    #[tokio::test]
    #[ignore = "performance test: run manually"]
    async fn query_performance_dialog_and_history_under_budget() {
        let (_dir, storage) = open_temp_storage();
        let dialog_count = 200usize;
        let messages_per_dialog = 200usize;

        for index in 0..dialog_count {
            let peer_id = 10_000 + index as i64;
            storage
                .upsert_dialog(&LocalDialog {
                    app_id: 0,
                    peer_type: 1,
                    peer_id,
                    top_message: messages_per_dialog as i64,
                    read_inbox_max: 0,
                    read_outbox_max: 0,
                    unread_count: 0,
                    unread_mentions: 0,
                    unread_reactions: 0,
                    pts: 0,
                    folder_id: 0,
                    ttl_period: None,
                    has_draft: false,
                    pinned_order: 0,
                    is_pinned: false,
                    is_unread_mark: false,
                    notify_mute_until: None,
                    notify_settings: None,
                    updated_at: 1_700_000_000 + index as i64,
                })
                .await
                .expect("seed dialog");

            let batch: Vec<LocalMessage> = (1..=messages_per_dialog as i64)
                .map(|message_id| LocalMessage {
                    peer_id,
                    message_id,
                    created_at: 1_700_000_000 + message_id,
                    date: 1_700_000_000 + message_id,
                    message_text: Some(format!("dialog-{peer_id}-msg-{message_id}")),
                    local_request_id: None,
                    ..sample_message(message_id, None)
                })
                .collect();
            storage
                .upsert_messages(batch.as_slice())
                .await
                .expect("seed messages for dialog");
        }

        let started_dialogs = Instant::now();
        let dialogs = storage
            .get_dialogs(0, 50, 0)
            .await
            .expect("load dialogs page");
        let dialogs_elapsed = started_dialogs.elapsed();
        assert_eq!(dialogs.len(), 50);

        let first_peer_id = dialogs[0].peer_id;
        let started_messages = Instant::now();
        let messages = storage
            .get_messages_backward(1, first_peer_id, i64::MAX, 100)
            .await
            .expect("load message history");
        let messages_elapsed = started_messages.elapsed();
        assert_eq!(messages.len(), 100);

        assert!(
            dialogs_elapsed <= std::time::Duration::from_secs(5),
            "dialogs query exceeded budget: {:?}",
            dialogs_elapsed
        );
        assert!(
            messages_elapsed <= std::time::Duration::from_secs(5),
            "history query exceeded budget: {:?}",
            messages_elapsed
        );
    }

    #[tokio::test]
    async fn data_is_isolated_between_different_app_ids() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let db_path_str = db_path.to_str().expect("db path utf-8");

        let storage_a =
            RusqliteUpdatesStorage::open_with_app_id(db_path_str, 100).expect("open storage a");
        let storage_b =
            RusqliteUpdatesStorage::open_with_app_id(db_path_str, 200).expect("open storage b");

        let mut message_a = sample_message(1, Some(9001));
        message_a.message_text = Some("hello-app-100".to_string());
        storage_a
            .upsert_message(&message_a)
            .await
            .expect("upsert app 100 message");
        storage_a
            .upsert_dialog(&sample_dialog())
            .await
            .expect("upsert app 100 dialog");

        let mut message_b = sample_message(2, Some(9002));
        message_b.message_text = Some("hello-app-200".to_string());
        storage_b
            .upsert_message(&message_b)
            .await
            .expect("upsert app 200 message");
        storage_a
            .save_updates_state(&LocalUpdatesState {
                app_id: 100,
                pts: 7001,
                qts: 7002,
                date: 7003,
                seq: 7004,
            })
            .await
            .expect("save app 100 state");
        storage_a
            .save_channel_pts(3001, 333)
            .await
            .expect("save app 100 channel pts");

        let search_a = storage_a
            .search_messages("app-100", 10)
            .await
            .expect("search app 100");
        assert_eq!(search_a.len(), 1);
        assert_eq!(search_a[0].app_id, 100);

        let search_b = storage_b
            .search_messages("app-100", 10)
            .await
            .expect("search app 200");
        assert!(
            search_b.is_empty(),
            "app 200 storage should not read app 100 messages"
        );

        assert!(
            storage_a
                .message_exists(1, 1001, 1)
                .await
                .expect("app 100 message exists"),
            "app 100 should see its own message"
        );
        assert!(
            !storage_b
                .message_exists(1, 1001, 1)
                .await
                .expect("app 200 message exists"),
            "app 200 should not see app 100 message"
        );

        let stats_a = storage_a
            .get_storage_stats()
            .await
            .expect("load app 100 stats");
        let stats_b = storage_b
            .get_storage_stats()
            .await
            .expect("load app 200 stats");
        assert_eq!(stats_a.message_count, 1);
        assert_eq!(stats_a.dialog_count, 1);
        assert_eq!(stats_b.message_count, 1);
        assert_eq!(stats_b.dialog_count, 0);

        let state_b = storage_b
            .get_updates_state()
            .await
            .expect("load app 200 updates state");
        assert_eq!(state_b.pts, 0);
        assert_eq!(state_b.qts, 0);
        assert_eq!(state_b.date, 0);
        assert_eq!(state_b.seq, 0);

        let channel_pts_b = storage_b
            .get_channel_pts(3001)
            .await
            .expect("load app 200 channel pts");
        assert_eq!(channel_pts_b, 0);
    }
}
