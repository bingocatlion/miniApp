//! `FileManager`: metadata hints, transfer queue control and file-resource tasks.
//!
//! Split out of the single `impl FileManager` block in `file.rs` (Phase 2 refactor, no behavior
//! change).

use super::*;

impl FileManager {
    /// Fetches file metadata hint.
    pub(super) async fn fetch_file_metadata_hint(&self, file_id: &str) -> FileMetadataHint {
        let mut hint = Self::infer_metadata_from_file_id(file_id);

        if let Some(rpc_hint) = self.file_client.take_file_metadata_hint(file_id).await {
            hint.merge(rpc_hint);
        }

        if !self.file_client.auth_manager.is_authenticated().await {
            return hint;
        }

        let token = match self.file_client.auth_manager.get_token().await {
            Some(token) => token,
            None => return hint,
        };

        let url = format!(
            "{}/api/v1/files/{}/info",
            self.file_client.api_endpoint, file_id
        );
        let response = match self
            .file_client
            .client
            .get(&url)
            .header("Authorization", format!("Bearer {}", token))
            .header(APP_ID_HTTP_HEADER, self.file_client.app_id_header_value())
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(_) => return hint,
        };

        if !response.status().is_success() {
            return hint;
        }

        let value: serde_json::Value = match response.json().await {
            Ok(v) => v,
            Err(_) => return hint,
        };

        let data = value.get("data").unwrap_or(&value);

        if let Some(bucket) = data.get("bucket").and_then(|v| v.as_str()) {
            hint.bucket = Some(bucket.to_string());
        }
        if let Some(domain) = data
            .get("domain")
            .or_else(|| data.get("biz_domain"))
            .and_then(|v| v.as_str())
        {
            hint.domain = Some(domain.to_string());
        }
        if let Some(scene_key) = data
            .get("scene_key")
            .or_else(|| data.get("scene"))
            .and_then(|v| v.as_str())
        {
            hint.scene_key = Some(scene_key.to_string());
        }
        if let Some(mime) = data
            .get("mime_type")
            .or_else(|| data.get("content_type"))
            .and_then(|v| v.as_str())
        {
            hint.mime_type = Some(mime.to_string());
        }
        if let Some(md5) = data
            .get("md5")
            .or_else(|| data.get("md5_hash"))
            .and_then(|v| v.as_str())
        {
            hint.md5 = Some(md5.to_string());
        }
        if let Some(encryption_key) = data.get("encryption_key").and_then(|v| v.as_str()) {
            hint.encryption_key = Some(encryption_key.to_string());
        }
        if let Some(encrypt_type) = data.get("encrypt_type") {
            hint.encrypt_type = Self::parse_i32_loose(encrypt_type).or(hint.encrypt_type);
        }
        if let Some(content_type) = data.get("content_type") {
            hint.content_type = Self::parse_i32_loose(content_type).or(hint.content_type);
        }
        if let Some(media_metadata) = data.get("media_metadata") {
            hint.media_metadata_json = Some(media_metadata.to_string());
        }
        if let Some(media_relation) = data.get("media_relation") {
            hint.media_relation_json = Some(media_relation.to_string());
        }

        hint
    }

    /// Returns the infer metadata from file id.
    pub(super) fn infer_metadata_from_file_id(file_id: &str) -> FileMetadataHint {
        let mut hint = FileMetadataHint::default();
        hint.domain = Some(default_file_domain());
        let parts: Vec<&str> = file_id.split('_').collect();
        if parts.len() == 5 {
            hint.encrypt_type = parts[2].parse::<i32>().ok();
            hint.content_type = parts[3].parse::<i32>().ok();
        }
        hint
    }

    /// Parses i32 loose.
    pub(super) fn parse_i32_loose(value: &serde_json::Value) -> Option<i32> {
        if let Some(v) = value.as_i64() {
            return i32::try_from(v).ok();
        }
        if let Some(v) = value.as_u64() {
            return i32::try_from(v).ok();
        }
        if let Some(v) = value.as_str() {
            return v.parse::<i32>().ok();
        }
        None
    }

    /// Caches file payload.
    pub(super) async fn cache_file_payload(
        &self,
        file_id: &str,
        data: &Bytes,
        source: &str,
        metadata_hint: &FileMetadataHint,
    ) {
        if self.memory_cache_enabled {
            if let Err(err) = self.add_to_cache(file_id.to_string(), data.clone()).await {
                tracing::warn!(
                    "Failed to update memory cache: file_id={}, source={}, err={}",
                    file_id,
                    source,
                    err
                );
            }
        }

        #[cfg(not(target_arch = "wasm32"))]
        if self.disk_cache_enabled {
            let cache_path = self.disk_cache_file_path(file_id);
            match std::fs::write(&cache_path, data.as_ref()) {
                Ok(_) => {
                    let mut record = Self::completed_cache_record(
                        file_id.to_string(),
                        Some(file_id.to_string()),
                        metadata_hint
                            .bucket
                            .clone()
                            .unwrap_or_else(|| "default".to_string()),
                        metadata_hint
                            .domain
                            .clone()
                            .unwrap_or_else(default_file_domain),
                        metadata_hint.scene_key.clone(),
                        metadata_hint.mime_type.clone(),
                        metadata_hint.md5.clone(),
                        metadata_hint.encrypt_type.unwrap_or(0),
                        metadata_hint.encryption_key.clone(),
                        metadata_hint.content_type,
                        data.len() as i64,
                        cache_path.to_string_lossy().to_string(),
                        source.to_string(),
                    );
                    record.media_metadata_json = metadata_hint.media_metadata_json.clone();
                    record.media_relation_json = metadata_hint.media_relation_json.clone();
                    if let Err(err) = self.upsert_disk_cache_index(&record) {
                        tracing::warn!(
                            "Failed to update disk cache index: file_id={}, source={}, path={}, err={}",
                            file_id,
                            source,
                            cache_path.display(),
                            err
                        );
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        "Failed to write disk cache file: file_id={}, source={}, path={}, err={}",
                        file_id,
                        source,
                        cache_path.display(),
                        err
                    );
                }
            }
        }

        #[cfg(target_arch = "wasm32")]
        if self.wasm_cache_enabled() {
            let record = Self::completed_cache_record(
                file_id.to_string(),
                Some(file_id.to_string()),
                metadata_hint
                    .bucket
                    .clone()
                    .unwrap_or_else(|| "default".to_string()),
                metadata_hint
                    .domain
                    .clone()
                    .unwrap_or_else(default_file_domain),
                metadata_hint.scene_key.clone(),
                metadata_hint.mime_type.clone(),
                metadata_hint.md5.clone(),
                metadata_hint.encrypt_type.unwrap_or(0),
                metadata_hint.encryption_key.clone(),
                metadata_hint.content_type,
                data.len() as i64,
                format!("wasm://cache/{}", file_id),
                source.to_string(),
            );
            let mut record = record;
            record.media_metadata_json = metadata_hint.media_metadata_json.clone();
            record.media_relation_json = metadata_hint.media_relation_json.clone();
            self.upsert_wasm_cache_entry(record).await;
            self.upsert_wasm_cache_payload(file_id, data.clone()).await;
        }
    }

    /// Upload a large file with chunking support
    pub async fn upload_large_file<P>(
        &self,
        file_data: Bytes,
        filename: &str,
        progress_listener: Option<P>,
    ) -> SdkResult<String>
    where
        P: ProgressCallback + 'static,
    {
        self.upload_large_file_with_options(file_data, filename, None, None, progress_listener)
            .await
    }

    /// Enqueue an upload task and return immediately with task metadata.
    pub async fn enqueue_upload_file(
        &self,
        file_data: Bytes,
        filename: &str,
    ) -> SdkResult<FileTransferTask> {
        let total_bytes = file_data.len() as u64;
        let task = self
            .transfer_queue
            .enqueue_upload(FileTransferRequest::upload_bytes(
                file_data.to_vec(),
                filename.to_string(),
            ))
            .await?;
        let multipart_session = MultipartTransferSession::new_upload(
            task.task_id.clone(),
            task.file_id
                .clone()
                .unwrap_or_else(|| format!("queued:{}", task.task_id)),
            task.task_id.clone(),
            filename.to_string(),
            task.bucket.clone(),
            total_bytes,
            self.chunk_size as u64,
        )?;
        self.multipart_transfer_state_store
            .save_session(multipart_session)
            .await?;
        Ok(task)
    }

    /// Enqueue a download task and return immediately with task metadata.
    pub async fn enqueue_download_file(&self, file_id: &str) -> SdkResult<FileTransferTask> {
        self.transfer_queue
            .enqueue_download(FileTransferRequest::download_to_memory(file_id.to_string()))
            .await
    }

    /// Enqueue a download task that writes to a local path using resumable chunks.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn enqueue_download_file_to_path(
        &self,
        file_id: &str,
        local_path: &str,
    ) -> SdkResult<FileTransferTask> {
        if local_path.trim().is_empty() {
            return Err(SdkError::invalid_input("local_path cannot be empty"));
        }
        self.transfer_queue
            .enqueue_download(
                FileTransferRequest::download_to_memory(file_id.to_string())
                    .with_local_path(local_path.to_string()),
            )
            .await
    }

    /// Pause a transfer task and interrupt any active HTTP/RPC request.
    pub async fn pause_transfer(&self, task_id: &str) -> SdkResult<()> {
        self.transfer_queue.pause_task(task_id).await
    }

    /// Resume a paused transfer task.
    pub async fn resume_transfer(&self, task_id: &str) -> SdkResult<()> {
        self.transfer_queue.resume_task(task_id).await
    }

    /// Cancel a transfer task and interrupt any active HTTP/RPC request.
    pub async fn cancel_transfer(&self, task_id: &str) -> SdkResult<()> {
        self.transfer_queue.cancel_task(task_id).await?;
        self.cancel_multipart_sessions_for_transfer(task_id).await
    }

    /// Retry a failed or cancelled transfer task.
    pub async fn retry_transfer(&self, task_id: &str) -> SdkResult<()> {
        self.transfer_queue.retry_task(task_id).await
    }

    /// Remove a non-running transfer task and release retained request context.
    pub async fn remove_transfer(&self, task_id: &str) -> SdkResult<()> {
        self.transfer_queue.remove_task(task_id).await?;
        self.multipart_transfer_state_store
            .delete_session(task_id)
            .await?;
        Ok(())
    }

    /// Pause all upload tasks.
    pub async fn pause_all_uploads(&self) -> SdkResult<()> {
        self.transfer_queue.pause_all_uploads().await
    }

    /// Resume all upload tasks.
    pub async fn resume_all_uploads(&self) -> SdkResult<()> {
        self.transfer_queue.resume_all_uploads().await
    }

    /// Pause all download tasks.
    pub async fn pause_all_downloads(&self) -> SdkResult<()> {
        self.transfer_queue.pause_all_downloads().await
    }

    /// Resume all download tasks.
    pub async fn resume_all_downloads(&self) -> SdkResult<()> {
        self.transfer_queue.resume_all_downloads().await
    }

    /// Return a transfer task snapshot.
    pub async fn get_transfer_task(&self, task_id: &str) -> SdkResult<FileTransferTask> {
        self.transfer_queue.get_task(task_id).await
    }

    /// List transfer tasks by optional kind and status filters.
    pub async fn list_transfer_tasks(
        &self,
        kind: Option<FileTransferKind>,
        status: Option<FileTransferStatus>,
    ) -> Vec<FileTransferTask> {
        self.transfer_queue.list_tasks(kind, status).await
    }

    /// Restores file resource tasks from snapshots.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn restore_file_resource_tasks_from_snapshots(&self) {
        let tasks = match self.file_resource_task_store.load_tasks().await {
            Ok(tasks) => tasks,
            Err(err) => {
                tracing::warn!(
                    "failed to restore file resource task snapshots (continuing without high-level task resume): {}",
                    err
                );
                return;
            }
        };
        for task in tasks {
            if matches!(
                task.status,
                FileResourceTaskStatus::Completed
                    | FileResourceTaskStatus::Cancelled
                    | FileResourceTaskStatus::Failed
                    | FileResourceTaskStatus::Paused
            ) {
                continue;
            }
            if let Err(err) = self.restore_file_resource_task(task).await {
                tracing::warn!("failed to restore file resource task: {}", err);
            }
        }
    }

    /// Restores file resource task.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn restore_file_resource_task(
        &self,
        mut task: FileResourceTask,
    ) -> SdkResult<()> {
        let Some(request_bytes) = self
            .file_resource_task_store
            .load_request(&task.task_id)
            .await?
        else {
            task.status = FileResourceTaskStatus::Failed;
            task.error_message = Some("missing file resource request snapshot".to_string());
            task.touch();
            self.file_resource_task_store.save_task(task).await?;
            return Ok(());
        };
        let request: FileResourceTaskRequest = serde_json::from_slice(&request_bytes)?;
        match request {
            FileResourceTaskRequest::UploadCachedFile {
                local_file_id,
                options,
                ..
            } => {
                self.restore_upload_cached_file_resource_task(task, local_file_id, options)
                    .await
            }
            FileResourceTaskRequest::GetOrPrepareFileToPath {
                file_id,
                local_path,
                ..
            } => {
                self.restore_get_or_prepare_file_to_path_resource_task(task, file_id, local_path)
                    .await
            }
            FileResourceTaskRequest::PrepareAndUploadCachedFile { .. }
            | FileResourceTaskRequest::PrepareAndUploadVideoWithCover { .. }
            | FileResourceTaskRequest::PrepareAndUploadVideoExtractingCover { .. }
            | FileResourceTaskRequest::GetOrPrepareMedia { .. } => {
                self.spawn_file_resource_request_worker(task.task_id.clone(), request);
                Ok(())
            }
        }
    }

    /// Restores upload cached file resource task.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn restore_upload_cached_file_resource_task(
        &self,
        mut task: FileResourceTask,
        local_file_id: String,
        options: Option<FileUploadOptions>,
    ) -> SdkResult<()> {
        let stale_child_task_id = task.child_transfer_task_id.clone();
        let record = self.get_disk_cache_entry(&local_file_id)?.ok_or_else(|| {
            SdkError::file_operation(format!("cache file not found: {}", local_file_id))
        })?;
        let local_path = PathBuf::from(&record.local_path);
        if !local_path.exists() {
            return Err(SdkError::file_operation(format!(
                "cache file payload missing: file_id={}, path={}",
                local_file_id,
                local_path.display()
            )));
        }
        let cache_bytes = std::fs::read(&local_path).map_err(|e| {
            SdkError::file_operation(format!(
                "failed to read cache file {}: {}",
                local_path.display(),
                e
            ))
        })?;
        let filename = local_path
            .file_name()
            .and_then(|value| value.to_str())
            .filter(|value| !value.is_empty())
            .unwrap_or(local_file_id.as_str())
            .to_string();
        if record.md5.as_deref().is_some_and(|expected| {
            !expected.eq_ignore_ascii_case(&format!("{:x}", md5::compute(&cache_bytes)))
        }) {
            return Err(SdkError::file_operation("cached upload content changed"));
        }
        let retained = if let Some(task_id) = stale_child_task_id.as_deref() {
            self.transfer_queue
                .resume_cached_upload(task_id, &cache_bytes, &filename)
                .await?
        } else {
            None
        };
        let child = match retained {
            Some(child) => child,
            None => {
                self.enqueue_upload_file(Bytes::from(cache_bytes), &filename)
                    .await?
            }
        };
        if stale_child_task_id.as_deref() != Some(child.task_id.as_str()) {
            if let Some(stale_child_task_id) = stale_child_task_id {
                let _ = self.remove_transfer(&stale_child_task_id).await;
            }
        }
        task.local_file_id = Some(record.file_id.clone());
        task.child_transfer_task_id = Some(child.task_id.clone());
        task.transferred_bytes = child.transferred_bytes;
        task.total_bytes = child.total_bytes;
        task.status = FileResourceTaskStatus::Pending;
        task.stage = Some("upload".to_string());
        task.error_code = None;
        task.error_message = None;
        task.touch();
        self.file_resource_task_store
            .save_task(task.clone())
            .await?;
        self.file_resource_task_store
            .save_request(
                &task.task_id,
                serde_json::to_vec(&FileResourceTaskRequest::UploadCachedFile {
                    local_file_id: record.file_id,
                    options,
                    child_transfer_task_id: Some(child.task_id),
                })?,
            )
            .await?;
        self.spawn_upload_cached_file_resource_watcher(task.task_id);
        Ok(())
    }

    /// Restores get or prepare file to path resource task.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn restore_get_or_prepare_file_to_path_resource_task(
        &self,
        mut task: FileResourceTask,
        file_id: String,
        local_path: String,
    ) -> SdkResult<()> {
        let stale_child_task_id = task.child_transfer_task_id.clone();
        if let Some(stale_child_task_id) = stale_child_task_id {
            let _ = self.remove_transfer(&stale_child_task_id).await;
        }
        let child = self
            .enqueue_download_file_to_path(&file_id, &local_path)
            .await?;
        task.server_file_id = Some(file_id.clone());
        task.child_transfer_task_id = Some(child.task_id.clone());
        task.transferred_bytes = child.transferred_bytes;
        task.total_bytes = child.total_bytes;
        task.status = FileResourceTaskStatus::Pending;
        task.stage = Some("download".to_string());
        task.output_json = Some(
            serde_json::json!({
                "local_path": local_path,
                "file_id": file_id,
            })
            .to_string(),
        );
        task.error_code = None;
        task.error_message = None;
        task.touch();
        self.file_resource_task_store
            .save_task(task.clone())
            .await?;
        self.file_resource_task_store
            .save_request(
                &task.task_id,
                serde_json::to_vec(&FileResourceTaskRequest::GetOrPrepareFileToPath {
                    file_id,
                    local_path,
                    child_transfer_task_id: Some(child.task_id),
                })?,
            )
            .await?;
        self.spawn_download_file_resource_watcher(task.task_id);
        Ok(())
    }

    /// Enqueue a high-level task that imports bytes into cache and uploads them.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn enqueue_prepare_and_upload_file_from_bytes(
        &self,
        file_data: Bytes,
        filename: &str,
        mime_type: Option<&str>,
        upload_options: Option<FileUploadOptions>,
    ) -> SdkResult<FileResourceTask> {
        if file_data.is_empty() {
            return Err(SdkError::invalid_input("file_data cannot be empty"));
        }
        if filename.trim().is_empty() {
            return Err(SdkError::invalid_input("filename cannot be empty"));
        }
        let prepared = self
            .prepare_local_file_from_bytes(file_data, filename, mime_type)
            .await?;
        let request = FileResourceTaskRequest::PrepareAndUploadCachedFile {
            local_file_id: prepared.file_id,
            upload_options,
        };
        self.enqueue_file_resource_request_task(FileResourceTaskKind::PrepareAndUploadFile, request)
            .await
    }

    /// Enqueue a high-level task that imports a local path into cache and uploads it.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn enqueue_prepare_and_upload_file_from_path(
        &self,
        local_path: &str,
        mime_type: Option<&str>,
        upload_options: Option<FileUploadOptions>,
    ) -> SdkResult<FileResourceTask> {
        if local_path.trim().is_empty() {
            return Err(SdkError::invalid_input("local_path cannot be empty"));
        }
        let prepared = self
            .prepare_local_file_from_path(local_path, mime_type)
            .await?;
        let request = FileResourceTaskRequest::PrepareAndUploadCachedFile {
            local_file_id: prepared.file_id,
            upload_options,
        };
        self.enqueue_file_resource_request_task(FileResourceTaskKind::PrepareAndUploadFile, request)
            .await
    }

    /// Enqueue a high-level video upload task for cached video and cover files.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn enqueue_prepare_and_upload_video_with_cover(
        &self,
        video_local_file_id: &str,
        cover_local_file_id: &str,
        options: VideoUploadOptions,
    ) -> SdkResult<FileResourceTask> {
        if video_local_file_id.trim().is_empty() {
            return Err(SdkError::invalid_input(
                "video_local_file_id cannot be empty",
            ));
        }
        if cover_local_file_id.trim().is_empty() {
            return Err(SdkError::invalid_input(
                "cover_local_file_id cannot be empty",
            ));
        }
        let request = FileResourceTaskRequest::PrepareAndUploadVideoWithCover {
            video_local_file_id: video_local_file_id.to_string(),
            cover_local_file_id: cover_local_file_id.to_string(),
            options,
        };
        self.enqueue_file_resource_request_task(
            FileResourceTaskKind::PrepareAndUploadVideo,
            request,
        )
        .await
    }

    /// Enqueue a high-level video upload task that extracts a cover before upload.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn enqueue_prepare_and_upload_video_extracting_cover(
        &self,
        video_local_file_id: &str,
        options: VideoUploadOptions,
    ) -> SdkResult<FileResourceTask> {
        if video_local_file_id.trim().is_empty() {
            return Err(SdkError::invalid_input(
                "video_local_file_id cannot be empty",
            ));
        }
        let request = FileResourceTaskRequest::PrepareAndUploadVideoExtractingCover {
            video_local_file_id: video_local_file_id.to_string(),
            options,
        };
        self.enqueue_file_resource_request_task(
            FileResourceTaskKind::PrepareAndUploadVideo,
            request,
        )
        .await
    }

    /// Enqueue a high-level media resource preparation task.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn enqueue_get_or_prepare_media(
        &self,
        file_id: &str,
        options: MediaAccessOptions,
    ) -> SdkResult<FileResourceTask> {
        if file_id.trim().is_empty() {
            return Err(SdkError::invalid_input("file_id cannot be empty"));
        }
        let request = FileResourceTaskRequest::GetOrPrepareMedia {
            file_id: file_id.to_string(),
            options,
        };
        self.enqueue_file_resource_request_task(FileResourceTaskKind::GetOrPrepareMedia, request)
            .await
    }

    /// Enqueues file resource request task.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn enqueue_file_resource_request_task(
        &self,
        kind: FileResourceTaskKind,
        request: FileResourceTaskRequest,
    ) -> SdkResult<FileResourceTask> {
        let mut task = FileResourceTask::new(kind);
        task.stage = Some("prepare".to_string());
        task.touch();
        self.file_resource_task_store
            .save_task(task.clone())
            .await?;
        self.file_resource_task_store
            .save_request(&task.task_id, serde_json::to_vec(&request)?)
            .await?;
        self.spawn_file_resource_request_worker(task.task_id.clone(), request);
        Ok(task)
    }

    /// Spawns file resource request worker.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn spawn_file_resource_request_worker(
        &self,
        resource_task_id: String,
        request: FileResourceTaskRequest,
    ) {
        let manager = self.clone();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("file resource request worker runtime");
            runtime.block_on(async move {
                manager
                    .run_file_resource_request_task(resource_task_id, request)
                    .await;
            });
        });
    }

    /// Runs file resource request task.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn run_file_resource_request_task(
        &self,
        resource_task_id: String,
        request: FileResourceTaskRequest,
    ) {
        let result = self
            .execute_file_resource_request_task(&resource_task_id, request)
            .await;
        let mut task = match require_file_resource_task(
            self.file_resource_task_store.as_ref(),
            &resource_task_id,
        )
        .await
        {
            Ok(task) => task,
            Err(_) => return,
        };
        match result {
            Ok((output_json, local_file_id, server_file_id)) => {
                task.output_json = Some(output_json);
                task.local_file_id = local_file_id.or(task.local_file_id);
                task.server_file_id = server_file_id.or(task.server_file_id);
                task.status = FileResourceTaskStatus::Completed;
                task.stage = Some("completed".to_string());
                task.error_code = None;
                task.error_message = None;
            }
            Err(err) => {
                if matches!(
                    task.status,
                    FileResourceTaskStatus::Cancelled | FileResourceTaskStatus::Cancelling
                ) {
                    task.status = FileResourceTaskStatus::Cancelled;
                } else {
                    task.status = FileResourceTaskStatus::Failed;
                    task.error_message = Some(err.to_string());
                }
            }
        }
        task.touch();
        let _ = self.file_resource_task_store.save_task(task).await;
    }

    /// Executes file resource request task.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn execute_file_resource_request_task(
        &self,
        resource_task_id: &str,
        request: FileResourceTaskRequest,
    ) -> SdkResult<(String, Option<String>, Option<String>)> {
        let mut task =
            require_file_resource_task(self.file_resource_task_store.as_ref(), resource_task_id)
                .await?;
        task.status = FileResourceTaskStatus::Running;
        task.touch();
        self.file_resource_task_store.save_task(task).await?;

        match request {
            FileResourceTaskRequest::PrepareAndUploadCachedFile {
                local_file_id,
                upload_options,
            } => {
                self.update_file_resource_task_stage(resource_task_id, "upload")
                    .await?;
                let result = self
                    .upload_cached_file::<NoopProgressCallback>(
                        &local_file_id,
                        upload_options,
                        None,
                    )
                    .await?;
                self.file_upload_result_resource_output(resource_task_id, result)
            }
            FileResourceTaskRequest::PrepareAndUploadVideoWithCover {
                video_local_file_id,
                cover_local_file_id,
                options,
            } => {
                self.update_file_resource_task_stage(resource_task_id, "upload_video")
                    .await?;
                let result = self
                    .prepare_and_upload_video_with_cover::<NoopProgressCallback>(
                        &video_local_file_id,
                        &cover_local_file_id,
                        options,
                        None,
                    )
                    .await?;
                let video_file_id = result.video.server_file_id.clone();
                Ok((
                    serde_json::to_string(&result)?,
                    Some(result.video.local_file_id),
                    Some(video_file_id),
                ))
            }
            FileResourceTaskRequest::PrepareAndUploadVideoExtractingCover {
                video_local_file_id,
                options,
            } => {
                self.update_file_resource_task_stage(resource_task_id, "prepare_video")
                    .await?;
                let result = self
                    .prepare_and_upload_video_extracting_cover::<NoopProgressCallback>(
                        &video_local_file_id,
                        options,
                        None,
                    )
                    .await?;
                let video_file_id = result.video.server_file_id.clone();
                Ok((
                    serde_json::to_string(&result)?,
                    Some(result.video.local_file_id),
                    Some(video_file_id),
                ))
            }
            FileResourceTaskRequest::GetOrPrepareMedia { file_id, options } => {
                self.update_file_resource_task_stage(resource_task_id, "prepare_media")
                    .await?;
                let result = self
                    .get_or_prepare_media::<NoopProgressCallback>(&file_id, options, None)
                    .await?;
                Ok((serde_json::to_string(&result)?, None, Some(file_id)))
            }
            FileResourceTaskRequest::UploadCachedFile { .. }
            | FileResourceTaskRequest::GetOrPrepareFileToPath { .. } => Err(
                SdkError::file_operation("child-transfer resource requests use transfer watchers"),
            ),
        }
    }

    /// Updates file resource task stage.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn update_file_resource_task_stage(
        &self,
        task_id: &str,
        stage: &str,
    ) -> SdkResult<()> {
        let mut task =
            require_file_resource_task(self.file_resource_task_store.as_ref(), task_id).await?;
        task.status = FileResourceTaskStatus::Running;
        task.stage = Some(stage.to_string());
        task.touch();
        self.file_resource_task_store.save_task(task).await
    }

    /// Returns the file upload result resource output.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn file_upload_result_resource_output(
        &self,
        resource_task_id: &str,
        mut result: FileUploadResult,
    ) -> SdkResult<(String, Option<String>, Option<String>)> {
        result.upload_task_id = Some(resource_task_id.to_string());
        let local_file_id = result.local_file_id.clone();
        let server_file_id = result.server_file_id.clone();
        Ok((
            serde_json::to_string(&result)?,
            Some(local_file_id),
            Some(server_file_id),
        ))
    }

    /// Enqueue a high-level upload task for a file already imported into SDK cache.
    ///
    /// This App-facing task wraps the low-level transfer queue so callers can
    /// observe and control cache-first upload workflows with a stable task id.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn enqueue_upload_cached_file(
        &self,
        local_file_id: &str,
        options: Option<FileUploadOptions>,
    ) -> SdkResult<FileResourceTask> {
        if local_file_id.trim().is_empty() {
            return Err(SdkError::invalid_input("local_file_id cannot be empty"));
        }
        if options.as_ref().is_some_and(|value| {
            value.force_reupload
                || value.prefer_multipart
                || value.metadata_json.is_some()
                || value.media_metadata_json.is_some()
                || value.media_relation_json.is_some()
                || value.encrypt_policy.is_some()
                || value.progress_token.is_some()
        }) {
            return Err(SdkError::file_operation(
                "enqueue_upload_cached_file currently supports default upload options; use upload_cached_file for advanced options until staged resumable upload is enabled",
            ));
        }

        let record = self.get_disk_cache_entry(local_file_id)?.ok_or_else(|| {
            SdkError::file_operation(format!("cache file not found: {}", local_file_id))
        })?;
        if record.cache_state != FILE_CACHE_STATE_COMPLETED || record.status != "completed" {
            return Err(SdkError::file_operation(format!(
                "cache file is not ready: file_id={}, cache_state={}, status={}",
                local_file_id, record.cache_state, record.status
            )));
        }
        let local_path = PathBuf::from(&record.local_path);
        if !local_path.exists() {
            return Err(SdkError::file_operation(format!(
                "cache file payload missing: file_id={}, path={}",
                local_file_id,
                local_path.display()
            )));
        }
        let cache_bytes = std::fs::read(&local_path).map_err(|e| {
            SdkError::file_operation(format!(
                "failed to read cache file {}: {}",
                local_path.display(),
                e
            ))
        })?;
        if cache_bytes.is_empty() {
            return Err(SdkError::file_operation(format!(
                "cache file payload is empty: file_id={}",
                local_file_id
            )));
        }
        let filename = local_path
            .file_name()
            .and_then(|value| value.to_str())
            .filter(|value| !value.is_empty())
            .unwrap_or(local_file_id)
            .to_string();
        let child = self
            .enqueue_upload_file(Bytes::from(cache_bytes), &filename)
            .await?;

        let mut task = FileResourceTask::new(FileResourceTaskKind::UploadCachedFile);
        task.local_file_id = Some(record.file_id.clone());
        task.child_transfer_task_id = Some(child.task_id.clone());
        task.total_bytes = child.total_bytes;
        task.transferred_bytes = child.transferred_bytes;
        task.stage = Some("upload".to_string());
        task.touch();
        self.file_resource_task_store
            .save_task(task.clone())
            .await?;
        self.file_resource_task_store
            .save_request(
                &task.task_id,
                serde_json::to_vec(&FileResourceTaskRequest::UploadCachedFile {
                    local_file_id: record.file_id,
                    options,
                    child_transfer_task_id: Some(child.task_id),
                })?,
            )
            .await?;

        self.spawn_upload_cached_file_resource_watcher(task.task_id.clone());
        Ok(task)
    }

    /// Enqueue a high-level get-or-prepare download task that writes to a local path.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn enqueue_get_or_prepare_file_to_path(
        &self,
        file_id: &str,
        local_path: &str,
        _options: FileAccessOptions,
    ) -> SdkResult<FileResourceTask> {
        if file_id.trim().is_empty() {
            return Err(SdkError::invalid_input("file_id cannot be empty"));
        }
        if local_path.trim().is_empty() {
            return Err(SdkError::invalid_input("local_path cannot be empty"));
        }
        let child = self
            .enqueue_download_file_to_path(file_id, local_path)
            .await?;
        let mut task = FileResourceTask::new(FileResourceTaskKind::GetOrPrepareFile);
        task.server_file_id = Some(file_id.to_string());
        task.child_transfer_task_id = Some(child.task_id.clone());
        task.total_bytes = child.total_bytes;
        task.transferred_bytes = child.transferred_bytes;
        task.stage = Some("download".to_string());
        task.output_json = Some(
            serde_json::json!({
                "local_path": local_path,
                "file_id": file_id,
            })
            .to_string(),
        );
        task.touch();
        self.file_resource_task_store
            .save_task(task.clone())
            .await?;
        self.file_resource_task_store
            .save_request(
                &task.task_id,
                serde_json::to_vec(&FileResourceTaskRequest::GetOrPrepareFileToPath {
                    file_id: file_id.to_string(),
                    local_path: local_path.to_string(),
                    child_transfer_task_id: Some(child.task_id),
                })?,
            )
            .await?;
        self.spawn_download_file_resource_watcher(task.task_id.clone());
        Ok(task)
    }

    /// Spawns download file resource watcher.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn spawn_download_file_resource_watcher(&self, resource_task_id: String) {
        let store = Arc::clone(&self.file_resource_task_store);
        let transfer_queue = self.transfer_queue.clone();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("file resource download worker runtime");
            runtime.block_on(async move {
                let _ = Self::watch_download_file_resource_task(
                    store,
                    transfer_queue,
                    resource_task_id,
                )
                .await;
            });
        });
    }

    /// Watches download file resource task.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn watch_download_file_resource_task(
        store: Arc<dyn FileResourceTaskStore>,
        transfer_queue: FileTransferQueue,
        resource_task_id: String,
    ) -> SdkResult<()> {
        loop {
            let stored = require_file_resource_task(store.as_ref(), &resource_task_id).await?;
            let mut task = stored.clone();
            let Some(child_task_id) = task.child_transfer_task_id.clone() else {
                task.status = FileResourceTaskStatus::Failed;
                task.error_message =
                    Some("download resource task missing child transfer".to_string());
                task.touch();
                store.save_task(task).await?;
                return Ok(());
            };
            let child = transfer_queue.get_task(&child_task_id).await?;
            task.transferred_bytes = child.transferred_bytes;
            task.total_bytes = child.total_bytes;
            task.status = match child.status {
                FileTransferStatus::Pending => FileResourceTaskStatus::Pending,
                FileTransferStatus::Running => FileResourceTaskStatus::Running,
                FileTransferStatus::Pausing => FileResourceTaskStatus::Pausing,
                FileTransferStatus::Paused => FileResourceTaskStatus::Paused,
                FileTransferStatus::Cancelling => FileResourceTaskStatus::Cancelling,
                FileTransferStatus::Cancelled => FileResourceTaskStatus::Cancelled,
                FileTransferStatus::Completed => FileResourceTaskStatus::Completed,
                FileTransferStatus::Failed => FileResourceTaskStatus::Failed,
            };
            task.error_message = child.error_message.clone();
            task.error_code = child.failure_code.clone();
            if child.status == FileTransferStatus::Completed {
                task.output_json = Some(
                    serde_json::json!({
                        "file_id": child.file_id,
                        "local_path": child.local_path,
                    })
                    .to_string(),
                );
            }
            let terminal = matches!(
                child.status,
                FileTransferStatus::Completed
                    | FileTransferStatus::Cancelled
                    | FileTransferStatus::Failed
            );
            Self::save_watched_resource_task_if_changed(store.as_ref(), &stored, task).await?;
            if terminal {
                return Ok(());
            }
            crate::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }

    /// Spawns upload cached file resource watcher.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn spawn_upload_cached_file_resource_watcher(&self, resource_task_id: String) {
        let store = Arc::clone(&self.file_resource_task_store);
        let transfer_queue = self.transfer_queue.clone();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("file resource task worker runtime");
            runtime.block_on(async move {
                let _ = Self::watch_upload_cached_file_resource_task(
                    store,
                    transfer_queue,
                    resource_task_id,
                )
                .await;
            });
        });
    }

    /// Watches upload cached file resource task.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn watch_upload_cached_file_resource_task(
        store: Arc<dyn FileResourceTaskStore>,
        transfer_queue: FileTransferQueue,
        resource_task_id: String,
    ) -> SdkResult<()> {
        let mut previous_child = None;
        loop {
            let stored = require_file_resource_task(store.as_ref(), &resource_task_id).await?;
            if matches!(
                stored.status,
                FileResourceTaskStatus::Completed
                    | FileResourceTaskStatus::Cancelled
                    | FileResourceTaskStatus::Failed
            ) {
                return Ok(());
            }
            let mut task = stored.clone();
            let Some(child_task_id) = task.child_transfer_task_id.clone() else {
                task.status = FileResourceTaskStatus::Failed;
                task.error_message =
                    Some("upload resource task missing child transfer".to_string());
                task.touch();
                store.save_task(task).await?;
                return Ok(());
            };
            let child = transfer_queue.get_task(&child_task_id).await?;
            if previous_child.as_ref() == Some(&child) {
                crate::time::sleep(std::time::Duration::from_millis(25)).await;
                continue;
            }
            previous_child = Some(child.clone());
            task.transferred_bytes = child.transferred_bytes;
            task.total_bytes = child.total_bytes;
            task.status = match child.status {
                FileTransferStatus::Pending => FileResourceTaskStatus::Pending,
                FileTransferStatus::Running => FileResourceTaskStatus::Running,
                FileTransferStatus::Pausing => FileResourceTaskStatus::Pausing,
                FileTransferStatus::Paused => FileResourceTaskStatus::Paused,
                FileTransferStatus::Cancelling => FileResourceTaskStatus::Cancelling,
                FileTransferStatus::Cancelled => FileResourceTaskStatus::Cancelled,
                FileTransferStatus::Completed => FileResourceTaskStatus::Completed,
                FileTransferStatus::Failed => FileResourceTaskStatus::Failed,
            };
            if let Some(file_id) = child.file_id.clone() {
                task.server_file_id = Some(file_id);
            }
            task.error_message = child.error_message.clone();
            task.error_code = child.failure_code.clone();
            if child.status == FileTransferStatus::Completed {
                let result = Self::complete_upload_cached_resource_task_from_child(&task, &child)?;
                task.output_json = Some(serde_json::to_string(&result)?);
                task.local_file_id = Some(result.local_file_id.clone());
                task.server_file_id = Some(result.server_file_id.clone());
                task.status = FileResourceTaskStatus::Completed;
                task.touch();
                store.save_task(task).await?;
                return Ok(());
            }
            let terminal = matches!(
                child.status,
                FileTransferStatus::Cancelled | FileTransferStatus::Failed
            );
            Self::save_watched_resource_task_if_changed(store.as_ref(), &stored, task).await?;
            if terminal {
                return Ok(());
            }
            crate::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }

    /// Returns whether a watcher-derived resource task differs from the record it was derived
    /// from, comparing only the fields a child-transfer watcher writes (`updated_at` excluded).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn watched_resource_task_changed(
        stored: &FileResourceTask,
        derived: &FileResourceTask,
    ) -> bool {
        stored.status != derived.status
            || stored.transferred_bytes != derived.transferred_bytes
            || stored.total_bytes != derived.total_bytes
            || stored.local_file_id != derived.local_file_id
            || stored.server_file_id != derived.server_file_id
            || stored.output_json != derived.output_json
            || stored.error_code != derived.error_code
            || stored.error_message != derived.error_message
    }

    /// Persists a watcher-derived resource task only when it changed relative to `stored`.
    ///
    /// Watchers poll every 25 ms. Rewriting an unchanged record on every tick let a stale watcher
    /// (e.g. one owned by an older `FileManager` on the same storage, whose child transfer is
    /// parked) keep overwriting the record a newer owner had just resumed
    /// (BugFix-20261028-sdk-file-task-store-isolation). Skipping no-op writes confines a
    /// watcher's writes to real child-state transitions.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn save_watched_resource_task_if_changed(
        store: &dyn FileResourceTaskStore,
        stored: &FileResourceTask,
        mut derived: FileResourceTask,
    ) -> SdkResult<()> {
        if !Self::watched_resource_task_changed(stored, &derived) {
            tracing::debug!(
                task_id = %derived.task_id,
                status = ?derived.status,
                "resource task watcher skipped unchanged save"
            );
            return Ok(());
        }
        tracing::debug!(
            task_id = %derived.task_id,
            from = ?stored.status,
            to = ?derived.status,
            transferred_bytes = derived.transferred_bytes,
            "resource task watcher saving changed state"
        );
        derived.touch();
        store.save_task(derived).await
    }

    /// Completes upload cached resource task from child.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn complete_upload_cached_resource_task_from_child(
        task: &FileResourceTask,
        child: &FileTransferTask,
    ) -> SdkResult<FileUploadResult> {
        let local_file_id = task.local_file_id.as_deref().ok_or_else(|| {
            SdkError::file_operation("upload resource task missing local_file_id")
        })?;
        let server_file_id = child.file_id.clone().ok_or_else(|| {
            SdkError::file_operation("completed child upload missing server file_id")
        })?;
        let cached_handle = CachedFileHandle {
            file_id: local_file_id.to_string(),
            source_file_id: server_file_id.clone(),
            variant_key: FILE_CACHE_ORIGINAL_VARIANT_KEY.to_string(),
            local_path: child.local_path.clone().unwrap_or_default(),
            mime_type: None,
            size: child.total_bytes,
            cache_hit: false,
            cache_state: FILE_CACHE_STATE_COMPLETED.to_string(),
            from_negative_cache: false,
        };
        Ok(FileUploadResult {
            local_file_id: local_file_id.to_string(),
            server_file_id,
            cached_handle,
            upload_task_id: Some(task.task_id.clone()),
            encryption_info: None,
            md5: None,
            size: child.total_bytes,
            cache_state: FILE_CACHE_STATE_COMPLETED.to_string(),
        })
    }

    /// Pause a high-level file resource task and its child transfer task.
    pub async fn pause_file_resource_task(&self, task_id: &str) -> SdkResult<()> {
        let mut task =
            require_file_resource_task(self.file_resource_task_store.as_ref(), task_id).await?;
        if let Some(child_task_id) = task.child_transfer_task_id.clone() {
            self.pause_transfer(&child_task_id).await?;
            let child = self.get_transfer_task(&child_task_id).await?;
            task.status = Self::resource_status_from_transfer_status(child.status);
        } else {
            task.status = match task.status {
                FileResourceTaskStatus::Pending => FileResourceTaskStatus::Paused,
                FileResourceTaskStatus::Running => FileResourceTaskStatus::Pausing,
                status => status,
            };
        }
        task.touch();
        self.file_resource_task_store.save_task(task).await
    }

    /// Resume a paused high-level file resource task and its child transfer task.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn resume_file_resource_task(&self, task_id: &str) -> SdkResult<()> {
        let mut task =
            require_file_resource_task(self.file_resource_task_store.as_ref(), task_id).await?;
        if matches!(
            task.status,
            FileResourceTaskStatus::Paused | FileResourceTaskStatus::Pausing
        ) && self
            .file_resource_task_store
            .load_request(task_id)
            .await?
            .is_some()
        {
            self.restore_file_resource_task(task).await?;
            return Ok(());
        }
        if let Some(child_task_id) = task.child_transfer_task_id.clone() {
            let child = self.get_transfer_task(&child_task_id).await?;
            if child.status == FileTransferStatus::Paused
                && child.error_message.as_deref().is_some_and(|message| {
                    message.contains("restored after SDK restart")
                        || message.contains("cannot continue without request context")
                })
            {
                task.child_transfer_task_id = None;
                self.restore_file_resource_task(task).await?;
                return Ok(());
            }
            match self.resume_transfer(&child_task_id).await {
                Ok(()) => {}
                Err(err)
                    if err
                        .to_string()
                        .contains("cannot continue without request context") =>
                {
                    task.child_transfer_task_id = None;
                    self.restore_file_resource_task(task).await?;
                    return Ok(());
                }
                Err(err) => return Err(err),
            }
        } else if matches!(
            task.status,
            FileResourceTaskStatus::Paused
                | FileResourceTaskStatus::Pausing
                | FileResourceTaskStatus::Pending
                | FileResourceTaskStatus::Running
        ) {
            self.restore_file_resource_task(task).await?;
            return Ok(());
        }
        if matches!(
            task.status,
            FileResourceTaskStatus::Paused | FileResourceTaskStatus::Pausing
        ) {
            task.status = FileResourceTaskStatus::Pending;
            task.touch();
            self.file_resource_task_store.save_task(task).await?;
        }
        Ok(())
    }

    /// Resume is implemented by bindings-wasm for browser resource tasks.
    #[cfg(target_arch = "wasm32")]
    pub async fn resume_file_resource_task(&self, _task_id: &str) -> SdkResult<()> {
        Err(SdkError::file_operation(
            "core wasm FileResourceTask resume is provided by bindings-wasm",
        ))
    }

    /// Cancel a high-level file resource task and its child transfer task.
    pub async fn cancel_file_resource_task(&self, task_id: &str) -> SdkResult<()> {
        let mut task =
            require_file_resource_task(self.file_resource_task_store.as_ref(), task_id).await?;
        #[cfg(not(target_arch = "wasm32"))]
        let cancel_cleanup_path = task.output_json.as_ref().and_then(|json| {
            serde_json::from_str::<serde_json::Value>(json)
                .ok()
                .and_then(|value| {
                    value
                        .get("local_path")
                        .and_then(|path| path.as_str())
                        .map(str::to_string)
                })
        });
        if let Some(child_task_id) = task.child_transfer_task_id.clone() {
            self.cancel_transfer(&child_task_id).await?;
            let child = self.get_transfer_task(&child_task_id).await?;
            task.status = Self::resource_status_from_transfer_status(child.status);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(local_path) = cancel_cleanup_path {
            Self::cleanup_download_sidecar_paths(&local_path)?;
        }
        if task.child_transfer_task_id.is_none() {
            task.status = match task.status {
                FileResourceTaskStatus::Running | FileResourceTaskStatus::Pausing => {
                    FileResourceTaskStatus::Cancelling
                }
                FileResourceTaskStatus::Completed => FileResourceTaskStatus::Completed,
                _ => FileResourceTaskStatus::Cancelled,
            };
        }
        task.touch();
        self.file_resource_task_store.save_task(task).await
    }

    /// Returns the resource status from transfer status.
    pub(super) fn resource_status_from_transfer_status(
        status: FileTransferStatus,
    ) -> FileResourceTaskStatus {
        match status {
            FileTransferStatus::Pending => FileResourceTaskStatus::Pending,
            FileTransferStatus::Running => FileResourceTaskStatus::Running,
            FileTransferStatus::Pausing => FileResourceTaskStatus::Pausing,
            FileTransferStatus::Paused => FileResourceTaskStatus::Paused,
            FileTransferStatus::Cancelling => FileResourceTaskStatus::Cancelling,
            FileTransferStatus::Cancelled => FileResourceTaskStatus::Cancelled,
            FileTransferStatus::Completed => FileResourceTaskStatus::Completed,
            FileTransferStatus::Failed => FileResourceTaskStatus::Failed,
        }
    }

    /// Cleans up download sidecar paths.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn cleanup_download_sidecar_paths(local_path: &str) -> SdkResult<()> {
        let final_path = PathBuf::from(local_path);
        for path in [
            final_path.with_extension("part"),
            final_path.with_extension("resume.json"),
        ] {
            match std::fs::remove_file(&path) {
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(SdkError::file_operation(format!(
                        "failed to remove download sidecar {}: {}",
                        path.display(),
                        err
                    )));
                }
            }
        }
        Ok(())
    }

    /// Return a high-level file resource task snapshot.
    pub async fn get_file_resource_task(&self, task_id: &str) -> SdkResult<FileResourceTask> {
        require_file_resource_task(self.file_resource_task_store.as_ref(), task_id).await
    }

    /// Return the persisted request snapshot JSON for a high-level file resource task.
    pub async fn get_file_resource_task_request_json(
        &self,
        task_id: &str,
    ) -> SdkResult<Option<String>> {
        let Some(bytes) = self.file_resource_task_store.load_request(task_id).await? else {
            return Ok(None);
        };
        let request_json = String::from_utf8(bytes).map_err(|err| {
            SdkError::file_operation(format!("file resource request is not utf8: {}", err))
        })?;
        Ok(Some(request_json))
    }

    /// List all high-level file resource tasks.
    pub async fn list_file_resource_tasks(&self) -> SdkResult<Vec<FileResourceTask>> {
        self.file_resource_task_store.load_tasks().await
    }

    /// Delete a high-level task snapshot and its persisted request snapshot.
    pub async fn remove_file_resource_task(&self, task_id: &str) -> SdkResult<()> {
        self.file_resource_task_store.delete_task(task_id).await?;
        self.file_resource_task_store.delete_request(task_id).await
    }
}
