//! `FileManager`: chunked upload with options, cache insert and video transcode/cover processing.
//!
//! Split out of the single `impl FileManager` block in `file.rs` (Phase 2 refactor, no behavior
//! change).

#[cfg(not(target_arch = "wasm32"))]
use super::manager_media_helpers::PendingMediaFile;
use super::*;

impl FileManager {
    /// Removes cached file.
    pub(super) async fn remove_cached_file(&self, file_id: &str) -> SdkResult<()> {
        if self.memory_cache_enabled {
            let mut cache = self.cache.write().await;
            if let Some(bytes) = cache.remove(file_id) {
                let mut cache_size = self.cache_size.write().await;
                *cache_size = cache_size.saturating_sub(bytes.len() as u64);
            }
        }

        #[cfg(not(target_arch = "wasm32"))]
        if self.disk_cache_enabled {
            let file_id = file_id.to_owned();
            self.with_native_cache(move |cache| {
                if let Some(entry) = cache.get_disk_cache_entry_sync(&file_id)? {
                    match std::fs::remove_file(&entry.local_path) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => {
                            return Err(SdkError::file_operation(format!(
                                "remove cached file failed: {error}"
                            )))
                        }
                    }
                }
                cache.remove_disk_cache_index_sync(&file_id)
            })
            .await?;
        }

        #[cfg(target_arch = "wasm32")]
        {
            self.remove_wasm_cache_entry(file_id).await;
        }

        self.remove_file_send_records_for_file(file_id).await?;
        Ok(())
    }

    /// Uploads a file in chunks and advances the caller's progress after each part.
    pub(super) async fn upload_chunked_with_options(
        &self,
        file_data: Bytes,
        filename: &str,
        encrypt_type: Option<i32>,
        encryption_key: Option<String>,
        media: Option<FileProtocolUploadMetadata>,
        progress_listener: Option<Box<dyn ProgressCallback>>,
    ) -> SdkResult<String> {
        tracing::info!("Starting chunked upload for: {}", filename);

        #[cfg(feature = "im")]
        if let Some(protocol_client) = self
            .file_client
            .resolve_protocol_client_for_file_ops()
            .await?
        {
            let total_size = file_data.len() as u64;
            let content_md5 = upload_content_md5(&file_data).await;
            let bucket_name = DEFAULT_HTTP_FILE_BUCKET;
            let fs_config = protocol_client.get_fs_config().await.map_err(|e| {
                SdkError::file_operation(format!("protocol get_fs_config failed: {}", e))
            })?;

            if fs_config.storage_mode == FileStorageModeValue::FileStorageModeDirectS3 as i32 {
                let media = media.unwrap_or_default();
                let client_file_id = self
                    .file_client
                    .generate_client_file_id_with_media(
                        encrypt_type,
                        None,
                        bucket_name,
                        media.media_role_or_original(),
                        media.relation_flags,
                        media.variant_type_or_original(),
                        media.variant_param_hash,
                        media.source_uuid,
                    )
                    .await?;
                let init = protocol_client
                    .presigned_multipart_init(FilePresignedMultipartInitRequest {
                        bucket: bucket_name.to_string(),
                        filename: filename.to_string(),
                        size: total_size as i64,
                        md5: Some(content_md5.clone()),
                        encrypt_type,
                        encryption_key: encryption_key.clone(),
                        expires_in: None,
                        client_file_id,
                        media_metadata: media.media_metadata.clone(),
                        media_relation: media.media_relation.clone(),
                        ..Default::default()
                    })
                    .await
                    .map_err(|e| {
                        SdkError::file_operation(format!(
                            "protocol presigned multipart init failed: {}",
                            e
                        ))
                    })?;

                let mut multipart_session = MultipartTransferSession::new_upload(
                    format!("presigned-multipart:{}", init.upload_id),
                    init.file_id.clone(),
                    init.upload_id.clone(),
                    filename.to_string(),
                    bucket_name.to_string(),
                    total_size,
                    init.part_size as u64,
                )?;
                self.multipart_transfer_state_store
                    .save_session(multipart_session.clone())
                    .await?;
                let mut uploaded = 0u64;
                let mut parts = Vec::with_capacity(init.total_parts as usize);

                for part in init.part_urls {
                    let part_index = (part.part_number - 1).max(0) as usize;
                    let chunk_start = part_index * init.part_size as usize;
                    let chunk_end =
                        std::cmp::min(chunk_start + init.part_size as usize, file_data.len());
                    let chunk = file_data.slice(chunk_start..chunk_end);

                    multipart_session.mark_part_uploading(part.part_number)?;
                    self.multipart_transfer_state_store
                        .save_session(multipart_session.clone())
                        .await?;
                    let upload_response = match self
                        .file_client
                        .client
                        .put(&part.upload_url)
                        .header("Content-Type", "application/octet-stream")
                        .body(chunk.to_vec())
                        .send()
                        .await
                    {
                        Ok(response) => response,
                        Err(e) => {
                            multipart_session.mark_part_failed(part.part_number, e.to_string())?;
                            multipart_session.mark_aborted();
                            let _ = self
                                .multipart_transfer_state_store
                                .save_session(multipart_session.clone())
                                .await;
                            let _ = protocol_client
                                .multipart_abort(FileMultipartAbortRequest {
                                    file_id: init.file_id.clone(),
                                    upload_id: init.upload_id.clone(),
                                    bucket: bucket_name.to_string(),
                                })
                                .await;
                            return Err(SdkError::network(e.to_string()));
                        }
                    };

                    if !upload_response.status().is_success() {
                        let status = upload_response.status();
                        let error_text = upload_response
                            .text()
                            .await
                            .unwrap_or_else(|_| "Unknown error".to_string());
                        multipart_session.mark_part_failed(
                            part.part_number,
                            format!("status {}: {}", status, error_text),
                        )?;
                        multipart_session.mark_aborted();
                        let _ = self
                            .multipart_transfer_state_store
                            .save_session(multipart_session.clone())
                            .await;
                        let _ = protocol_client
                            .multipart_abort(FileMultipartAbortRequest {
                                file_id: init.file_id.clone(),
                                upload_id: init.upload_id.clone(),
                                bucket: bucket_name.to_string(),
                            })
                            .await;
                        return Err(SdkError::file_operation(format!(
                            "presigned multipart part {} upload failed with status {}: {}",
                            part.part_number, status, error_text
                        )));
                    }

                    let etag = upload_response
                        .headers()
                        .get("etag")
                        .and_then(|v| v.to_str().ok())
                        .map(|v| v.trim_matches('"').to_string())
                        .unwrap_or_default();

                    multipart_session.mark_part_completed(part.part_number, Some(etag.clone()))?;
                    self.multipart_transfer_state_store
                        .save_session(multipart_session.clone())
                        .await?;
                    parts.push(FilePartInfo {
                        part_number: part.part_number,
                        etag,
                        size: Some((chunk_end - chunk_start) as i64),
                    });

                    uploaded += (chunk_end - chunk_start) as u64;
                    if let Some(ref callback) = progress_listener {
                        callback.on_progress(uploaded, total_size);
                    }
                }

                if let Err(e) = protocol_client
                    .confirm_multipart(FileConfirmMultipartRequest {
                        bucket: bucket_name.to_string(),
                        file_id: init.file_id.clone(),
                        upload_id: init.upload_id.clone(),
                        parts,
                        media_metadata: media.media_metadata.clone(),
                        media_relation: media.media_relation.clone(),
                    })
                    .await
                {
                    multipart_session.mark_aborted();
                    let _ = self
                        .multipart_transfer_state_store
                        .save_session(multipart_session.clone())
                        .await;
                    let _ = protocol_client
                        .multipart_abort(FileMultipartAbortRequest {
                            file_id: init.file_id.clone(),
                            upload_id: init.upload_id.clone(),
                            bucket: bucket_name.to_string(),
                        })
                        .await;
                    return Err(SdkError::file_operation(format!(
                        "protocol confirm multipart failed: {}",
                        e
                    )));
                }
                multipart_session.mark_completed();
                self.multipart_transfer_state_store
                    .save_session(multipart_session.clone())
                    .await?;

                tracing::info!(
                    "Chunked upload completed via presigned protocol: {}",
                    init.file_id
                );
                return Ok(init.file_id);
            }

            let media = media.unwrap_or_default();
            let content_type_hint = backend_compatible_content_type_for_filename(filename);
            let client_file_id = self
                .file_client
                .generate_client_file_id_with_media(
                    encrypt_type,
                    Some(content_type_hint),
                    bucket_name,
                    media.media_role_or_original(),
                    media.relation_flags,
                    media.variant_type_or_original(),
                    media.variant_param_hash,
                    media.source_uuid,
                )
                .await?;
            let init = protocol_client
                .multipart_init(FileMultipartInitRequest {
                    bucket: bucket_name.to_string(),
                    filename: filename.to_string(),
                    size: total_size as i64,
                    encrypt_type,
                    md5: Some(content_md5),
                    encryption_key: encryption_key.clone(),
                    client_file_id,
                    media_metadata: media.media_metadata.clone(),
                    media_relation: media.media_relation.clone(),
                    ..Default::default()
                })
                .await
                .map_err(|e| {
                    SdkError::file_operation(format!("protocol multipart init failed: {}", e))
                })?;

            let part_size = init.part_size as usize;
            if part_size == 0 {
                let _ = protocol_client
                    .multipart_abort(FileMultipartAbortRequest {
                        file_id: init.file_id.clone(),
                        upload_id: init.upload_id.clone(),
                        bucket: bucket_name.to_string(),
                    })
                    .await;
                return Err(SdkError::file_operation(
                    "protocol multipart init returned invalid part_size=0",
                ));
            }
            let mut multipart_session = MultipartTransferSession::new_upload(
                format!("multipart:{}", init.upload_id),
                init.file_id.clone(),
                init.upload_id.clone(),
                filename.to_string(),
                bucket_name.to_string(),
                total_size,
                init.part_size as u64,
            )?;
            self.multipart_transfer_state_store
                .save_session(multipart_session.clone())
                .await?;
            let mut uploaded = 0u64;
            let mut parts = Vec::with_capacity(init.total_parts as usize);

            for (chunk_index, chunk_start) in (0..file_data.len()).step_by(part_size).enumerate() {
                let chunk_end = std::cmp::min(chunk_start + part_size, file_data.len());
                let chunk = file_data.slice(chunk_start..chunk_end);
                let part_number = (chunk_index + 1) as i32;

                multipart_session.mark_part_uploading(part_number)?;
                self.multipart_transfer_state_store
                    .save_session(multipart_session.clone())
                    .await?;
                let response = match protocol_client
                    .multipart_upload_part(FileMultipartUploadPartRequest {
                        file_id: init.file_id.clone(),
                        upload_id: init.upload_id.clone(),
                        part_number,
                        part_data: chunk.to_vec(),
                    })
                    .await
                {
                    Ok(resp) => resp,
                    Err(e) => {
                        multipart_session.mark_part_failed(part_number, e.to_string())?;
                        multipart_session.mark_aborted();
                        let _ = self
                            .multipart_transfer_state_store
                            .save_session(multipart_session.clone())
                            .await;
                        let _ = protocol_client
                            .multipart_abort(FileMultipartAbortRequest {
                                file_id: init.file_id.clone(),
                                upload_id: init.upload_id.clone(),
                                bucket: bucket_name.to_string(),
                            })
                            .await;
                        return Err(SdkError::file_operation(format!(
                            "protocol multipart upload part {} failed: {}",
                            part_number, e
                        )));
                    }
                };

                let part = match response.part {
                    Some(part) => part,
                    None => {
                        multipart_session
                            .mark_part_failed(part_number, "empty multipart part".to_string())?;
                        multipart_session.mark_aborted();
                        let _ = self
                            .multipart_transfer_state_store
                            .save_session(multipart_session.clone())
                            .await;
                        let _ = protocol_client
                            .multipart_abort(FileMultipartAbortRequest {
                                file_id: init.file_id.clone(),
                                upload_id: init.upload_id.clone(),
                                bucket: bucket_name.to_string(),
                            })
                            .await;
                        return Err(SdkError::file_operation(format!(
                            "protocol multipart upload part {} returned empty part",
                            part_number
                        )));
                    }
                };
                multipart_session.mark_part_completed(part_number, Some(part.etag.clone()))?;
                self.multipart_transfer_state_store
                    .save_session(multipart_session.clone())
                    .await?;
                parts.push(part);

                uploaded += (chunk_end - chunk_start) as u64;
                if let Some(ref callback) = progress_listener {
                    callback.on_progress(uploaded, total_size);
                }
            }

            let upload_id_for_complete = init.upload_id.clone();
            if let Err(e) = protocol_client
                .multipart_complete(FileMultipartCompleteRequest {
                    file_id: init.file_id.clone(),
                    upload_id: init.upload_id,
                    bucket: bucket_name.to_string(),
                    parts,
                })
                .await
            {
                multipart_session.mark_aborted();
                let _ = self
                    .multipart_transfer_state_store
                    .save_session(multipart_session.clone())
                    .await;
                let _ = protocol_client
                    .multipart_abort(FileMultipartAbortRequest {
                        file_id: init.file_id.clone(),
                        upload_id: upload_id_for_complete,
                        bucket: bucket_name.to_string(),
                    })
                    .await;
                return Err(SdkError::file_operation(format!(
                    "protocol multipart complete failed: {}",
                    e
                )));
            }
            multipart_session.mark_completed();
            self.multipart_transfer_state_store
                .save_session(multipart_session.clone())
                .await?;

            tracing::info!("Chunked upload completed via protocol: {}", init.file_id);
            return Ok(init.file_id);
        }
        #[cfg(not(feature = "im"))]
        {
            self.file_client.ensure_http_file_transport().await?;
            let _ = (&media, &encrypt_type, &encryption_key);
        }

        let transport = self.file_client.legacy_transport()?;
        let total_size = file_data.len() as u64;
        let num_chunks = (total_size as usize).div_ceil(self.chunk_size);

        // Initialize upload session
        let session_id = uuid::Uuid::new_v4().to_string();
        let file_id = uuid::Uuid::new_v4().to_string();

        let session = UploadSession {
            file_id: file_id.clone(),
            filename: filename.to_string(),
            total_size,
            uploaded_chunks: vec![false; num_chunks],
            chunk_size: self.chunk_size,
            created_at: crate::time::utc_now(),
        };

        // Store the session
        {
            let mut sessions = self.upload_sessions.write().await;
            sessions.insert(session_id.clone(), session.clone());
        }
        let mut multipart_session = MultipartTransferSession::new_upload(
            format!("http-chunked:{session_id}"),
            file_id.clone(),
            session_id.clone(),
            filename.to_string(),
            "default".to_string(),
            total_size,
            self.chunk_size as u64,
        )?;
        self.multipart_transfer_state_store
            .save_session(multipart_session.clone())
            .await?;

        // Check authentication
        if !transport.auth_manager.is_authenticated().await {
            return Err(SdkError::auth("Not authenticated"));
        }

        let token = transport
            .auth_manager
            .get_token()
            .await
            .ok_or_else(|| SdkError::auth("No authentication token available"))?;

        // Initialize chunked upload on server
        let init_url = format!(
            "{}/api/v1/files/upload/chunked/init",
            transport.api_endpoint
        );
        let init_response = self
            .file_client
            .client
            .post(&init_url)
            .header("Authorization", format!("Bearer {}", token))
            .header(APP_ID_HTTP_HEADER, self.file_client.app_id_header_value())
            .json(&serde_json::json!({
                "filename": filename,
                "total_size": total_size,
                "chunk_size": self.chunk_size,
                "session_id": session_id,
                "client_file_id": file_id
            }))
            .send()
            .await
            .map_err(|e| SdkError::network(e.to_string()))?;

        if !init_response.status().is_success() {
            let error_text = init_response
                .text()
                .await
                .unwrap_or_else(|_| "Unknown error".to_string());
            return Err(SdkError::file_operation(format!(
                "Failed to initialize chunked upload: {}",
                error_text
            )));
        }

        let mut uploaded = 0u64;

        // Upload chunks
        for (chunk_index, chunk_start) in (0..file_data.len()).step_by(self.chunk_size).enumerate()
        {
            let chunk_end = std::cmp::min(chunk_start + self.chunk_size, file_data.len());
            let chunk = file_data.slice(chunk_start..chunk_end);
            let part_number = (chunk_index + 1) as i32;

            // Upload this chunk
            let chunk_url = format!(
                "{}/api/v1/files/upload/chunked/{}/chunk/{}",
                transport.api_endpoint, session_id, chunk_index
            );

            multipart_session.mark_part_uploading(part_number)?;
            self.multipart_transfer_state_store
                .save_session(multipart_session.clone())
                .await?;
            let chunk_response = match self
                .file_client
                .client
                .put(&chunk_url)
                .header("Authorization", format!("Bearer {}", token))
                .header(APP_ID_HTTP_HEADER, self.file_client.app_id_header_value())
                .header("Content-Type", "application/octet-stream")
                .body(chunk.to_vec())
                .send()
                .await
            {
                Ok(response) => response,
                Err(e) => {
                    let message = e.to_string();
                    multipart_session.mark_part_failed(part_number, message.clone())?;
                    multipart_session.mark_failed();
                    let _ = self
                        .multipart_transfer_state_store
                        .save_session(multipart_session.clone())
                        .await;
                    return Err(SdkError::network(message));
                }
            };

            if !chunk_response.status().is_success() {
                let error_text = chunk_response
                    .text()
                    .await
                    .unwrap_or_else(|_| "Unknown error".to_string());
                multipart_session.mark_part_failed(part_number, error_text.clone())?;
                multipart_session.mark_failed();
                let _ = self
                    .multipart_transfer_state_store
                    .save_session(multipart_session.clone())
                    .await;
                return Err(SdkError::file_operation(format!(
                    "Failed to upload chunk {}: {}",
                    chunk_index, error_text
                )));
            }

            // Update progress
            uploaded += (chunk_end - chunk_start) as u64;

            // Update session
            {
                let mut sessions = self.upload_sessions.write().await;
                if let Some(session) = sessions.get_mut(&session_id) {
                    session.uploaded_chunks[chunk_index] = true;
                }
            }
            multipart_session.mark_part_completed(part_number, None)?;
            self.multipart_transfer_state_store
                .save_session(multipart_session.clone())
                .await?;

            if let Some(ref callback) = progress_listener {
                callback.on_progress(uploaded, total_size);
            }

            // Small delay to prevent overwhelming the server
            crate::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        // Finalize the upload
        let finalize_url = format!(
            "{}/api/v1/files/upload/chunked/{}/finalize",
            transport.api_endpoint, session_id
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
            multipart_session.mark_failed();
            let _ = self
                .multipart_transfer_state_store
                .save_session(multipart_session.clone())
                .await;
            return Err(SdkError::file_operation(format!(
                "Failed to finalize chunked upload: {}",
                error_text
            )));
        }
        multipart_session.mark_completed();
        self.multipart_transfer_state_store
            .save_session(multipart_session.clone())
            .await?;

        // Clean up session
        {
            let mut sessions = self.upload_sessions.write().await;
            sessions.remove(&session_id);
        }

        tracing::info!("Chunked upload completed: {}", file_id);
        Ok(file_id)
    }

    /// Add data to cache with size management
    pub(super) async fn add_to_cache(&self, file_id: String, data: Bytes) -> SdkResult<()> {
        if !self.memory_cache_enabled || self.max_cache_size == 0 {
            return Ok(());
        }

        let data_size = data.len() as u64;

        // Check if we need to evict items
        let mut cache_size = self.cache_size.write().await;
        while *cache_size + data_size > self.max_cache_size {
            // Simple LRU eviction (remove first item)
            let mut cache = self.cache.write().await;
            if let Some((evicted_key, evicted_data)) =
                cache.iter().next().map(|(k, v)| (k.clone(), v.clone()))
            {
                cache.remove(&evicted_key);
                *cache_size -= evicted_data.len() as u64;
            } else {
                break;
            }
        }

        // Add new item
        let mut cache = self.cache.write().await;
        cache.insert(file_id, data);
        *cache_size += data_size;

        Ok(())
    }

    /// Transcodes video for upload.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn transcode_video_for_upload<P>(
        &self,
        video_local_file_id: &str,
        options: Option<VideoTranscodeOptions>,
        progress_listener: Option<&P>,
    ) -> SdkResult<(String, Option<VideoTranscodeResult>)>
    where
        P: ProgressCallback + 'static,
    {
        let Some(options) = options else {
            return Ok((video_local_file_id.to_string(), None));
        };

        match options.policy {
            VideoTranscodePolicy::Disabled => Ok((video_local_file_id.to_string(), None)),
            VideoTranscodePolicy::PreferSdkFfmpeg {
                fallback_to_platform_native,
            } => match self
                .transcode_video_with_sdk_ffmpeg(video_local_file_id, &options, progress_listener)
                .await
            {
                Ok(result) => Ok((
                    Self::video_upload_file_id_for_transcode(video_local_file_id, &result),
                    Some(result),
                )),
                Err(error) if fallback_to_platform_native => {
                    let result = self
                        .transcode_video_with_platform_native(video_local_file_id, &options)
                        .await
                        .map_err(|fallback_error| {
                            SdkError::file_operation(format!(
                                "unsupported_transcode: sdk_ffmpeg_error={}; platform_error={}",
                                error, fallback_error
                            ))
                        })?;
                    Ok((
                        Self::video_upload_file_id_for_transcode(video_local_file_id, &result),
                        Some(result),
                    ))
                }
                Err(error) => Err(SdkError::file_operation(format!(
                    "unsupported_transcode: {}",
                    error
                ))),
            },
            VideoTranscodePolicy::ForceSdkFfmpeg => {
                let result = self
                    .transcode_video_with_sdk_ffmpeg(
                        video_local_file_id,
                        &options,
                        progress_listener,
                    )
                    .await
                    .map_err(|error| {
                        SdkError::file_operation(format!("unsupported_transcode: {}", error))
                    })?;
                Ok((
                    Self::video_upload_file_id_for_transcode(video_local_file_id, &result),
                    Some(result),
                ))
            }
            VideoTranscodePolicy::ForcePlatformNative => {
                let result = self
                    .transcode_video_with_platform_native(video_local_file_id, &options)
                    .await?;
                Ok((
                    Self::video_upload_file_id_for_transcode(video_local_file_id, &result),
                    Some(result),
                ))
            }
        }
    }

    /// Returns the video upload file id for transcode.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn video_upload_file_id_for_transcode(
        original_file_id: &str,
        result: &VideoTranscodeResult,
    ) -> String {
        if result.skipped_reencode {
            original_file_id.to_string()
        } else {
            result.output_file_id.clone()
        }
    }

    /// Processes video upload with platform media processor.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn process_video_upload_with_platform_media_processor(
        &self,
        video_local_file_id: &str,
        transcode_options: &VideoTranscodeOptions,
        cover_options: &VideoCoverUploadOptions,
    ) -> SdkResult<(String, String, VideoTranscodeResult)> {
        let source = self
            .get_disk_cache_entry(video_local_file_id)
            .await?
            .ok_or_else(|| {
                SdkError::file_operation(format!("cache file not found: {}", video_local_file_id))
            })?;
        let source_path = PathBuf::from(&source.local_path);
        if !tokio::fs::try_exists(&source_path).await.unwrap_or(false) {
            return Err(SdkError::file_operation(format!(
                "cache file payload missing: file_id={}, path={}",
                video_local_file_id,
                source_path.display()
            )));
        }

        let processor = self
            .platform_media_processor
            .read()
            .await
            .clone()
            .ok_or_else(|| SdkError::file_operation("platform_media_processor_not_registered"))?;
        let task_id = format!("platform_media_upload:{}", uuid::Uuid::new_v4());
        let video_ext = transcode_options
            .container
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase();
        let video_ext = if video_ext.is_empty() {
            "mp4".to_string()
        } else {
            video_ext
        };
        let cover_ext = match cover_options
            .cover_format
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "" | "jpg" | "jpeg" => "jpg",
            "png" => "png",
            other => {
                return Err(SdkError::invalid_input(format!(
                    "unsupported video cover format: {}",
                    other
                )))
            }
        };
        let output_video_path = self.disk_cache_dir.join(format!(
            "{}__platform_media_{}.{}",
            Self::sanitize_file_id(video_local_file_id),
            crate::media::now_ms(),
            video_ext
        ));
        let output_cover_path = self.disk_cache_dir.join(format!(
            "{}__platform_media_cover_{}_q{}_{}.{}",
            Self::sanitize_file_id(video_local_file_id),
            cover_options.cover_time_ms,
            cover_options.cover_quality.clamp(1, 100),
            cover_ext,
            cover_ext
        ));
        let request = PlatformVideoUploadProcessRequest {
            task_id,
            input_file_id: video_local_file_id.to_string(),
            input_local_path: source.local_path.clone(),
            output_video_path: output_video_path.to_string_lossy().to_string(),
            output_cover_path: output_cover_path.to_string_lossy().to_string(),
            transcode_options: transcode_options.clone(),
            cover_options: cover_options.clone(),
        };
        let result = processor.process_video_upload(request).await?;

        let video_hint = format!(
            "{}__platform_native_video_{}",
            video_local_file_id,
            Self::stable_u64_hash(
                &result
                    .video_result_json
                    .clone()
                    .unwrap_or_else(|| result.output_video_path.clone())
            )
        );
        let video_file_id = self
            .import_local_media_file(&result.output_video_path, Some(&video_hint))
            .await?;

        let cover_hint = format!(
            "{}__platform_native_cover_{}_q{}_{}",
            video_file_id,
            cover_options.cover_time_ms,
            cover_options.cover_quality.clamp(1, 100),
            cover_ext
        );
        let cover_file_id = self
            .import_local_media_file(&result.output_cover_path, Some(&cover_hint))
            .await?;
        if let Some(mime_type) = result.cover_mime_type.as_ref() {
            if let Some(mut cover_record) = self.get_disk_cache_entry(&cover_file_id).await? {
                cover_record.mime_type = Some(mime_type.clone());
                cover_record.source = "platform_native_video_cover".to_string();
                cover_record.scene_key = Some(format!(
                    "platform_video_cover:{}:{}:{}",
                    video_file_id,
                    cover_options.cover_time_ms,
                    cover_options.cover_quality.clamp(1, 100)
                ));
                cover_record.media_metadata_json = result.cover_result_json.clone();
                self.upsert_disk_cache_index(&cover_record).await?;
            }
        }

        let imported = self
            .get_disk_cache_entry(&video_file_id)
            .await?
            .ok_or_else(|| {
                SdkError::file_operation(format!(
                    "platform media processor output was not imported: {}",
                    video_file_id
                ))
            })?;
        if let Some(mime_type) = result.video_mime_type.as_ref() {
            let mut video_record = imported.clone();
            video_record.mime_type = Some(mime_type.clone());
            video_record.source = "platform_native_video_upload".to_string();
            video_record.media_metadata_json = Self::media_metadata_json_from_transcode_result_json(
                result.video_result_json.as_deref(),
            );
            self.upsert_disk_cache_index(&video_record).await?;
        }

        Ok((
            video_file_id.clone(),
            cover_file_id,
            VideoTranscodeResult {
                engine: result.engine,
                input_file_id: video_local_file_id.to_string(),
                output_file_id: video_file_id,
                output_local_path: imported.local_path,
                skipped_reencode: Self::transcode_result_bool(
                    result.video_result_json.as_deref(),
                    "skipped_reencode",
                ),
                skip_reason: Self::transcode_result_string(
                    result.video_result_json.as_deref(),
                    "skip_reason",
                ),
                output_media_metadata_json: Self::media_metadata_json_from_transcode_result_json(
                    result.video_result_json.as_deref(),
                ),
                result_json: result.result_json.or(result.video_result_json),
            },
        ))
    }

    /// Prepares a cover for the actual video payload without blocking the executor.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn extract_video_cover_to_cache(
        &self,
        video_file_id: &str,
        options: &VideoCoverUploadOptions,
    ) -> SdkResult<String> {
        let video_file_id = video_file_id.to_owned();
        let options = options.clone();
        self.with_native_cache(move |cache| cache.prepare_video_cover(&video_file_id, &options))
            .await
    }

    /// Decodes and publishes the cover while holding the native cache lock.
    #[cfg(not(target_arch = "wasm32"))]
    fn prepare_video_cover(
        &self,
        video_file_id: &str,
        options: &VideoCoverUploadOptions,
    ) -> SdkResult<String> {
        let cover_time_ms = options.cover_time_ms;
        let quality = options.cover_quality.clamp(1, 100);
        let cover_format = options.cover_format.trim().to_ascii_lowercase();
        let (extension, mime_type) = match cover_format.as_str() {
            "" | "png" => ("png", "image/png"),
            "jpg" | "jpeg" => ("jpg", "image/jpeg"),
            other => {
                return Err(SdkError::invalid_input(format!(
                    "unsupported video cover format: {other}"
                )))
            }
        };
        let source_entry = self
            .get_disk_cache_entry_sync(video_file_id)?
            .ok_or_else(|| {
                SdkError::not_found(format!("source video not found in cache: {video_file_id}"))
            })?;
        let source_path = PathBuf::from(&source_entry.local_path);
        if !source_path.exists() {
            return Err(SdkError::not_found(format!(
                "source video cache file missing: {}",
                source_path.display()
            )));
        }

        let derived_id =
            format!("{video_file_id}__video_cover_{cover_time_ms}_q{quality}_{extension}");
        if let Some(existing) = self.get_disk_cache_entry_sync(&derived_id)? {
            if Path::new(&existing.local_path).exists() {
                return Ok(existing.file_id);
            }
        }
        let encoded = self.encode_video_cover(&source_path, extension, quality)?;
        let derived_path = self.disk_cache_dir.join(format!(
            "{}.{extension}",
            Self::sanitize_file_id(&derived_id)
        ));
        std::fs::create_dir_all(&self.disk_cache_dir).map_err(|error| {
            SdkError::file_operation(format!(
                "failed to create video cover cache directory: {error}"
            ))
        })?;
        let mut pending = PendingMediaFile::new(&derived_path);
        let publish = std::fs::write(pending.path(), &encoded)
            .map_err(|error| {
                SdkError::file_operation(format!("failed to write video cover: {error}"))
            })
            .and_then(|()| pending.publish(&derived_path));
        if publish.is_err() {
            pending.discard_on_worker();
        }
        publish?;

        let now = chrono::Utc::now().timestamp();
        let record = MediaFileCacheRecord {
            file_id: derived_id,
            server_file_id: None,
            bucket: source_entry.bucket,
            domain: "derived_media".to_string(),
            scene_key: Some(format!(
                "video_cover:{video_file_id}:{cover_time_ms}:{quality}"
            )),
            mime_type: Some(mime_type.to_owned()),
            md5: Some(format!("{:x}", md5::compute(&encoded))),
            encrypt_type: 0,
            encryption_key: None,
            content_type: source_entry.content_type,
            file_size: encoded.len() as i64,
            local_path: derived_path.to_string_lossy().into_owned(),
            status: "completed".to_string(),
            source: "derived_video_cover".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            ..MediaFileCacheRecord::default()
        };
        self.upsert_disk_cache_index_sync(&record)?;
        Ok(record.file_id)
    }

    /// Converts the first video frame or an injected test cover into the requested image format.
    #[cfg(not(target_arch = "wasm32"))]
    fn encode_video_cover(
        &self,
        source_path: &Path,
        extension: &str,
        quality: u8,
    ) -> SdkResult<Vec<u8>> {
        #[cfg(test)]
        {
            let fixture = self.test_video_cover_extract_result.blocking_write().take();
            if let Some(fixture) = fixture {
                let bytes = std::fs::read(fixture).map_err(|error| {
                    SdkError::file_operation(format!("failed to read test video cover: {error}"))
                })?;
                if extension == "png" {
                    return Ok(bytes);
                }
                let rgba = image::load_from_memory(&bytes)
                    .map_err(|error| {
                        SdkError::file_operation(format!(
                            "failed to decode extracted cover png: {error}"
                        ))
                    })?
                    .into_rgba8();
                let (width, height) = rgba.dimensions();
                return Self::encode_video_cover_jpeg(width, height, rgba.into_raw(), quality);
            }
        }

        #[cfg(feature = "ffmpeg-linked")]
        {
            let (width, height, rgba) =
                crate::media::ffmpeg::decode_video_first_frame_rgba(source_path)?;
            if extension == "jpg" {
                Self::encode_video_cover_jpeg(width, height, rgba, quality)
            } else {
                crate::media::ffmpeg::encode_png_rgba(width, height, &rgba)
            }
        }

        #[cfg(not(feature = "ffmpeg-linked"))]
        {
            let _ = (source_path, extension, quality);
            Err(SdkError::file_operation(crate::media::unsupported_message()))
        }
    }

    /// Records video progress.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn record_video_progress<P>(
        events: &mut Vec<VideoProcessingProgress>,
        listener: Option<&P>,
        phase: &str,
        current: u64,
    ) where
        P: ProgressCallback,
    {
        const TOTAL_PHASES: u64 = 7;
        if let Some(listener) = listener {
            listener.on_progress(current, TOTAL_PHASES);
        }
        events.push(VideoProcessingProgress {
            phase: phase.to_string(),
            status: VideoProcessingStatus::Completed,
            current,
            total: TOTAL_PHASES,
        });
    }

    /// Transcodes video with sdk ffmpeg.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn transcode_video_with_sdk_ffmpeg<P>(
        &self,
        video_local_file_id: &str,
        options: &VideoTranscodeOptions,
        progress_listener: Option<&P>,
    ) -> SdkResult<VideoTranscodeResult>
    where
        P: ProgressCallback + 'static,
    {
        #[cfg(all(test, not(target_arch = "wasm32")))]
        if let Some(result) = self.test_sdk_ffmpeg_transcode_result.write().await.take() {
            let output_file_id = self
                .import_local_media_file(
                    &result.output_local_path,
                    Some(&format!(
                        "{}__sdk_ffmpeg_transcoded_{}",
                        video_local_file_id,
                        Self::stable_u64_hash(
                            &result
                                .result_json
                                .clone()
                                .unwrap_or_else(|| result.output_local_path.clone())
                        )
                    )),
                )
                .await?;
            let imported = self
                .get_disk_cache_entry(&output_file_id)
                .await?
                .ok_or_else(|| {
                    SdkError::file_operation(format!(
                        "sdk ffmpeg transcode output was not imported: {}",
                        output_file_id
                    ))
                })?;
            let skipped_reencode =
                Self::transcode_result_bool(result.result_json.as_deref(), "skipped_reencode");
            let skip_reason =
                Self::transcode_result_string(result.result_json.as_deref(), "skip_reason");
            let output_media_metadata_json =
                Self::media_metadata_json_from_transcode_result_json(result.result_json.as_deref());
            return Ok(VideoTranscodeResult {
                engine: "sdk-ffmpeg-linked".to_string(),
                input_file_id: video_local_file_id.to_string(),
                output_file_id,
                output_local_path: imported.local_path,
                skipped_reencode,
                skip_reason,
                output_media_metadata_json,
                result_json: result.result_json,
            });
        }

        #[cfg(not(feature = "ffmpeg-linked"))]
        {
            let _ = (video_local_file_id, options, progress_listener);
            Err(SdkError::file_operation(
                "sdk ffmpeg-linked engine is not available",
            ))
        }
        #[cfg(feature = "ffmpeg-linked")]
        {
            let request = serde_json::json!({
                "op": "transcode",
                "input": {
                    "kind": "cached_file",
                    "file_id": video_local_file_id,
                },
                "options": Self::video_transcode_media_task_options(options),
            });
            let _ = progress_listener;
            let task = self.enqueue_media_task_json(&request.to_string()).await?;
            if task.status != MediaTaskStatus::Completed {
                return Err(SdkError::file_operation(format!(
                    "sdk ffmpeg transcode failed: {}",
                    task.error
                        .unwrap_or_else(|| "unknown media task error".to_string())
                )));
            }
            let output_file_id = task.output_file_id.ok_or_else(|| {
                SdkError::file_operation("sdk ffmpeg transcode completed without output_file_id")
            })?;
            let output_local_path = task.output_local_path.ok_or_else(|| {
                SdkError::file_operation("sdk ffmpeg transcode completed without output_local_path")
            })?;
            Ok(VideoTranscodeResult {
                engine: "sdk-ffmpeg-linked".to_string(),
                input_file_id: video_local_file_id.to_string(),
                output_file_id,
                output_local_path,
                skipped_reencode: Self::transcode_result_bool(
                    task.result_json.as_deref(),
                    "skipped_reencode",
                ),
                skip_reason: Self::transcode_result_string(
                    task.result_json.as_deref(),
                    "skip_reason",
                ),
                output_media_metadata_json: Self::media_metadata_json_from_transcode_result_json(
                    task.result_json.as_deref(),
                ),
                result_json: task.result_json,
            })
        }
    }

    /// Transcodes video with platform native.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn transcode_video_with_platform_native(
        &self,
        video_local_file_id: &str,
        options: &VideoTranscodeOptions,
    ) -> SdkResult<VideoTranscodeResult> {
        let source = self
            .get_disk_cache_entry(video_local_file_id)
            .await?
            .ok_or_else(|| {
                SdkError::file_operation(format!("cache file not found: {}", video_local_file_id))
            })?;
        let source_path = PathBuf::from(&source.local_path);
        if !tokio::fs::try_exists(&source_path).await.unwrap_or(false) {
            return Err(SdkError::file_operation(format!(
                "cache file payload missing: file_id={}, path={}",
                video_local_file_id,
                source_path.display()
            )));
        }
        let transcoder = self
            .platform_video_transcoder
            .read()
            .await
            .clone()
            .ok_or_else(|| SdkError::file_operation("platform_transcoder_not_registered"))?;
        let output_path = self.disk_cache_dir.join(format!(
            "{}__platform_transcode_{}.{}",
            Self::sanitize_file_id(video_local_file_id),
            crate::media::now_ms(),
            options.container.trim().trim_start_matches('.')
        ));
        let result = transcoder
            .transcode(PlatformVideoTranscodeRequest {
                input_file_id: video_local_file_id.to_string(),
                input_local_path: source.local_path.clone(),
                output_local_path: output_path.to_string_lossy().to_string(),
                options: options.clone(),
            })
            .await?;
        let output_file_id = self
            .import_local_media_file(
                &result.output_local_path,
                Some(&format!(
                    "{}__platform_transcoded_{}",
                    video_local_file_id,
                    Self::stable_u64_hash(
                        &result
                            .result_json
                            .clone()
                            .unwrap_or_else(|| result.output_local_path.clone())
                    )
                )),
            )
            .await?;
        let imported = self
            .get_disk_cache_entry(&output_file_id)
            .await?
            .ok_or_else(|| {
                SdkError::file_operation(format!(
                    "platform transcode output was not imported: {}",
                    output_file_id
                ))
            })?;
        Ok(VideoTranscodeResult {
            engine: result.engine,
            input_file_id: video_local_file_id.to_string(),
            output_file_id,
            output_local_path: imported.local_path,
            skipped_reencode: Self::transcode_result_bool(
                result.result_json.as_deref(),
                "skipped_reencode",
            ),
            skip_reason: Self::transcode_result_string(
                result.result_json.as_deref(),
                "skip_reason",
            ),
            output_media_metadata_json: Self::media_metadata_json_from_transcode_result_json(
                result.result_json.as_deref(),
            ),
            result_json: result.result_json,
        })
    }

    /// Returns the video transcode media task options.
    #[cfg(all(
        not(target_arch = "wasm32"),
        any(feature = "ffmpeg-linked", all(test, feature = "im"))
    ))]
    pub(super) fn video_transcode_media_task_options(
        options: &VideoTranscodeOptions,
    ) -> serde_json::Value {
        let mut value = serde_json::json!({
            "video_codec": options.video_codec,
            "audio_codec": options.audio_codec,
            "container": options.container,
        });
        if let Some(max_width) = options.max_width {
            value["max_width"] = serde_json::json!(max_width);
        }
        if let Some(max_height) = options.max_height {
            value["max_height"] = serde_json::json!(max_height);
        }
        if let Some(resolution_preset) = options.resolution_preset.as_ref() {
            value["resolution_preset"] = serde_json::json!(resolution_preset);
        }
        if let Some(quality) = options.quality.as_ref() {
            value["quality"] = serde_json::json!(quality);
        }
        if let Some(target_bitrate) = options.target_bitrate {
            value["video_bitrate"] = serde_json::json!(target_bitrate);
        }
        value["disable_audio"] = serde_json::json!(options.disable_audio);
        value["keep_original_when_smaller"] = serde_json::json!(options.keep_original_when_smaller);
        value
    }

    /// Transcodes result bool.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn transcode_result_bool(result_json: Option<&str>, key: &str) -> bool {
        result_json
            .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
            .and_then(|value| value.get(key).and_then(|item| item.as_bool()))
            .unwrap_or(false)
    }

    /// Transcodes result string.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn transcode_result_string(result_json: Option<&str>, key: &str) -> Option<String> {
        result_json
            .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
            .and_then(|value| {
                value
                    .get(key)
                    .and_then(|item| item.as_str())
                    .map(str::to_string)
            })
    }

    /// Returns the media metadata json from transcode result json.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn media_metadata_json_from_transcode_result_json(
        result_json: Option<&str>,
    ) -> Option<String> {
        let value =
            result_json.and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())?;
        let mut metadata = serde_json::Map::new();
        for key in [
            "duration_ms",
            "width",
            "height",
            "bitrate",
            "frame_rate",
            "video_codec",
            "audio_codec",
            "container",
            "rotation_degrees",
        ] {
            if let Some(item) = value.get(key) {
                metadata.insert(key.to_string(), item.clone());
            }
        }
        (!metadata.is_empty()).then(|| serde_json::Value::Object(metadata).to_string())
    }
}
