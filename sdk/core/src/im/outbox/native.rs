//! Durable PLAIN sends for a native application account.

use std::{path::Path, sync::Arc};

use im_protocol::protocol::MessageEnvelope;
use rusqlite::{params, Connection, OptionalExtension};
use tokio::{runtime::Handle, sync::Notify};
use uuid::Uuid;

use super::{
    conflict, drive, send, unavailable, validate_client_id, AppOutboxStatus, DispatchQueue,
    Submission,
};
use crate::{group_channel_session::AccountSession, im::app_runtime::ImLease, SdkError, SdkResult};

/// Opens an account queue shared across launch tickets under one SDK application.
pub(in crate::im) struct AppOutbox {
    db: Arc<parking_lot::Mutex<Connection>>,
    runtime: Handle,
    app_files: Arc<tokio::sync::Mutex<()>>,
    lease: ImLease,
    wake: Notify,
}

impl AppOutbox {
    /// Ensures the status and receipt share one atomic SQLite row.
    pub(in crate::im) fn open(
        path: &Path,
        runtime: Handle,
        app_files: Arc<tokio::sync::Mutex<()>>,
        lease: ImLease,
    ) -> SdkResult<Self> {
        let db = Connection::open(path).map_err(storage_error)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS app_im_outbox (
                enqueue_order INTEGER PRIMARY KEY,
                client_message_id TEXT NOT NULL UNIQUE,
                random_id INTEGER NOT NULL UNIQUE,
                fingerprint BLOB NOT NULL,
                envelope BLOB,
                receipt BLOB,
                rejection INTEGER
             );
             CREATE INDEX IF NOT EXISTS app_im_queued_order
                ON app_im_outbox(enqueue_order) WHERE envelope IS NOT NULL;",
        )
        .map_err(storage_error)?;
        Ok(Self {
            db: Arc::new(parking_lot::Mutex::new(db)),
            runtime,
            app_files,
            lease,
            wake: Notify::new(),
        })
    }

    /// Permanently assigns a Wire2 random ID and inserts an immutable message if it is new.
    pub(in crate::im) async fn queue(&self, id: Uuid, envelope: MessageEnvelope) -> SdkResult<()> {
        let Submission {
            random_id,
            envelope: payload,
            fingerprint,
        } = Submission::new(id, envelope)?;
        let inserted = self
            .with_connection(move |db| {
                let client_id = id.to_string();
                let inserted = db
                    .execute(
                        "INSERT INTO app_im_outbox (client_message_id, random_id, fingerprint, envelope)
                         VALUES (?1, ?2, ?3, ?4) ON CONFLICT(client_message_id) DO NOTHING",
                        params![client_id, random_id, fingerprint, payload],
                    )
                    .map_err(storage_error)?;
                if inserted == 0 {
                    let stored: Vec<u8> = db
                        .query_row(
                            "SELECT fingerprint FROM app_im_outbox WHERE client_message_id=?1",
                            [&client_id],
                            |row| row.get(0),
                        )
                        .map_err(storage_error)?;
                    if stored != fingerprint {
                        return Err(conflict());
                    }
                }
                Ok(inserted == 1)
            })
            .await?;
        tracing::debug!(inserted, "persisted application IM submission");
        self.wake.notify_one();
        Ok(())
    }

    /// Reads the server receipt or the current local status without connecting to Wire2.
    pub(in crate::im) async fn status(&self, id: Uuid) -> SdkResult<Option<AppOutboxStatus>> {
        validate_client_id(id)?;
        self.with_connection(move |db| {
            let status: Option<(Option<Vec<u8>>, Option<i32>)> = db
                .query_row(
                    "SELECT receipt, rejection FROM app_im_outbox WHERE client_message_id=?1",
                    [id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(storage_error)?;
            status
                .map(|(receipt, rejection)| super::status(receipt, rejection))
                .transpose()
        })
        .await
    }

    /// Drains the queue in submission order and waits on enqueue or transient backoff.
    pub(in crate::im) async fn drive(&self, messages: &AccountSession) {
        drive(self, &self.wake, messages).await;
    }

    /// Keeps SQLite off the caller's executor and serializes local writes with unbind.
    async fn with_connection<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Connection) -> SdkResult<T> + Send + 'static,
    ) -> SdkResult<T> {
        let turn = self.app_files.clone().lock_owned().await;
        self.lease.check()?;
        let db = self.db.clone();
        self.runtime
            .spawn_blocking(move || {
                let _turn = turn;
                operation(&db.lock())
            })
            .await
            .map_err(|_| unavailable())?
    }
}

#[async_trait::async_trait(?Send)]
impl DispatchQueue for AppOutbox {
    /// Advances a queued entry only after a matching receipt or a permanent message rejection.
    async fn send_next(&self, messages: &AccountSession) -> SdkResult<bool> {
        let next = self
            .with_connection(|db| {
                db.query_row(
                    "SELECT enqueue_order, random_id, envelope FROM app_im_outbox
                 WHERE envelope IS NOT NULL ORDER BY enqueue_order LIMIT 1",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, Vec<u8>>(2)?,
                        ))
                    },
                )
                .optional()
                .map_err(storage_error)
            })
            .await?;
        let Some((order, random_id, bytes)) = next else {
            return Ok(false);
        };
        self.lease.check()?;
        let (receipt, rejection) = send(messages, random_id, &bytes).await?;
        self.with_connection(move |db| {
            db.execute(
                "UPDATE app_im_outbox SET envelope=NULL, receipt=?2, rejection=?3
                 WHERE enqueue_order=?1 AND envelope IS NOT NULL",
                params![order, receipt, rejection],
            )
            .map_err(storage_error)?;
            tracing::debug!(rejection, "saved application IM send outcome");
            Ok(true)
        })
        .await
    }
}

/// Retains the SQLite error code for diagnostics without recording message data or local paths.
fn storage_error(error: rusqlite::Error) -> SdkError {
    tracing::debug!(sqlite_code = ?error.sqlite_error_code(), "application IM queue storage error");
    unavailable()
}
