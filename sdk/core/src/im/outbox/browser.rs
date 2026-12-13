//! Transactional IndexedDB storage for Wire2 sends and receipts.

use std::sync::Arc;

use im_protocol::{protocol::MessageEnvelope, wire2::control::MESSAGE_ENVELOPE_V2};
use rexie::{Index, KeyRange, ObjectStore, Rexie, Store, TransactionMode};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use uuid::Uuid;
use wasm_bindgen::JsValue;

use super::{
    conflict, drive, hash_parts, plain_text_reply_envelope, send, status, unavailable,
    validate_client_id, AppOutboxStatus, DispatchQueue, Submission,
};
use crate::{
    group_channel_session::{AccountSession, ProtocolClientRpcTransport, SessionRpcTransport},
    im_protocol_adapter::{AccountSendQueue, ProtocolClientRuntime},
    SdkError, SdkResult,
};

const TABLE: &str = "outbox";
const ID: &str = "clientId";
const RANDOM_ID: &str = "randomId";
const PENDING: &str = "pending";

/// Retains the last verified account's queue for offline use and binds dispatch to its connection.
pub struct BrowserImOutbox {
    database: String,
    scope: String,
    messages: AccountSession,
    wake: Notify,
    #[cfg(feature = "updates")]
    binding: Option<BrowserBinding>,
}

/// Serializes the application's IndexedDB operations with unbind and rechecks its launch.
#[cfg(feature = "updates")]
struct BrowserBinding {
    gate: Arc<tokio::sync::Mutex<()>>,
    lease: crate::im::app_runtime::ImLease,
}

/// One submission or its settled receipt, written as an IndexedDB transaction.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(skip_serializing_if = "Option::is_none")]
    order: Option<f64>,
    client_id: String,
    random_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending: Option<String>,
    fingerprint: Vec<u8>,
    envelope: Option<Vec<u8>>,
    receipt: Option<Vec<u8>>,
    rejection: Option<i32>,
}

impl BrowserImOutbox {
    /// Opens the queue for an authenticated Wire2 v2 link in the caller's app namespace.
    pub fn attach(
        runtime: &ProtocolClientRuntime,
        user_id: i64,
        namespace: &[&str],
    ) -> SdkResult<Arc<Self>> {
        Ok(Self::new(runtime, user_id, namespace)?.install(runtime))
    }

    /// Associates durable local access and background writes with a verified application ticket.
    #[cfg(feature = "updates")]
    pub(in crate::im) fn attach_app(
        runtime: &ProtocolClientRuntime,
        user_id: i64,
        namespace: &[&str],
        gate: Arc<tokio::sync::Mutex<()>>,
        lease: crate::im::app_runtime::ImLease,
    ) -> SdkResult<Arc<Self>> {
        lease.check()?;
        let mut outbox = Self::new(runtime, user_id, namespace)?;
        outbox.binding = Some(BrowserBinding { gate, lease });
        Ok(outbox.install(runtime))
    }

    /// Validates the authenticated scope before any browser database is opened.
    fn new(runtime: &ProtocolClientRuntime, user_id: i64, namespace: &[&str]) -> SdkResult<Self> {
        let transport = Arc::new(ProtocolClientRpcTransport::from_runtime(runtime));
        let scope = transport
            .envelope_sync_scope()
            .filter(|_| transport.has_negotiated_capability(MESSAGE_ENVELOPE_V2))
            .ok_or_else(|| {
                SdkError::ConfigurationError("outbox requires authenticated Wire2 v2".into())
            })?;
        scope.validate(scope.app_id)?;
        Ok(Self {
            database: database_name(namespace),
            scope: hash_parts(&[
                &scope.app_id.to_string(),
                &scope.account_ref,
                &scope.device_ref,
            ]),
            messages: AccountSession::with_transport(user_id, transport),
            wake: Notify::new(),
            #[cfg(feature = "updates")]
            binding: None,
        })
    }

    /// Starts replay on the existing reader and opens storage only when accessed.
    fn install(self, runtime: &ProtocolClientRuntime) -> Arc<Self> {
        let queue = Arc::new(self);
        let dispatch: Arc<dyn AccountSendQueue> = queue.clone();
        runtime.attach_account_send_queue(Arc::downgrade(&dispatch));
        queue
    }

    /// Retains local access only while the bound application and ticket are active.
    #[cfg(feature = "updates")]
    async fn lock_binding(&self) -> SdkResult<Option<tokio::sync::OwnedMutexGuard<()>>> {
        if let Some(binding) = &self.binding {
            let guard = binding.gate.clone().lock_owned().await;
            binding.lease.check()?;
            return Ok(Some(guard));
        }
        Ok(None)
    }

    /// Queues a private or basic-group reply through the same durable transaction used for text.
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
        self.queue(id, envelope).await
    }

    /// Queues an edit using the account that owns this outbox and the exact original key.
    pub async fn queue_text_edit(
        &self,
        conversation: im_protocol::protocol::ConversationRef,
        id: Uuid,
        target: im_protocol::protocol::MessageKey,
        text: String,
    ) -> SdkResult<()> {
        let envelope =
            super::plain_text_edit_envelope(conversation, self.messages.user_id(), target, text)?;
        self.queue(id, envelope).await
    }

    /// Stores a withdrawal against the authored row for this verified account and device.
    pub async fn queue_retraction(
        &self,
        conversation: im_protocol::protocol::ConversationRef,
        id: Uuid,
        target: im_protocol::protocol::MessageKey,
    ) -> SdkResult<()> {
        let envelope =
            super::plain_retraction_envelope(conversation, self.messages.user_id(), target)?;
        self.queue(id, envelope).await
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
        self.queue(id, envelope).await
    }

    /// Commits a PLAIN submission or verifies that its UUIDv7 names the same content.
    pub async fn queue(&self, id: Uuid, envelope: MessageEnvelope) -> SdkResult<()> {
        #[cfg(feature = "updates")]
        let _binding = self.lock_binding().await?;
        let submission = Submission::new(id, envelope)?;
        let client_id = self.entry_key(id);
        let db = Database::open(&self.database).await?;
        let transaction = db.transaction(TransactionMode::ReadWrite)?;
        let store = transaction.store(TABLE).map_err(storage_error)?;
        let previous = find(&store, &client_id).await?;
        let added = if let Some(entry) = previous {
            if entry.fingerprint != submission.fingerprint {
                return Err(conflict());
            }
            false
        } else {
            let entry = Entry {
                order: None,
                client_id,
                random_id: format!("{}:{}", self.scope, submission.random_id),
                pending: Some(self.scope.clone()),
                fingerprint: submission.fingerprint,
                envelope: Some(submission.envelope),
                receipt: None,
                rejection: None,
            };
            store
                .add(&encode(&entry)?, None)
                .await
                .map_err(storage_error)?;
            true
        };
        commit(transaction).await?;
        tracing::debug!(added, "persisted browser IM submission");
        self.wake.notify_one();
        Ok(())
    }

    /// Reads the committed local status, including when the socket is disconnected.
    pub async fn status(&self, id: Uuid) -> SdkResult<Option<AppOutboxStatus>> {
        #[cfg(feature = "updates")]
        let _binding = self.lock_binding().await?;
        validate_client_id(id)?;
        let db = Database::open(&self.database).await?;
        let transaction = db.transaction(TransactionMode::ReadOnly)?;
        let store = transaction.store(TABLE).map_err(storage_error)?;
        let entry = find(&store, &self.entry_key(id)).await?;
        commit(transaction).await?;
        entry
            .map(|entry| status(entry.receipt, entry.rejection))
            .transpose()
    }

    /// Deletes all account queues in one application namespace after its binding has closed.
    #[cfg(feature = "updates")]
    pub(crate) async fn clear(namespace: &[&str]) -> SdkResult<()> {
        Rexie::delete(&database_name(namespace))
            .await
            .map_err(storage_error)
    }

    /// Names a client's UUID within the current verified account and device scope.
    fn entry_key(&self, id: Uuid) -> String {
        format!("{}:{id}", self.scope)
    }

    /// Loads the first pending entry by its indexed scope and auto-incremented insertion order.
    async fn next(&self) -> SdkResult<Option<Entry>> {
        #[cfg(feature = "updates")]
        let _binding = self.lock_binding().await?;
        let db = Database::open(&self.database).await?;
        let transaction = db.transaction(TransactionMode::ReadOnly)?;
        let store = transaction.store(TABLE).map_err(storage_error)?;
        let range = KeyRange::only(&JsValue::from_str(&self.scope)).map_err(|_| unavailable())?;
        let rows = store
            .index(PENDING)
            .map_err(storage_error)?
            .get_all(Some(range), Some(1))
            .await
            .map_err(storage_error)?;
        commit(transaction).await?;
        rows.into_iter().next().map(decode).transpose()
    }

    /// Removes an entry from the pending index only when the first final outcome is committed.
    async fn finish(
        &self,
        key: &str,
        receipt: Option<Vec<u8>>,
        rejection: Option<i32>,
    ) -> SdkResult<()> {
        #[cfg(feature = "updates")]
        let _binding = self.lock_binding().await?;
        let db = Database::open(&self.database).await?;
        let transaction = db.transaction(TransactionMode::ReadWrite)?;
        let store = transaction.store(TABLE).map_err(storage_error)?;
        if let Some(mut entry) = find(&store, key)
            .await?
            .filter(|entry| entry.pending.is_some())
        {
            entry.pending = None;
            entry.envelope = None;
            entry.receipt = receipt;
            entry.rejection = rejection;
            store
                .put(&encode(&entry)?, None)
                .await
                .map_err(storage_error)?;
        }
        commit(transaction).await?;
        tracing::debug!(rejection, "saved browser IM send outcome");
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl AccountSendQueue for BrowserImOutbox {
    /// Runs replay on the browser's existing Wire2 reader task.
    async fn drive(&self) {
        drive(self, &self.wake, &self.messages).await;
    }
}

#[async_trait::async_trait(?Send)]
impl DispatchQueue for BrowserImOutbox {
    /// Transfers a stored envelope without holding an IndexedDB transaction during the RPC.
    async fn send_next(&self, messages: &AccountSession) -> SdkResult<bool> {
        let Some(row) = self.next().await? else {
            return Ok(false);
        };
        let random_id = row
            .random_id
            .rsplit_once(':')
            .and_then(|(_, value)| value.parse::<i64>().ok())
            .ok_or_else(unavailable)?;
        let envelope = row.envelope.as_deref().ok_or_else(unavailable)?;
        #[cfg(feature = "updates")]
        if let Some(binding) = &self.binding {
            binding.lease.check()?;
        }
        let (receipt, rejection) = send(messages, random_id, envelope).await?;
        self.finish(&row.client_id, receipt, rejection).await?;
        Ok(true)
    }
}

/// Holds the IndexedDB connection only for the duration of one local operation.
struct Database(Option<Rexie>);

impl Database {
    /// Builds the queue and enforces unique client and wire identifiers within each account.
    async fn open(name: &str) -> SdkResult<Self> {
        let database = Rexie::builder(name)
            .version(1)
            .add_object_store(
                ObjectStore::new(TABLE)
                    .key_path("order")
                    .auto_increment(true)
                    .add_index(Index::new(ID, ID).unique(true))
                    .add_index(Index::new(RANDOM_ID, RANDOM_ID).unique(true))
                    .add_index(Index::new(PENDING, PENDING)),
            )
            .build()
            .await
            .map_err(storage_error)?;
        Ok(Self(Some(database)))
    }

    /// Creates a scoped transaction while preserving the connection's lifetime.
    fn transaction(&self, mode: TransactionMode) -> SdkResult<rexie::Transaction> {
        self.0
            .as_ref()
            .ok_or_else(unavailable)?
            .transaction(&[TABLE], mode)
            .map_err(storage_error)
    }
}

impl Drop for Database {
    /// Closes even when the reader or caller cancels an in-flight operation.
    fn drop(&mut self) {
        if let Some(db) = self.0.take() {
            db.close();
        }
    }
}

/// Confirms durable completion rather than just the individual IndexedDB request result.
async fn commit(transaction: rexie::Transaction) -> SdkResult<()> {
    if !transaction
        .done()
        .await
        .map_err(storage_error)?
        .is_committed()
    {
        return Err(unavailable());
    }
    Ok(())
}

/// Reads a submitted row by its scoped client message ID.
async fn find(store: &Store, key: &str) -> SdkResult<Option<Entry>> {
    store
        .index(ID)
        .map_err(storage_error)?
        .get(JsValue::from_str(key))
        .await
        .map_err(storage_error)?
        .map(decode)
        .transpose()
}

/// Converts a row to a structured IndexedDB value.
fn encode(row: &Entry) -> SdkResult<JsValue> {
    serde_wasm_bindgen::to_value(row).map_err(|_| unavailable())
}

/// Decodes an IndexedDB row without exposing stored message bytes in errors.
fn decode(value: JsValue) -> SdkResult<Entry> {
    serde_wasm_bindgen::from_value(value).map_err(|_| unavailable())
}

/// Separates different partitions within the same browser origin.
fn database_name(parts: &[&str]) -> String {
    format!("imq::v1::{}", hash_parts(parts))
}

/// Keeps storage diagnostics separate from keys, content, and local credentials.
fn storage_error(_: rexie::Error) -> SdkError {
    tracing::debug!("browser IM IndexedDB operation failed");
    unavailable()
}
