//! `FileManager`: file-send records, platform media hooks, local import/prepare and cached upload.
//!
//! Split out of the single `impl FileManager` block in `file.rs` (Phase 2 refactor, no behavior
//! change).

use super::*;

impl FileManager {
    /// Record that an app-level file message was sent or staged for sending.
    pub async fn record_file_send(
        &self,
        file_id: &str,
        recipient: &str,
        caption: Option<&str>,
        message_id: Option<&str>,
        transfer_task_id: Option<&str>,
    ) -> SdkResult<FileSendRecord> {
        if file_id.trim().is_empty() {
            return Err(SdkError::invalid_input("file_id cannot be empty"));
        }
        if recipient.trim().is_empty() {
            return Err(SdkError::invalid_input("recipient cannot be empty"));
        }

        let now = chrono::Utc::now().timestamp_millis();
        let record = FileSendRecord::new(
            file_id,
            recipient,
            caption,
            message_id,
            transfer_task_id,
            now,
        );
        self.file_send_record_store
            .save_record(record.clone())
            .await?;
        Ok(record)
    }

    /// Update a file send record lifecycle state after message delivery changes.
    pub async fn update_file_send_record_status(
        &self,
        record_id: &str,
        status: &str,
        message_id: Option<&str>,
        error_message: Option<&str>,
    ) -> SdkResult<FileSendRecord> {
        if record_id.trim().is_empty() {
            return Err(SdkError::invalid_input("record_id cannot be empty"));
        }
        if status.trim().is_empty() {
            return Err(SdkError::invalid_input("status cannot be empty"));
        }

        let mut record = self.get_file_send_record(record_id).await?;
        record.status = status.to_string();
        if let Some(message_id) = message_id {
            record.message_id = Some(message_id.to_string());
        }
        record.error_message = error_message.map(ToOwned::to_owned);
        record.updated_at = chrono::Utc::now().timestamp_millis();
        self.file_send_record_store
            .save_record(record.clone())
            .await?;
        Ok(record)
    }

    /// Return one app-queryable file send record by id.
    pub async fn get_file_send_record(&self, record_id: &str) -> SdkResult<FileSendRecord> {
        self.file_send_record_store
            .load_records()
            .await?
            .into_iter()
            .find(|record| record.record_id == record_id)
            .ok_or_else(|| SdkError::not_found(format!("file send record not found: {record_id}")))
    }

    /// List file send records by optional file_id and status filters.
    pub async fn list_file_send_records(
        &self,
        file_id: Option<&str>,
        status: Option<&str>,
    ) -> SdkResult<Vec<FileSendRecord>> {
        let mut records = self.file_send_record_store.load_records().await?;
        if let Some(file_id) = file_id {
            records.retain(|record| record.file_id == file_id);
        }
        if let Some(status) = status {
            records.retain(|record| record.status == status);
        }
        records.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| b.created_at.cmp(&a.created_at))
        });
        Ok(records)
    }

    /// Remove one file send record.
    pub async fn remove_file_send_record(&self, record_id: &str) -> SdkResult<()> {
        self.file_send_record_store.delete_record(record_id).await
    }

    /// Remove all send records linked to a file_id.
    pub async fn remove_file_send_records_for_file(&self, file_id: &str) -> SdkResult<usize> {
        let records = self.list_file_send_records(Some(file_id), None).await?;
        let count = records.len();
        for record in records {
            self.file_send_record_store
                .delete_record(&record.record_id)
                .await?;
        }
        Ok(count)
    }

    /// Return linked FFmpeg/media engine capabilities as compact JSON.
    pub fn ffmpeg_probe_json(&self) -> String {
        crate::media::ffmpeg_probe_json()
    }

    /// Registers platform video transcoder.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn register_platform_video_transcoder(
        &self,
        transcoder: Arc<dyn PlatformVideoTranscoder>,
    ) {
        *self.platform_video_transcoder.write().await = Some(transcoder);
    }

    /// Clears platform video transcoder.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn clear_platform_video_transcoder(&self) {
        *self.platform_video_transcoder.write().await = None;
    }

    /// Registers platform media processor.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn register_platform_media_processor(
        &self,
        processor: Arc<dyn PlatformMediaProcessor>,
    ) {
        *self.platform_media_processor.write().await = Some(processor);
    }

    /// Clears platform media processor.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn clear_platform_media_processor(&self) {
        *self.platform_media_processor.write().await = None;
    }

    /// Registers platform media composition processor.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn register_platform_media_composition_processor(
        &self,
        processor: Arc<dyn PlatformMediaCompositionProcessor>,
    ) {
        *self.platform_media_composition_processor.write().await = Some(processor);
    }

    /// Clears platform media composition processor.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn clear_platform_media_composition_processor(&self) {
        *self.platform_media_composition_processor.write().await = None;
    }

    /// Sets test sdk ffmpeg transcode result.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    #[cfg_attr(not(feature = "im"), allow(dead_code))]
    pub(super) async fn set_test_sdk_ffmpeg_transcode_result(
        &self,
        result: PlatformVideoTranscodeResult,
    ) {
        *self.test_sdk_ffmpeg_transcode_result.write().await = Some(result);
    }

    /// Sets test video cover extract result.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    #[cfg_attr(not(feature = "im"), allow(dead_code))]
    pub(super) async fn set_test_video_cover_extract_result(&self, path: String) {
        *self.test_video_cover_extract_result.write().await = Some(path);
    }

    /// Import a local media file into the SDK-managed cache without network upload.
    ///
    /// This is intended for app-local media editor and custom emoji workflows where the
    /// caller already has a sandbox file path and needs a cached `file_id` for SDK media
    /// processing APIs such as WebM frame decoding.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn import_local_media_file(
        &self,
        local_path: &str,
        file_id_hint: Option<&str>,
    ) -> SdkResult<String> {
        let source_path = PathBuf::from(local_path);
        if local_path.trim().is_empty() {
            return Err(SdkError::invalid_input("local_path cannot be empty"));
        }
        let extension = source_path
            .extension()
            .and_then(|value| value.to_str())
            .map(|value| value.to_ascii_lowercase())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "bin".to_string());
        let file_id = file_id_hint
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                let key = format!("{}:{}", source_path.display(), crate::media::now_ms());
                format!("local_media_{:x}", md5::compute(key))
            });
        let cache_path = self.disk_cache_dir.join(format!(
            "{}.{}",
            Self::sanitize_file_id(&file_id),
            extension
        ));
        let cached_id = file_id.clone();
        let encoded = self
            .with_native_cache(move |cache| {
                let file_id = cached_id;
                if !source_path.exists() {
                    return Err(SdkError::not_found(format!(
                        "local media file missing: {}",
                        source_path.display()
                    )));
                }
                if !source_path.is_file() {
                    return Err(SdkError::invalid_input(format!(
                        "local media path is not a file: {}",
                        source_path.display()
                    )));
                }

                std::fs::create_dir_all(&cache.disk_cache_dir).map_err(|e| {
                    SdkError::file_operation(format!(
                        "failed to create media cache directory {}: {}",
                        cache.disk_cache_dir.display(),
                        e
                    ))
                })?;
                std::fs::copy(&source_path, &cache_path).map_err(|e| {
                    SdkError::file_operation(format!(
                        "failed to import local media file {}: {}",
                        source_path.display(),
                        e
                    ))
                })?;
                let encoded = std::fs::read(&cache_path).map_err(|e| {
                    SdkError::file_operation(format!("failed to read imported media file: {}", e))
                })?;
                let record = Self::completed_cache_record(
                    file_id.clone(),
                    None,
                    DEFAULT_HTTP_FILE_BUCKET.to_string(),
                    "local_media".to_string(),
                    Some(format!("local_media_import:{}", file_id)),
                    Some(media_mime_for_extension(&extension).to_string()),
                    Some(format!("{:x}", md5::compute(&encoded))),
                    0,
                    None,
                    None,
                    encoded.len() as i64,
                    cache_path.to_string_lossy().to_string(),
                    "local_media_import".to_string(),
                );
                cache.upsert_disk_cache_index_sync(&record)?;
                Ok(encoded)
            })
            .await?;
        if self.memory_cache_enabled {
            let _ = self
                .add_to_cache(file_id.clone(), bytes::Bytes::from(encoded))
                .await;
        }
        Ok(file_id)
    }

    /// Import bytes into the SDK-managed file cache and return an app-usable cache handle.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn prepare_local_file_from_bytes(
        &self,
        file_data: Bytes,
        filename: &str,
        mime_type: Option<&str>,
    ) -> SdkResult<CachedFileHandle> {
        if file_data.is_empty() {
            return Err(SdkError::invalid_input("file_data cannot be empty"));
        }
        let extension = Path::new(filename)
            .extension()
            .and_then(|value| value.to_str())
            .map(|value| value.to_ascii_lowercase())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "bin".to_string());
        let seed = format!(
            "bytes:{}:{}:{}",
            filename,
            file_data.len(),
            crate::media::now_ms()
        );
        let file_id = format!("local_file_{:x}", md5::compute(seed));
        self.persist_prepared_local_file(
            file_id,
            file_data,
            &extension,
            mime_type.map(ToOwned::to_owned),
            "local_prepare_bytes",
        )
        .await
    }

    /// Copy a native local file into the SDK-managed file cache without mutating the source path.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn prepare_local_file_from_path(
        &self,
        local_path: &str,
        mime_type: Option<&str>,
    ) -> SdkResult<CachedFileHandle> {
        if local_path.trim().is_empty() {
            return Err(SdkError::invalid_input("local_path cannot be empty"));
        }
        let source_path = PathBuf::from(local_path);
        if !tokio::fs::try_exists(&source_path).await.unwrap_or(false) {
            return Err(SdkError::not_found(format!(
                "local file missing: {}",
                source_path.display()
            )));
        }
        if !tokio::fs::metadata(&source_path)
            .await
            .is_ok_and(|meta| meta.is_file())
        {
            return Err(SdkError::invalid_input(format!(
                "local path is not a file: {}",
                source_path.display()
            )));
        }
        let extension = source_path
            .extension()
            .and_then(|value| value.to_str())
            .map(|value| value.to_ascii_lowercase())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "bin".to_string());
        let data = Bytes::from(tokio::fs::read(&source_path).await.map_err(|e| {
            SdkError::file_operation(format!(
                "failed to read local file {}: {}",
                source_path.display(),
                e
            ))
        })?);
        let seed = format!(
            "path:{}:{}:{}",
            source_path.display(),
            data.len(),
            crate::media::now_ms()
        );
        let file_id = format!("local_file_{:x}", md5::compute(seed));
        self.persist_prepared_local_file(
            file_id,
            data,
            &extension,
            mime_type
                .map(ToOwned::to_owned)
                .or_else(|| Some(media_mime_for_extension(&extension).to_string())),
            "local_prepare_path",
        )
        .await
    }

    /// Persists prepared local file.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn persist_prepared_local_file(
        &self,
        file_id: String,
        file_data: Bytes,
        extension: &str,
        mime_type: Option<String>,
        source: &str,
    ) -> SdkResult<CachedFileHandle> {
        let cache_path = self.disk_cache_dir.join(format!(
            "{}.{}",
            Self::sanitize_file_id(&file_id),
            Self::sanitize_variant_component(extension)
        ));
        let record = Self::completed_cache_record(
            file_id.clone(),
            None,
            DEFAULT_HTTP_FILE_BUCKET.to_string(),
            default_file_domain(),
            Some(format!("local_prepare:{}", file_id)),
            mime_type,
            Some(format!("{:x}", md5::compute(file_data.as_ref()))),
            0,
            None,
            None,
            file_data.len() as i64,
            cache_path.to_string_lossy().to_string(),
            source.to_string(),
        );
        self.write_indexed_disk_cache(&record, file_data.clone())
            .await?;
        if self.memory_cache_enabled {
            let _ = self.add_to_cache(file_id, file_data).await;
        }
        Ok(Self::handle_from_cache_record(&record, false))
    }

    /// Upload a file that was already imported into the SDK-managed native cache.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn upload_cached_file<P>(
        &self,
        local_file_id: &str,
        options: Option<FileUploadOptions>,
        progress_listener: Option<P>,
    ) -> SdkResult<FileUploadResult>
    where
        P: ProgressCallback + 'static,
    {
        if local_file_id.trim().is_empty() {
            return Err(SdkError::invalid_input("local_file_id cannot be empty"));
        }
        let mut record = self
            .get_disk_cache_entry(local_file_id)
            .await?
            .ok_or_else(|| {
                SdkError::file_operation(format!("cache file not found: {}", local_file_id))
            })?;
        if record.cache_state != FILE_CACHE_STATE_COMPLETED || record.status != "completed" {
            return Err(SdkError::file_operation(format!(
                "cache file is not ready: file_id={}, cache_state={}, status={}",
                local_file_id, record.cache_state, record.status
            )));
        }
        if !options
            .as_ref()
            .map(|value| value.force_reupload)
            .unwrap_or(false)
        {
            if let Some(server_file_id) = record.server_file_id.clone() {
                let handle = Self::handle_from_cache_record(&record, true);
                let encryption_info = Self::encryption_info_from_cache_record(&record);
                return Ok(FileUploadResult {
                    local_file_id: record.file_id.clone(),
                    server_file_id,
                    cached_handle: handle,
                    upload_task_id: None,
                    encryption_info,
                    md5: record.md5.clone(),
                    size: record.file_size.max(0) as u64,
                    cache_state: record.cache_state.clone(),
                });
            }
        }

        let local_path = PathBuf::from(&record.local_path);
        if !tokio::fs::try_exists(&local_path).await.unwrap_or(false) {
            return Err(SdkError::file_operation(format!(
                "cache file payload missing: file_id={}, path={}",
                local_file_id,
                local_path.display()
            )));
        }
        let cache_bytes = tokio::fs::read(&local_path).await.map_err(|e| {
            SdkError::file_operation(format!(
                "failed to read cache file {}: {}",
                local_path.display(),
                e
            ))
        })?;
        let plaintext_payload =
            if record.cache_content_state == FILE_CACHE_CONTENT_STATE_ENCRYPTED_AT_REST {
                let key_ref = record.encryption_key.clone().ok_or_else(|| {
                    SdkError::file_operation(format!(
                        "encrypted cache missing key_ref: file_id={}",
                        local_file_id
                    ))
                })?;
                Self::decrypt_file_payload_with_key_ref(&cache_bytes, &key_ref)?
            } else if record.cache_content_state != FILE_CACHE_CONTENT_STATE_PLAINTEXT {
                return Err(SdkError::file_operation(format!(
                    "cache file content state is unsupported: file_id={}, content_state={}",
                    local_file_id, record.cache_content_state
                )));
            } else {
                cache_bytes
            };
        let options = options.unwrap_or_default();
        let encryption_result =
            Self::encryption_policy_to_payload(options.encrypt_policy.clone(), &plaintext_payload)?;
        let upload_bytes = encryption_result
            .as_ref()
            .map(|result| result.ciphertext.clone())
            .unwrap_or_else(|| plaintext_payload.clone());
        let payload = Bytes::from(upload_bytes);
        if payload.is_empty() {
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
        let media_metadata =
            Self::parse_file_media_metadata(options.media_metadata_json.as_deref())?;
        let media_relation =
            Self::parse_file_media_relation(options.media_relation_json.as_deref())?;
        let media = media_relation
            .as_ref()
            .map(|relation| FileProtocolUploadMetadata {
                media_metadata: media_metadata.clone(),
                media_relation: Some(relation.clone()),
                media_role: relation.media_role.clamp(0, u8::MAX as i32) as u8,
                relation_flags: relation.relation_flags,
                variant_type: relation.variant_type.clamp(0, u8::MAX as i32) as u8,
                variant_param_hash: relation.variant_param_hash,
                source_uuid: hex::decode(&relation.source_uuid)
                    .ok()
                    .and_then(|bytes| bytes.try_into().ok()),
            });

        let server_file_id = self
            .upload_large_file_with_media(
                payload,
                &filename,
                encryption_result
                    .as_ref()
                    .map(|result| result.encrypt_type)
                    .or_else(|| {
                        (record.cache_content_state == FILE_CACHE_CONTENT_STATE_PLAINTEXT
                            && record.encrypt_type != 0)
                            .then_some(record.encrypt_type)
                    }),
                encryption_result
                    .as_ref()
                    .map(|result| result.key_ref.clone())
                    .or_else(|| {
                        (record.cache_content_state == FILE_CACHE_CONTENT_STATE_PLAINTEXT)
                            .then(|| record.encryption_key.clone())
                            .flatten()
                    }),
                media,
                progress_listener.map(|callback| Box::new(callback) as Box<dyn ProgressCallback>),
            )
            .await?;

        let now = chrono::Utc::now().timestamp();
        record.server_file_id = Some(server_file_id.clone());
        record.source_file_id = Some(server_file_id.clone());
        if let Some(result) = encryption_result.as_ref() {
            record.encrypt_type = result.encrypt_type;
            record.encryption_key = Some(result.key_ref.clone());
            record.md5 = Some(result.plaintext_md5.clone());
        }
        record.updated_at = now;
        record.last_accessed_at = now;
        self.upsert_disk_cache_index(&record).await?;

        let handle = Self::handle_from_cache_record(&record, true);
        let encryption_info = encryption_result
            .as_ref()
            .map(Self::encryption_result_to_info)
            .or_else(|| Self::encryption_info_from_cache_record(&record));
        Ok(FileUploadResult {
            local_file_id: record.file_id.clone(),
            server_file_id,
            cached_handle: handle,
            upload_task_id: None,
            encryption_info,
            md5: record.md5.clone(),
            size: record.file_size.max(0) as u64,
            cache_state: record.cache_state.clone(),
        })
    }

    /// Import bytes into the SDK cache, then upload from that cached copy.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn prepare_and_upload_file_from_bytes<P>(
        &self,
        file_data: Bytes,
        filename: &str,
        mime_type: Option<&str>,
        upload_options: Option<FileUploadOptions>,
        progress_listener: Option<P>,
    ) -> SdkResult<FileUploadResult>
    where
        P: ProgressCallback + 'static,
    {
        let prepared = self
            .prepare_local_file_from_bytes(file_data, filename, mime_type)
            .await?;
        self.upload_cached_file(&prepared.file_id, upload_options, progress_listener)
            .await
    }

    /// Import a native file path into the SDK cache, then upload from that cached copy.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn prepare_and_upload_file_from_path<P>(
        &self,
        local_path: &str,
        mime_type: Option<&str>,
        upload_options: Option<FileUploadOptions>,
        progress_listener: Option<P>,
    ) -> SdkResult<FileUploadResult>
    where
        P: ProgressCallback + 'static,
    {
        let prepared = self
            .prepare_local_file_from_path(local_path, mime_type)
            .await?;
        self.upload_cached_file(&prepared.file_id, upload_options, progress_listener)
            .await
    }

    /// Prepares and upload video with cover.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn prepare_and_upload_video_with_cover<P>(
        &self,
        video_local_file_id: &str,
        cover_local_file_id: &str,
        options: VideoUploadOptions,
        progress_listener: Option<P>,
    ) -> SdkResult<VideoUploadResult>
    where
        P: ProgressCallback + 'static,
    {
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

        let mut progress_events = Vec::new();
        Self::record_video_progress(
            &mut progress_events,
            progress_listener.as_ref(),
            "prepare",
            1,
        );
        Self::record_video_progress(&mut progress_events, progress_listener.as_ref(), "probe", 2);
        Self::record_video_progress(
            &mut progress_events,
            progress_listener.as_ref(),
            "transcode",
            3,
        );
        let (video_upload_file_id, transcode) = self
            .transcode_video_for_upload::<P>(video_local_file_id, options.transcode.clone(), None)
            .await?;

        self.upload_prepared_video_with_cover::<P>(
            video_upload_file_id,
            cover_local_file_id.to_string(),
            options,
            transcode,
            progress_listener,
            progress_events,
        )
        .await
    }

    /// Prepares and upload video extracting cover.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn prepare_and_upload_video_extracting_cover<P>(
        &self,
        video_local_file_id: &str,
        options: VideoUploadOptions,
        progress_listener: Option<P>,
    ) -> SdkResult<VideoUploadResult>
    where
        P: ProgressCallback + 'static,
    {
        if video_local_file_id.trim().is_empty() {
            return Err(SdkError::invalid_input(
                "video_local_file_id cannot be empty",
            ));
        }

        let mut progress_events = Vec::new();
        Self::record_video_progress(
            &mut progress_events,
            progress_listener.as_ref(),
            "prepare",
            1,
        );
        Self::record_video_progress(&mut progress_events, progress_listener.as_ref(), "probe", 2);
        Self::record_video_progress(
            &mut progress_events,
            progress_listener.as_ref(),
            "transcode",
            3,
        );
        if matches!(
            options.transcode.as_ref().map(|value| &value.policy),
            Some(VideoTranscodePolicy::ForcePlatformNative)
        ) {
            let transcode_options = options
                .transcode
                .clone()
                .expect("ForcePlatformNative policy exists");
            let (video_upload_file_id, cover_local_file_id, transcode) = self
                .process_video_upload_with_platform_media_processor(
                    video_local_file_id,
                    &transcode_options,
                    &options.cover,
                )
                .await?;
            return self
                .upload_prepared_video_with_cover::<P>(
                    video_upload_file_id,
                    cover_local_file_id,
                    options,
                    Some(transcode),
                    progress_listener,
                    progress_events,
                )
                .await;
        }
        let (video_upload_file_id, transcode) = self
            .transcode_video_for_upload::<P>(video_local_file_id, options.transcode.clone(), None)
            .await?;
        let cover_local_file_id = self
            .extract_video_cover_to_cache(&video_upload_file_id, &options.cover)
            .await?;

        self.upload_prepared_video_with_cover::<P>(
            video_upload_file_id,
            cover_local_file_id,
            options,
            transcode,
            progress_listener,
            progress_events,
        )
        .await
    }

    /// Uploads prepared video with cover.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn upload_prepared_video_with_cover<P>(
        &self,
        video_upload_file_id: String,
        cover_local_file_id: String,
        options: VideoUploadOptions,
        transcode: Option<VideoTranscodeResult>,
        progress_listener: Option<P>,
        mut progress_events: Vec<VideoProcessingProgress>,
    ) -> SdkResult<VideoUploadResult>
    where
        P: ProgressCallback + 'static,
    {
        Self::record_video_progress(
            &mut progress_events,
            progress_listener.as_ref(),
            "extract_cover",
            4,
        );
        let source_uuid_bytes =
            Self::source_uuid_from_local_ids(&video_upload_file_id, &cover_local_file_id);
        let source_uuid = hex::encode(source_uuid_bytes);
        let cover_params_json = Self::video_cover_params_json(&options.cover);
        let variant_param_hash = Self::stable_u64_hash(&cover_params_json);

        let mut cover_upload = options.cover_upload.unwrap_or_default();
        cover_upload.media_relation_json = Some(
            serde_json::json!({
                "media_role": FileMediaRoleValue::FileMediaRoleCover as i32,
                "relation_flags": 0,
                "variant_type": FileVariantTypeValue::FileVariantTypeVideoCover as i32,
                "variant_param_hash": variant_param_hash,
                "source_uuid": source_uuid,
                "source_file_id": null,
                "cover_file_id": null,
                "cover_params_json": cover_params_json,
            })
            .to_string(),
        );

        Self::record_video_progress(
            &mut progress_events,
            progress_listener.as_ref(),
            "upload_cover",
            5,
        );
        let cover = self
            .upload_cached_file::<NoopProgressCallback>(
                &cover_local_file_id,
                Some(cover_upload),
                None,
            )
            .await?;

        let mut video_upload = options.video_upload.unwrap_or_default();
        if video_upload.media_metadata_json.is_none() {
            video_upload.media_metadata_json = transcode
                .as_ref()
                .and_then(|result| result.output_media_metadata_json.clone());
        }
        video_upload.media_relation_json = Some(
            serde_json::json!({
                "media_role": FileMediaRoleValue::FileMediaRoleOriginal as i32,
                "relation_flags": 1,
                "variant_type": FileVariantTypeValue::FileVariantTypeOriginal as i32,
                "variant_param_hash": 0,
                "source_uuid": source_uuid,
                "source_file_id": null,
                "cover_file_id": cover.server_file_id,
                "cover_params_json": cover_params_json,
            })
            .to_string(),
        );

        Self::record_video_progress(
            &mut progress_events,
            progress_listener.as_ref(),
            "upload_video",
            6,
        );
        Self::record_video_progress(
            &mut progress_events,
            progress_listener.as_ref(),
            "bind_relation",
            7,
        );
        let video = self
            .upload_cached_file(&video_upload_file_id, Some(video_upload), progress_listener)
            .await?;

        Ok(VideoUploadResult {
            video,
            cover,
            cover_params_json,
            variant_param_hash,
            source_uuid,
            transcode,
            progress: progress_events,
        })
    }

    /// Returns the encryption info from cache record.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn encryption_info_from_cache_record(
        record: &MediaFileCacheRecord,
    ) -> Option<FileEncryptionInfo> {
        (record.encrypt_type != 0 || record.encryption_key.is_some()).then(|| FileEncryptionInfo {
            encrypt_type: record.encrypt_type,
            key_ref: record.encryption_key.clone(),
            algorithm: "legacy-sdk-file-encryption".to_string(),
            plaintext_md5: record.md5.clone(),
            ciphertext_md5: None,
        })
    }

    /// Imports local media file.
    #[cfg(target_arch = "wasm32")]
    pub async fn import_local_media_file(
        &self,
        _local_path: &str,
        _file_id_hint: Option<&str>,
    ) -> SdkResult<String> {
        Err(SdkError::file_operation(
            "import_local_media_file is native-only; Web/WASM should import Blob data through the wasm media engine",
        ))
    }

    /// Probe cached media metadata through the media task JSON API.
    pub async fn probe_cached_media_json(&self, file_id: &str) -> SdkResult<String> {
        if file_id.trim().is_empty() {
            return Err(SdkError::invalid_input("file_id cannot be empty"));
        }
        let request = serde_json::json!({
            "op": "probe",
            "input": {
                "kind": "cached_file",
                "file_id": file_id,
            }
        });
        let task = self.enqueue_media_task_json(&request.to_string()).await?;
        serde_json::to_string(&task)
            .map_err(|e| SdkError::file_operation(format!("serialize media probe task: {e}")))
    }

    /// Return planned media composition engine and schema capabilities.
    pub fn media_composition_capabilities_json(&self) -> String {
        crate::media::composition::capabilities_json()
    }

    /// Generate a collision-resistant media composition output filename.
    pub fn generate_media_composition_output_filename(extension: &str) -> SdkResult<String> {
        let extension = extension
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase();
        if extension.is_empty()
            || !extension
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            return Err(SdkError::invalid_input(format!(
                "invalid media composition output extension: {extension}"
            )));
        }
        let mut random = [0u8; 8];
        #[cfg(not(target_arch = "wasm32"))]
        OsRng.fill_bytes(&mut random);
        #[cfg(target_arch = "wasm32")]
        {
            let uuid = uuid::Uuid::new_v4();
            random.copy_from_slice(&uuid.as_bytes()[..8]);
        }
        let random_u64 = u64::from_le_bytes(random);
        Ok(format!(
            "{}_{}.{}",
            crate::media::now_ms(),
            random_u64,
            extension
        ))
    }
}
