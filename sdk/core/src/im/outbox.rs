//! Durable PLAIN sends for a native application account.

use std::{path::Path, sync::Arc, time::Duration};

use im_protocol::protocol::{message_envelope, MessageEnvelope, MessagesSendRequest, SendResult};
use prost::Message;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use tokio::{runtime::Handle, sync::Notify};
use uuid::Uuid;

use super::app_runtime::ImLease;
use crate::{
    errors::SdkError as ImError, group_channel_session::AccountSession, SdkError, SdkResult,
};

/// Delivery state for a client message ID in the application outbox.
#[derive(Debug, PartialEq)]
pub enum AppOutboxStatus {
    /// The message is stored locally and awaiting a server receipt.
    Queued,
    /// The server committed the message and returned its sequence.
    Sent(SendResult),
    /// The gateway rejected the message permanently.
    Rejected { code: i32 },
}

/// Opens an account queue shared across launch tickets under one SDK application.
pub(super) struct AppOutbox {
    db: Arc<parking_lot::Mutex<Connection>>,
    runtime: Handle,
    app_files: Arc<tokio::sync::Mutex<()>>,
    lease: ImLease,
    wake: Notify,
}

impl AppOutbox {
    /// Ensures the status and receipt share one atomic SQLite row.
    pub(super) fn open(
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
    pub(super) async fn queue(&self, id: Uuid, mut envelope: MessageEnvelope) -> SdkResult<()> {
        validate_client_id(id)?;
        match envelope.payload.as_ref() {
            Some(message_envelope::Payload::Plain(_)) => {}
            Some(message_envelope::Payload::Sealed(_)) => {
                return Err(super::app_runtime::encryption_disabled());
            }
            None => return Err(SdkError::InvalidInput("message payload is required".into())),
        }
        let random_id = random_id(id);
        envelope.random_id = random_id;
        let payload = envelope.encode_to_vec();
        let fingerprint = Sha256::digest(&payload).to_vec();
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
                        return Err(SdkError::Api {
                            code: 409,
                            message: "client message ID already used with different content".into(),
                        });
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
    pub(super) async fn status(&self, id: Uuid) -> SdkResult<Option<AppOutboxStatus>> {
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
                .map(|(receipt, rejection)| match (receipt, rejection) {
                    (Some(bytes), None) => SendResult::decode(bytes.as_slice())
                        .map(AppOutboxStatus::Sent)
                        .map_err(|_| unavailable()),
                    (None, Some(code)) => Ok(AppOutboxStatus::Rejected { code }),
                    (None, None) => Ok(AppOutboxStatus::Queued),
                    (Some(_), Some(_)) => Err(unavailable()),
                })
                .transpose()
        })
        .await
    }

    /// Drains the queue in submission order and waits on enqueue or transient backoff.
    pub(super) async fn drive(&self, messages: &AccountSession) {
        let mut delay = Duration::from_millis(500);
        while self.lease.check().is_ok() {
            match self.send_next(messages).await {
                Ok(true) => delay = Duration::from_millis(500),
                Ok(false) => {
                    self.wake.notified().await;
                    delay = Duration::from_millis(500);
                }
                Err(error) => {
                    tracing::debug!(code = error.error_code(), "application IM queue will retry");
                    crate::time::sleep(delay).await;
                    delay = (delay * 2).min(Duration::from_secs(30));
                }
            }
        }
    }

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
        let envelope = MessageEnvelope::decode(bytes.as_slice()).map_err(|_| unavailable())?;
        self.lease.check()?;
        let response = messages
            .messages_send(MessagesSendRequest {
                envelopes: vec![envelope],
                ..Default::default()
            })
            .await;
        let (receipt, rejection) = match response {
            Ok(response) => {
                let [result] = response.results.as_slice() else {
                    return Err(unexpected_receipt());
                };
                if !result
                    .key
                    .as_ref()
                    .is_some_and(|key| key.random_id == random_id && key.conv_seq > 0)
                {
                    return Err(unexpected_receipt());
                }
                (Some(result.encode_to_vec()), None)
            }
            Err(ImError::Api {
                code: code @ (400 | 409 | 413 | 422),
                ..
            }) => (None, Some(code)),
            Err(error) => return Err(error.into()),
        };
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

/// Rejects transport IDs and unversioned identifiers at the application boundary.
fn validate_client_id(id: Uuid) -> SdkResult<()> {
    if id.get_version_num() != 7 || id.get_variant() != uuid::Variant::RFC4122 {
        return Err(SdkError::InvalidInput(
            "client message ID must be a UUIDv7".into(),
        ));
    }
    Ok(())
}

/// Deterministically maps the application UUID into the server's positive 64-bit deduplication key.
fn random_id(id: Uuid) -> i64 {
    let digest = Sha256::digest(id.as_bytes());
    let bits = i64::from_be_bytes(digest[..8].try_into().expect("SHA-256 prefix"));
    (bits & i64::MAX).max(1)
}

/// Reports malformed success replies as uncertain sends so the original key stays queued.
fn unexpected_receipt() -> SdkError {
    SdkError::NetworkError("application IM send receipt did not match the queued message".into())
}

/// Retains the SQLite error code for diagnostics without recording message data or local paths.
fn storage_error(error: rusqlite::Error) -> SdkError {
    tracing::debug!(sqlite_code = ?error.sqlite_error_code(), "application IM queue storage error");
    unavailable()
}

/// Reports outbox storage failures with a stable SDK category.
fn unavailable() -> SdkError {
    SdkError::StorageError("application IM outbox storage is unavailable".into())
}
