//! Persistent Open API upload tasks belonging to a bound application.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{file_request, OpenFileUploadCheckpoint};
use crate::{
    app_session::AppSession,
    file_transfer::{
        FileTransferExecutor, FileTransferQueue, FileTransferRequest, FileTransferTask,
        FileTransferTaskStore, SdkStorageFileTransferTaskStore, TransferExecutionContext,
    },
    storage::SdkStorage,
    AppNamespace, MpSdk, SdkError, SdkResult,
};

/// The durable Open API upload queue accessed through one authorized launch.
pub struct OpenFileQueue {
    app: AppSession,
    inner: Weak<OpenQueue>,
}

struct OpenQueue {
    transfers: FileTransferQueue,
    app: Arc<Mutex<AppSession>>,
}

/// Serializes initialization and removal for all queues owned by a foundation.
#[derive(Default)]
pub(crate) struct OpenUploadRegistry(tokio::sync::Mutex<RegistryState>);

#[derive(Default)]
struct RegistryState {
    closing: bool,
    queues: HashMap<(AppNamespace, String), Arc<OpenQueue>>,
}

#[derive(Serialize, Deserialize)]
struct UploadContext {
    content_type: String,
    checkpoint: OpenFileUploadCheckpoint,
}

struct Executor {
    app: Arc<Mutex<AppSession>>,
    tasks: Arc<SdkStorageFileTransferTaskStore>,
}

impl AppSession {
    /// Opens the persistent upload queue for the current application, device and account.
    ///
    /// After reopening, an interrupted upload is paused. Resume it by its original task ID.
    pub async fn open_file_queue(&self) -> SdkResult<OpenFileQueue> {
        let (sdk, _) = self.open_upload_scope()?;
        sdk.open_uploads.open(&sdk, self).await
    }
}

impl OpenFileQueue {
    /// Commits the source bytes and metadata before scheduling an authorized Open upload.
    pub async fn enqueue_upload(
        &self,
        filename: &str,
        content_type: &str,
        data: Bytes,
    ) -> SdkResult<FileTransferTask> {
        let queue = self.authorize_attempt()?;
        file_request(filename, content_type, data.len())?;
        let context = serde_json::to_value(UploadContext {
            content_type: content_type.to_owned(),
            checkpoint: OpenFileUploadCheckpoint::default(),
        })?;
        queue
            .transfers
            .enqueue_upload_with_context(
                FileTransferRequest::upload_bytes(data.into(), filename.to_owned()),
                &context,
            )
            .await
    }

    /// Reads a task in the currently authorized queue.
    pub async fn get_task(&self, task_id: &str) -> SdkResult<FileTransferTask> {
        let task = self.authorize()?.transfers.get_task(task_id).await?;
        self.authorize()?;
        Ok(task)
    }

    /// Lists the current application's upload history, including paused uploads.
    pub async fn list_tasks(&self) -> SdkResult<Vec<FileTransferTask>> {
        let tasks = self.authorize()?.transfers.list_tasks(None, None).await;
        self.authorize()?;
        Ok(tasks)
    }

    /// Resumes a paused upload using its staged source and durable checkpoint.
    pub async fn resume_task(&self, task_id: &str) -> SdkResult<()> {
        self.authorize_attempt()?
            .transfers
            .resume_task(task_id)
            .await
    }

    /// Retries an upload with the current launch authority.
    pub async fn retry_task(&self, task_id: &str) -> SdkResult<()> {
        self.authorize_attempt()?
            .transfers
            .retry_task(task_id)
            .await
    }

    /// Pauses a pending or running upload while keeping the source bytes.
    pub async fn pause_task(&self, task_id: &str) -> SdkResult<()> {
        self.authorize()?.transfers.pause_task(task_id).await
    }

    /// Cancels the current attempt and releases its unfinished queue slot.
    pub async fn cancel_task(&self, task_id: &str) -> SdkResult<()> {
        self.authorize()?.transfers.cancel_task(task_id).await
    }

    /// Removes a settled or paused task and its local source and checkpoint.
    pub async fn remove_task(&self, task_id: &str) -> SdkResult<()> {
        self.authorize()?.transfers.remove_task(task_id).await
    }

    /// Rejects stale handles before allowing them to operate on the shared queue.
    fn authorize(&self) -> SdkResult<Arc<OpenQueue>> {
        self.app.open_upload_scope()?;
        let queue = self.inner.upgrade().ok_or_else(SdkError::not_initialized)?;
        queue.transfers.ensure_open()?;
        Ok(queue)
    }

    /// Supplies a valid launch from the same scope to newly dispatched attempts.
    fn authorize_attempt(&self) -> SdkResult<Arc<OpenQueue>> {
        let queue = self.authorize()?;
        *queue.app.lock().map_err(|_| queue_unavailable())? = self.app.clone();
        Ok(queue)
    }
}

impl OpenUploadRegistry {
    /// Shares one scheduler per scope, with the current binding checked before and after disk I/O.
    async fn open(&self, sdk: &MpSdk, app: &AppSession) -> SdkResult<OpenFileQueue> {
        let mut state = self.0.lock().await;
        if state.closing {
            return Err(SdkError::not_initialized());
        }
        let (_, checkpoint_scope) = app.open_upload_scope()?;
        let mut digest = Sha256::new();
        for item in [
            sdk.open_file_host_key(),
            sdk.auth_issuer().as_str(),
            &checkpoint_scope,
        ] {
            digest.update((item.len() as u64).to_be_bytes());
            digest.update(item.as_bytes());
        }
        let scope = hex::encode(digest.finalize());
        let key = (app.namespace().clone(), scope.clone());
        let inner = if let Some(queue) = state.queues.get(&key) {
            Arc::clone(queue)
        } else {
            let store = open_storage(sdk, app.namespace()).await?;
            let tasks = Arc::new(SdkStorageFileTransferTaskStore::scoped(
                store,
                format!("open-file-v1::{scope}::"),
            ));
            let restored = tasks.load_tasks().await?;
            app.open_upload_scope()?;
            let authority = Arc::new(Mutex::new(app.clone()));
            let executor = Arc::new(Executor {
                app: authority.clone(),
                tasks: tasks.clone(),
            });
            #[cfg(not(target_arch = "wasm32"))]
            let _runtime = sdk.runtime().enter();
            let transfers = FileTransferQueue::new_with_task_store_and_restored_tasks(
                executor, 3, 1, tasks, restored,
            );
            let queue = Arc::new(OpenQueue {
                transfers,
                app: authority,
            });
            state.queues.insert(key, queue.clone());
            queue
        };
        Ok(OpenFileQueue {
            app: app.clone(),
            inner: Arc::downgrade(&inner),
        })
    }

    /// Stops all active schedulers and flushes resumed task snapshots before runtime teardown.
    pub(crate) async fn close(&self) -> SdkResult<()> {
        let mut state = self.0.lock().await;
        state.closing = true;
        let results = futures::future::join_all(
            state
                .queues
                .values()
                .map(|queue| queue.transfers.shutdown()),
        )
        .await;
        state.queues.clear();
        results.into_iter().collect()
    }

    /// Stops workers before the app storage is removed or opened by another binding.
    pub(crate) async fn close_app(
        &self,
        sdk: &MpSdk,
        app: &AppNamespace,
        keep_data: bool,
    ) -> SdkResult<()> {
        let mut state = self.0.lock().await;
        let results = futures::future::join_all(
            state
                .queues
                .iter()
                .filter(|((namespace, _), _)| namespace == app)
                .map(|(_, queue)| queue.transfers.shutdown()),
        )
        .await;
        state.queues.retain(|(namespace, _), _| namespace != app);
        let shutdown: SdkResult<()> = results.into_iter().collect();
        shutdown?;
        #[cfg(target_arch = "wasm32")]
        if !keep_data {
            open_storage(sdk, app).await?.clear_all().await?;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = (sdk, keep_data);
        Ok(())
    }
}

impl Drop for OpenUploadRegistry {
    /// Fences background tasks if the host drops the foundation without requesting shutdown.
    fn drop(&mut self) {
        for queue in self.0.get_mut().queues.values() {
            queue.transfers.abort();
        }
    }
}

#[async_trait::async_trait(?Send)]
impl FileTransferExecutor for Executor {
    /// Loads the task's transport checkpoint and runs it inside the authorized launch.
    async fn execute_upload(
        &self,
        request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        let app = self.app.lock().map_err(|_| queue_unavailable())?.clone();
        let filename = request.filename.ok_or_else(queue_unavailable)?;
        let data: Bytes = request.file_data.ok_or_else(queue_unavailable)?.into();
        let size = data.len() as u64;
        let task_id = ctx.task_id();
        let UploadContext {
            content_type,
            mut checkpoint,
        } = serde_json::from_value(self.tasks.load_upload_context(task_id).await?)?;
        let stop = ctx.interruption_token();
        let upload = app.upload_file_checkpointed(
            &filename,
            &content_type,
            data,
            &mut checkpoint,
            async |checkpoint| {
                let context =
                    serde_json::json!({ "content_type": content_type, "checkpoint": checkpoint });
                self.tasks.store_upload_context(task_id, context).await?;
                ctx.update_progress(checkpoint.transferred_bytes(), size)
                    .await;
                Ok(())
            },
        );
        tokio::select! {
            biased;
            () = stop.cancelled() => Err(SdkError::operation_cancelled()),
            result = upload => match result {
                Err(_) if app.open_upload_scope().is_err() => Err(SdkError::operation_cancelled()),
                result => result.map(Some),
            },
        }
    }

    /// The Open upload queue only drives uploads.
    async fn execute_download(
        &self,
        _request: FileTransferRequest,
        _ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        Err(SdkError::file_operation(
            "Open upload queue does not schedule downloads",
        ))
    }
}

/// Opens a database inside the SDK's canonical application storage directory.
#[cfg(not(target_arch = "wasm32"))]
async fn open_storage(sdk: &MpSdk, namespace: &AppNamespace) -> SdkResult<Arc<dyn SdkStorage>> {
    let root = sdk.storage_root().to_owned();
    let namespace = namespace.clone();
    let storage = sdk
        .runtime()
        .spawn_blocking(move || {
            let path = namespace
                .prepare_database_path(&root, "open-file-uploads.sqlite3")
                .map_err(|_| queue_unavailable())?;
            crate::storage::RusqliteSdkStorage::open_with_app_id(path, 0)
                .map_err(|_| queue_unavailable())
        })
        .await
        .map_err(|_| queue_unavailable())??;
    Ok(Arc::new(storage))
}

/// Opens a dedicated browser database for the application, isolated by scoped task keys.
#[cfg(target_arch = "wasm32")]
async fn open_storage(sdk: &MpSdk, namespace: &AppNamespace) -> SdkResult<Arc<dyn SdkStorage>> {
    let name = format!(
        "{}::open-file-v1::{}",
        sdk.storage_root().display(),
        namespace.app_id()
    );
    Ok(Arc::new(
        crate::storage::IndexedDbSdkStorage::new(&name).await?,
    ))
}

/// Reports local queue failures without leaking storage paths or account identities.
fn queue_unavailable() -> SdkError {
    SdkError::StorageError("Open file upload queue unavailable".into())
}
