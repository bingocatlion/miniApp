//! `FileManager`: multipart / chunked upload resume and download.
//!
//! Split out of the single `impl FileManager` block in `file.rs` (Phase 2 refactor, no behavior
//! change).

use super::*;

impl FileManager {
    /// List persisted multipart upload session states.
    pub async fn list_multipart_transfer_sessions(
        &self,
    ) -> SdkResult<Vec<MultipartTransferSession>> {
        self.multipart_transfer_state_store.load_sessions().await
    }

    /// Cancels multipart sessions for transfer.
    pub(super) async fn cancel_multipart_sessions_for_transfer(
        &self,
        task_id: &str,
    ) -> SdkResult<()> {
        let sessions = self.multipart_transfer_state_store.load_sessions().await?;
        for mut session in sessions.into_iter().filter(|session| {
            Self::multipart_session_matches_transfer_task(&session.task_id, task_id)
        }) {
            if session.status != crate::file_transfer::MultipartTransferSessionStatus::Active {
                continue;
            }
            for part in session.parts.clone() {
                if part.status != crate::file_transfer::MultipartPartStatus::Completed {
                    session.mark_part_cancelled(part.part_number)?;
                }
            }
            session.mark_cancelled();
            self.multipart_transfer_state_store
                .save_session(session)
                .await?;
        }
        Ok(())
    }

    /// Returns the multipart session matches transfer task.
    pub(super) fn multipart_session_matches_transfer_task(
        session_task_id: &str,
        transfer_task_id: &str,
    ) -> bool {
        if session_task_id == transfer_task_id {
            return true;
        }
        session_task_id
            .strip_prefix("multipart:")
            .map_or(false, |value| value == transfer_task_id)
            || session_task_id
                .strip_prefix("presigned-multipart:")
                .map_or(false, |value| value == transfer_task_id)
            || session_task_id
                .strip_prefix("http-chunked:")
                .map_or(false, |value| value == transfer_task_id)
    }

    /// Resume an active RPC multipart upload and skip already completed parts.
    pub async fn resume_multipart_upload<P>(
        &self,
        task_id: &str,
        file_data: Bytes,
        progress_listener: Option<P>,
    ) -> SdkResult<String>
    where
        P: ProgressCallback + 'static,
    {
        let session = self
            .multipart_transfer_state_store
            .load_session(task_id)
            .await?
            .ok_or_else(|| {
                SdkError::not_found(format!("multipart session not found: {task_id}"))
            })?;

        if session.status != crate::file_transfer::MultipartTransferSessionStatus::Active {
            return Err(SdkError::file_operation(format!(
                "multipart session {} is not resumable because status is {:?}",
                task_id, session.status
            )));
        }
        if !session.task_id.starts_with("multipart:")
            && !session.task_id.starts_with("presigned-multipart:")
        {
            return Err(SdkError::file_operation(format!(
                "unsupported multipart resume transport; session {} uses transport {}",
                task_id, session.task_id
            )));
        }
        if file_data.len() as u64 != session.total_bytes {
            return Err(SdkError::invalid_input(format!(
                "multipart resume data size mismatch: expected {}, got {}",
                session.total_bytes,
                file_data.len()
            )));
        }

        #[cfg(feature = "im")]
        {
            self.resume_multipart_upload_via_protocol(session, file_data, progress_listener)
                .await
        }
        #[cfg(not(feature = "im"))]
        {
            // Without `im` there is no protocol file client: same outcome as an upstream
            // build whose file-transfer runtime is not wired (f6 task 2.2).
            let _ = (session, file_data, progress_listener);
            self.file_client.ensure_http_file_transport().await?;
            Err(SdkError::file_operation(
                "multipart resume requires protocol file client",
            ))
        }
    }

    /// Protocol (IM file RPC) part of [`Self::resume_multipart_upload`].
    #[cfg(feature = "im")]
    async fn resume_multipart_upload_via_protocol<P>(
        &self,
        mut session: crate::file_transfer::MultipartTransferSession,
        file_data: Bytes,
        progress_listener: Option<P>,
    ) -> SdkResult<String>
    where
        P: ProgressCallback + 'static,
    {
        let protocol_client = self
            .file_client
            .resolve_protocol_client_for_file_ops()
            .await?
            .ok_or_else(|| {
                SdkError::file_operation("multipart resume requires protocol file client")
            })?;

        if session.task_id.starts_with("presigned-multipart:") {
            let missing_part_numbers = session
                .parts
                .iter()
                .filter(|part| part.status != crate::file_transfer::MultipartPartStatus::Completed)
                .map(|part| part.part_number)
                .collect::<Vec<_>>();
            let refreshed_part_urls = if missing_part_numbers.is_empty() {
                HashMap::new()
            } else {
                let response = protocol_client
                    .presigned_multipart_refresh(FilePresignedMultipartRefreshRequest {
                        bucket: session.bucket.clone(),
                        file_id: session.file_id.clone(),
                        upload_id: session.upload_id.clone(),
                        part_numbers: missing_part_numbers.clone(),
                        expires_in: None,
                    })
                    .await
                    .map_err(|e| {
                        SdkError::file_operation(format!(
                            "protocol presigned multipart refresh failed for upload {}: {}",
                            session.upload_id, e
                        ))
                    })?;
                response
                    .part_urls
                    .into_iter()
                    .map(|part| (part.part_number, part.upload_url))
                    .collect::<HashMap<_, _>>()
            };

            let mut uploaded = session
                .parts
                .iter()
                .filter(|part| part.status == crate::file_transfer::MultipartPartStatus::Completed)
                .map(|part| part.size)
                .sum::<u64>();
            if let Some(ref callback) = progress_listener {
                callback.on_progress(uploaded.min(session.total_bytes), session.total_bytes);
            }

            let mut completed_parts = Vec::with_capacity(session.parts.len());
            for part_snapshot in session.parts.clone() {
                let part_number = part_snapshot.part_number;
                if part_snapshot.status == crate::file_transfer::MultipartPartStatus::Completed {
                    completed_parts.push(FilePartInfo {
                        part_number,
                        etag: part_snapshot.etag.unwrap_or_default(),
                        size: Some(part_snapshot.size as i64),
                    });
                    continue;
                }

                let upload_url = refreshed_part_urls.get(&part_number).ok_or_else(|| {
                    SdkError::file_operation(format!(
                        "protocol presigned multipart refresh did not return URL for part {}",
                        part_number
                    ))
                })?;
                let chunk_start = usize::try_from(part_snapshot.offset)
                    .map_err(|_| SdkError::file_operation("multipart part offset overflow"))?;
                let chunk_size = usize::try_from(part_snapshot.size)
                    .map_err(|_| SdkError::file_operation("multipart part size overflow"))?;
                let chunk_end = chunk_start
                    .checked_add(chunk_size)
                    .ok_or_else(|| SdkError::file_operation("multipart part end overflow"))?;
                let chunk = file_data.slice(chunk_start..chunk_end);

                session.mark_part_uploading(part_number)?;
                self.multipart_transfer_state_store
                    .save_session(session.clone())
                    .await?;
                let upload_response = match self
                    .file_client
                    .client
                    .put(upload_url)
                    .header("Content-Type", "application/octet-stream")
                    .body(chunk.to_vec())
                    .send()
                    .await
                {
                    Ok(response) => response,
                    Err(e) => {
                        session.mark_part_failed(part_number, e.to_string())?;
                        self.multipart_transfer_state_store
                            .save_session(session.clone())
                            .await?;
                        return Err(SdkError::network(e.to_string()));
                    }
                };

                if !upload_response.status().is_success() {
                    let status = upload_response.status();
                    let error_text = upload_response
                        .text()
                        .await
                        .unwrap_or_else(|_| "Unknown error".to_string());
                    session.mark_part_failed(
                        part_number,
                        format!("status {}: {}", status, error_text),
                    )?;
                    self.multipart_transfer_state_store
                        .save_session(session.clone())
                        .await?;
                    return Err(SdkError::file_operation(format!(
                        "presigned multipart resume part {} upload failed with status {}: {}",
                        part_number, status, error_text
                    )));
                }

                let etag = upload_response
                    .headers()
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .map(|v| v.trim_matches('"').to_string())
                    .unwrap_or_default();
                session.mark_part_completed(part_number, Some(etag.clone()))?;
                self.multipart_transfer_state_store
                    .save_session(session.clone())
                    .await?;
                uploaded = uploaded.saturating_add(part_snapshot.size);
                if let Some(ref callback) = progress_listener {
                    callback.on_progress(uploaded.min(session.total_bytes), session.total_bytes);
                }
                completed_parts.push(FilePartInfo {
                    part_number,
                    etag,
                    size: Some(part_snapshot.size as i64),
                });
            }

            completed_parts.sort_by_key(|part| part.part_number);
            if let Err(e) = protocol_client
                .confirm_multipart(FileConfirmMultipartRequest {
                    bucket: session.bucket.clone(),
                    file_id: session.file_id.clone(),
                    upload_id: session.upload_id.clone(),
                    parts: completed_parts,
                    media_metadata: None,
                    media_relation: None,
                })
                .await
            {
                session.mark_failed();
                self.multipart_transfer_state_store
                    .save_session(session.clone())
                    .await?;
                return Err(SdkError::file_operation(format!(
                    "protocol presigned multipart resume confirm failed for upload {}: {}",
                    session.upload_id, e
                )));
            }

            session.mark_completed();
            self.multipart_transfer_state_store
                .save_session(session.clone())
                .await?;
            return Ok(session.file_id);
        }

        let mut uploaded = session
            .parts
            .iter()
            .filter(|part| part.status == crate::file_transfer::MultipartPartStatus::Completed)
            .map(|part| part.size)
            .sum::<u64>();
        if let Some(ref callback) = progress_listener {
            callback.on_progress(uploaded.min(session.total_bytes), session.total_bytes);
        }

        let mut completed_parts = Vec::with_capacity(session.parts.len());
        for part_snapshot in session.parts.clone() {
            let part_number = part_snapshot.part_number;
            if part_snapshot.status == crate::file_transfer::MultipartPartStatus::Completed {
                completed_parts.push(FilePartInfo {
                    part_number,
                    etag: part_snapshot.etag.unwrap_or_default(),
                    size: Some(part_snapshot.size as i64),
                });
                continue;
            }

            let chunk_start = usize::try_from(part_snapshot.offset)
                .map_err(|_| SdkError::file_operation("multipart part offset overflow"))?;
            let chunk_size = usize::try_from(part_snapshot.size)
                .map_err(|_| SdkError::file_operation("multipart part size overflow"))?;
            let chunk_end = chunk_start
                .checked_add(chunk_size)
                .ok_or_else(|| SdkError::file_operation("multipart part end overflow"))?;
            let chunk = file_data.slice(chunk_start..chunk_end);

            session.mark_part_uploading(part_number)?;
            self.multipart_transfer_state_store
                .save_session(session.clone())
                .await?;
            let response = match protocol_client
                .multipart_upload_part(FileMultipartUploadPartRequest {
                    file_id: session.file_id.clone(),
                    upload_id: session.upload_id.clone(),
                    part_number,
                    part_data: chunk.to_vec(),
                })
                .await
            {
                Ok(response) => response,
                Err(e) => {
                    session.mark_part_failed(part_number, e.to_string())?;
                    self.multipart_transfer_state_store
                        .save_session(session.clone())
                        .await?;
                    return Err(SdkError::file_operation(format!(
                        "protocol multipart resume part {} failed: {}",
                        part_number, e
                    )));
                }
            };

            let completed_part = response.part.ok_or_else(|| {
                SdkError::file_operation(format!(
                    "protocol multipart resume part {} returned empty part",
                    part_number
                ))
            })?;
            session.mark_part_completed(part_number, Some(completed_part.etag.clone()))?;
            self.multipart_transfer_state_store
                .save_session(session.clone())
                .await?;
            uploaded = uploaded.saturating_add(part_snapshot.size);
            if let Some(ref callback) = progress_listener {
                callback.on_progress(uploaded.min(session.total_bytes), session.total_bytes);
            }
            completed_parts.push(completed_part);
        }

        completed_parts.sort_by_key(|part| part.part_number);
        let upload_id_for_abort = session.upload_id.clone();
        if let Err(e) = protocol_client
            .multipart_complete(FileMultipartCompleteRequest {
                file_id: session.file_id.clone(),
                upload_id: session.upload_id.clone(),
                bucket: session.bucket.clone(),
                parts: completed_parts,
            })
            .await
        {
            session.mark_failed();
            self.multipart_transfer_state_store
                .save_session(session.clone())
                .await?;
            return Err(SdkError::file_operation(format!(
                "protocol multipart resume complete failed for upload {}: {}",
                upload_id_for_abort, e
            )));
        }

        session.mark_completed();
        self.multipart_transfer_state_store
            .save_session(session.clone())
            .await?;
        Ok(session.file_id)
    }

    /// Set upload file-level concurrency.
    pub async fn set_upload_concurrency(&self, limit: usize) {
        self.transfer_queue.set_upload_concurrency(limit).await;
    }

    /// Set download file-level concurrency.
    pub async fn set_download_concurrency(&self, limit: usize) {
        self.transfer_queue.set_download_concurrency(limit).await;
    }

    /// Upload a large file with optional encryption metadata.
    pub async fn upload_large_file_with_options<P>(
        &self,
        file_data: Bytes,
        filename: &str,
        encrypt_type: Option<i32>,
        encryption_key: Option<String>,
        progress_listener: Option<P>,
    ) -> SdkResult<String>
    where
        P: ProgressCallback + 'static,
    {
        self.upload_large_file_with_media(
            file_data,
            filename,
            encrypt_type,
            encryption_key,
            None,
            progress_listener,
        )
        .await
    }

    /// Uploads large file with media.
    pub(super) async fn upload_large_file_with_media<P>(
        &self,
        file_data: Bytes,
        filename: &str,
        encrypt_type: Option<i32>,
        encryption_key: Option<String>,
        media: Option<FileProtocolUploadMetadata>,
        progress_listener: Option<P>,
    ) -> SdkResult<String>
    where
        P: ProgressCallback + 'static,
    {
        tracing::info!(
            "Uploading large file: {} ({} bytes)",
            filename,
            file_data.len()
        );
        let payload_for_cache = file_data.clone();

        #[cfg(feature = "im")]
        let protocol_multipart_threshold = match self
            .file_client
            .resolve_protocol_client_for_file_ops()
            .await?
        {
            Some(protocol_client) => Some(
                protocol_client
                    .get_fs_config()
                    .await
                    .map(|cfg| cfg.multipart_threshold as usize)
                    .unwrap_or(10 * 1024 * 1024),
            ),
            None => None,
        };
        #[cfg(not(feature = "im"))]
        let protocol_multipart_threshold: Option<usize> = {
            self.file_client.ensure_http_file_transport().await?;
            None
        };
        let file_id = if let Some(multipart_threshold) = protocol_multipart_threshold {
            if file_data.len() > multipart_threshold {
                self.upload_chunked_with_options(
                    file_data,
                    filename,
                    encrypt_type,
                    encryption_key,
                    media,
                    progress_listener,
                )
                .await?
            } else {
                self.file_client
                    .upload_with_progress_with_media(
                        file_data,
                        filename,
                        encrypt_type,
                        encryption_key,
                        media,
                        progress_listener,
                    )
                    .await?
            }
        } else if file_data.len() > 10 * 1024 * 1024 {
            self.upload_chunked_with_options(
                file_data,
                filename,
                encrypt_type,
                encryption_key,
                media,
                progress_listener,
            )
            .await?
        } else {
            self.file_client
                .upload_with_progress_with_media(
                    file_data,
                    filename,
                    encrypt_type,
                    encryption_key,
                    media,
                    progress_listener,
                )
                .await?
        };

        let metadata_hint = self.fetch_file_metadata_hint(&file_id).await;
        self.cache_file_payload(&file_id, &payload_for_cache, "upload", &metadata_hint)
            .await;
        Ok(file_id)
    }

    /// Download a file with caching
    pub async fn download_file<P>(
        &self,
        file_id: &str,
        progress_listener: Option<P>,
    ) -> SdkResult<Bytes>
    where
        P: ProgressCallback + 'static,
    {
        if self.memory_cache_enabled {
            // Check cache first
            let cache = self.cache.read().await;
            if let Some(data) = cache.get(file_id) {
                tracing::info!("File found in cache: {}", file_id);
                if let Some(ref callback) = progress_listener {
                    callback.on_progress(data.len() as u64, data.len() as u64);
                }
                return Ok(data.clone());
            }
        }

        #[cfg(target_arch = "wasm32")]
        if self.wasm_cache_enabled() {
            if let Some(entry) = self.get_wasm_cache_entry(file_id).await {
                if let Some(bytes) = self.get_wasm_cache_payload(file_id).await {
                    tracing::info!(
                        "File found in wasm cache: file_id={}, backend={:?}, bucket={}, mime={:?}",
                        file_id,
                        self.wasm_cache_backend,
                        entry.bucket,
                        entry.mime_type
                    );
                    self.touch_wasm_cache_access(file_id).await;
                    if let Some(ref callback) = progress_listener {
                        callback.on_progress(bytes.len() as u64, bytes.len() as u64);
                    }
                    return Ok(bytes);
                } else {
                    self.remove_wasm_cache_entry(file_id).await;
                }
            }
        }

        #[cfg(not(target_arch = "wasm32"))]
        if self.disk_cache_enabled {
            match self.get_disk_cache_entry(file_id) {
                Ok(Some(entry)) => {
                    let path = PathBuf::from(&entry.local_path);
                    if !path.exists() {
                        let _ = self.remove_disk_cache_index(file_id);
                    } else {
                        match std::fs::read(&path) {
                            Ok(bytes) => {
                                tracing::info!(
                            "File found in disk cache: file_id={}, bucket={}, mime={:?}, encrypt_type={}, path={}",
                            file_id,
                            entry.bucket,
                            entry.mime_type,
                            entry.encrypt_type,
                            path.display()
                        );
                                let _ = self.touch_disk_cache_access(file_id);
                                if let Some(ref callback) = progress_listener {
                                    callback.on_progress(bytes.len() as u64, bytes.len() as u64);
                                }
                                return Ok(Bytes::from(bytes));
                            }
                            Err(err) => {
                                tracing::warn!(
                            "Failed to read disk cache file (will fallback to remote): file_id={}, path={}, err={}",
                            file_id,
                            path.display(),
                            err
                        );
                                let _ = self.remove_disk_cache_index(file_id);
                            }
                        }
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    tracing::warn!(
                        "Failed to query disk cache index (will fallback to remote): file_id={}, err={}",
                        file_id,
                        err
                    );
                }
            }
        }

        // Download from server
        let data = self
            .file_client
            .download_with_progress(file_id, progress_listener)
            .await?;

        let metadata_hint = self.fetch_file_metadata_hint(file_id).await;
        self.cache_file_payload(file_id, &data, "download", &metadata_hint)
            .await;

        Ok(data)
    }

    /// Resume an interrupted upload
    pub async fn resume_upload<P>(
        &self,
        upload_id: &str,
        progress_listener: Option<P>,
    ) -> SdkResult<()>
    where
        P: ProgressCallback + 'static,
    {
        tracing::info!("Resuming upload: {}", upload_id);

        // Get the upload session
        let session = {
            let sessions = self.upload_sessions.read().await;
            sessions.get(upload_id).cloned().ok_or_else(|| {
                SdkError::not_found(format!("Upload session not found: {}", upload_id))
            })?
        };

        // Check authentication
        if !self.file_client.auth_manager.is_authenticated().await {
            return Err(SdkError::auth("Not authenticated"));
        }

        let token = self
            .file_client
            .auth_manager
            .get_token()
            .await
            .ok_or_else(|| SdkError::auth("No authentication token available"))?;

        // Check which chunks are missing on the server
        let status_url = format!(
            "{}/api/v1/files/upload/chunked/{}/status",
            self.file_client.api_endpoint, upload_id
        );

        let status_response = self
            .file_client
            .client
            .get(&status_url)
            .header("Authorization", format!("Bearer {}", token))
            .header(APP_ID_HTTP_HEADER, self.file_client.app_id_header_value())
            .send()
            .await
            .map_err(|e| SdkError::network(e.to_string()))?;

        if !status_response.status().is_success() {
            let error_text = status_response
                .text()
                .await
                .unwrap_or_else(|_| "Unknown error".to_string());
            return Err(SdkError::file_operation(format!(
                "Failed to get upload status: {}",
                error_text
            )));
        }

        let status_json: serde_json::Value = status_response
            .json()
            .await
            .map_err(|e| SdkError::serialization(e.to_string()))?;

        let server_chunks: Vec<bool> = status_json["uploaded_chunks"]
            .as_array()
            .ok_or_else(|| SdkError::serialization("Invalid upload status response"))?
            .iter()
            .map(|v| v.as_bool().unwrap_or(false))
            .collect();

        // Calculate progress
        let completed_chunks = server_chunks.iter().filter(|&&x| x).count();
        let total_chunks = server_chunks.len();
        let uploaded_bytes = (completed_chunks * session.chunk_size) as u64;

        // Initial progress callback
        if let Some(ref callback) = progress_listener {
            callback.on_progress(uploaded_bytes, session.total_size);
        }

        // If already complete, nothing to do
        if completed_chunks == total_chunks {
            tracing::info!("Upload already complete: {}", upload_id);
            return Ok(());
        }

        // We would need the original file data to resume upload
        // For now, just update the progress to show current status
        tracing::info!(
            "Upload resume status: {}/{} chunks completed",
            completed_chunks,
            total_chunks
        );

        // Update local session state
        {
            let mut sessions = self.upload_sessions.write().await;
            if let Some(local_session) = sessions.get_mut(upload_id) {
                local_session.uploaded_chunks = server_chunks;
            }
        }

        Ok(())
    }

    /// Resume an interrupted HTTP chunked upload with the original file bytes.
    pub async fn resume_upload_with_data<P>(
        &self,
        upload_id: &str,
        file_data: Bytes,
        progress_listener: Option<P>,
    ) -> SdkResult<()>
    where
        P: ProgressCallback + 'static,
    {
        tracing::info!("Resuming upload with data: {}", upload_id);

        let session = {
            let sessions = self.upload_sessions.read().await;
            sessions.get(upload_id).cloned().ok_or_else(|| {
                SdkError::not_found(format!("Upload session not found: {}", upload_id))
            })?
        };
        if file_data.len() as u64 != session.total_size {
            return Err(SdkError::invalid_input(format!(
                "upload resume data size mismatch: expected {}, got {}",
                session.total_size,
                file_data.len()
            )));
        }

        let server_chunks = self.fetch_chunked_upload_status(upload_id).await?;
        let completed_chunks = server_chunks.iter().filter(|&&uploaded| uploaded).count();
        let total_chunks = server_chunks.len();
        if total_chunks != session.uploaded_chunks.len() {
            return Err(SdkError::file_operation(format!(
                "upload resume chunk count mismatch: local {}, server {}",
                session.uploaded_chunks.len(),
                total_chunks
            )));
        }
        self.sync_http_chunked_multipart_state(upload_id, &server_chunks, false)
            .await?;

        let mut uploaded_bytes = server_chunks
            .iter()
            .enumerate()
            .filter(|(_, uploaded)| **uploaded)
            .map(|(index, _)| {
                let start = index.saturating_mul(session.chunk_size);
                let end = std::cmp::min(start + session.chunk_size, file_data.len());
                end.saturating_sub(start) as u64
            })
            .sum::<u64>();
        if let Some(ref callback) = progress_listener {
            callback.on_progress(uploaded_bytes, session.total_size);
        }
        if completed_chunks == total_chunks {
            tracing::info!("Upload already complete: {}", upload_id);
            self.update_local_upload_chunks(upload_id, server_chunks)
                .await;
            self.sync_http_chunked_multipart_state(upload_id, &vec![true; total_chunks], true)
                .await?;
            return Ok(());
        }

        let token = self.auth_token_for_file_upload().await?;
        let mut local_chunks = server_chunks.clone();
        for (chunk_index, uploaded) in server_chunks.iter().enumerate() {
            if *uploaded {
                continue;
            }
            let chunk_start = chunk_index.saturating_mul(session.chunk_size);
            let chunk_end = std::cmp::min(chunk_start + session.chunk_size, file_data.len());
            let chunk = file_data.slice(chunk_start..chunk_end);
            let chunk_url = format!(
                "{}/api/v1/files/upload/chunked/{}/chunk/{}",
                self.file_client.api_endpoint, upload_id, chunk_index
            );
            let chunk_response = self
                .file_client
                .client
                .put(&chunk_url)
                .header("Authorization", format!("Bearer {}", token))
                .header(APP_ID_HTTP_HEADER, self.file_client.app_id_header_value())
                .header("Content-Type", "application/octet-stream")
                .body(chunk.to_vec())
                .send()
                .await
                .map_err(|e| SdkError::network(e.to_string()))?;

            if !chunk_response.status().is_success() {
                let error_text = chunk_response
                    .text()
                    .await
                    .unwrap_or_else(|_| "Unknown error".to_string());
                return Err(SdkError::file_operation(format!(
                    "Failed to upload resumed chunk {}: {}",
                    chunk_index, error_text
                )));
            }
            local_chunks[chunk_index] = true;
            uploaded_bytes = uploaded_bytes.saturating_add((chunk_end - chunk_start) as u64);
            self.update_local_upload_chunks(upload_id, local_chunks.clone())
                .await;
            self.sync_http_chunked_multipart_state(upload_id, &local_chunks, false)
                .await?;
            if let Some(ref callback) = progress_listener {
                callback.on_progress(uploaded_bytes.min(session.total_size), session.total_size);
            }
        }

        self.finalize_chunked_upload(upload_id, &token).await?;
        self.sync_http_chunked_multipart_state(upload_id, &local_chunks, true)
            .await?;
        Ok(())
    }

    /// Fetches chunked upload status.
    pub(super) async fn fetch_chunked_upload_status(
        &self,
        upload_id: &str,
    ) -> SdkResult<Vec<bool>> {
        let token = self.auth_token_for_file_upload().await?;
        let status_url = format!(
            "{}/api/v1/files/upload/chunked/{}/status",
            self.file_client.api_endpoint, upload_id
        );
        let status_response = self
            .file_client
            .client
            .get(&status_url)
            .header("Authorization", format!("Bearer {}", token))
            .header(APP_ID_HTTP_HEADER, self.file_client.app_id_header_value())
            .send()
            .await
            .map_err(|e| SdkError::network(e.to_string()))?;

        if !status_response.status().is_success() {
            let error_text = status_response
                .text()
                .await
                .unwrap_or_else(|_| "Unknown error".to_string());
            return Err(SdkError::file_operation(format!(
                "Failed to get upload status: {}",
                error_text
            )));
        }

        let status_json: serde_json::Value = status_response
            .json()
            .await
            .map_err(|e| SdkError::serialization(e.to_string()))?;

        status_json["uploaded_chunks"]
            .as_array()
            .ok_or_else(|| SdkError::serialization("Invalid upload status response"))
            .map(|chunks| {
                chunks
                    .iter()
                    .map(|value| value.as_bool().unwrap_or(false))
                    .collect()
            })
    }

    /// Finalizes chunked upload.
    pub(super) async fn finalize_chunked_upload(
        &self,
        upload_id: &str,
        token: &str,
    ) -> SdkResult<()> {
        let finalize_url = format!(
            "{}/api/v1/files/upload/chunked/{}/finalize",
            self.file_client.api_endpoint, upload_id
        );
        let finalize_response = self
            .file_client
            .client
            .post(&finalize_url)
            .header("Authorization", format!("Bearer {}", token))
            .header(APP_ID_HTTP_HEADER, self.file_client.app_id_header_value())
            .send()
            .await
            .map_err(|e| SdkError::network(e.to_string()))?;

        if !finalize_response.status().is_success() {
            let error_text = finalize_response
                .text()
                .await
                .unwrap_or_else(|_| "Unknown error".to_string());
            return Err(SdkError::file_operation(format!(
                "Failed to finalize resumed upload: {}",
                error_text
            )));
        }
        Ok(())
    }

    /// Returns the auth token for file upload.
    pub(super) async fn auth_token_for_file_upload(&self) -> SdkResult<String> {
        if !self.file_client.auth_manager.is_authenticated().await {
            return Err(SdkError::auth("Not authenticated"));
        }
        self.file_client
            .auth_manager
            .get_token()
            .await
            .ok_or_else(|| SdkError::auth("No authentication token available"))
    }

    /// Updates local upload chunks.
    pub(super) async fn update_local_upload_chunks(
        &self,
        upload_id: &str,
        uploaded_chunks: Vec<bool>,
    ) {
        let mut sessions = self.upload_sessions.write().await;
        if let Some(local_session) = sessions.get_mut(upload_id) {
            local_session.uploaded_chunks = uploaded_chunks;
        }
    }

    /// Synchronizes http chunked multipart state.
    pub(super) async fn sync_http_chunked_multipart_state(
        &self,
        upload_id: &str,
        uploaded_chunks: &[bool],
        finalized: bool,
    ) -> SdkResult<()> {
        let task_id = format!("http-chunked:{upload_id}");
        let Some(mut session) = self
            .multipart_transfer_state_store
            .load_session(&task_id)
            .await?
        else {
            return Ok(());
        };

        for (chunk_index, uploaded) in uploaded_chunks.iter().enumerate() {
            if *uploaded {
                session.mark_part_completed((chunk_index + 1) as i32, None)?;
            }
        }
        if finalized && uploaded_chunks.iter().all(|uploaded| *uploaded) {
            session.mark_completed();
        }
        self.multipart_transfer_state_store
            .save_session(session)
            .await
    }

    /// Download a large file via RPC/HTTP range chunks and persist progress for resume.
    ///
    /// This path supports restarting from persisted sidecar state after process restarts.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn download_chunked_with_resume<P>(
        &self,
        file_id: &str,
        output_path: &str,
        chunk_size: u64,
        progress_listener: Option<P>,
    ) -> SdkResult<()>
    where
        P: ProgressCallback + 'static,
    {
        let _ = progress_listener;
        self.file_client
            .download_to_path_with_resume(file_id, output_path, chunk_size, None)
            .await?;
        Ok(())
    }
}
