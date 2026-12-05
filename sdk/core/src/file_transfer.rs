//! File transfer queue and task state management.
//!
//! The queue is the SDK-level control plane for file uploads/downloads. It
//! owns task state, file-level concurrency and pause/cancel commands; concrete
//! network transfer is delegated to a `FileTransferExecutor`.

use crate::{SdkError, SdkResult};
use async_trait::async_trait;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use tokio::sync::{Mutex, Notify};
use tokio_util::sync::CancellationToken;
#[cfg(not(target_arch = "wasm32"))]
use tokio_util::task::LocalPoolHandle;
use tokio_util::task::TaskTracker;

const TRANSFER_TASK_INDEX_KEY: &str = "__uak_file_transfer_task_index_v1";
const TRANSFER_TASK_KEY_PREFIX: &str = "__uak_file_transfer_task_v1:";
const UPLOAD_PAYLOAD_KEY_PREFIX: &str = "__uak_file_transfer_upload_payload_v1:";
const UPLOAD_PAYLOAD_CHUNK_SIZE: usize = 1024 * 1024;
const MULTIPART_TRANSFER_SESSION_INDEX_KEY: &str = "__uak_file_multipart_transfer_session_index_v1";
const MULTIPART_TRANSFER_SESSION_KEY_PREFIX: &str = "__uak_file_multipart_transfer_session_v1:";
const MAX_UNFINISHED_UPLOADS: usize = 50;
const TRANSFER_SHUTDOWN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Direction of a file transfer task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileTransferKind {
    Upload,
    Download,
}

/// Observable state for a file transfer task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileTransferStatus {
    Pending,
    Running,
    Pausing,
    Paused,
    Cancelling,
    Cancelled,
    Completed,
    Failed,
}

/// Persistent state for a single multipart upload part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MultipartPartStatus {
    Pending,
    Uploading,
    Completed,
    Failed,
    Cancelled,
}

/// Persistent lifecycle state for a multipart upload session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MultipartTransferSessionStatus {
    Active,
    Completed,
    Failed,
    Aborted,
    Cancelled,
}

/// Snapshot of one multipart upload part.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MultipartTransferPart {
    pub part_number: i32,
    pub offset: u64,
    pub size: u64,
    pub status: MultipartPartStatus,
    pub etag: Option<String>,
    pub error_message: Option<String>,
    pub updated_at: i64,
}

/// Persistent multipart upload session used to resume large file transfers.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MultipartTransferSession {
    pub task_id: String,
    pub kind: FileTransferKind,
    pub file_id: String,
    pub upload_id: String,
    pub filename: String,
    pub bucket: String,
    pub total_bytes: u64,
    pub part_size: u64,
    #[serde(default = "default_multipart_transfer_session_status")]
    pub status: MultipartTransferSessionStatus,
    pub parts: Vec<MultipartTransferPart>,
    pub created_at: i64,
    pub updated_at: i64,
}

fn default_multipart_transfer_session_status() -> MultipartTransferSessionStatus {
    MultipartTransferSessionStatus::Active
}

impl MultipartTransferSession {
    /// Create a resumable multipart upload session with one state entry per part.
    pub fn new_upload(
        task_id: String,
        file_id: String,
        upload_id: String,
        filename: String,
        bucket: String,
        total_bytes: u64,
        part_size: u64,
    ) -> SdkResult<Self> {
        if part_size == 0 {
            return Err(SdkError::file_operation(
                "multipart transfer part_size must be greater than zero",
            ));
        }

        let now = crate::time::utc_now().timestamp();
        let total_parts = if total_bytes == 0 {
            1
        } else {
            total_bytes.div_ceil(part_size)
        };
        let mut parts = Vec::with_capacity(total_parts as usize);
        for index in 0..total_parts {
            let offset = index
                .checked_mul(part_size)
                .ok_or_else(|| SdkError::file_operation("multipart part offset overflow"))?;
            let remaining = total_bytes.saturating_sub(offset);
            let size = if total_bytes == 0 {
                0
            } else {
                remaining.min(part_size)
            };
            parts.push(MultipartTransferPart {
                part_number: (index + 1) as i32,
                offset,
                size,
                status: MultipartPartStatus::Pending,
                etag: None,
                error_message: None,
                updated_at: now,
            });
        }

        Ok(Self {
            task_id,
            kind: FileTransferKind::Upload,
            file_id,
            upload_id,
            filename,
            bucket,
            total_bytes,
            part_size,
            status: MultipartTransferSessionStatus::Active,
            parts,
            created_at: now,
            updated_at: now,
        })
    }

    /// Return a part by protocol part number.
    pub fn part(&self, part_number: i32) -> Option<&MultipartTransferPart> {
        self.parts
            .iter()
            .find(|part| part.part_number == part_number)
    }

    /// Return how many parts have completed successfully.
    pub fn completed_part_count(&self) -> usize {
        self.parts
            .iter()
            .filter(|part| part.status == MultipartPartStatus::Completed)
            .count()
    }

    /// Mark a part as actively uploading.
    pub fn mark_part_uploading(&mut self, part_number: i32) -> SdkResult<()> {
        self.update_part(part_number, MultipartPartStatus::Uploading, None, None)
    }

    /// Return a part to pending after a resumable pause interrupted it.
    pub fn mark_part_pending(&mut self, part_number: i32) -> SdkResult<()> {
        self.update_part(part_number, MultipartPartStatus::Pending, None, None)
    }

    /// Mark a part as completed and persist its server-provided ETag when available.
    pub fn mark_part_completed(&mut self, part_number: i32, etag: Option<String>) -> SdkResult<()> {
        self.update_part(part_number, MultipartPartStatus::Completed, etag, None)
    }

    /// Mark a part as failed while keeping the rest of the session resumable.
    pub fn mark_part_failed(&mut self, part_number: i32, error_message: String) -> SdkResult<()> {
        self.update_part(
            part_number,
            MultipartPartStatus::Failed,
            None,
            Some(error_message),
        )
    }

    /// Mark a part as cancelled after the owning file task was cancelled.
    pub fn mark_part_cancelled(&mut self, part_number: i32) -> SdkResult<()> {
        self.update_part(part_number, MultipartPartStatus::Cancelled, None, None)
    }

    /// Mark the whole multipart upload session as completed.
    pub fn mark_completed(&mut self) {
        self.status = MultipartTransferSessionStatus::Completed;
        self.updated_at = crate::time::utc_now().timestamp();
    }

    /// Mark the whole multipart upload session as failed.
    pub fn mark_failed(&mut self) {
        self.status = MultipartTransferSessionStatus::Failed;
        self.updated_at = crate::time::utc_now().timestamp();
    }

    /// Mark the whole multipart upload session as aborted by the server/client.
    pub fn mark_aborted(&mut self) {
        self.status = MultipartTransferSessionStatus::Aborted;
        self.updated_at = crate::time::utc_now().timestamp();
    }

    /// Mark the whole multipart upload session as cancelled by the user.
    pub fn mark_cancelled(&mut self) {
        self.status = MultipartTransferSessionStatus::Cancelled;
        self.updated_at = crate::time::utc_now().timestamp();
    }

    fn update_part(
        &mut self,
        part_number: i32,
        status: MultipartPartStatus,
        etag: Option<String>,
        error_message: Option<String>,
    ) -> SdkResult<()> {
        let now = crate::time::utc_now().timestamp();
        let Some(part) = self
            .parts
            .iter_mut()
            .find(|part| part.part_number == part_number)
        else {
            return Err(SdkError::file_operation(format!(
                "multipart transfer part {} not found",
                part_number
            )));
        };

        part.status = status;
        part.etag = etag;
        part.error_message = error_message;
        part.updated_at = now;
        self.updated_at = now;
        Ok(())
    }
}

/// Request payload used when creating a transfer task.
#[derive(Debug, Clone)]
pub struct FileTransferRequest {
    pub kind: FileTransferKind,
    pub file_data: Option<Vec<u8>>,
    pub file_id: Option<String>,
    pub filename: Option<String>,
    pub local_path: Option<String>,
    pub bucket: String,
    pub total_bytes: u64,
}

impl FileTransferRequest {
    /// Create an in-memory upload request.
    pub fn upload_bytes(file_data: Vec<u8>, filename: String) -> Self {
        let total_bytes = file_data.len() as u64;
        Self {
            kind: FileTransferKind::Upload,
            file_data: Some(file_data),
            file_id: None,
            filename: Some(filename),
            local_path: None,
            bucket: "default".to_string(),
            total_bytes,
        }
    }

    /// Create a download request that stores the result in SDK-managed memory/cache.
    pub fn download_to_memory(file_id: String) -> Self {
        Self {
            kind: FileTransferKind::Download,
            file_data: None,
            file_id: Some(file_id),
            filename: None,
            local_path: None,
            bucket: "default".to_string(),
            total_bytes: 0,
        }
    }

    /// Set the bucket for this transfer.
    pub fn with_bucket(mut self, bucket: String) -> Self {
        self.bucket = bucket;
        self
    }

    /// Set the local output path for downloads.
    pub fn with_local_path(mut self, local_path: String) -> Self {
        self.local_path = Some(local_path);
        self
    }

    fn download_dedupe_key(&self) -> SdkResult<Option<String>> {
        if self.kind != FileTransferKind::Download {
            return Ok(None);
        }
        let file_id = self
            .file_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| SdkError::invalid_input("download file_id must not be empty"))?;
        let bucket = self.bucket.trim();
        let bucket = if bucket.is_empty() { "default" } else { bucket };
        Ok(Some(format!("download:{bucket}:{file_id}")))
    }

    fn download_dedupe_key_lossy(&self) -> Option<String> {
        self.download_dedupe_key().ok().flatten()
    }
}

/// Public task snapshot returned by queue APIs.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileTransferTask {
    pub task_id: String,
    pub kind: FileTransferKind,
    pub status: FileTransferStatus,
    pub file_id: Option<String>,
    pub filename: Option<String>,
    pub local_path: Option<String>,
    pub bucket: String,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub error_message: Option<String>,
    #[serde(default)]
    pub failure_code: Option<String>,
    #[serde(default)]
    pub dedupe_key: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl FileTransferTask {
    fn from_request(task_id: String, request: &FileTransferRequest) -> Self {
        let now = crate::time::utc_now().timestamp();
        Self {
            task_id,
            kind: request.kind,
            status: FileTransferStatus::Pending,
            file_id: request.file_id.clone(),
            filename: request.filename.clone(),
            local_path: request.local_path.clone(),
            bucket: request.bucket.clone(),
            total_bytes: request.total_bytes,
            transferred_bytes: 0,
            error_message: None,
            failure_code: None,
            dedupe_key: request.download_dedupe_key_lossy(),
            created_at: now,
            updated_at: now,
        }
    }

    fn touch(&mut self) {
        self.updated_at = crate::time::utc_now().timestamp();
    }

    fn restored_for_display(mut self) -> (Self, bool) {
        let original_status = self.status;
        let original_total_bytes = self.total_bytes;
        let original_transferred_bytes = self.transferred_bytes;
        self.total_bytes = self.total_bytes.max(self.transferred_bytes);
        if matches!(
            self.status,
            FileTransferStatus::Pending
                | FileTransferStatus::Running
                | FileTransferStatus::Pausing
                | FileTransferStatus::Cancelling
        ) {
            self.status = FileTransferStatus::Paused;
            self.error_message =
                Some("transfer was restored after SDK restart and is paused".to_string());
            self.touch();
        }
        let changed = self.status != original_status
            || self.total_bytes != original_total_bytes
            || self.transferred_bytes != original_transferred_bytes;
        (self, changed)
    }
}

fn restored_transfer_context_error(task_id: &str) -> SdkError {
    SdkError::file_operation(format!(
        "transfer was restored after SDK restart and cannot continue without request context: {task_id}; enqueue a new transfer to continue"
    ))
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct FileTransferTaskIndex {
    task_ids: Vec<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct UploadPayload {
    size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context: Option<serde_json::Value>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct MultipartTransferSessionIndex {
    task_ids: Vec<String>,
}

#[derive(Debug, Clone)]
struct QueuedTransfer {
    request: FileTransferRequest,
    control: Arc<TransferControl>,
}

#[derive(Debug)]
struct TransferControl {
    task_id: String,
    attempt_id: u64,
    pause_token: CancellationToken,
    cancel_token: CancellationToken,
    interruption: CancellationToken,
}

impl TransferControl {
    fn new(task_id: String, attempt_id: u64) -> Self {
        Self {
            task_id,
            attempt_id,
            pause_token: CancellationToken::new(),
            cancel_token: CancellationToken::new(),
            interruption: CancellationToken::new(),
        }
    }

    /// Pauses the attempt and wakes its in-flight requests.
    fn pause(&self) {
        self.pause_token.cancel();
        self.interruption.cancel();
    }

    /// Cancels the attempt and wakes its in-flight requests.
    fn cancel(&self) {
        self.cancel_token.cancel();
        self.interruption.cancel();
    }
}

#[derive(Debug, Default)]
struct QueueState {
    tasks: HashMap<String, FileTransferTask>,
    requests: HashMap<String, QueuedTransfer>,
    upload_pending: VecDeque<String>,
    download_pending: VecDeque<String>,
    running_uploads: usize,
    running_downloads: usize,
    running_task_ids: HashSet<String>,
    max_uploads: usize,
    max_downloads: usize,
    upload_paused: bool,
    download_paused: bool,
    next_attempt_id: u64,
}

/// Persistent task snapshot store used by the transfer queue.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait FileTransferTaskStore: Send + Sync + 'static {
    async fn save_task(&self, task: FileTransferTask) -> SdkResult<()>;
    async fn load_tasks(&self) -> SdkResult<Vec<FileTransferTask>>;
    async fn delete_task(&self, task_id: &str) -> SdkResult<()>;

    /// Accepts an upload and its original bytes. Snapshot-only stores may opt out of byte storage.
    async fn save_upload(&self, task: FileTransferTask, _bytes: &[u8]) -> SdkResult<()> {
        self.save_task(task).await
    }

    /// Commits source bytes alongside the transport context before making the task visible.
    async fn save_upload_with_context(
        &self,
        _task: FileTransferTask,
        _bytes: &[u8],
        _context: &serde_json::Value,
    ) -> SdkResult<()> {
        Err(crate::SdkError::file_operation(
            "upload context is not supported by this task store",
        ))
    }

    /// Returns an upload's saved bytes, if this store persisted them.
    async fn load_upload_payload(&self, _task_id: &str) -> SdkResult<Option<Vec<u8>>> {
        Ok(None)
    }
}

/// Persistent task snapshot store used by the transfer queue.
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait FileTransferTaskStore: 'static {
    async fn save_task(&self, task: FileTransferTask) -> SdkResult<()>;
    async fn load_tasks(&self) -> SdkResult<Vec<FileTransferTask>>;
    async fn delete_task(&self, task_id: &str) -> SdkResult<()>;

    /// Accepts an upload and its original bytes. Snapshot-only stores may opt out of byte storage.
    async fn save_upload(&self, task: FileTransferTask, _bytes: &[u8]) -> SdkResult<()> {
        self.save_task(task).await
    }

    /// Commits source bytes alongside the transport context before making the task visible.
    async fn save_upload_with_context(
        &self,
        _task: FileTransferTask,
        _bytes: &[u8],
        _context: &serde_json::Value,
    ) -> SdkResult<()> {
        Err(crate::SdkError::file_operation(
            "upload context is not supported by this task store",
        ))
    }

    /// Returns an upload's saved bytes, if this store persisted them.
    async fn load_upload_payload(&self, _task_id: &str) -> SdkResult<Option<Vec<u8>>> {
        Ok(None)
    }
}

/// In-memory task store. Useful for tests and memory-only SDK storage.
#[derive(Debug, Default)]
pub struct MemoryFileTransferTaskStore {
    tasks: Mutex<HashMap<String, FileTransferTask>>,
}

impl MemoryFileTransferTaskStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl FileTransferTaskStore for MemoryFileTransferTaskStore {
    async fn save_task(&self, task: FileTransferTask) -> SdkResult<()> {
        self.tasks.lock().await.insert(task.task_id.clone(), task);
        Ok(())
    }

    async fn load_tasks(&self) -> SdkResult<Vec<FileTransferTask>> {
        Ok(self.tasks.lock().await.values().cloned().collect())
    }

    async fn delete_task(&self, task_id: &str) -> SdkResult<()> {
        self.tasks.lock().await.remove(task_id);
        Ok(())
    }
}

/// Task store backed by the SDK storage session-data namespace.
///
/// This keeps transfer queue snapshots portable across Native and WASM storage
/// backends without requiring each backend to introduce a dedicated table.
pub struct SdkStorageFileTransferTaskStore {
    storage: Arc<dyn crate::storage::SdkStorage>,
    index_updates: Mutex<()>,
    prefix: String,
}

impl SdkStorageFileTransferTaskStore {
    /// Create a file transfer task store scoped by the provided SDK storage app_id.
    pub fn new(storage: Arc<dyn crate::storage::SdkStorage>) -> Self {
        Self::scoped(storage, String::new())
    }

    /// Opens an independent queue in the same physical backend.
    pub(crate) fn scoped(storage: Arc<dyn crate::storage::SdkStorage>, prefix: String) -> Self {
        Self {
            storage,
            index_updates: Mutex::new(()),
            prefix,
        }
    }

    fn task_key(&self, task_id: &str) -> String {
        format!("{}{TRANSFER_TASK_KEY_PREFIX}{task_id}", self.prefix)
    }

    /// Identifies the immutable source manifest for one queued upload.
    fn upload_payload_key(&self, task_id: &str) -> String {
        format!("{}{UPLOAD_PAYLOAD_KEY_PREFIX}{task_id}", self.prefix)
    }

    /// Loads the source manifest under the caller's index lock.
    async fn upload_manifest(&self, task_id: &str) -> SdkResult<Option<UploadPayload>> {
        self.storage
            .load_session_data(&self.upload_payload_key(task_id))
            .await?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(Into::into))
            .transpose()
    }

    /// Reads the source size and validates it against the current address space.
    async fn upload_payload_size(&self, task_id: &str) -> SdkResult<Option<usize>> {
        self.upload_manifest(task_id)
            .await?
            .map(|payload| {
                usize::try_from(payload.size).map_err(|_| {
                    SdkError::file_operation("upload payload size exceeds available address space")
                })
            })
            .transpose()
    }

    /// Reads the currently committed transport metadata for an admitted upload.
    #[cfg(all(feature = "file", feature = "updates"))]
    pub(crate) async fn load_upload_context(&self, task_id: &str) -> SdkResult<serde_json::Value> {
        let _index = self.index_updates.lock().await;
        self.upload_manifest(task_id)
            .await?
            .and_then(|manifest| manifest.context)
            .ok_or_else(|| restored_transfer_context_error(task_id))
    }

    /// Saves a transport checkpoint while retaining the original file chunks.
    #[cfg(all(feature = "file", feature = "updates"))]
    pub(crate) async fn store_upload_context(
        &self,
        task_id: &str,
        context: serde_json::Value,
    ) -> SdkResult<()> {
        let _index = self.index_updates.lock().await;
        let mut manifest = self
            .upload_manifest(task_id)
            .await?
            .ok_or_else(|| restored_transfer_context_error(task_id))?;
        manifest.context = Some(context);
        self.storage
            .store_session_data(
                &self.upload_payload_key(task_id),
                &serde_json::to_vec(&manifest)?,
            )
            .await
    }

    /// Removes source chunks while keeping their manifest available for cleanup retries.
    async fn delete_upload_payload(&self, task_id: &str) -> SdkResult<()> {
        let Some(size) = self.upload_payload_size(task_id).await? else {
            return Ok(());
        };
        let key = self.upload_payload_key(task_id);
        let count = size.div_ceil(UPLOAD_PAYLOAD_CHUNK_SIZE);
        for index in 0..count {
            self.storage
                .delete_session_data(&format!("{key}:{index}"))
                .await?;
            Self::yield_between_upload_chunks(index + 1 < count).await;
        }
        self.storage.delete_session_data(&key).await?;
        Ok(())
    }

    /// Lets browser callbacks run between persisted upload chunks.
    async fn yield_between_upload_chunks(more: bool) {
        #[cfg(not(target_arch = "wasm32"))]
        let _ = more;
        #[cfg(target_arch = "wasm32")]
        if more {
            crate::time::sleep(std::time::Duration::ZERO).await;
        }
    }

    async fn load_index(&self) -> SdkResult<BTreeSet<String>> {
        let Some(bytes) = self
            .storage
            .load_session_data(&format!("{}{TRANSFER_TASK_INDEX_KEY}", self.prefix))
            .await?
        else {
            return Ok(BTreeSet::new());
        };
        let index: FileTransferTaskIndex = serde_json::from_slice(&bytes)?;
        Ok(index.task_ids.into_iter().collect())
    }

    async fn save_index(&self, task_ids: BTreeSet<String>) -> SdkResult<()> {
        let index = FileTransferTaskIndex {
            task_ids: task_ids.into_iter().collect(),
        };
        let bytes = serde_json::to_vec(&index)?;
        self.storage
            .store_session_data(&format!("{}{TRANSFER_TASK_INDEX_KEY}", self.prefix), &bytes)
            .await?;
        Ok(())
    }

    /// Records the task ID before writing its data so interrupted staging can be reclaimed.
    async fn index_task(&self, task_id: &str) -> SdkResult<()> {
        let mut index = self.load_index().await?;
        if index.insert(task_id.to_owned()) {
            self.save_index(index).await?;
        }
        Ok(())
    }

    /// Stages the manifest and source chunks before publishing the task snapshot.
    async fn stage_upload(
        &self,
        task: FileTransferTask,
        bytes: &[u8],
        context: Option<serde_json::Value>,
    ) -> SdkResult<()> {
        if task.kind != FileTransferKind::Upload {
            return Err(SdkError::invalid_input(
                "payload storage requires an upload task",
            ));
        }
        let task_bytes = serde_json::to_vec(&task)?;
        let _index = self.index_updates.lock().await;
        let task_key = self.task_key(&task.task_id);
        if self.storage.load_session_data(&task_key).await?.is_some() {
            return Err(SdkError::file_operation(
                "upload task already has a saved snapshot",
            ));
        }
        // Repair any previous staging attempt with this ID before trying again.
        self.delete_upload_payload(&task.task_id).await?;
        self.index_task(&task.task_id).await?;
        let key = self.upload_payload_key(&task.task_id);
        let manifest = serde_json::to_vec(&UploadPayload {
            size: bytes.len() as u64,
            context,
        })?;
        self.storage.store_session_data(&key, &manifest).await?;
        let count = bytes.len().div_ceil(UPLOAD_PAYLOAD_CHUNK_SIZE);
        for (index, chunk) in bytes.chunks(UPLOAD_PAYLOAD_CHUNK_SIZE).enumerate() {
            self.storage
                .store_session_data(&format!("{key}:{index}"), chunk)
                .await?;
            Self::yield_between_upload_chunks(index + 1 < count).await;
        }
        self.storage
            .store_session_data(&task_key, &task_bytes)
            .await?;
        Ok(())
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl FileTransferTaskStore for SdkStorageFileTransferTaskStore {
    async fn save_task(&self, task: FileTransferTask) -> SdkResult<()> {
        let task_bytes = serde_json::to_vec(&task)?;
        let _index = self.index_updates.lock().await;
        self.index_task(&task.task_id).await?;
        self.storage
            .store_session_data(&self.task_key(&task.task_id), &task_bytes)
            .await?;
        if task.kind == FileTransferKind::Upload && task.status == FileTransferStatus::Completed {
            self.delete_upload_payload(&task.task_id).await?;
        }
        Ok(())
    }

    async fn save_upload(&self, task: FileTransferTask, bytes: &[u8]) -> SdkResult<()> {
        self.stage_upload(task, bytes, None).await
    }

    async fn save_upload_with_context(
        &self,
        task: FileTransferTask,
        bytes: &[u8],
        context: &serde_json::Value,
    ) -> SdkResult<()> {
        self.stage_upload(task, bytes, Some(context.clone())).await
    }

    async fn load_upload_payload(&self, task_id: &str) -> SdkResult<Option<Vec<u8>>> {
        let _index = self.index_updates.lock().await;
        let Some(size) = self.upload_payload_size(task_id).await? else {
            return Ok(None);
        };
        let key = self.upload_payload_key(task_id);
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|error| {
            SdkError::file_operation(format!("allocate restored upload payload: {error}"))
        })?;
        let count = size.div_ceil(UPLOAD_PAYLOAD_CHUNK_SIZE);
        for index in 0..count {
            let chunk = self
                .storage
                .load_session_data(&format!("{key}:{index}"))
                .await?
                .ok_or_else(|| {
                    SdkError::file_operation("restored upload payload is missing a chunk")
                })?;
            if chunk.len() != (size - bytes.len()).min(UPLOAD_PAYLOAD_CHUNK_SIZE) {
                return Err(SdkError::file_operation(
                    "restored upload payload has an invalid chunk length",
                ));
            }
            bytes.extend_from_slice(&chunk);
            Self::yield_between_upload_chunks(index + 1 < count).await;
        }
        Ok(Some(bytes))
    }

    async fn load_tasks(&self) -> SdkResult<Vec<FileTransferTask>> {
        let _index = self.index_updates.lock().await;
        let mut tasks = Vec::new();
        let mut valid_task_ids = BTreeSet::new();
        for task_id in self.load_index().await? {
            if let Some(bytes) = self
                .storage
                .load_session_data(&self.task_key(&task_id))
                .await?
            {
                let task: FileTransferTask = serde_json::from_slice(&bytes)?;
                if task.kind == FileTransferKind::Upload
                    && task.status == FileTransferStatus::Completed
                {
                    self.delete_upload_payload(&task_id).await?;
                }
                valid_task_ids.insert(task.task_id.clone());
                tasks.push(task);
            } else {
                self.delete_upload_payload(&task_id).await?;
            }
        }
        self.save_index(valid_task_ids).await?;
        Ok(tasks)
    }

    async fn delete_task(&self, task_id: &str) -> SdkResult<()> {
        let _index = self.index_updates.lock().await;
        self.storage
            .delete_session_data(&self.task_key(task_id))
            .await?;
        self.delete_upload_payload(task_id).await?;
        let mut index = self.load_index().await?;
        index.remove(task_id);
        self.save_index(index).await
    }
}

/// Persistent store for resumable multipart transfer sessions.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait FileMultipartTransferStateStore: Send + Sync + 'static {
    async fn save_session(&self, session: MultipartTransferSession) -> SdkResult<()>;
    async fn load_session(&self, task_id: &str) -> SdkResult<Option<MultipartTransferSession>>;
    async fn load_sessions(&self) -> SdkResult<Vec<MultipartTransferSession>>;
    async fn delete_session(&self, task_id: &str) -> SdkResult<()>;
}

/// Persistent store for resumable multipart transfer sessions.
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait FileMultipartTransferStateStore: 'static {
    async fn save_session(&self, session: MultipartTransferSession) -> SdkResult<()>;
    async fn load_session(&self, task_id: &str) -> SdkResult<Option<MultipartTransferSession>>;
    async fn load_sessions(&self) -> SdkResult<Vec<MultipartTransferSession>>;
    async fn delete_session(&self, task_id: &str) -> SdkResult<()>;
}

/// In-memory multipart state store for tests and memory-only SDK storage.
#[derive(Debug, Default)]
pub struct MemoryFileMultipartTransferStateStore {
    sessions: Mutex<HashMap<String, MultipartTransferSession>>,
}

impl MemoryFileMultipartTransferStateStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl FileMultipartTransferStateStore for MemoryFileMultipartTransferStateStore {
    async fn save_session(&self, session: MultipartTransferSession) -> SdkResult<()> {
        self.sessions
            .lock()
            .await
            .insert(session.task_id.clone(), session);
        Ok(())
    }

    async fn load_session(&self, task_id: &str) -> SdkResult<Option<MultipartTransferSession>> {
        Ok(self.sessions.lock().await.get(task_id).cloned())
    }

    async fn load_sessions(&self) -> SdkResult<Vec<MultipartTransferSession>> {
        Ok(self.sessions.lock().await.values().cloned().collect())
    }

    async fn delete_session(&self, task_id: &str) -> SdkResult<()> {
        self.sessions.lock().await.remove(task_id);
        Ok(())
    }
}

/// Multipart state store backed by SDK session-data storage.
pub struct SdkStorageFileMultipartTransferStateStore {
    storage: Arc<dyn crate::storage::SdkStorage>,
    index_updates: Mutex<()>,
}

impl SdkStorageFileMultipartTransferStateStore {
    /// Create a multipart state store scoped by the provided SDK storage app_id.
    pub fn new(storage: Arc<dyn crate::storage::SdkStorage>) -> Self {
        Self {
            storage,
            index_updates: Mutex::new(()),
        }
    }

    fn session_key(task_id: &str) -> String {
        format!("{MULTIPART_TRANSFER_SESSION_KEY_PREFIX}{task_id}")
    }

    async fn load_index(&self) -> SdkResult<BTreeSet<String>> {
        let Some(bytes) = self
            .storage
            .load_session_data(MULTIPART_TRANSFER_SESSION_INDEX_KEY)
            .await?
        else {
            return Ok(BTreeSet::new());
        };
        let index: MultipartTransferSessionIndex = serde_json::from_slice(&bytes)?;
        Ok(index.task_ids.into_iter().collect())
    }

    async fn save_index(&self, task_ids: BTreeSet<String>) -> SdkResult<()> {
        let index = MultipartTransferSessionIndex {
            task_ids: task_ids.into_iter().collect(),
        };
        let bytes = serde_json::to_vec(&index)?;
        self.storage
            .store_session_data(MULTIPART_TRANSFER_SESSION_INDEX_KEY, &bytes)
            .await?;
        Ok(())
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl FileMultipartTransferStateStore for SdkStorageFileMultipartTransferStateStore {
    async fn save_session(&self, session: MultipartTransferSession) -> SdkResult<()> {
        let session_bytes = serde_json::to_vec(&session)?;
        let _index = self.index_updates.lock().await;
        let mut index = self.load_index().await?;
        if index.insert(session.task_id.clone()) {
            // Recovery can remove an index entry for a session that was never written.
            self.save_index(index).await?;
        }
        self.storage
            .store_session_data(&Self::session_key(&session.task_id), &session_bytes)
            .await?;
        Ok(())
    }

    async fn load_session(&self, task_id: &str) -> SdkResult<Option<MultipartTransferSession>> {
        let Some(bytes) = self
            .storage
            .load_session_data(&Self::session_key(task_id))
            .await?
        else {
            return Ok(None);
        };
        let session = serde_json::from_slice(&bytes)?;
        Ok(Some(session))
    }

    async fn load_sessions(&self) -> SdkResult<Vec<MultipartTransferSession>> {
        let _index = self.index_updates.lock().await;
        let mut sessions = Vec::new();
        let mut valid_task_ids = BTreeSet::new();
        for task_id in self.load_index().await? {
            if let Some(session) = self.load_session(&task_id).await? {
                valid_task_ids.insert(session.task_id.clone());
                sessions.push(session);
            }
        }
        self.save_index(valid_task_ids).await?;
        Ok(sessions)
    }

    async fn delete_session(&self, task_id: &str) -> SdkResult<()> {
        let _index = self.index_updates.lock().await;
        self.storage
            .delete_session_data(&Self::session_key(task_id))
            .await?;
        let mut index = self.load_index().await?;
        index.remove(task_id);
        self.save_index(index).await
    }
}

/// Execution context passed to the concrete transfer implementation.
#[derive(Clone)]
pub struct TransferExecutionContext {
    task_id: String,
    attempt_id: u64,
    queue: FileTransferQueue,
    pause_token: CancellationToken,
    cancel_token: CancellationToken,
    interruption: CancellationToken,
}

impl TransferExecutionContext {
    fn new(queue: FileTransferQueue, control: Arc<TransferControl>) -> Self {
        Self {
            task_id: control.task_id.clone(),
            attempt_id: control.attempt_id,
            queue,
            pause_token: control.pause_token.clone(),
            cancel_token: control.cancel_token.clone(),
            interruption: control.interruption.clone(),
        }
    }

    /// Return this transfer task id.
    pub fn task_id(&self) -> &str {
        &self.task_id
    }

    /// Persist progress for this transfer.
    pub async fn update_progress(&self, transferred: u64, total: u64) {
        self.queue
            .update_task_progress(&self.task_id, self.attempt_id, transferred, total)
            .await;
    }

    /// Fail fast when a pause or cancel command has interrupted the current request.
    pub async fn check_control(&self) -> SdkResult<()> {
        if self.cancel_token.is_cancelled() {
            return Err(crate::SdkError::operation_cancelled());
        }
        if self.pause_token.is_cancelled() {
            return Err(crate::SdkError::operation_cancelled());
        }
        Ok(())
    }

    /// True when the task was explicitly cancelled instead of paused.
    pub fn is_cancelled(&self) -> bool {
        self.cancel_token.is_cancelled()
    }

    /// True when the task was paused.
    pub fn is_paused(&self) -> bool {
        self.pause_token.is_cancelled()
    }

    /// Independent subscription to the attempt's pause or cancellation signal.
    pub fn interruption_token(&self) -> CancellationToken {
        self.interruption.child_token()
    }
}

/// Concrete file transfer implementation used by the queue workers.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait(?Send)]
pub trait FileTransferExecutor: Send + Sync + 'static {
    async fn execute_upload(
        &self,
        request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>>;
    async fn execute_download(
        &self,
        request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>>;
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait FileTransferExecutor: 'static {
    async fn execute_upload(
        &self,
        request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>>;
    async fn execute_download(
        &self,
        request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>>;
}

/// SDK-level file transfer queue.
#[derive(Clone)]
pub struct FileTransferQueue {
    inner: Arc<FileTransferQueueInner>,
}

struct FileTransferQueueInner {
    state: Mutex<QueueState>,
    notify: Notify,
    executor: Arc<dyn FileTransferExecutor>,
    task_store: Arc<dyn FileTransferTaskStore>,
    closing: CancellationToken,
    force_stop: CancellationToken,
    background: TaskTracker,
    #[cfg(not(target_arch = "wasm32"))]
    worker_pool: std::sync::Mutex<Option<LocalPoolHandle>>,
}

impl std::fmt::Debug for FileTransferQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileTransferQueue").finish_non_exhaustive()
    }
}

impl FileTransferQueue {
    /// Create a transfer queue with file-level concurrency limits.
    pub fn new(
        executor: Arc<dyn FileTransferExecutor>,
        max_concurrent_uploads: usize,
        max_concurrent_downloads: usize,
    ) -> Self {
        Self::new_with_task_store(
            executor,
            max_concurrent_uploads,
            max_concurrent_downloads,
            Arc::new(MemoryFileTransferTaskStore::new()),
        )
    }

    /// Create a transfer queue with an explicit task snapshot store.
    pub fn new_with_task_store(
        executor: Arc<dyn FileTransferExecutor>,
        max_concurrent_uploads: usize,
        max_concurrent_downloads: usize,
        task_store: Arc<dyn FileTransferTaskStore>,
    ) -> Self {
        Self::new_with_task_store_and_restored_tasks(
            executor,
            max_concurrent_uploads,
            max_concurrent_downloads,
            task_store,
            Vec::new(),
        )
    }

    /// Create a transfer queue with task snapshots restored for listing/history.
    pub fn new_with_task_store_and_restored_tasks(
        executor: Arc<dyn FileTransferExecutor>,
        max_concurrent_uploads: usize,
        max_concurrent_downloads: usize,
        task_store: Arc<dyn FileTransferTaskStore>,
        restored_tasks: Vec<FileTransferTask>,
    ) -> Self {
        let (restored_tasks, changed_restored_tasks): (Vec<_>, Vec<_>) = restored_tasks
            .into_iter()
            .map(FileTransferTask::restored_for_display)
            .fold((Vec::new(), Vec::new()), |mut acc, (task, changed)| {
                if changed {
                    acc.1.push(task.task_id.clone());
                }
                acc.0.push(task);
                acc
            });
        let restored_tasks = restored_tasks
            .into_iter()
            .map(|task| (task.task_id.clone(), task))
            .collect::<HashMap<_, _>>();
        let queue = Self {
            inner: Arc::new(FileTransferQueueInner {
                state: Mutex::new(QueueState {
                    tasks: restored_tasks,
                    max_uploads: max_concurrent_uploads.max(1),
                    max_downloads: max_concurrent_downloads.max(1),
                    ..QueueState::default()
                }),
                notify: Notify::new(),
                executor,
                task_store,
                closing: CancellationToken::new(),
                force_stop: CancellationToken::new(),
                background: TaskTracker::new(),
                #[cfg(not(target_arch = "wasm32"))]
                worker_pool: std::sync::Mutex::new(None),
            }),
        };
        queue.persist_restored_task_snapshots(changed_restored_tasks);
        queue.spawn_scheduler(FileTransferKind::Upload);
        queue.spawn_scheduler(FileTransferKind::Download);
        queue
    }

    /// Writes normalized restored state through the live queue so it cannot overwrite newer state.
    fn persist_restored_task_snapshots(&self, restored_tasks: Vec<String>) {
        if restored_tasks.is_empty() {
            return;
        }
        let queue = self.clone();
        let persist = self.inner.background.track_future(async move {
            for task_id in restored_tasks {
                queue.persist_task_snapshot(&task_id).await;
            }
        });
        #[cfg(not(target_arch = "wasm32"))]
        tokio::spawn(persist);
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(persist);
    }

    /// Enqueue an upload task.
    pub async fn enqueue_upload(
        &self,
        request: FileTransferRequest,
    ) -> SdkResult<FileTransferTask> {
        if request.kind != FileTransferKind::Upload {
            return Err(SdkError::invalid_input("request kind must be upload"));
        }
        self.enqueue(request, None).await
    }

    /// Admits an upload and transport metadata in the same durable task snapshot.
    #[cfg(all(feature = "file", feature = "updates"))]
    pub(crate) async fn enqueue_upload_with_context(
        &self,
        request: FileTransferRequest,
        context: &serde_json::Value,
    ) -> SdkResult<FileTransferTask> {
        if request.kind != FileTransferKind::Upload || request.file_data.is_none() {
            return Err(SdkError::invalid_input(
                "upload context requires source bytes",
            ));
        }
        self.enqueue(request, Some(context)).await
    }

    /// Enqueue a download task.
    pub async fn enqueue_download(
        &self,
        request: FileTransferRequest,
    ) -> SdkResult<FileTransferTask> {
        if request.kind != FileTransferKind::Download {
            return Err(SdkError::invalid_input("request kind must be download"));
        }
        self.enqueue(request, None).await
    }

    async fn enqueue(
        &self,
        request: FileTransferRequest,
        context: Option<&serde_json::Value>,
    ) -> SdkResult<FileTransferTask> {
        self.ensure_open()?;
        let dedupe_key = request.download_dedupe_key()?;
        let mut state = self.inner.state.lock().await;
        self.ensure_open()?;
        if let Some(dedupe_key) = dedupe_key.as_deref() {
            if let Some(existing) = Self::find_existing_download_task(&state, dedupe_key) {
                return Ok(existing);
            }
        }
        Self::require_upload_slot(&state, request.kind)?;
        let task_id = uuid::Uuid::new_v4().to_string();
        let task = FileTransferTask::from_request(task_id.clone(), &request);
        match (request.kind, request.file_data.as_deref(), context) {
            (FileTransferKind::Upload, Some(bytes), Some(context)) => {
                self.inner
                    .task_store
                    .save_upload_with_context(task.clone(), bytes, context)
                    .await?;
            }
            (FileTransferKind::Upload, Some(bytes), None) => {
                self.inner
                    .task_store
                    .save_upload(task.clone(), bytes)
                    .await?;
            }
            _ => self.inner.task_store.save_task(task.clone()).await?,
        }
        let attempt_id = Self::allocate_attempt_id(&mut state);
        let control = Arc::new(TransferControl::new(task_id.clone(), attempt_id));
        let kind = request.kind;
        let queued = QueuedTransfer { request, control };
        state.tasks.insert(task_id.clone(), task.clone());
        state.requests.insert(task_id.clone(), queued);
        match kind {
            FileTransferKind::Upload => state.upload_pending.push_back(task_id),
            FileTransferKind::Download => state.download_pending.push_back(task_id),
        }
        drop(state);
        self.inner.notify.notify_waiters();
        Ok(task)
    }

    /// Pause a single transfer task.
    pub async fn pause_task(&self, task_id: &str) -> SdkResult<()> {
        self.ensure_open()?;
        let changed = {
            let mut state = self.inner.state.lock().await;
            self.ensure_open()?;
            let mut pending_remove_kind = None;
            let mut changed = None;
            let status = state
                .tasks
                .get(task_id)
                .map(|task| task.status)
                .ok_or_else(|| {
                    SdkError::file_operation(format!("transfer task not found: {task_id}"))
                })?;
            let queued = if status == FileTransferStatus::Running {
                Some(state.requests.get(task_id).cloned().ok_or_else(|| {
                    SdkError::file_operation(format!("transfer task not found: {task_id}"))
                })?)
            } else {
                None
            };
            if let Some(task) = state.tasks.get_mut(task_id) {
                match status {
                    FileTransferStatus::Pending => {
                        pending_remove_kind = Some(task.kind);
                        task.status = FileTransferStatus::Paused;
                        task.touch();
                        changed = Some(task.clone());
                    }
                    FileTransferStatus::Running => {
                        task.status = FileTransferStatus::Pausing;
                        task.touch();
                        if let Some(queued) = queued {
                            queued.control.pause();
                        }
                        changed = Some(task.clone());
                    }
                    FileTransferStatus::Paused | FileTransferStatus::Pausing => {}
                    FileTransferStatus::Completed
                    | FileTransferStatus::Cancelled
                    | FileTransferStatus::Cancelling
                    | FileTransferStatus::Failed => {}
                }
            }
            if let Some(kind) = pending_remove_kind {
                Self::remove_pending(&mut state, kind, task_id);
            }
            changed
        };
        if let Some(task) = changed {
            self.persist_task_snapshot(&task.task_id).await;
        }
        Ok(())
    }

    /// Reuses the in-memory request or reconstructs an upload from its persisted source.
    async fn request_for_task(
        &self,
        state: &QueueState,
        task: &FileTransferTask,
    ) -> SdkResult<FileTransferRequest> {
        if let Some(queued) = state.requests.get(&task.task_id) {
            return Ok(queued.request.clone());
        }
        let (FileTransferKind::Upload, Some(filename)) = (task.kind, task.filename.as_ref()) else {
            return Err(restored_transfer_context_error(&task.task_id));
        };
        let bytes = self
            .inner
            .task_store
            .load_upload_payload(&task.task_id)
            .await?
            .ok_or_else(|| restored_transfer_context_error(&task.task_id))?;
        let mut request = FileTransferRequest::upload_bytes(bytes, filename.clone())
            .with_bucket(task.bucket.clone());
        request.file_id = task.file_id.clone();
        request.local_path = task.local_path.clone();
        Ok(request)
    }

    /// Resume a paused transfer task.
    pub async fn resume_task(&self, task_id: &str) -> SdkResult<()> {
        self.ensure_open()?;
        let changed = {
            let mut state = self.inner.state.lock().await;
            self.ensure_open()?;
            let task = state.tasks.get(task_id).ok_or_else(|| {
                SdkError::file_operation(format!("transfer task not found: {task_id}"))
            })?;
            let request = if matches!(
                task.status,
                FileTransferStatus::Paused | FileTransferStatus::Pausing
            ) {
                Some(self.request_for_task(&state, task).await?)
            } else {
                None
            };
            let mut changed = None;
            if let Some(task) = state.tasks.get_mut(task_id) {
                if let Some(request) = request {
                    let kind = request.kind;
                    task.status = FileTransferStatus::Pending;
                    task.transferred_bytes = 0;
                    task.total_bytes = request.total_bytes;
                    task.file_id = request.file_id.clone();
                    task.local_path = request.local_path.clone();
                    task.error_message = None;
                    task.touch();
                    changed = Some(task.clone());
                    let attempt_id = Self::allocate_attempt_id(&mut state);
                    let new_control =
                        Arc::new(TransferControl::new(task_id.to_string(), attempt_id));
                    state.requests.insert(
                        task_id.to_string(),
                        QueuedTransfer {
                            request,
                            control: new_control,
                        },
                    );
                    Self::push_pending(&mut state, kind, task_id.to_string());
                }
            }
            changed
        };
        if let Some(task) = changed {
            self.persist_task_snapshot(&task.task_id).await;
        }
        self.inner.notify.notify_waiters();
        Ok(())
    }

    /// Reattaches trusted cached bytes to a restored upload without creating a new queue entry.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) async fn resume_cached_upload(
        &self,
        task_id: &str,
        bytes: &[u8],
        filename: &str,
    ) -> SdkResult<Option<FileTransferTask>> {
        self.ensure_open()?;
        let mut state = self.inner.state.lock().await;
        self.ensure_open()?;
        let Some(mut task) = state.tasks.get(task_id).cloned() else {
            return Ok(None);
        };
        if task.kind != FileTransferKind::Upload {
            return Err(SdkError::invalid_input(
                "cached upload refers to a different transfer kind",
            ));
        }
        if matches!(
            task.status,
            FileTransferStatus::Pending | FileTransferStatus::Running
        ) {
            return Ok(Some(task));
        }
        if !matches!(
            task.status,
            FileTransferStatus::Paused | FileTransferStatus::Pausing
        ) {
            return Ok(None);
        }
        if task.total_bytes != bytes.len() as u64 {
            return Err(SdkError::file_operation("cached upload length changed"));
        }
        if state.requests.contains_key(task_id) {
            drop(state);
            self.resume_task(task_id).await?;
            return self.get_task(task_id).await.map(Some);
        }
        let request = FileTransferRequest::upload_bytes(bytes.to_vec(), filename.to_owned());
        task.status = FileTransferStatus::Pending;
        task.error_message = None;
        task.failure_code = None;
        task.touch();
        self.inner.task_store.save_task(task.clone()).await?;

        let attempt_id = Self::allocate_attempt_id(&mut state);
        state.requests.insert(
            task_id.to_owned(),
            QueuedTransfer {
                request,
                control: Arc::new(TransferControl::new(task_id.to_owned(), attempt_id)),
            },
        );
        state.tasks.insert(task_id.to_owned(), task.clone());
        Self::push_pending(&mut state, FileTransferKind::Upload, task_id.to_owned());
        drop(state);
        self.inner.notify.notify_waiters();
        tracing::debug!(task_id, "restored cached upload request");
        Ok(Some(task))
    }

    /// Cancel a transfer task.
    pub async fn cancel_task(&self, task_id: &str) -> SdkResult<()> {
        self.ensure_open()?;
        let mut state = self.inner.state.lock().await;
        self.ensure_open()?;
        let mut task = state.tasks.get(task_id).cloned().ok_or_else(|| {
            SdkError::file_operation(format!("transfer task not found: {task_id}"))
        })?;
        let control = match task.status {
            FileTransferStatus::Pending | FileTransferStatus::Paused => {
                task.status = FileTransferStatus::Cancelled;
                None
            }
            FileTransferStatus::Running | FileTransferStatus::Pausing => {
                task.status = FileTransferStatus::Cancelling;
                Some(
                    state
                        .requests
                        .get(task_id)
                        .ok_or_else(|| {
                            SdkError::file_operation(format!("transfer task not found: {task_id}"))
                        })?
                        .control
                        .clone(),
                )
            }
            _ => return Ok(()),
        };
        task.touch();
        if let Some(control) = control {
            control.cancel();
            state.tasks.insert(task_id.to_string(), task);
            drop(state);
            self.persist_task_snapshot(task_id).await;
        } else {
            self.inner.task_store.save_task(task.clone()).await?;
            Self::remove_pending(&mut state, task.kind, task_id);
            state.tasks.insert(task_id.to_string(), task);
        }
        Ok(())
    }

    /// Retry a failed or cancelled task.
    pub async fn retry_task(&self, task_id: &str) -> SdkResult<()> {
        self.ensure_open()?;
        let mut state = self.inner.state.lock().await;
        self.ensure_open()?;
        let mut task = state.tasks.get(task_id).cloned().ok_or_else(|| {
            SdkError::file_operation(format!("transfer task not found: {task_id}"))
        })?;
        if Self::is_not_found_download(&task) {
            return Err(SdkError::not_found(format!(
                "download file is known missing and cannot be retried: {task_id}"
            )));
        }
        if !matches!(
            task.status,
            FileTransferStatus::Failed | FileTransferStatus::Cancelled
        ) {
            return Ok(());
        }
        let request = self.request_for_task(&state, &task).await?;
        let kind = request.kind;
        Self::require_upload_slot(&state, kind)?;
        task.status = FileTransferStatus::Pending;
        task.transferred_bytes = 0;
        task.total_bytes = request.total_bytes;
        task.file_id = request.file_id.clone();
        task.local_path = request.local_path.clone();
        task.error_message = None;
        task.failure_code = None;
        task.touch();
        self.inner.task_store.save_task(task.clone()).await?;

        state.tasks.insert(task_id.to_string(), task);
        let attempt_id = Self::allocate_attempt_id(&mut state);
        state.requests.insert(
            task_id.to_string(),
            QueuedTransfer {
                request,
                control: Arc::new(TransferControl::new(task_id.to_string(), attempt_id)),
            },
        );
        Self::push_pending(&mut state, kind, task_id.to_string());
        drop(state);
        self.inner.notify.notify_waiters();
        Ok(())
    }

    /// Remove a non-running transfer task and release its retained request context.
    ///
    /// Running or interrupting tasks must first reach a terminal/paused state so
    /// their worker cannot later write back into a deleted snapshot.
    pub async fn remove_task(&self, task_id: &str) -> SdkResult<()> {
        self.ensure_open()?;
        {
            let mut state = self.inner.state.lock().await;
            self.ensure_open()?;
            let status = state
                .tasks
                .get(task_id)
                .map(|task| task.status)
                .ok_or_else(|| {
                    SdkError::file_operation(format!("transfer task not found: {task_id}"))
                })?;
            if matches!(
                status,
                FileTransferStatus::Running
                    | FileTransferStatus::Pausing
                    | FileTransferStatus::Cancelling
            ) {
                return Err(SdkError::file_operation(format!(
                    "transfer task is still active and cannot be removed: {task_id}"
                )));
            }
            let kind = state
                .tasks
                .get(task_id)
                .map(|task| task.kind)
                .expect("task exists after status lookup");
            self.inner.task_store.delete_task(task_id).await?;
            Self::remove_pending(&mut state, kind, task_id);
            state.requests.remove(task_id);
            state.tasks.remove(task_id);
            state.running_task_ids.remove(task_id);
        }
        self.inner.notify.notify_waiters();
        Ok(())
    }

    /// Pause all upload tasks and prevent new upload workers from starting.
    pub async fn pause_all_uploads(&self) -> SdkResult<()> {
        self.pause_all(FileTransferKind::Upload).await
    }

    /// Resume all upload tasks.
    pub async fn resume_all_uploads(&self) -> SdkResult<()> {
        self.resume_all(FileTransferKind::Upload).await
    }

    /// Pause all download tasks and prevent new download workers from starting.
    pub async fn pause_all_downloads(&self) -> SdkResult<()> {
        self.pause_all(FileTransferKind::Download).await
    }

    /// Resume all download tasks.
    pub async fn resume_all_downloads(&self) -> SdkResult<()> {
        self.resume_all(FileTransferKind::Download).await
    }

    async fn pause_all(&self, kind: FileTransferKind) -> SdkResult<()> {
        self.ensure_open()?;
        let task_ids = {
            let mut state = self.inner.state.lock().await;
            match kind {
                FileTransferKind::Upload => state.upload_paused = true,
                FileTransferKind::Download => state.download_paused = true,
            }
            state
                .tasks
                .values()
                .filter(|task| task.kind == kind)
                .map(|task| task.task_id.clone())
                .collect::<Vec<_>>()
        };
        let mut errors = Vec::new();
        for task_id in task_ids {
            if let Err(err) = self.pause_task(&task_id).await {
                errors.push(format!("{task_id}: {err}"));
            }
        }
        if !errors.is_empty() {
            return Err(SdkError::file_operation(format!(
                "failed to pause some transfer tasks: {}",
                errors.join("; ")
            )));
        }
        Ok(())
    }

    async fn resume_all(&self, kind: FileTransferKind) -> SdkResult<()> {
        self.ensure_open()?;
        let task_ids = {
            let mut state = self.inner.state.lock().await;
            match kind {
                FileTransferKind::Upload => state.upload_paused = false,
                FileTransferKind::Download => state.download_paused = false,
            }
            state
                .tasks
                .values()
                .filter(|task| {
                    task.kind == kind
                        && matches!(
                            task.status,
                            FileTransferStatus::Paused | FileTransferStatus::Pausing
                        )
                })
                .map(|task| task.task_id.clone())
                .collect::<Vec<_>>()
        };
        let mut errors = Vec::new();
        for task_id in task_ids {
            if let Err(err) = self.resume_task(&task_id).await {
                errors.push(format!("{task_id}: {err}"));
            }
        }
        self.inner.notify.notify_waiters();
        if !errors.is_empty() {
            return Err(SdkError::file_operation(format!(
                "failed to resume some transfer tasks: {}",
                errors.join("; ")
            )));
        }
        Ok(())
    }

    /// Return a task snapshot.
    pub async fn get_task(&self, task_id: &str) -> SdkResult<FileTransferTask> {
        let state = self.inner.state.lock().await;
        state
            .tasks
            .get(task_id)
            .cloned()
            .ok_or_else(|| SdkError::file_operation(format!("transfer task not found: {task_id}")))
    }

    /// Return all tasks filtered by kind and status.
    pub async fn list_tasks(
        &self,
        kind: Option<FileTransferKind>,
        status: Option<FileTransferStatus>,
    ) -> Vec<FileTransferTask> {
        let state = self.inner.state.lock().await;
        let mut tasks = state
            .tasks
            .values()
            .filter(|task| kind.map_or(true, |k| task.kind == k))
            .filter(|task| status.map_or(true, |s| task.status == s))
            .cloned()
            .collect::<Vec<_>>();
        tasks.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.task_id.cmp(&right.task_id))
        });
        tasks
    }

    /// Set upload file-level concurrency.
    pub async fn set_upload_concurrency(&self, limit: usize) {
        let mut state = self.inner.state.lock().await;
        state.max_uploads = limit.max(1);
        drop(state);
        self.inner.notify.notify_waiters();
    }

    /// Set download file-level concurrency.
    pub async fn set_download_concurrency(&self, limit: usize) {
        let mut state = self.inner.state.lock().await;
        state.max_downloads = limit.max(1);
        drop(state);
        self.inner.notify.notify_waiters();
    }

    async fn update_task_progress(
        &self,
        task_id: &str,
        attempt_id: u64,
        transferred: u64,
        total: u64,
    ) {
        let changed = {
            let mut state = self.inner.state.lock().await;
            let is_current_attempt = state
                .requests
                .get(task_id)
                .map_or(false, |queued| queued.control.attempt_id == attempt_id);
            if is_current_attempt {
                if let Some(task) = state.tasks.get_mut(task_id) {
                    if task.status == FileTransferStatus::Running {
                        if transferred >= task.transferred_bytes {
                            task.transferred_bytes = transferred;
                            task.total_bytes = task.total_bytes.max(total).max(transferred);
                            task.touch();
                            Some(task.clone())
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some(task) = changed {
            self.persist_task_snapshot(&task.task_id).await;
        }
    }

    /// Rejects commands that could schedule work or overwrite snapshots on a closed queue.
    pub(crate) fn ensure_open(&self) -> SdkResult<()> {
        if self.inner.closing.is_cancelled() {
            return Err(crate::SdkError::operation_cancelled());
        }
        Ok(())
    }

    /// Lets resource workers stop together with their transfer queue.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn shutdown_signal(&self) -> CancellationToken {
        self.inner.closing.child_token()
    }

    /// Schedules a resource worker on the same executor as its child transfers.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn spawn_resource_worker<F, Fut>(&self, create_task: F)
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + 'static,
    {
        let activity = self.inner.background.token();
        if self.ensure_open().is_ok() {
            self.spawn_native_worker(move || async move {
                let _activity = activity;
                create_task().await;
            });
        }
    }

    /// Polls local transport futures on the queue's lazily started worker.
    #[cfg(not(target_arch = "wasm32"))]
    fn spawn_native_worker<F, Fut>(&self, create_task: F)
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + 'static,
    {
        let mut pool = self.inner.worker_pool.lock().expect("file worker pool");
        if !self.inner.force_stop.is_cancelled() {
            pool.get_or_insert_with(|| LocalPoolHandle::new(1))
                .spawn_pinned(create_task);
        }
    }

    /// Stops dispatch, checkpoints pending transfers, and waits up to five seconds for workers.
    pub(crate) async fn shutdown(&self) -> SdkResult<()> {
        self.inner.closing.cancel();
        self.inner.background.close();
        let _force_on_exit = self.inner.force_stop.clone().drop_guard();
        let result = crate::time::timeout(TRANSFER_SHUTDOWN_TIMEOUT, async {
            let checkpoints = self.pause_for_shutdown().await;
            self.inner.background.wait().await;
            // Finish commands that were admitted before close and fence later snapshot writes.
            let mut state = self.inner.state.lock().await;
            state.requests.clear();
            self.inner.force_stop.cancel();
            checkpoints
        })
        .await;
        self.inner.force_stop.cancel();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.inner
                .worker_pool
                .lock()
                .expect("file worker pool")
                .take();
        }
        match result {
            Ok(result) => result,
            Err(_) => {
                tracing::warn!("file transfer shutdown deadline expired");
                Err(crate::SdkError::timeout())
            }
        }
    }

    /// Stops background work when the platform owner is dropped without graceful shutdown.
    #[cfg(all(feature = "file", feature = "updates"))]
    pub(crate) fn abort(&self) {
        self.inner.closing.cancel();
        self.inner.force_stop.cancel();
    }

    /// Writes paused snapshots before a new SDK instance can restore them.
    async fn pause_for_shutdown(&self) -> SdkResult<()> {
        let mut state = self.inner.state.lock().await;
        state.upload_pending.clear();
        state.download_pending.clear();
        let QueueState {
            tasks, requests, ..
        } = &mut *state;
        let mut paused = Vec::new();
        for task in tasks.values_mut() {
            task.status = match task.status {
                FileTransferStatus::Pending => FileTransferStatus::Paused,
                FileTransferStatus::Running => FileTransferStatus::Pausing,
                _ => continue,
            };
            if let Some(request) = requests.get(&task.task_id) {
                request.control.pause();
            }
            task.touch();
            paused.push(task.clone());
        }
        for task in paused {
            self.inner.task_store.save_task(task).await?;
        }
        Ok(())
    }

    /// Runs a scheduler until its SDK queue closes.
    fn spawn_scheduler(&self, kind: FileTransferKind) {
        let queue = self.clone();
        let scheduler = self.inner.background.track_future(async move {
            loop {
                let wake = queue.inner.notify.notified();
                tokio::pin!(wake);
                wake.as_mut().enable();
                queue.dispatch_available(kind).await;
                tokio::select! {
                    biased;
                    _ = queue.inner.closing.cancelled() => break,
                    _ = wake => {}
                }
            }
        });
        #[cfg(not(target_arch = "wasm32"))]
        tokio::spawn(scheduler);
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(scheduler);
    }

    async fn dispatch_available(&self, kind: FileTransferKind) {
        loop {
            let queued = {
                let mut state = self.inner.state.lock().await;
                if self.inner.closing.is_cancelled()
                    || Self::is_global_paused(&state, kind)
                    || !Self::has_capacity(&state, kind)
                {
                    return;
                }
                let Some(task_id) = Self::pop_dispatchable_pending(&mut state, kind) else {
                    return;
                };
                let Some(queued) = state.requests.get(&task_id).cloned() else {
                    continue;
                };
                let Some(task) = state.tasks.get_mut(&task_id) else {
                    continue;
                };
                if task.status != FileTransferStatus::Pending {
                    continue;
                }
                task.status = FileTransferStatus::Running;
                task.error_message = None;
                task.touch();
                let started_task_id = task.task_id.clone();
                match kind {
                    FileTransferKind::Upload => state.running_uploads += 1,
                    FileTransferKind::Download => state.running_downloads += 1,
                }
                state.running_task_ids.insert(task_id);
                (queued, started_task_id)
            };
            self.persist_task_snapshot(&queued.1).await;
            self.spawn_worker(queued.0);
        }
    }

    fn spawn_worker(&self, queued: QueuedTransfer) {
        let queue = self.clone();
        let executor = Arc::clone(&self.inner.executor);
        let activity = self.inner.background.token();
        let worker = move || async move {
            let _activity = activity;
            Self::run_worker(queue, executor, queued).await;
        };
        #[cfg(not(target_arch = "wasm32"))]
        self.spawn_native_worker(worker);
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(worker());
    }

    async fn run_worker(
        queue: FileTransferQueue,
        executor: Arc<dyn FileTransferExecutor>,
        queued: QueuedTransfer,
    ) {
        let task_id = queued.control.task_id.clone();
        let attempt_id = queued.control.attempt_id;
        let kind = queued.request.kind;
        let ctx = TransferExecutionContext::new(queue.clone(), queued.control.clone());
        let result = if queue.inner.closing.is_cancelled() {
            Err(crate::SdkError::operation_cancelled())
        } else {
            tokio::select! {
                biased;
                _ = queue.inner.force_stop.cancelled() => Err(crate::SdkError::operation_cancelled()),
                result = async {
                    match kind {
                        FileTransferKind::Upload => executor.execute_upload(queued.request, ctx).await,
                        FileTransferKind::Download => executor.execute_download(queued.request, ctx).await,
                    }
                } => result,
            }
        };
        queue
            .complete_worker(&task_id, attempt_id, kind, result)
            .await;
    }

    async fn complete_worker(
        &self,
        task_id: &str,
        attempt_id: u64,
        kind: FileTransferKind,
        result: SdkResult<Option<String>>,
    ) {
        let changed = {
            let mut state = self.inner.state.lock().await;
            let is_current_attempt = state
                .requests
                .get(task_id)
                .map_or(false, |queued| queued.control.attempt_id == attempt_id);
            match kind {
                FileTransferKind::Upload => {
                    state.running_uploads = state.running_uploads.saturating_sub(1)
                }
                FileTransferKind::Download => {
                    state.running_downloads = state.running_downloads.saturating_sub(1)
                }
            }
            state.running_task_ids.remove(task_id);
            let mut changed = None;
            let mut release_request = false;
            if is_current_attempt {
                if let Some(task) = state.tasks.get_mut(task_id) {
                    match result {
                        Ok(Some(output)) => {
                            match kind {
                                FileTransferKind::Upload => task.file_id = Some(output),
                                FileTransferKind::Download => task.local_path = Some(output),
                            }
                            task.status = FileTransferStatus::Completed;
                            task.transferred_bytes = task.transferred_bytes.max(task.total_bytes);
                            task.error_message = None;
                            task.failure_code = None;
                            task.touch();
                            release_request = true;
                        }
                        Ok(None) => {
                            task.status = FileTransferStatus::Completed;
                            task.transferred_bytes = task.transferred_bytes.max(task.total_bytes);
                            task.error_message = None;
                            task.failure_code = None;
                            task.touch();
                            release_request = true;
                        }
                        Err(crate::SdkError {
                            diagnostic: crate::SdkErrorKind::OperationCancelled,
                            ..
                        }) => {
                            task.status = match task.status {
                                FileTransferStatus::Cancelling | FileTransferStatus::Cancelled => {
                                    FileTransferStatus::Cancelled
                                }
                                FileTransferStatus::Pending => FileTransferStatus::Pending,
                                _ => FileTransferStatus::Paused,
                            };
                            task.touch();
                        }
                        Err(err) => {
                            match task.status {
                                FileTransferStatus::Cancelling | FileTransferStatus::Cancelled => {
                                    task.status = FileTransferStatus::Cancelled;
                                    task.error_message = None;
                                    task.failure_code = None;
                                }
                                FileTransferStatus::Pausing | FileTransferStatus::Paused => {
                                    task.status = FileTransferStatus::Paused;
                                    task.error_message = None;
                                    task.failure_code = None;
                                }
                                _ => {
                                    task.status = FileTransferStatus::Failed;
                                    task.failure_code = Self::failure_code_for_error(&err);
                                    task.error_message = Some(err.to_string());
                                }
                            }
                            task.touch();
                        }
                    }
                    changed = Some(task.clone());
                }
            }
            if release_request {
                state.requests.remove(task_id);
            }
            changed
        };
        if let Some(task) = changed {
            self.persist_task_snapshot(&task.task_id).await;
        }
        self.inner.notify.notify_waiters();
    }

    /// Serializes writes and stores the latest state rather than a stale progress snapshot.
    async fn persist_task_snapshot(&self, task_id: &str) {
        let state = self.inner.state.lock().await;
        if self.inner.force_stop.is_cancelled() {
            return;
        }
        let Some(current) = state.tasks.get(task_id) else {
            return;
        };
        if let Err(err) = self.inner.task_store.save_task(current.clone()).await {
            tracing::warn!("failed to persist file transfer task snapshot: {}", err);
        }
    }

    /// Counts queued, running, paused and interrupting uploads in the application queue.
    fn require_upload_slot(state: &QueueState, kind: FileTransferKind) -> SdkResult<()> {
        if kind == FileTransferKind::Upload
            && state
                .tasks
                .values()
                .filter(|task| {
                    task.kind == FileTransferKind::Upload
                        && matches!(
                            task.status,
                            FileTransferStatus::Pending
                                | FileTransferStatus::Running
                                | FileTransferStatus::Pausing
                                | FileTransferStatus::Paused
                                | FileTransferStatus::Cancelling
                        )
                })
                .take(MAX_UNFINISHED_UPLOADS)
                .count()
                == MAX_UNFINISHED_UPLOADS
        {
            tracing::debug!(
                limit = MAX_UNFINISHED_UPLOADS,
                "application upload queue is full"
            );
            return Err(crate::SdkError::api_failure(
                9017,
                "application upload queue is full".into(),
            ));
        }
        Ok(())
    }

    fn has_capacity(state: &QueueState, kind: FileTransferKind) -> bool {
        match kind {
            FileTransferKind::Upload => state.running_uploads < state.max_uploads,
            FileTransferKind::Download => state.running_downloads < state.max_downloads,
        }
    }

    fn is_global_paused(state: &QueueState, kind: FileTransferKind) -> bool {
        match kind {
            FileTransferKind::Upload => state.upload_paused,
            FileTransferKind::Download => state.download_paused,
        }
    }

    fn allocate_attempt_id(state: &mut QueueState) -> u64 {
        let attempt_id = state.next_attempt_id.max(1);
        state.next_attempt_id = attempt_id.saturating_add(1);
        attempt_id
    }

    fn find_existing_download_task(
        state: &QueueState,
        dedupe_key: &str,
    ) -> Option<FileTransferTask> {
        state
            .tasks
            .values()
            .find(|task| {
                task.kind == FileTransferKind::Download
                    && task.dedupe_key.as_deref() == Some(dedupe_key)
                    && (matches!(
                        task.status,
                        FileTransferStatus::Pending
                            | FileTransferStatus::Running
                            | FileTransferStatus::Pausing
                            | FileTransferStatus::Paused
                    ) || Self::is_not_found_download(task))
            })
            .cloned()
    }

    fn is_not_found_download(task: &FileTransferTask) -> bool {
        task.kind == FileTransferKind::Download
            && task.status == FileTransferStatus::Failed
            && task.failure_code.as_deref() == Some("not_found")
    }

    fn failure_code_for_error(err: &SdkError) -> Option<String> {
        match err {
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::NotFound(_),
                ..
            } => Some("not_found".to_string()),
            _ => None,
        }
    }

    fn push_pending(state: &mut QueueState, kind: FileTransferKind, task_id: String) {
        let pending = match kind {
            FileTransferKind::Upload => &mut state.upload_pending,
            FileTransferKind::Download => &mut state.download_pending,
        };
        if !pending.iter().any(|id| id == &task_id) {
            pending.push_back(task_id);
        }
    }

    fn pop_dispatchable_pending(state: &mut QueueState, kind: FileTransferKind) -> Option<String> {
        let pending = match kind {
            FileTransferKind::Upload => &mut state.upload_pending,
            FileTransferKind::Download => &mut state.download_pending,
        };
        let pending_len = pending.len();
        for _ in 0..pending_len {
            let Some(task_id) = pending.pop_front() else {
                break;
            };
            if state.running_task_ids.contains(&task_id) {
                pending.push_back(task_id);
                continue;
            }
            return Some(task_id);
        }
        None
    }

    fn remove_pending(state: &mut QueueState, kind: FileTransferKind, task_id: &str) {
        let pending = match kind {
            FileTransferKind::Upload => &mut state.upload_pending,
            FileTransferKind::Download => &mut state.download_pending,
        };
        pending.retain(|id| id != task_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// Concurrent uploads can suspend on the same worker with thread-local data.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn should_share_native_worker_between_concurrent_uploads() {
        struct LocalUpload {
            started: tokio::sync::mpsc::UnboundedSender<std::thread::ThreadId>,
            both_started: tokio::sync::Barrier,
        }

        #[async_trait(?Send)]
        impl FileTransferExecutor for LocalUpload {
            /// Keep thread-local data alive while waiting for the other upload.
            async fn execute_upload(
                &self,
                _: FileTransferRequest,
                _: TransferExecutionContext,
            ) -> SdkResult<Option<String>> {
                let owner = std::rc::Rc::new(std::thread::current().id());
                self.started.send(*owner).unwrap();
                self.both_started.wait().await;
                assert_eq!(*owner, std::thread::current().id());
                Ok(None)
            }

            /// This fixture only enqueues uploads.
            async fn execute_download(
                &self,
                _: FileTransferRequest,
                _: TransferExecutionContext,
            ) -> SdkResult<Option<String>> {
                panic!("unexpected download");
            }
        }

        let (started, mut owners) = tokio::sync::mpsc::unbounded_channel();
        let queue = FileTransferQueue::new(
            Arc::new(LocalUpload {
                started,
                both_started: tokio::sync::Barrier::new(2),
            }),
            2,
            1,
        );
        for name in ["first.bin", "second.bin"] {
            queue
                .enqueue_upload(FileTransferRequest::upload_bytes(vec![1], name.into()))
                .await
                .unwrap();
        }
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            (owners.recv().await.unwrap(), owners.recv().await.unwrap())
        })
        .await
        .expect("both uploads can run concurrently");
        queue.shutdown().await.unwrap();
        assert_eq!(first, second, "both uploads must use the queue's worker");
    }

    /// A non-cooperative upload cannot extend shutdown past its deadline.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(start_paused = true)]
    async fn should_stop_waiting_for_unresponsive_upload_at_shutdown_deadline() {
        struct StalledUpload {
            started: Notify,
            dropped: Notify,
        }

        struct NotifyWhenDropped<'a>(&'a Notify);

        impl Drop for NotifyWhenDropped<'_> {
            /// Reports when the transfer future has been stopped.
            fn drop(&mut self) {
                self.0.notify_one();
            }
        }

        #[async_trait(?Send)]
        impl FileTransferExecutor for StalledUpload {
            /// Deliberately waits without checking the graceful pause signal.
            async fn execute_upload(
                &self,
                _: FileTransferRequest,
                _: TransferExecutionContext,
            ) -> SdkResult<Option<String>> {
                let _finish = NotifyWhenDropped(&self.dropped);
                self.started.notify_one();
                std::future::pending().await
            }

            /// Only the upload path is exercised in this fixture.
            async fn execute_download(
                &self,
                _: FileTransferRequest,
                _: TransferExecutionContext,
            ) -> SdkResult<Option<String>> {
                panic!("unexpected download");
            }
        }

        let executor = Arc::new(StalledUpload {
            started: Notify::new(),
            dropped: Notify::new(),
        });
        let tasks = Arc::new(MemoryFileTransferTaskStore::new());
        let queue = FileTransferQueue::new_with_task_store(executor.clone(), 1, 1, tasks.clone());
        let active = queue
            .enqueue_upload(FileTransferRequest::upload_bytes(
                vec![1],
                "active.bin".into(),
            ))
            .await
            .unwrap();
        executor.started.notified().await;
        let pending = queue
            .enqueue_upload(FileTransferRequest::upload_bytes(
                vec![2],
                "pending.bin".into(),
            ))
            .await
            .unwrap();

        let started = tokio::time::Instant::now();
        assert!(matches!(
            queue.shutdown().await,
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::Timeout,
                ..
            })
        ));
        assert_eq!(started.elapsed(), TRANSFER_SHUTDOWN_TIMEOUT);
        tokio::time::resume();
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            executor.dropped.notified(),
        )
        .await
        .expect("deadline cancels the active future");
        let snapshots = tasks.load_tasks().await.unwrap();
        assert!(snapshots.iter().any(|task| {
            task.task_id == pending.task_id && task.status == FileTransferStatus::Paused
        }));
        assert!(snapshots.iter().any(|task| {
            task.task_id == active.task_id && task.status == FileTransferStatus::Pausing
        }));
        assert!(queue.resume_task(&active.task_id).await.is_err());
    }

    /// Browser transfer workers can subscribe to pause and cancellation without a Tokio runtime.
    #[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn should_interrupt_browser_transfers_without_a_tokio_runtime() {
        let queue = FileTransferQueue::new(Arc::new(ImmediateExecutor), 1, 1);
        for pause in [true, false] {
            let control = Arc::new(TransferControl::new("test".into(), 1));
            let context = TransferExecutionContext::new(queue.clone(), control.clone());
            let child = context.interruption_token();
            child.cancel();
            let listener = context.interruption_token();
            assert!(
                !listener.is_cancelled(),
                "each caller owns its subscription"
            );
            if pause {
                control.pause();
            } else {
                control.cancel();
            }
            crate::time::timeout(std::time::Duration::from_secs(1), listener.cancelled())
                .await
                .expect("transfer interruption reached the browser worker");
            assert_eq!(context.is_paused(), pause);
            assert_eq!(context.is_cancelled(), !pause);
        }
    }

    struct ImmediateExecutor;

    #[async_trait(?Send)]
    impl FileTransferExecutor for ImmediateExecutor {
        async fn execute_upload(
            &self,
            _request: FileTransferRequest,
            _ctx: TransferExecutionContext,
        ) -> SdkResult<Option<String>> {
            Ok(Some("completed-file".to_string()))
        }

        async fn execute_download(
            &self,
            _request: FileTransferRequest,
            _ctx: TransferExecutionContext,
        ) -> SdkResult<Option<String>> {
            Ok(Some("/tmp/completed-file".to_string()))
        }
    }

    struct NeverCompletingDownloadExecutor;

    #[async_trait(?Send)]
    impl FileTransferExecutor for NeverCompletingDownloadExecutor {
        async fn execute_upload(
            &self,
            _request: FileTransferRequest,
            _ctx: TransferExecutionContext,
        ) -> SdkResult<Option<String>> {
            Ok(Some("completed-file".to_string()))
        }

        async fn execute_download(
            &self,
            _request: FileTransferRequest,
            ctx: TransferExecutionContext,
        ) -> SdkResult<Option<String>> {
            ctx.interruption_token().cancelled().await;
            Err(crate::SdkError::operation_cancelled())
        }
    }

    struct NotFoundDownloadExecutor;

    #[async_trait(?Send)]
    impl FileTransferExecutor for NotFoundDownloadExecutor {
        async fn execute_upload(
            &self,
            _request: FileTransferRequest,
            _ctx: TransferExecutionContext,
        ) -> SdkResult<Option<String>> {
            Ok(Some("completed-file".to_string()))
        }

        async fn execute_download(
            &self,
            request: FileTransferRequest,
            _ctx: TransferExecutionContext,
        ) -> SdkResult<Option<String>> {
            Err(SdkError::not_found(format!(
                "download file not found: {}",
                request.file_id.unwrap_or_default()
            )))
        }
    }

    #[tokio::test]
    async fn completed_upload_releases_retained_request_payload() {
        let queue = FileTransferQueue::new(Arc::new(ImmediateExecutor), 1, 1);
        let task = queue
            .enqueue_upload(FileTransferRequest::upload_bytes(
                vec![7; 1024],
                "completed.bin".to_string(),
            ))
            .await
            .expect("enqueue upload");

        for _ in 0..10 {
            let completed = queue.get_task(&task.task_id).await.expect("task exists");
            if completed.status == FileTransferStatus::Completed {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let state = queue.inner.state.lock().await;
        assert_eq!(
            state
                .tasks
                .get(&task.task_id)
                .expect("task snapshot exists")
                .status,
            FileTransferStatus::Completed
        );
        assert!(
            !state.requests.contains_key(&task.task_id),
            "completed uploads must release retained request payloads"
        );
    }

    #[tokio::test]
    async fn duplicate_download_enqueue_returns_existing_active_task() {
        let queue = FileTransferQueue::new(Arc::new(NeverCompletingDownloadExecutor), 1, 1);
        let first = queue
            .enqueue_download(
                FileTransferRequest::download_to_memory("file-dup".to_string())
                    .with_bucket("public".to_string())
                    .with_local_path("/tmp/file-dup".to_string()),
            )
            .await
            .expect("enqueue first download");
        let second = queue
            .enqueue_download(
                FileTransferRequest::download_to_memory("file-dup".to_string())
                    .with_bucket("public".to_string())
                    .with_local_path("/tmp/file-dup-other".to_string()),
            )
            .await
            .expect("enqueue duplicate download");

        assert_eq!(first.task_id, second.task_id);
        assert_eq!(
            first.dedupe_key.as_deref(),
            Some("download:public:file-dup")
        );

        let tasks = queue
            .list_tasks(Some(FileTransferKind::Download), None)
            .await;
        assert_eq!(
            tasks.len(),
            1,
            "duplicate download must not create a second task"
        );

        queue
            .cancel_task(&first.task_id)
            .await
            .expect("cancel running task");
    }

    #[tokio::test]
    async fn not_found_download_is_persisted_and_blocks_requeue() {
        let queue = FileTransferQueue::new(Arc::new(NotFoundDownloadExecutor), 1, 1);
        let first = queue
            .enqueue_download(
                FileTransferRequest::download_to_memory("missing-file".to_string())
                    .with_bucket("public".to_string()),
            )
            .await
            .expect("enqueue missing download");

        for _ in 0..20 {
            let current = queue.get_task(&first.task_id).await.expect("task exists");
            if current.status == FileTransferStatus::Failed {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let failed = queue.get_task(&first.task_id).await.expect("task exists");
        assert_eq!(failed.status, FileTransferStatus::Failed);
        assert_eq!(failed.failure_code.as_deref(), Some("not_found"));

        let second = queue
            .enqueue_download(
                FileTransferRequest::download_to_memory("missing-file".to_string())
                    .with_bucket("public".to_string()),
            )
            .await
            .expect("repeat missing download");

        assert_eq!(failed.task_id, second.task_id);
        assert_eq!(second.status, FileTransferStatus::Failed);
        assert_eq!(second.failure_code.as_deref(), Some("not_found"));

        let tasks = queue
            .list_tasks(Some(FileTransferKind::Download), None)
            .await;
        assert_eq!(
            tasks.len(),
            1,
            "not_found downloads must not be requeued repeatedly"
        );
    }

    #[tokio::test]
    async fn restored_not_found_download_blocks_requeue_after_restart() {
        let store = Arc::new(MemoryFileTransferTaskStore::new());
        let queue = FileTransferQueue::new_with_task_store(
            Arc::new(NotFoundDownloadExecutor),
            1,
            1,
            store.clone(),
        );
        let first = queue
            .enqueue_download(
                FileTransferRequest::download_to_memory("restart-missing-file".to_string())
                    .with_bucket("public".to_string()),
            )
            .await
            .expect("enqueue missing download");

        for _ in 0..20 {
            let current = queue.get_task(&first.task_id).await.expect("task exists");
            if current.status == FileTransferStatus::Failed {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let stored_tasks = store.load_tasks().await.expect("load persisted tasks");
        assert_eq!(stored_tasks.len(), 1);
        assert_eq!(stored_tasks[0].failure_code.as_deref(), Some("not_found"));

        let restored_queue = FileTransferQueue::new_with_task_store_and_restored_tasks(
            Arc::new(NotFoundDownloadExecutor),
            1,
            1,
            store,
            stored_tasks,
        );
        let second = restored_queue
            .enqueue_download(
                FileTransferRequest::download_to_memory("restart-missing-file".to_string())
                    .with_bucket("public".to_string()),
            )
            .await
            .expect("repeat missing download after restart");

        assert_eq!(first.task_id, second.task_id);
        assert_eq!(second.status, FileTransferStatus::Failed);
        assert_eq!(second.failure_code.as_deref(), Some("not_found"));

        let tasks = restored_queue
            .list_tasks(Some(FileTransferKind::Download), None)
            .await;
        assert_eq!(
            tasks.len(),
            1,
            "restored not_found downloads must not be requeued repeatedly"
        );
    }

    #[tokio::test]
    async fn not_found_download_retry_is_rejected_and_keeps_failed_cache() {
        let queue = FileTransferQueue::new(Arc::new(NotFoundDownloadExecutor), 1, 1);
        let task = queue
            .enqueue_download(
                FileTransferRequest::download_to_memory("retry-missing-file".to_string())
                    .with_bucket("public".to_string()),
            )
            .await
            .expect("enqueue missing download");

        for _ in 0..20 {
            let current = queue.get_task(&task.task_id).await.expect("task exists");
            if current.status == FileTransferStatus::Failed {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let failed = queue.get_task(&task.task_id).await.expect("task exists");
        assert_eq!(failed.status, FileTransferStatus::Failed);
        assert_eq!(failed.failure_code.as_deref(), Some("not_found"));

        let retry = queue.retry_task(&task.task_id).await;
        assert!(
            retry.is_err(),
            "not_found download must not be moved back into the queue"
        );

        let unchanged = queue.get_task(&task.task_id).await.expect("task exists");
        assert_eq!(unchanged.status, FileTransferStatus::Failed);
        assert_eq!(unchanged.failure_code.as_deref(), Some("not_found"));

        let tasks = queue
            .list_tasks(Some(FileTransferKind::Download), None)
            .await;
        assert_eq!(
            tasks.len(),
            1,
            "retrying a not_found download must not add duplicate queued work"
        );
    }

    #[tokio::test]
    async fn remove_cancelled_upload_releases_retained_request_payload_and_snapshot() {
        let queue = FileTransferQueue::new(Arc::new(ImmediateExecutor), 1, 1);
        queue.pause_all_uploads().await.expect("pause uploads");
        let task = queue
            .enqueue_upload(FileTransferRequest::upload_bytes(
                vec![9; 1024],
                "cancelled-remove.bin".to_string(),
            ))
            .await
            .expect("enqueue upload");

        queue.cancel_task(&task.task_id).await.expect("cancel task");
        {
            let state = queue.inner.state.lock().await;
            assert!(
                state.requests.contains_key(&task.task_id),
                "cancelled task keeps request before explicit removal so retry can work"
            );
        }

        queue
            .remove_task(&task.task_id)
            .await
            .expect("remove cancelled task");

        let state = queue.inner.state.lock().await;
        assert!(
            !state.requests.contains_key(&task.task_id),
            "removed task must release retained upload payload"
        );
        assert!(
            !state.tasks.contains_key(&task.task_id),
            "removed task should disappear from task snapshots"
        );
    }

    #[tokio::test]
    async fn pause_all_reports_tasks_missing_runtime_control_without_unpausing_queue() {
        let queue = FileTransferQueue::new(Arc::new(ImmediateExecutor), 1, 1);
        {
            let mut state = queue.inner.state.lock().await;
            state.tasks.insert(
                "missing-control".to_string(),
                FileTransferTask {
                    task_id: "missing-control".to_string(),
                    kind: FileTransferKind::Upload,
                    status: FileTransferStatus::Running,
                    file_id: None,
                    filename: Some("missing-control.bin".to_string()),
                    local_path: None,
                    bucket: "default".to_string(),
                    total_bytes: 100,
                    transferred_bytes: 10,
                    error_message: None,
                    failure_code: None,
                    dedupe_key: None,
                    created_at: 1,
                    updated_at: 1,
                },
            );
        }

        let err = queue
            .pause_all_uploads()
            .await
            .expect_err("pause all should report task control failure");

        assert!(err.to_string().contains("missing-control"), "{err}");
        assert!(
            err.to_string()
                .contains("failed to pause some transfer tasks"),
            "{err}"
        );

        let queued_after_error = queue
            .enqueue_upload(FileTransferRequest::upload_bytes(
                vec![1, 2, 3],
                "queued-after-pause-error.bin".to_string(),
            ))
            .await
            .expect("enqueue upload");
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;

        let pending = queue
            .get_task(&queued_after_error.task_id)
            .await
            .expect("new task exists");
        assert_eq!(pending.status, FileTransferStatus::Pending);
    }
}
