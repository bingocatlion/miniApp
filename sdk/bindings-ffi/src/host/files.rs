//! Application-authorized file transfers and resumable upload queue bindings.

use std::{path::Path, sync::Arc};

use mp_sdk_core::open_files::OpenFileQueue as CoreQueue;

use crate::{
    error::FfiResult, file::transfer_task_from_core, runtime::InstanceRuntime, FileTransferTask,
    OpenFileMetadata,
};

use super::AppSession;

impl AppSession {
    /// Opens the file interface for the current application's approved launch.
    pub fn file(&self) -> FfiResult<Arc<AppFileClient>> {
        self.core.check_file_capability()?;
        Ok(Arc::new(AppFileClient(Self {
            core: self.core.clone(),
            runtime: self.runtime.clone(),
        })))
    }

    /// Uploads bytes with the current launch's file grant and returns the completed file reference.
    pub async fn upload_file(
        &self,
        filename: String,
        content_type: String,
        data: Vec<u8>,
    ) -> FfiResult<String> {
        let app = self.core.clone();
        Ok(self
            .runtime
            .run_local(move || async move {
                app.upload_file(&filename, &content_type, data.into()).await
            })
            .await??)
    }

    /// Reads metadata for a published file visible to the current launch.
    pub async fn file_metadata(&self, file_ref: String) -> FfiResult<OpenFileMetadata> {
        let app = self.core.clone();
        Ok(self
            .runtime
            .run_local(move || async move { app.file_metadata(&file_ref).await })
            .await??)
    }

    /// Saves an authorized file to the host's chosen path and returns its metadata.
    pub async fn download_file_to_path(
        &self,
        file_ref: String,
        destination: String,
    ) -> FfiResult<OpenFileMetadata> {
        let app = self.core.clone();
        Ok(self
            .runtime
            .run_local(move || async move {
                app.download_file_to_path(&file_ref, Path::new(&destination))
                    .await
            })
            .await??)
    }

    /// Opens the current application's persistent upload queue.
    pub async fn open_file_queue(&self) -> FfiResult<Arc<OpenFileQueue>> {
        let app = self.core.clone();
        let queue = self
            .runtime
            .run(async move { app.open_file_queue().await })
            .await??;
        Ok(Arc::new(OpenFileQueue {
            queue: Arc::new(queue),
            runtime: self.runtime.clone(),
        }))
    }
}

/// Transfers files using the original application's launch and OAuth grants.
pub struct AppFileClient(AppSession);

impl AppFileClient {
    /// Publishes a file using the launch's current write authorization.
    pub async fn upload_file(
        &self,
        filename: String,
        content_type: String,
        data: Vec<u8>,
    ) -> FfiResult<String> {
        self.0.upload_file(filename, content_type, data).await
    }

    /// Returns metadata using the launch's current read authorization.
    pub async fn file_metadata(&self, file_ref: String) -> FfiResult<OpenFileMetadata> {
        self.0.file_metadata(file_ref).await
    }

    /// Saves a complete file into the host's destination using the current read authorization.
    pub async fn download_file_to_path(
        &self,
        file_ref: String,
        destination: String,
    ) -> FfiResult<OpenFileMetadata> {
        self.0.download_file_to_path(file_ref, destination).await
    }

    /// Opens the persistent upload queue for this bound application, account and device.
    pub async fn open_file_queue(&self) -> FfiResult<Arc<OpenFileQueue>> {
        self.0.open_file_queue().await
    }
}

/// Provides upload tasks scoped to the authorized launch, account and device.
pub struct OpenFileQueue {
    queue: Arc<CoreQueue>,
    runtime: InstanceRuntime,
}

impl OpenFileQueue {
    /// Stages the source and returns the accepted upload's persistent task ID.
    pub async fn enqueue_upload(
        &self,
        filename: String,
        content_type: String,
        data: Vec<u8>,
    ) -> FfiResult<FileTransferTask> {
        let queue = self.queue.clone();
        let task = self
            .runtime
            .run_to_completion(async move {
                queue
                    .enqueue_upload(&filename, &content_type, data.into())
                    .await
            })
            .await??;
        Ok(transfer_task_from_core(task))
    }

    /// Reads a task visible to the current launch.
    pub async fn get_task(&self, task_id: String) -> FfiResult<FileTransferTask> {
        let queue = self.queue.clone();
        let task = self
            .runtime
            .run(async move { queue.get_task(&task_id).await })
            .await??;
        Ok(transfer_task_from_core(task))
    }

    /// Lists the application's pending and settled upload tasks.
    pub async fn list_tasks(&self) -> FfiResult<Vec<FileTransferTask>> {
        let queue = self.queue.clone();
        let tasks = self
            .runtime
            .run(async move { queue.list_tasks().await })
            .await??;
        Ok(tasks.into_iter().map(transfer_task_from_core).collect())
    }

    /// Pauses the upload and retains its source and checkpoint.
    pub async fn pause_task(&self, task_id: String) -> FfiResult<()> {
        let queue = self.queue.clone();
        Ok(self
            .runtime
            .run_to_completion(async move { queue.pause_task(&task_id).await })
            .await??)
    }

    /// Resumes an upload using its original task ID.
    pub async fn resume_task(&self, task_id: String) -> FfiResult<()> {
        let queue = self.queue.clone();
        Ok(self
            .runtime
            .run_to_completion(async move { queue.resume_task(&task_id).await })
            .await??)
    }

    /// Retries a task using the current launch's authority.
    pub async fn retry_task(&self, task_id: String) -> FfiResult<()> {
        let queue = self.queue.clone();
        Ok(self
            .runtime
            .run_to_completion(async move { queue.retry_task(&task_id).await })
            .await??)
    }

    /// Cancels the transfer and releases its queue slot.
    pub async fn cancel_task(&self, task_id: String) -> FfiResult<()> {
        let queue = self.queue.clone();
        Ok(self
            .runtime
            .run_to_completion(async move { queue.cancel_task(&task_id).await })
            .await??)
    }

    /// Removes a settled or paused task and its staged source.
    pub async fn remove_task(&self, task_id: String) -> FfiResult<()> {
        let queue = self.queue.clone();
        Ok(self
            .runtime
            .run_to_completion(async move { queue.remove_task(&task_id).await })
            .await??)
    }
}
