//! Durable PLAIN sends for a native application account.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use im_protocol::{protocol::MessageEnvelope, wire2::control::MESSAGE_ENVELOPE_V2};
use rusqlite::{params, Connection, OptionalExtension};
use tokio::{runtime::Handle, sync::Notify};
use uuid::Uuid;

use super::{
    conflict, drive, hash_parts, plain_text_envelope, plain_text_reply_envelope, send, unavailable,
    validate_client_id, AppOutboxStatus, DispatchQueue, Submission,
};
#[cfg(feature = "updates")]
use crate::im::app_runtime::ImLease;
use crate::{
    group_channel_session::{AccountSession, ProtocolClientRpcTransport, SessionRpcTransport},
    im_protocol_adapter::{AccountSendQueue, ProtocolClientRuntime},
    SdkError, SdkResult,
};

/// A native host's durable outbox, attached to a verified Wire2 account and device.
pub struct NativeImOutbox {
    store: AppOutbox,
    messages: AccountSession,
    runtime: ProtocolClientRuntime,
}

impl NativeImOutbox {
    /// Opens authenticated host storage and starts replay on the current Wire2 connection.
    pub async fn attach(
        runtime: &ProtocolClientRuntime,
        executor: Handle,
        storage_root: PathBuf,
        namespace: &[&str],
    ) -> SdkResult<Arc<Self>> {
        let transport = Arc::new(ProtocolClientRpcTransport::from_runtime(runtime));
        let scope = transport
            .envelope_sync_scope()
            .filter(|_| transport.has_negotiated_capability(MESSAGE_ENVELOPE_V2))
            .ok_or_else(|| {
                SdkError::AuthenticationError("outbox requires authenticated Wire2 v2".into())
            })?;
        scope.validate(scope.app_id)?;
        let user_id = scope
            .account_user_id()
            .ok_or_else(|| SdkError::AuthenticationError("invalid Wire2 account".into()))?;
        let partition = hash_parts(namespace);
        let scope = hash_parts(&[
            &scope.app_id.to_string(),
            &scope.account_ref,
            &scope.device_ref,
        ]);
        let name = format!("imq-v1-host-{partition}-{scope}.sqlite");
        let worker = executor.clone();
        let store = executor
            .spawn_blocking(move || {
                let path = storage_path(&storage_root, &name)?;
                AppOutbox::open(&path, worker)
            })
            .await
            .map_err(|_| unavailable())??;
        let outbox = Arc::new(Self {
            store,
            messages: AccountSession::with_transport(user_id, transport),
            runtime: runtime.clone(),
        });
        let dispatch: Arc<dyn AccountSendQueue> = outbox.clone();
        runtime.attach_account_send_queue(Arc::downgrade(&dispatch));
        runtime.schedule_account_catch_up();
        Ok(outbox)
    }

    /// Commits one PLAIN text message for this account, including while disconnected.
    pub async fn queue_text(&self, conversation: &str, id: Uuid, text: String) -> SdkResult<()> {
        self.store
            .queue(
                id,
                plain_text_envelope(conversation, self.messages.user_id(), text)?,
            )
            .await
    }

    /// Queues a PLAIN reply to a committed sequence in a private conversation or basic group.
    pub async fn queue_text_reply(
        &self,
        conversation: &str,
        id: Uuid,
        target_sequence: &str,
        text: String,
    ) -> SdkResult<()> {
        let envelope = plain_text_reply_envelope(
            conversation,
            self.messages.user_id(),
            target_sequence,
            text,
        )?;
        self.store.queue(id, envelope).await
    }

    /// Queues a committed text edit even when the verified account is disconnected.
    pub async fn queue_text_edit(
        &self,
        conversation: im_protocol::protocol::ConversationRef,
        id: Uuid,
        target: im_protocol::protocol::MessageKey,
        text: String,
    ) -> SdkResult<()> {
        let envelope =
            super::plain_text_edit_envelope(conversation, self.messages.user_id(), target, text)?;
        self.store.queue(id, envelope).await
    }

    /// Queues a withdrawal for this account while connected or disconnected.
    pub async fn queue_retraction(
        &self,
        conversation: im_protocol::protocol::ConversationRef,
        id: Uuid,
        target: im_protocol::protocol::MessageKey,
    ) -> SdkResult<()> {
        let envelope =
            super::plain_retraction_envelope(conversation, self.messages.user_id(), target)?;
        self.store.queue(id, envelope).await
    }

    /// Persists an explicit reaction change for the authenticated account.
    pub async fn queue_reaction(
        &self,
        conversation: im_protocol::protocol::ConversationRef,
        id: Uuid,
        target: im_protocol::protocol::MessageKey,
        emoji: String,
        remove: bool,
    ) -> SdkResult<()> {
        let envelope = super::plain_reaction_envelope(
            conversation,
            self.messages.user_id(),
            target,
            emoji,
            remove,
        )?;
        self.store.queue(id, envelope).await
    }

    /// Queues a reference to a file verified for the authenticated conversation.
    pub async fn queue_attachment(
        &self,
        conversation: im_protocol::protocol::ConversationRef,
        id: Uuid,
        file_id: Uuid,
        kind: im_protocol::protocol::MediaType,
        caption: String,
    ) -> SdkResult<()> {
        let envelope = super::plain_attachment_envelope(conversation, file_id, kind, caption)?;
        self.store.queue(id, envelope).await
    }

    /// Reads the retained status for a UUIDv7 sent or queued by this account.
    pub async fn status(&self, id: Uuid) -> SdkResult<Option<AppOutboxStatus>> {
        self.store.status(id).await
    }
}

#[async_trait::async_trait(?Send)]
impl AccountSendQueue for NativeImOutbox {
    /// Reuses the same replay engine as other authenticated application sessions.
    async fn drive(&self) {
        drive(self, &self.store.wake, &self.messages).await;
    }
}

#[async_trait::async_trait(?Send)]
impl DispatchQueue for NativeImOutbox {
    /// Requests a fresh baseline when the gateway says the host has not established one yet.
    async fn send_next(&self, messages: &AccountSession) -> SdkResult<bool> {
        let result = self.store.send_next(messages).await;
        if matches!(
            result,
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::Api { code: 428, .. },
                ..
            })
        ) {
            self.runtime.schedule_account_catch_up();
        }
        result
    }
}

/// Resolves a host-owned directory and only opens a regular file within it.
fn storage_path(root: &Path, name: &str) -> SdkResult<PathBuf> {
    if !root.is_absolute()
        || root
            .components()
            .any(|p| p == std::path::Component::ParentDir)
    {
        return Err(SdkError::InvalidInput(
            "outbox requires an absolute storage directory".into(),
        ));
    }
    std::fs::create_dir_all(root).map_err(|_| unavailable())?;
    let root = root.canonicalize().map_err(|_| unavailable())?;
    let path = root.join(name);
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => Ok(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(path),
        _ => Err(unavailable()),
    }
}

/// Opens an account queue shared across launch tickets under one SDK application.
pub(in crate::im) struct AppOutbox {
    db: Arc<parking_lot::Mutex<Connection>>,
    runtime: Handle,
    #[cfg(feature = "updates")]
    binding: Option<NativeAppBinding>,
    wake: Notify,
}

/// Couples an application-owned queue's local operations to its launch and unbind gate.
#[cfg(feature = "updates")]
struct NativeAppBinding {
    app_files: Arc<tokio::sync::Mutex<()>>,
    lease: ImLease,
}

impl AppOutbox {
    /// Ensures the status and receipt share one atomic SQLite row.
    fn open(path: &Path, runtime: Handle) -> SdkResult<Self> {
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
            #[cfg(feature = "updates")]
            binding: None,
            wake: Notify::new(),
        })
    }

    /// Reuses the native store under an admitted application binding.
    #[cfg(feature = "updates")]
    pub(in crate::im) fn open_app(
        path: &Path,
        runtime: Handle,
        app_files: Arc<tokio::sync::Mutex<()>>,
        lease: ImLease,
    ) -> SdkResult<Self> {
        let mut queue = Self::open(path, runtime)?;
        queue.binding = Some(NativeAppBinding { app_files, lease });
        Ok(queue)
    }

    /// Checks the launch after acquiring its storage gate.
    #[cfg(feature = "updates")]
    async fn lock_binding(&self) -> SdkResult<Option<tokio::sync::OwnedMutexGuard<()>>> {
        if let Some(binding) = &self.binding {
            let guard = binding.app_files.clone().lock_owned().await;
            binding.lease.check()?;
            return Ok(Some(guard));
        }
        Ok(None)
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
    #[cfg(feature = "updates")]
    pub(in crate::im) async fn drive(&self, messages: &AccountSession) {
        drive(self, &self.wake, messages).await;
    }

    /// Keeps SQLite off the caller's executor and serializes local writes with unbind.
    async fn with_connection<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Connection) -> SdkResult<T> + Send + 'static,
    ) -> SdkResult<T> {
        #[cfg(feature = "updates")]
        let turn = self.lock_binding().await?;
        let db = self.db.clone();
        self.runtime
            .spawn_blocking(move || {
                #[cfg(feature = "updates")]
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
        #[cfg(feature = "updates")]
        if let Some(binding) = &self.binding {
            binding.lease.check()?;
        }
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
