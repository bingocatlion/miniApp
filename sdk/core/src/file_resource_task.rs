//! High-level file resource task state.
//!
//! These tasks wrap SDK file resource workflows such as cache-first upload and
//! get-or-prepare downloads. They are intentionally separate from the low-level
//! byte transfer queue so App-facing APIs can expose stable task handles.

use crate::{SdkError, SdkResult};
use async_trait::async_trait;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use tokio::sync::Mutex;

const FILE_RESOURCE_TASK_INDEX_KEY: &str = "__uak_file_resource_task_index_v1";
const FILE_RESOURCE_TASK_KEY_PREFIX: &str = "__uak_file_resource_task_v1:";
const FILE_RESOURCE_REQUEST_KEY_PREFIX: &str = "__uak_file_resource_request_v1:";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct FileResourceTaskIndex {
    task_ids: Vec<String>,
}

/// High-level file resource workflow kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileResourceTaskKind {
    UploadCachedFile,
    PrepareAndUploadFile,
    PrepareAndUploadVideo,
    GetOrPrepareFile,
    GetOrPrepareMedia,
}

/// Observable high-level file resource task state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileResourceTaskStatus {
    Pending,
    Running,
    Pausing,
    Paused,
    Cancelling,
    Cancelled,
    Completed,
    Failed,
}

/// App-facing snapshot for a high-level file resource task.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FileResourceTask {
    pub task_id: String,
    pub kind: FileResourceTaskKind,
    pub status: FileResourceTaskStatus,
    pub stage: Option<String>,
    pub local_file_id: Option<String>,
    pub server_file_id: Option<String>,
    pub child_transfer_task_id: Option<String>,
    pub output_json: Option<String>,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl FileResourceTask {
    /// Create a pending task snapshot.
    pub fn new(kind: FileResourceTaskKind) -> Self {
        let now = crate::time::utc_now().timestamp();
        Self {
            task_id: uuid::Uuid::new_v4().to_string(),
            kind,
            status: FileResourceTaskStatus::Pending,
            stage: None,
            local_file_id: None,
            server_file_id: None,
            child_transfer_task_id: None,
            output_json: None,
            transferred_bytes: 0,
            total_bytes: 0,
            error_code: None,
            error_message: None,
            created_at: now,
            updated_at: now,
        }
    }

    /// Refresh updated_at after a state mutation.
    pub fn touch(&mut self) {
        self.updated_at = crate::time::utc_now().timestamp();
    }
}

/// Store for high-level file resource tasks.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait FileResourceTaskStore: Send + Sync + 'static {
    async fn save_task(&self, task: FileResourceTask) -> SdkResult<()>;
    async fn load_task(&self, task_id: &str) -> SdkResult<Option<FileResourceTask>>;
    async fn load_tasks(&self) -> SdkResult<Vec<FileResourceTask>>;
    async fn delete_task(&self, task_id: &str) -> SdkResult<()>;
    async fn save_request(&self, task_id: &str, request_json: Vec<u8>) -> SdkResult<()>;
    async fn load_request(&self, task_id: &str) -> SdkResult<Option<Vec<u8>>>;
    async fn delete_request(&self, task_id: &str) -> SdkResult<()>;
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait FileResourceTaskStore: 'static {
    async fn save_task(&self, task: FileResourceTask) -> SdkResult<()>;
    async fn load_task(&self, task_id: &str) -> SdkResult<Option<FileResourceTask>>;
    async fn load_tasks(&self) -> SdkResult<Vec<FileResourceTask>>;
    async fn delete_task(&self, task_id: &str) -> SdkResult<()>;
    async fn save_request(&self, task_id: &str, request_json: Vec<u8>) -> SdkResult<()>;
    async fn load_request(&self, task_id: &str) -> SdkResult<Option<Vec<u8>>>;
    async fn delete_request(&self, task_id: &str) -> SdkResult<()>;
}

/// In-memory store used by tests and memory-only SDK configurations.
#[derive(Debug, Default)]
pub struct MemoryFileResourceTaskStore {
    tasks: Mutex<HashMap<String, FileResourceTask>>,
    requests: Mutex<HashMap<String, Vec<u8>>>,
}

impl MemoryFileResourceTaskStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl FileResourceTaskStore for MemoryFileResourceTaskStore {
    async fn save_task(&self, task: FileResourceTask) -> SdkResult<()> {
        self.tasks.lock().await.insert(task.task_id.clone(), task);
        Ok(())
    }

    async fn load_task(&self, task_id: &str) -> SdkResult<Option<FileResourceTask>> {
        Ok(self.tasks.lock().await.get(task_id).cloned())
    }

    async fn load_tasks(&self) -> SdkResult<Vec<FileResourceTask>> {
        let mut tasks = self
            .tasks
            .lock()
            .await
            .values()
            .cloned()
            .collect::<Vec<_>>();
        tasks.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.task_id.cmp(&right.task_id))
        });
        Ok(tasks)
    }

    async fn delete_task(&self, task_id: &str) -> SdkResult<()> {
        self.tasks.lock().await.remove(task_id);
        Ok(())
    }

    async fn save_request(&self, task_id: &str, request_json: Vec<u8>) -> SdkResult<()> {
        self.requests
            .lock()
            .await
            .insert(task_id.to_string(), request_json);
        Ok(())
    }

    async fn load_request(&self, task_id: &str) -> SdkResult<Option<Vec<u8>>> {
        Ok(self.requests.lock().await.get(task_id).cloned())
    }

    async fn delete_request(&self, task_id: &str) -> SdkResult<()> {
        self.requests.lock().await.remove(task_id);
        Ok(())
    }
}

/// File resource task store backed by SDK session-data storage.
pub struct SdkStorageFileResourceTaskStore {
    storage: Arc<dyn crate::storage::SdkStorage>,
    index_updates: Mutex<()>,
}

impl SdkStorageFileResourceTaskStore {
    /// Create a store scoped by the provided SDK storage app_id.
    pub fn new(storage: Arc<dyn crate::storage::SdkStorage>) -> Self {
        Self {
            storage,
            index_updates: Mutex::new(()),
        }
    }

    fn task_key(task_id: &str) -> String {
        format!("{FILE_RESOURCE_TASK_KEY_PREFIX}{task_id}")
    }

    fn request_key(task_id: &str) -> String {
        format!("{FILE_RESOURCE_REQUEST_KEY_PREFIX}{task_id}")
    }

    async fn load_index(&self) -> SdkResult<BTreeSet<String>> {
        let Some(bytes) = self
            .storage
            .load_session_data(FILE_RESOURCE_TASK_INDEX_KEY)
            .await?
        else {
            return Ok(BTreeSet::new());
        };
        let index: FileResourceTaskIndex = serde_json::from_slice(&bytes)?;
        Ok(index.task_ids.into_iter().collect())
    }

    async fn save_index(&self, task_ids: BTreeSet<String>) -> SdkResult<()> {
        let index = FileResourceTaskIndex {
            task_ids: task_ids.into_iter().collect(),
        };
        let bytes = serde_json::to_vec(&index)?;
        self.storage
            .store_session_data(FILE_RESOURCE_TASK_INDEX_KEY, &bytes)
            .await?;
        Ok(())
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl FileResourceTaskStore for SdkStorageFileResourceTaskStore {
    async fn save_task(&self, task: FileResourceTask) -> SdkResult<()> {
        let task_bytes = serde_json::to_vec(&task)?;
        let _index = self.index_updates.lock().await;
        let mut index = self.load_index().await?;
        if index.insert(task.task_id.clone()) {
            self.save_index(index).await?;
        }
        self.storage
            .store_session_data(&Self::task_key(&task.task_id), &task_bytes)
            .await?;
        Ok(())
    }

    async fn load_task(&self, task_id: &str) -> SdkResult<Option<FileResourceTask>> {
        let Some(bytes) = self
            .storage
            .load_session_data(&Self::task_key(task_id))
            .await?
        else {
            return Ok(None);
        };
        let task = serde_json::from_slice(&bytes)?;
        Ok(Some(task))
    }

    async fn load_tasks(&self) -> SdkResult<Vec<FileResourceTask>> {
        let _index = self.index_updates.lock().await;
        let mut tasks = Vec::new();
        let mut valid_task_ids = BTreeSet::new();
        for task_id in self.load_index().await? {
            if let Some(task) = self.load_task(&task_id).await? {
                valid_task_ids.insert(task.task_id.clone());
                tasks.push(task);
            }
        }
        self.save_index(valid_task_ids).await?;
        tasks.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.task_id.cmp(&right.task_id))
        });
        Ok(tasks)
    }

    async fn delete_task(&self, task_id: &str) -> SdkResult<()> {
        let _index = self.index_updates.lock().await;
        self.storage
            .delete_session_data(&Self::task_key(task_id))
            .await?;
        self.delete_request(task_id).await?;
        let mut index = self.load_index().await?;
        index.remove(task_id);
        self.save_index(index).await
    }

    async fn save_request(&self, task_id: &str, request_json: Vec<u8>) -> SdkResult<()> {
        self.storage
            .store_session_data(&Self::request_key(task_id), &request_json)
            .await?;
        Ok(())
    }

    async fn load_request(&self, task_id: &str) -> SdkResult<Option<Vec<u8>>> {
        let request = self
            .storage
            .load_session_data(&Self::request_key(task_id))
            .await?;
        Ok(request)
    }

    async fn delete_request(&self, task_id: &str) -> SdkResult<()> {
        self.storage
            .delete_session_data(&Self::request_key(task_id))
            .await?;
        Ok(())
    }
}

/// Return a task or a consistent not-found error.
pub async fn require_task(
    store: &dyn FileResourceTaskStore,
    task_id: &str,
) -> SdkResult<FileResourceTask> {
    store
        .load_task(task_id)
        .await?
        .ok_or_else(|| SdkError::file_operation(format!("file resource task not found: {task_id}")))
}
