//! `FileManager`: media task queue and media composition execution.
//!
//! Split out of the single `impl FileManager` block in `file.rs` (Phase 2 refactor, no behavior
//! change).

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
use super::manager_media_helpers::PendingMediaFile;
use super::*;

impl FileManager {
    /// Enqueue a local CPU-bound media task and return its latest snapshot.
    pub async fn enqueue_media_task_json(&self, request_json: &str) -> SdkResult<MediaTask> {
        self.enqueue_media_task_json_with_progress::<NoopProgressCallback>(request_json, None)
            .await
    }

    /// Enqueue a local CPU-bound media task and report progress when a listener is provided.
    pub async fn enqueue_media_task_json_with_progress<P>(
        &self,
        request_json: &str,
        progress_listener: Option<P>,
    ) -> SdkResult<MediaTask>
    where
        P: ProgressCallback + 'static,
    {
        let request: MediaTaskRequest = serde_json::from_str(request_json)
            .map_err(|e| SdkError::invalid_input(format!("invalid media task json: {e}")))?;
        if request.op.trim().is_empty() {
            return Err(SdkError::invalid_input("media task op cannot be empty"));
        }
        let progress_listener = progress_listener
            .as_ref()
            .map(|listener| listener as &dyn ProgressCallback);

        let now = crate::media::now_ms();
        let task_id = format!("media:{}", uuid::Uuid::new_v4());
        let task = MediaTask::new(
            task_id.clone(),
            request.op.clone(),
            request.input_file_id(),
            now,
        );
        notify_optional_progress(progress_listener, 0, 100);
        let cancellation_token = CancellationToken::new();
        self.media_task_cancellations
            .lock()
            .expect("media task cancellations mutex poisoned")
            .insert(task_id.clone(), cancellation_token.clone());
        let mut running_task = task.clone();
        running_task.status = MediaTaskStatus::Running;
        running_task.updated_at_ms = now;
        self.media_tasks
            .write()
            .await
            .insert(task_id.clone(), running_task);
        let completed = self
            .execute_media_task(task, request, progress_listener, &cancellation_token)
            .await;
        let completed = {
            let mut tasks = self.media_tasks.write().await;
            let terminal = tasks
                .get(&task_id)
                .filter(|task| task.status == MediaTaskStatus::Cancelled)
                .cloned()
                .unwrap_or(completed);
            tasks.insert(task_id.clone(), terminal.clone());
            terminal
        };
        self.media_task_cancellations
            .lock()
            .expect("media task cancellations mutex poisoned")
            .remove(&task_id);
        notify_optional_progress(progress_listener, 100, 100);
        Ok(completed)
    }

    /// Return a media task snapshot as JSON.
    pub async fn get_media_task_json(&self, task_id: &str) -> SdkResult<String> {
        let tasks = self.media_tasks.read().await;
        let task = tasks
            .get(task_id)
            .ok_or_else(|| SdkError::not_found(format!("media task not found: {task_id}")))?;
        serde_json::to_string(task)
            .map_err(|e| SdkError::file_operation(format!("serialize media task: {e}")))
    }

    /// List media task snapshots by optional status string.
    pub async fn list_media_tasks_json(&self, status: Option<&str>) -> SdkResult<String> {
        let parsed_status = match status {
            Some(value) => Some(MediaTaskStatus::parse(value).ok_or_else(|| {
                SdkError::invalid_input(format!("unsupported media task status: {value}"))
            })?),
            None => None,
        };
        let mut tasks = self
            .media_tasks
            .read()
            .await
            .values()
            .filter(|task| {
                parsed_status
                    .map(|status| task.status == status)
                    .unwrap_or(true)
            })
            .cloned()
            .collect::<Vec<_>>();
        tasks.sort_by(|left, right| right.created_at_ms.cmp(&left.created_at_ms));
        serde_json::to_string(&tasks)
            .map_err(|e| SdkError::file_operation(format!("serialize media task list: {e}")))
    }

    /// Cancel a media task snapshot that has not completed yet.
    pub async fn cancel_media_task(&self, task_id: &str) -> SdkResult<()> {
        let mut tasks = self.media_tasks.write().await;
        let task = tasks
            .get_mut(task_id)
            .ok_or_else(|| SdkError::not_found(format!("media task not found: {task_id}")))?;
        if matches!(
            task.status,
            MediaTaskStatus::Completed | MediaTaskStatus::Failed | MediaTaskStatus::Cancelled
        ) {
            return Ok(());
        }
        if let Some(token) = self
            .media_task_cancellations
            .lock()
            .expect("media task cancellations mutex poisoned")
            .get(task_id)
        {
            token.cancel();
        }
        *task = task
            .clone()
            .cancel("media task cancelled", crate::media::now_ms());
        Ok(())
    }

    /// Executes media task.
    pub(super) async fn execute_media_task(
        &self,
        task: MediaTask,
        request: MediaTaskRequest,
        progress_listener: Option<&dyn ProgressCallback>,
        cancellation_token: &CancellationToken,
    ) -> MediaTask {
        if cancellation_token.is_cancelled() {
            return task.cancel("media task cancelled", crate::media::now_ms());
        }
        match request.op.as_str() {
            "probe" => match self.execute_probe_media_task(&request).await {
                Ok(result_json) => task.complete(None, None, Some(result_json), crate::media::now_ms()),
                Err(error) => task.fail(error.to_string(), crate::media::now_ms()),
            },
            "extract_thumbnail" => {
                match self.execute_extract_thumbnail_media_task(&request, cancellation_token).await {
                    Ok(output) => task.complete(
                        Some(output.file_id),
                        Some(output.local_path),
                        Some(output.result_json),
                        crate::media::now_ms(),
                    ),
                    Err(SdkError::OperationCancelled) => task.cancel("media task cancelled", crate::media::now_ms()),
                    Err(error) => task.fail(error.to_string(), crate::media::now_ms()),
                }
            }
            "decode_webm_first_frame_png" => {
                match request.input_file_id() {
                    Some(file_id) => match self.decode_cached_webm_first_frame_png(&file_id).await {
                        Ok(path) => task.complete(
                            Some(format!("{}__webm_first_frame_png", file_id)),
                            Some(path),
                            None,
                            crate::media::now_ms(),
                        ),
                        Err(error) => task.fail(error.to_string(), crate::media::now_ms()),
                    },
                    None => task.fail("cached file input.file_id is required", crate::media::now_ms()),
                }
            }
            "extract_frame_sequence" | "decode_webm_frame_sequence" => {
                let max_frames = request
                    .options
                    .get("max_frames")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(120)
                    .min(120) as u32;
                match request.input_file_id() {
                    Some(file_id) => {
                        match self
                            .decode_cached_webm_frame_sequence_json(&file_id, max_frames, 33)
                            .await
                        {
                            Ok(result_json) => task.complete(
                                Some(format!("{}__webm_frame_sequence", file_id)),
                                None,
                                Some(result_json),
                                crate::media::now_ms(),
                            ),
                            Err(error) => task.fail(error.to_string(), crate::media::now_ms()),
                        }
                    }
                    None => task.fail("cached file input.file_id is required", crate::media::now_ms()),
                }
            }
            "decode_webm_rgba_frame_sequence" => {
                let max_frames = request
                    .options
                    .get("max_frames")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(120)
                    .min(120) as u32;
                let fallback_frame_interval_ms = request
                    .options
                    .get("fallback_frame_interval_ms")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(33)
                    .clamp(1, 1000) as u32;
                match request.input_file_id() {
                    Some(file_id) => {
                        match self
                            .decode_cached_webm_rgba_frame_sequence_json(
                                &file_id,
                                max_frames,
                                fallback_frame_interval_ms,
                            )
                            .await
                        {
                            Ok(result_json) => task.complete(
                                Some(format!("{}__webm_rgba_frame_sequence", file_id)),
                                None,
                                Some(result_json),
                                crate::media::now_ms(),
                            ),
                            Err(error) => task.fail(error.to_string(), crate::media::now_ms()),
                        }
                    }
                    None => task.fail("cached file input.file_id is required", crate::media::now_ms()),
                }
            }
            "trim" | "scale" | "transmux" | "transcode" | "export_mp4" | "export_webm" => {
                match self
                    .execute_video_editor_media_task(
                        &request,
                        progress_listener,
                        Some(cancellation_token),
                    )
                    .await
                {
                    Ok((output_file_id, output_path, result_json)) => task.complete(
                        Some(output_file_id),
                        Some(output_path),
                        Some(result_json),
                        crate::media::now_ms(),
                    ),
                    Err(SdkError::OperationCancelled) => {
                        task.cancel("media task cancelled", crate::media::now_ms())
                    }
                    Err(error) => task.fail(error.to_string(), crate::media::now_ms()),
                }
            }
            "compose" | "export_composition" => {
                match self
                    .execute_media_composition_task(
                        &request,
                        progress_listener,
                        cancellation_token,
                    )
                    .await
                {
                    Ok((output_file_id, output_path, result_json)) => task.complete(
                        Some(output_file_id),
                        Some(output_path),
                        Some(result_json),
                        crate::media::now_ms(),
                    ),
                    Err(SdkError::OperationCancelled) => {
                        task.cancel("media task cancelled", crate::media::now_ms())
                    }
                    Err(error) => task.fail(error.to_string(), crate::media::now_ms()),
                }
            }
            _ => task.fail(
                format!(
                    "media op '{}' is not implemented; supported ops: probe, extract_thumbnail, extract_frame_sequence, trim, scale, transmux, transcode, export_mp4, export_webm, compose, export_composition",
                    request.op
                ),
                crate::media::now_ms(),
            ),
        }
    }

    /// Decodes and encodes the preview before publishing a thumbnail and its cache entry.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn execute_extract_thumbnail_media_task(
        &self,
        request: &MediaTaskRequest,
        cancellation_token: &CancellationToken,
    ) -> SdkResult<MediaThumbnailOutput> {
        #[cfg(not(feature = "ffmpeg-linked"))]
        {
            let _ = (request, cancellation_token);
            Err(SdkError::file_operation(crate::media::unsupported_message()))
        }
        #[cfg(feature = "ffmpeg-linked")]
        {
            let (source_path, source_entry, source_key) =
                self.resolve_media_task_source(request).await?;
            let format = Self::media_thumbnail_format(&request.options)?;
            let quality = request
                .options
                .get("quality")
                .or_else(|| request.options.get("cover_quality"))
                .and_then(|value| value.as_u64())
                .unwrap_or(80)
                .clamp(1, 100) as u8;
            let output_file_id = format!(
                "{}__thumbnail_{}_q{}_{}",
                source_key,
                crate::media::now_ms(),
                quality,
                format
            );
            let worker_token = cancellation_token.clone();
            let (width, height, encoded) = Self::run_native_media(move || {
                Self::ensure_media_task_not_cancelled(&worker_token)?;
                let (width, height, rgba) =
                    crate::media::ffmpeg::decode_video_first_frame_rgba(&source_path)?;
                Self::ensure_media_task_not_cancelled(&worker_token)?;
                let encoded = if format == "jpg" {
                    let image =
                        image::RgbaImage::from_raw(width, height, rgba).ok_or_else(|| {
                            SdkError::file_operation("invalid decoded thumbnail dimensions")
                        })?;
                    let rgb = image::DynamicImage::ImageRgba8(image).into_rgb8();
                    let mut encoded = Vec::new();
                    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, quality)
                        .encode(rgb.as_raw(), width, height, image::ColorType::Rgb8.into())
                        .map_err(|error| {
                            SdkError::file_operation(format!(
                                "failed to encode thumbnail jpeg: {error}"
                            ))
                        })?;
                    encoded
                } else {
                    crate::media::ffmpeg::encode_png_rgba(width, height, &rgba)?
                };
                Ok((width, height, encoded))
            })
            .await?;

            let options = request.options.clone();
            let op = request.op.clone();
            let cancellation = cancellation_token.clone();
            self.with_native_cache(move |cache| {
                Self::ensure_media_task_not_cancelled(&cancellation)?;
                let output_path =
                    cache.media_task_output_local_path(&options, &output_file_id, format)?;
                if let Some(parent) = output_path.parent() {
                    std::fs::create_dir_all(parent).map_err(|error| {
                        SdkError::file_operation(format!(
                            "failed to create thumbnail output directory: {error}"
                        ))
                    })?;
                }
                let mut pending = PendingMediaFile::new(&output_path);
                let publish = (|| {
                    std::fs::write(pending.path(), &encoded).map_err(|error| {
                        SdkError::file_operation(format!(
                            "failed to write temporary thumbnail: {error}"
                        ))
                    })?;
                    Self::ensure_media_task_not_cancelled(&cancellation)?;
                    pending.publish(&output_path)
                })();
                if publish.is_err() {
                    pending.discard_on_worker();
                }
                publish?;

                let mime_type = if format == "jpg" {
                    "image/jpeg"
                } else {
                    "image/png"
                };
                let now = chrono::Utc::now().timestamp();
                let local_path = output_path.to_string_lossy().into_owned();
                let record = MediaFileCacheRecord {
                    file_id: output_file_id.clone(),
                    server_file_id: None,
                    bucket: source_entry
                        .as_ref()
                        .map(|entry| entry.bucket.clone())
                        .unwrap_or_else(|| DEFAULT_HTTP_FILE_BUCKET.to_string()),
                    domain: "derived_media".to_string(),
                    scene_key: Some(format!("thumbnail:{}:{}:q{}", source_key, format, quality)),
                    mime_type: Some(mime_type.to_owned()),
                    md5: Some(format!("{:x}", md5::compute(&encoded))),
                    encrypt_type: source_entry
                        .as_ref()
                        .map(|entry| entry.encrypt_type)
                        .unwrap_or(0),
                    encryption_key: source_entry
                        .as_ref()
                        .and_then(|entry| entry.encryption_key.clone()),
                    content_type: source_entry.as_ref().and_then(|entry| entry.content_type),
                    file_size: encoded.len() as i64,
                    local_path: local_path.clone(),
                    status: "completed".to_string(),
                    source: "derived_media_thumbnail".to_string(),
                    created_at: now,
                    updated_at: now,
                    last_accessed_at: now,
                    ..MediaFileCacheRecord::default()
                };
                cache.upsert_disk_cache_index_sync(&record)?;
                let result_json = serde_json::json!({
                    "engine": "ffmpeg-linked",
                    "op": op,
                    "format": format,
                    "quality": quality,
                    "mime_type": mime_type,
                    "output": {
                        "local_path": local_path,
                        "width": width,
                        "height": height,
                        "size_bytes": encoded.len(),
                    }
                })
                .to_string();
                Ok(MediaThumbnailOutput {
                    file_id: output_file_id,
                    local_path,
                    result_json,
                })
            })
            .await
        }
    }

    /// Reports the Web/WASM thumbnail engine requirement.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn execute_extract_thumbnail_media_task(
        &self,
        _request: &MediaTaskRequest,
        _cancellation_token: &CancellationToken,
    ) -> SdkResult<MediaThumbnailOutput> {
        Err(SdkError::file_operation(
            "Web/WASM thumbnail extraction requires FileManager.register_media_engine in the wasm binding",
        ))
    }

    /// Probes the media source and its stream metadata on a native worker.
    pub(super) async fn execute_probe_media_task(
        &self,
        request: &MediaTaskRequest,
    ) -> SdkResult<String> {
        #[cfg(not(all(feature = "ffmpeg-linked", not(target_arch = "wasm32"))))]
        {
            let _ = request;
            Err(SdkError::file_operation(crate::media::unsupported_message()))
        }
        #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
        {
            let (source_path, source_description) = if let Some(file_id) = request.input_file_id() {
                let entry = self.get_disk_cache_entry(&file_id).await?.ok_or_else(|| {
                    SdkError::not_found(format!("source file not found in cache: {file_id}"))
                })?;
                (PathBuf::from(entry.local_path), "source cache file")
            } else if let Some(local_path) = request.input_local_path() {
                (PathBuf::from(local_path), "source local media file")
            } else {
                return Err(SdkError::invalid_input(
                    "probe requires input.kind=cached_file with input.file_id or input.kind=local_file with input.local_path",
                ));
            };
            Self::run_native_media(move || {
                if !source_path.exists() {
                    return Err(SdkError::not_found(format!(
                        "{source_description} missing: {}",
                        source_path.display()
                    )));
                }
                crate::media::ffmpeg::probe_media_file_json(&source_path)
            })
            .await
        }
    }

    /// Executes media composition task.
    pub(super) async fn execute_media_composition_task(
        &self,
        request: &MediaTaskRequest,
        progress_listener: Option<&dyn ProgressCallback>,
        cancellation_token: &CancellationToken,
    ) -> SdkResult<(String, String, String)> {
        Self::ensure_media_task_not_cancelled(cancellation_token)?;
        let summary = crate::media::composition::validate_request(request)?;
        if matches!(
            summary.engine_policy,
            crate::media::composition::CompositionEnginePolicy::ForcePlatformNative
        ) {
            return self
                .execute_platform_native_media_composition(request, &summary)
                .await;
        }
        if let Some(single_video) = summary.single_video.as_ref() {
            return self
                .execute_single_video_media_composition(
                    request,
                    &summary,
                    single_video,
                    progress_listener,
                    cancellation_token,
                )
                .await;
        }
        if let Some(video_with_audio) = summary.video_with_audio.as_ref() {
            return self
                .execute_video_with_audio_media_composition(
                    request,
                    &summary,
                    video_with_audio,
                    progress_listener,
                    cancellation_token,
                )
                .await;
        }
        if let Some(video_with_audio_mix) = summary.video_with_audio_mix.as_ref() {
            return self
                .execute_video_with_audio_mix_media_composition(
                    request,
                    &summary,
                    video_with_audio_mix,
                    progress_listener,
                    cancellation_token,
                )
                .await;
        }
        if let Some(video_with_image_overlay) = summary.video_with_image_overlay.as_ref() {
            return self
                .execute_video_with_image_overlay_media_composition(
                    request,
                    &summary,
                    video_with_image_overlay,
                    progress_listener,
                    cancellation_token,
                )
                .await;
        }
        if let Some(video_with_webm_overlay) = summary.video_with_webm_overlay.as_ref() {
            return self
                .execute_video_with_webm_overlay_media_composition(
                    request,
                    &summary,
                    video_with_webm_overlay,
                    progress_listener,
                    cancellation_token,
                )
                .await;
        }
        if let Some(video_with_tgs_overlay) = summary.video_with_tgs_overlay.as_ref() {
            return self
                .execute_video_with_tgs_overlay_media_composition(
                    request,
                    &summary,
                    video_with_tgs_overlay,
                    progress_listener,
                    cancellation_token,
                )
                .await;
        }
        if let Some(video_with_overlays) = summary.video_with_overlays.as_ref() {
            return self
                .execute_video_with_overlays_media_composition(
                    request,
                    &summary,
                    video_with_overlays,
                    progress_listener,
                    cancellation_token,
                )
                .await;
        }

        let output_filename =
            Self::generate_media_composition_output_filename(&summary.output_extension)?;
        #[cfg(not(target_arch = "wasm32"))]
        let output_path = self.media_composition_output_local_path(
            summary.output_local_path.as_deref(),
            &output_filename,
            &summary.output_extension,
        )?;
        #[cfg(not(target_arch = "wasm32"))]
        let output_path_string = output_path.to_string_lossy().to_string();
        #[cfg(target_arch = "wasm32")]
        let output_path_string = format!("memory://media-output/{output_filename}");

        let output_file_id = format!(
            "composition_export_{}_{}",
            crate::media::now_ms(),
            uuid::Uuid::new_v4()
        );
        let result_json = serde_json::json!({
            "schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
            "status": "failed",
            "error": "UnsupportedMediaCompositionEngine: media composition execution is not implemented yet; schema validation and task wiring are available",
            "engine_policy": summary.engine_policy.as_str(),
            "output": {
                "file_id": output_file_id,
                "local_path": output_path_string,
                "container": summary.output_container,
            },
            "source_file_ids": summary.source_file_ids,
        })
        .to_string();
        Err(SdkError::file_operation(result_json))
    }

    /// Executes platform native media composition.
    pub(super) async fn execute_platform_native_media_composition(
        &self,
        request: &MediaTaskRequest,
        summary: &crate::media::composition::CompositionRequestSummary,
    ) -> SdkResult<(String, String, String)> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = request;
            let _ = summary;
            Err(SdkError::file_operation(
                "UnsupportedMediaCompositionEngine: PlatformMediaCompositionProcessor is native-only",
            ))
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let processor = self
                .platform_media_composition_processor
                .read()
                .await
                .clone()
                .ok_or_else(|| {
                    SdkError::file_operation(
                        "UnsupportedMediaCompositionEngine: platform_media_composition_processor_not_registered",
                    )
                })?;
            let output_filename =
                Self::generate_media_composition_output_filename(&summary.output_extension)?;
            let output_path = self.media_composition_output_local_path(
                summary.output_local_path.as_deref(),
                &output_filename,
                &summary.output_extension,
            )?;
            if let Some(parent) = output_path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    SdkError::file_operation(format!(
                        "failed to create media composition output directory: {e}"
                    ))
                })?;
            }
            let request_json = self
                .platform_media_composition_request_json(request)
                .await?;
            let result = async {
                let result = processor
                    .compose_media(PlatformMediaCompositionRequest {
                        task_id: format!("composition:{}", uuid::Uuid::new_v4()),
                        request_json,
                        output_local_path: output_path.to_string_lossy().to_string(),
                    })
                    .await?;
                if !Path::new(&result.output_local_path).is_file() {
                    return Err(SdkError::file_operation(format!(
                        "platform composition output missing: {}",
                        result.output_local_path
                    )));
                }
                let output_file_id = self
                    .import_local_media_file(
                        &result.output_local_path,
                        Some(&format!(
                            "composition_platform_{}",
                            Self::stable_u64_hash(
                                result
                                    .result_json
                                    .as_deref()
                                    .unwrap_or(&result.output_local_path)
                            )
                        )),
                    )
                    .await?;
                let imported = self.get_disk_cache_entry(&output_file_id).await?.ok_or_else(|| {
                    SdkError::file_operation(format!(
                        "platform composition output was not imported: {}",
                        output_file_id
                    ))
                })?;
                let result_json = serde_json::json!({
                    "schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                    "composition_schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                    "media_kind": "composition_export",
                    "engine": {
                        "name": result.engine,
                        "fallback_used": false,
                    },
                    "engine_policy": summary.engine_policy.as_str(),
                    "orientation_policy": "bake",
                    "source_file_ids": summary.source_file_ids,
                    "output": {
                        "file_id": output_file_id,
                        "local_path": imported.local_path,
                        "container": summary.output_container,
                        "mime_type": result.mime_type.unwrap_or_else(|| "video/mp4".to_string()),
                    },
                    "platform": result.result_json,
                })
                .to_string();
                Ok((output_file_id, imported.local_path, result_json))
            }
            .await;
            if result.is_err() {
                Self::remove_media_composition_partial_output(&output_path);
            }
            result
        }
    }

    /// Returns the platform media composition request json.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) async fn platform_media_composition_request_json(
        &self,
        request: &MediaTaskRequest,
    ) -> SdkResult<String> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = request;
            return Err(SdkError::file_operation(
                "PlatformMediaCompositionProcessor is not available on Web/WASM; register a WASM media engine and use Auto or ForceSdkFfmpeg policy",
            ));
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut value = serde_json::to_value(request).map_err(|e| {
                SdkError::serialization(format!("serialize platform composition request: {e}"))
            })?;
            let tracks = value
                .get_mut("timeline")
                .and_then(|timeline| timeline.get_mut("tracks"))
                .and_then(|tracks| tracks.as_array_mut())
                .ok_or_else(|| {
                    SdkError::invalid_input(
                        "InvalidTimeline: platform composition requires timeline.tracks",
                    )
                })?;
            for (index, track) in tracks.iter_mut().enumerate() {
                let source = track
                    .get_mut("source")
                    .and_then(|source| source.as_object_mut())
                    .ok_or_else(|| {
                        SdkError::invalid_input(format!(
                            "InvalidTimeline: timeline.tracks[{index}].source is required"
                        ))
                    })?;
                let source_kind = source
                    .get("kind")
                    .and_then(|value| value.as_str())
                    .unwrap_or("cached_file");
                if source_kind != "cached_file" {
                    continue;
                }
                let file_id = source
                    .get("file_id")
                    .and_then(|value| value.as_str())
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        SdkError::invalid_input(format!(
                            "InvalidTimeline: timeline.tracks[{index}].source.file_id is required"
                        ))
                    })?;
                let record = self.get_disk_cache_entry(file_id).await?.ok_or_else(|| {
                    SdkError::not_found(format!(
                        "CachedFileNotFound: platform composition source file_id={file_id}"
                    ))
                })?;
                if !Path::new(&record.local_path).is_file() {
                    return Err(SdkError::not_found(format!(
                    "CachedFileNotFound: platform composition source local file missing for file_id={file_id}: {}",
                    record.local_path
                )));
                }
                source.insert(
                    "local_path".to_string(),
                    serde_json::Value::String(record.local_path),
                );
                if let Some(mime_type) = record.mime_type {
                    source.insert(
                        "mime_type".to_string(),
                        serde_json::Value::String(mime_type),
                    );
                }
                source.insert(
                    "size_bytes".to_string(),
                    serde_json::Value::Number(serde_json::Number::from(record.file_size)),
                );
            }
            serde_json::to_string(&value).map_err(|e| {
                SdkError::serialization(format!(
                    "serialize platform composition enriched request: {e}"
                ))
            })
        }
    }

    /// Executes single video media composition.
    pub(super) async fn execute_single_video_media_composition(
        &self,
        _request: &MediaTaskRequest,
        summary: &crate::media::composition::CompositionRequestSummary,
        single_video: &crate::media::composition::CompositionSingleVideo,
        progress_listener: Option<&dyn ProgressCallback>,
        cancellation_token: &CancellationToken,
    ) -> SdkResult<(String, String, String)> {
        #[cfg(not(all(feature = "ffmpeg-linked", not(target_arch = "wasm32"))))]
        {
            let _ = summary;
            let _ = single_video;
            let _ = progress_listener;
            let _ = cancellation_token;
            Err(SdkError::file_operation(
                "UnsupportedMediaCompositionEngine: single-video composition requires ffmpeg-linked or a registered PlatformMediaCompositionProcessor",
            ))
        }
        #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
        {
            Self::ensure_media_task_not_cancelled(cancellation_token)?;
            let output_filename =
                Self::generate_media_composition_output_filename(&summary.output_extension)?;
            let output_path = self.media_composition_output_local_path(
                summary.output_local_path.as_deref(),
                &output_filename,
                &summary.output_extension,
            )?;
            let mut partial_output_guard = MediaCompositionPartialOutputGuard::new(&output_path);
            let mut options = serde_json::json!({
                "container": summary.output_container,
                "video_codec": "h264",
                "audio_codec": if summary.audio_codec == "aac" { "none" } else { summary.audio_codec.as_str() },
                "start_ms": single_video.source_start_ms,
                "duration_ms": single_video.duration_ms.unwrap_or(summary.duration_ms),
                "output_local_path": output_path,
            });
            if let Some(preset) = summary.resolution_preset.as_deref() {
                options["resolution_preset"] = serde_json::json!(preset);
            }
            if let Some(fps) = summary.fps {
                options["fps"] = serde_json::json!(fps);
            }
            if let Some(quality) = summary.quality.as_deref() {
                options["quality"] = serde_json::json!(quality);
            }

            let transcode_request = MediaTaskRequest {
                op: "transcode".to_string(),
                input: Some(crate::media::MediaTaskInput {
                    kind: "cached_file".to_string(),
                    file_id: Some(single_video.file_id.clone()),
                    local_path: None,
                }),
                engine_policy: None,
                output: serde_json::Value::Null,
                timeline: serde_json::Value::Null,
                options,
            };
            let (output_file_id, output_path, transcode_result_json) = self
                .execute_video_editor_media_task(
                    &transcode_request,
                    progress_listener,
                    Some(cancellation_token),
                )
                .await?;
            Self::ensure_media_task_not_cancelled(cancellation_token)?;
            let transcode_result: serde_json::Value = serde_json::from_str(&transcode_result_json)
                .map_err(|e| {
                    SdkError::file_operation(format!("parse single-video composition result: {e}"))
                })?;
            let source_rotation_degrees = Self::composition_source_rotation_degrees_json(
                &single_video.file_id,
                &transcode_result,
            );
            let video_orientation = Self::composition_video_orientation_json(single_video);
            let output_size_bytes = std::fs::metadata(&output_path)
                .map(|metadata| metadata.len() as i64)
                .unwrap_or(0);
            let output_json = Self::composition_output_json(
                &output_file_id,
                &output_path,
                summary,
                single_video.duration_ms.unwrap_or(summary.duration_ms),
                &transcode_result,
                output_size_bytes,
            );
            if let Some(mut record) = self.get_disk_cache_entry(&output_file_id).await? {
                record.source = "composition_export".to_string();
                record.domain = "derived_media".to_string();
                record.scene_key = Some(format!("media_composition:{}", single_video.file_id));
                record.source_file_id = Some(single_video.file_id.clone());
                record.media_metadata_json = Some(
                    serde_json::json!({
                        "media_kind": "composition_export",
                        "composition_schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                        "orientation_policy": "bake",
                        "audio": {
                            "policy": summary.audio_mix_policy.as_str(),
                            "audio_codec": summary.audio_codec,
                        },
                        "video_orientation": video_orientation,
                        "source_file_ids": summary.source_file_ids,
                        "source_rotation_degrees": source_rotation_degrees,
                        "transcode": transcode_result,
                    })
                    .to_string(),
                );
                self.upsert_disk_cache_index(&record).await?;
            }
            let result_json = serde_json::json!({
                "schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                "composition_schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                "media_kind": "composition_export",
                "engine": {
                    "name": "ffmpeg-linked",
                    "fallback_used": false,
                },
                "engine_policy": summary.engine_policy.as_str(),
                "orientation_policy": "bake",
                "source_file_ids": summary.source_file_ids,
                "source_rotation_degrees": source_rotation_degrees,
                "single_video": {
                    "file_id": single_video.file_id,
                    "start_ms": single_video.start_ms,
                    "source_start_ms": single_video.source_start_ms,
                    "duration_ms": single_video.duration_ms.unwrap_or(summary.duration_ms),
                    "orientation": video_orientation,
                },
                "audio": {
                    "policy": summary.audio_mix_policy.as_str(),
                    "audio_codec": summary.audio_codec,
                },
                "output": output_json,
                "transcode": transcode_result,
            })
            .to_string();
            partial_output_guard.keep();
            Ok((output_file_id, output_path, result_json))
        }
    }

    /// Executes video with audio media composition.
    pub(super) async fn execute_video_with_audio_media_composition(
        &self,
        _request: &MediaTaskRequest,
        summary: &crate::media::composition::CompositionRequestSummary,
        composition: &crate::media::composition::CompositionVideoWithAudio,
        progress_listener: Option<&dyn ProgressCallback>,
        cancellation_token: &CancellationToken,
    ) -> SdkResult<(String, String, String)> {
        #[cfg(not(all(feature = "ffmpeg-linked", not(target_arch = "wasm32"))))]
        {
            let _ = summary;
            let _ = composition;
            let _ = progress_listener;
            let _ = cancellation_token;
            Err(SdkError::file_operation(
                "UnsupportedMediaCompositionEngine: video+audio composition requires ffmpeg-linked",
            ))
        }
        #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
        {
            Self::ensure_media_task_not_cancelled(cancellation_token)?;
            let output_filename =
                Self::generate_media_composition_output_filename(&summary.output_extension)?;
            let output_path = self.media_composition_output_local_path(
                summary.output_local_path.as_deref(),
                &output_filename,
                &summary.output_extension,
            )?;
            let mut partial_output_guard = MediaCompositionPartialOutputGuard::new(&output_path);
            let temp_dir = output_path
                .parent()
                .map(|parent| parent.join(".mp-media-composition-tmp"))
                .unwrap_or_else(|| self.disk_cache_dir.join(".mp-media-composition-tmp"));
            std::fs::create_dir_all(&temp_dir).map_err(|e| {
                SdkError::file_operation(format!(
                    "failed to create media composition temp directory: {e}"
                ))
            })?;
            let temp_stem = output_filename.trim_end_matches(".mp4");
            let temp_video_path = temp_dir.join(format!("{temp_stem}.video.mp4"));
            let temp_audio_path = temp_dir.join(format!("{temp_stem}.audio.mp4"));

            let result = async {
                let video_request = MediaTaskRequest {
                    op: "transcode".to_string(),
                    input: Some(crate::media::MediaTaskInput {
                        kind: "cached_file".to_string(),
                        file_id: Some(composition.video.file_id.clone()),
                        local_path: None,
                    }),
                    engine_policy: None,
                    output: serde_json::Value::Null,
                    timeline: serde_json::Value::Null,
                    options: serde_json::Value::Null,
                };
                let (video_source_path, _, _) = self.resolve_media_task_source(&video_request).await?;
                Self::ensure_media_task_not_cancelled(cancellation_token)?;
                let mut video_options = serde_json::json!({
                    "container": summary.output_container,
                    "video_codec": "h264",
                    "audio_codec": "none",
                    "start_ms": composition.video.source_start_ms,
                    "duration_ms": composition.video.duration_ms.unwrap_or(summary.duration_ms),
                    "output_local_path": temp_video_path,
                });
                if let Some(preset) = summary.resolution_preset.as_deref() {
                    video_options["resolution_preset"] = serde_json::json!(preset);
                }
                if let Some(fps) = summary.fps {
                    video_options["fps"] = serde_json::json!(fps);
                }
                if let Some(quality) = summary.quality.as_deref() {
                    video_options["quality"] = serde_json::json!(quality);
                }
                let video_result_json = crate::media::ffmpeg::run_video_editor_task_with_progress(
                    "transcode",
                    &video_source_path,
                    &temp_video_path,
                    &video_options,
                    progress_listener,
                    Some(cancellation_token),
                )?;
                Self::ensure_media_task_not_cancelled(cancellation_token)?;

                let audio_request = MediaTaskRequest {
                    op: "transcode".to_string(),
                    input: Some(crate::media::MediaTaskInput {
                        kind: "cached_file".to_string(),
                        file_id: Some(composition.audio.file_id.clone()),
                        local_path: None,
                    }),
                    engine_policy: None,
                    output: serde_json::Value::Null,
                    timeline: serde_json::Value::Null,
                    options: serde_json::Value::Null,
                };
                let (audio_source_path, _, _) = self.resolve_media_task_source(&audio_request).await?;
                Self::ensure_media_task_not_cancelled(cancellation_token)?;
                let mut audio_options = serde_json::json!({
                    "container": "mp4",
                    "video_codec": "none",
                    "audio_codec": "aac",
                    "start_ms": composition.audio.source_start_ms,
                    "duration_ms": composition.audio.duration_ms.unwrap_or(summary.duration_ms),
                    "output_local_path": temp_audio_path,
                    "volume": composition.audio.volume,
                    "fade_in_ms": composition.audio.fade_in_ms,
                    "fade_out_ms": composition.audio.fade_out_ms,
                });
                if let Some(audio_bitrate) = _request
                    .output
                    .get("audio_bitrate")
                    .and_then(|value| value.as_i64())
                {
                    audio_options["audio_bitrate"] = serde_json::json!(audio_bitrate);
                }
                let audio_result_json = crate::media::ffmpeg::run_video_editor_task_with_progress(
                    "transcode",
                    &audio_source_path,
                    &temp_audio_path,
                    &audio_options,
                    progress_listener,
                    Some(cancellation_token),
                )?;
                Self::ensure_media_task_not_cancelled(cancellation_token)?;

                let mux_result_json = crate::media::ffmpeg::mux_video_with_audio_mp4(
                    &temp_video_path,
                    &temp_audio_path,
                    &output_path,
                )?;
                Self::ensure_media_task_not_cancelled(cancellation_token)?;
                let video_result: serde_json::Value =
                    serde_json::from_str(&video_result_json).unwrap_or(serde_json::Value::Null);
                let audio_result: serde_json::Value =
                    serde_json::from_str(&audio_result_json).unwrap_or(serde_json::Value::Null);
                let mux_result: serde_json::Value =
                    serde_json::from_str(&mux_result_json).unwrap_or(serde_json::Value::Null);
                let source_rotation_degrees = Self::composition_source_rotation_degrees_json(
                    &composition.video.file_id,
                    &video_result,
                );
                let video_orientation = Self::composition_video_orientation_json(&composition.video);
                let encoded = std::fs::read(&output_path).map_err(|e| {
                    SdkError::file_operation(format!(
                        "failed to read video+audio composition output: {e}"
                    ))
                })?;
                let output_file_id = format!(
                    "composition_video_audio_{}",
                    Self::stable_u64_hash(&format!(
                        "{}:{}:{}:{}",
                        composition.video.file_id,
                        composition.audio.file_id,
                        output_path.to_string_lossy(),
                        format!("{:x}", md5::compute(&encoded))
                    ))
                );
                let now = chrono::Utc::now().timestamp();
                let media_metadata_json = serde_json::json!({
                    "media_kind": "composition_export",
                    "composition_schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                    "orientation_policy": "bake",
                    "video_orientation": video_orientation,
                    "source_file_ids": summary.source_file_ids,
                    "source_rotation_degrees": source_rotation_degrees,
                    "video": video_result,
                    "audio": audio_result,
                    "mux": mux_result,
                })
                .to_string();
                let record = MediaFileCacheRecord {
                    file_id: output_file_id.clone(),
                    server_file_id: None,
                    bucket: DEFAULT_HTTP_FILE_BUCKET.to_string(),
                    domain: "derived_media".to_string(),
                    scene_key: Some(format!(
                        "media_composition:{}:{}",
                        composition.video.file_id, composition.audio.file_id
                    )),
                    mime_type: Some("video/mp4".to_string()),
                    md5: Some(format!("{:x}", md5::compute(&encoded))),
                    encrypt_type: 0,
                    encryption_key: None,
                    content_type: None,
                    file_size: encoded.len() as i64,
                    local_path: output_path.to_string_lossy().to_string(),
                    status: "completed".to_string(),
                    source: "composition_export".to_string(),
                    created_at: now,
                    updated_at: now,
                    last_accessed_at: now,
                    source_file_id: Some(composition.video.file_id.clone()),
                    media_metadata_json: Some(media_metadata_json),
                    ..MediaFileCacheRecord::default()
                };
                self.upsert_disk_cache_index(&record).await?;
                let output_json = Self::composition_output_json(
                    &output_file_id,
                    &record.local_path,
                    summary,
                    composition.video.duration_ms.unwrap_or(summary.duration_ms),
                    &video_result,
                    record.file_size,
                );
                let result_json = serde_json::json!({
                    "schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                    "composition_schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                    "media_kind": "composition_export",
                    "engine": {
                        "name": "ffmpeg-linked",
                        "fallback_used": false,
                    },
                    "engine_policy": summary.engine_policy.as_str(),
                    "orientation_policy": "bake",
                    "source_file_ids": summary.source_file_ids,
                    "source_rotation_degrees": source_rotation_degrees,
                    "video": {
                        "file_id": composition.video.file_id,
                        "start_ms": composition.video.start_ms,
                        "source_start_ms": composition.video.source_start_ms,
                        "duration_ms": composition.video.duration_ms.unwrap_or(summary.duration_ms),
                        "orientation": video_orientation,
                    },
                    "audio": {
                        "file_id": composition.audio.file_id,
                        "start_ms": composition.audio.start_ms,
                        "source_start_ms": composition.audio.source_start_ms,
                        "duration_ms": composition.audio.duration_ms.unwrap_or(summary.duration_ms),
                        "audio_codec": "aac",
                        "volume": composition.audio.volume,
                        "fade_in_ms": composition.audio.fade_in_ms,
                        "fade_out_ms": composition.audio.fade_out_ms,
                    },
                    "output": output_json,
                    "steps": {
                        "video": video_result,
                        "audio": audio_result,
                        "mux": mux_result,
                    },
                })
                .to_string();
                Ok((output_file_id, record.local_path, result_json))
            }
            .await;

            let _ = std::fs::remove_file(&temp_video_path);
            let _ = std::fs::remove_file(&temp_audio_path);
            if result.is_ok() {
                partial_output_guard.keep();
            }
            result
        }
    }

    /// Executes video with audio mix media composition.
    pub(super) async fn execute_video_with_audio_mix_media_composition(
        &self,
        request: &MediaTaskRequest,
        summary: &crate::media::composition::CompositionRequestSummary,
        composition: &crate::media::composition::CompositionVideoWithAudioMix,
        progress_listener: Option<&dyn ProgressCallback>,
        cancellation_token: &CancellationToken,
    ) -> SdkResult<(String, String, String)> {
        match composition.policy {
            crate::media::composition::CompositionAudioMixPolicy::None
            | crate::media::composition::CompositionAudioMixPolicy::KeepOriginal => {
                self.execute_single_video_media_composition(
                    request,
                    summary,
                    &composition.video,
                    progress_listener,
                    cancellation_token,
                )
                .await
            }
            crate::media::composition::CompositionAudioMixPolicy::Replace
                if composition.audio_tracks.len() == 1 =>
            {
                let single_audio = crate::media::composition::CompositionVideoWithAudio {
                    video: composition.video.clone(),
                    audio: composition.audio_tracks[0].clone(),
                };
                self.execute_video_with_audio_media_composition(
                    request,
                    summary,
                    &single_audio,
                    progress_listener,
                    cancellation_token,
                )
                .await
            }
            crate::media::composition::CompositionAudioMixPolicy::Replace => {
                Err(SdkError::file_operation(format!(
                    "UnsupportedMediaCompositionEngine: audio_mix_policy=replace requires exactly one external audio track, got {}",
                    composition.audio_tracks.len()
                )))
            }
            crate::media::composition::CompositionAudioMixPolicy::Mix => {
                self.execute_video_with_multi_audio_mix_media_composition(
                    request,
                    summary,
                    composition,
                    progress_listener,
                    cancellation_token,
                )
                .await
            }
        }
    }

    /// Executes video with multi audio mix media composition.
    pub(super) async fn execute_video_with_multi_audio_mix_media_composition(
        &self,
        request: &MediaTaskRequest,
        summary: &crate::media::composition::CompositionRequestSummary,
        composition: &crate::media::composition::CompositionVideoWithAudioMix,
        progress_listener: Option<&dyn ProgressCallback>,
        cancellation_token: &CancellationToken,
    ) -> SdkResult<(String, String, String)> {
        #[cfg(not(all(feature = "ffmpeg-linked", not(target_arch = "wasm32"))))]
        {
            let _ = request;
            let _ = summary;
            let _ = composition;
            let _ = progress_listener;
            let _ = cancellation_token;
            Err(SdkError::file_operation(
                "UnsupportedMediaCompositionEngine: audio_mix_policy=mix requires ffmpeg-linked",
            ))
        }
        #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
        {
            if composition.audio_tracks.is_empty() {
                return Err(SdkError::invalid_input(
                    "InvalidTimeline: audio_mix_policy=mix requires at least one audio track",
                ));
            }
            Self::ensure_media_task_not_cancelled(cancellation_token)?;
            let output_filename =
                Self::generate_media_composition_output_filename(&summary.output_extension)?;
            let output_path = self.media_composition_output_local_path(
                summary.output_local_path.as_deref(),
                &output_filename,
                &summary.output_extension,
            )?;
            let mut partial_output_guard = MediaCompositionPartialOutputGuard::new(&output_path);
            let temp_dir = output_path
                .parent()
                .map(|parent| parent.join(".mp-media-composition-tmp"))
                .unwrap_or_else(|| self.disk_cache_dir.join(".mp-media-composition-tmp"));
            std::fs::create_dir_all(&temp_dir).map_err(|e| {
                SdkError::file_operation(format!(
                    "failed to create media composition temp directory: {e}"
                ))
            })?;
            let temp_stem = output_filename.trim_end_matches(".mp4");
            let temp_video_path = temp_dir.join(format!("{temp_stem}.video.mp4"));
            let mixed_wav_path = temp_dir.join(format!("{temp_stem}.mixed.wav"));
            let mixed_aac_path = temp_dir.join(format!("{temp_stem}.mixed-audio.mp4"));

            let result = async {
                let video_request = MediaTaskRequest {
                    op: "transcode".to_string(),
                    input: Some(crate::media::MediaTaskInput {
                        kind: "cached_file".to_string(),
                        file_id: Some(composition.video.file_id.clone()),
                        local_path: None,
                    }),
                    engine_policy: None,
                    output: serde_json::Value::Null,
                    timeline: serde_json::Value::Null,
                    options: serde_json::Value::Null,
                };
                let (video_source_path, _, _) = self.resolve_media_task_source(&video_request).await?;
                let mut video_options =
                    Self::composition_video_options_json(summary, &composition.video, &temp_video_path);
                video_options["audio_codec"] = serde_json::json!("none");
                let video_result_json = crate::media::ffmpeg::run_video_editor_task_with_progress(
                    "transcode",
                    &video_source_path,
                    &temp_video_path,
                    &video_options,
                    progress_listener,
                    Some(cancellation_token),
                )?;
                Self::ensure_media_task_not_cancelled(cancellation_token)?;

                let mut decoded_tracks = Vec::new();
                let mut audio_step_results = Vec::new();
                for (index, audio_track) in composition.audio_tracks.iter().enumerate() {
                    Self::ensure_media_task_not_cancelled(cancellation_token)?;
                    let audio_request = MediaTaskRequest {
                        op: "transcode".to_string(),
                        input: Some(crate::media::MediaTaskInput {
                            kind: "cached_file".to_string(),
                            file_id: Some(audio_track.file_id.clone()),
                            local_path: None,
                        }),
                        engine_policy: None,
                        output: serde_json::Value::Null,
                        timeline: serde_json::Value::Null,
                        options: serde_json::Value::Null,
                    };
                    let (audio_source_path, _, _) = self.resolve_media_task_source(&audio_request).await?;
                    let decoded_wav_path =
                        temp_dir.join(format!("{temp_stem}.audio-track-{index}.wav"));
                    let audio_options = serde_json::json!({
                        "container": "wav",
                        "video_codec": "none",
                        "audio_codec": "pcm_s16le",
                        "start_ms": audio_track.source_start_ms,
                        "duration_ms": audio_track.duration_ms.unwrap_or(summary.duration_ms),
                        "output_local_path": decoded_wav_path,
                    });
                    let audio_result_json =
                        crate::media::ffmpeg::run_video_editor_task_with_progress(
                            "transcode",
                            &audio_source_path,
                            &decoded_wav_path,
                            &audio_options,
                            progress_listener,
                            Some(cancellation_token),
                        )?;
                    audio_step_results.push(
                        serde_json::from_str::<serde_json::Value>(&audio_result_json)
                            .unwrap_or(serde_json::Value::Null),
                    );
                    decoded_tracks.push((audio_track.clone(), decoded_wav_path));
                }

                let audio_mix_result = Self::mix_composition_audio_tracks_to_wav(
                    &decoded_tracks,
                    &mixed_wav_path,
                    summary.duration_ms,
                    cancellation_token,
                )?;
                let mut encode_options = serde_json::json!({
                    "container": "mp4",
                    "video_codec": "none",
                    "audio_codec": "aac",
                    "start_ms": 0,
                    "duration_ms": summary.duration_ms,
                    "output_local_path": mixed_aac_path,
                });
                if let Some(audio_bitrate) = request
                    .output
                    .get("audio_bitrate")
                    .and_then(|value| value.as_i64())
                {
                    encode_options["audio_bitrate"] = serde_json::json!(audio_bitrate);
                }
                let audio_encode_result_json =
                    crate::media::ffmpeg::run_video_editor_task_with_progress(
                        "transcode",
                        &mixed_wav_path,
                        &mixed_aac_path,
                        &encode_options,
                        progress_listener,
                        Some(cancellation_token),
                    )?;
                Self::ensure_media_task_not_cancelled(cancellation_token)?;

                let mux_result_json = crate::media::ffmpeg::mux_video_with_audio_mp4(
                    &temp_video_path,
                    &mixed_aac_path,
                    &output_path,
                )?;
                Self::ensure_media_task_not_cancelled(cancellation_token)?;

                let video_result: serde_json::Value =
                    serde_json::from_str(&video_result_json).unwrap_or(serde_json::Value::Null);
                let audio_encode_result: serde_json::Value =
                    serde_json::from_str(&audio_encode_result_json)
                        .unwrap_or(serde_json::Value::Null);
                let mux_result: serde_json::Value =
                    serde_json::from_str(&mux_result_json).unwrap_or(serde_json::Value::Null);
                let source_rotation_degrees = Self::composition_source_rotation_degrees_json(
                    &composition.video.file_id,
                    &video_result,
                );
                let video_orientation =
                    Self::composition_video_orientation_json(&composition.video);
                let encoded = std::fs::read(&output_path).map_err(|e| {
                    SdkError::file_operation(format!(
                        "failed to read video+multi-audio composition output: {e}"
                    ))
                })?;
                let audio_ids = composition
                    .audio_tracks
                    .iter()
                    .map(|track| track.file_id.as_str())
                    .collect::<Vec<_>>()
                    .join(":");
                let output_file_id = format!(
                    "composition_video_audio_mix_{}",
                    Self::stable_u64_hash(&format!(
                        "{}:{}:{}:{}",
                        composition.video.file_id,
                        audio_ids,
                        output_path.to_string_lossy(),
                        format!("{:x}", md5::compute(&encoded))
                    ))
                );
                let now = chrono::Utc::now().timestamp();
                let audio_tracks_json = Self::composition_audio_tracks_json(&composition.audio_tracks);
                let media_metadata_json = serde_json::json!({
                    "media_kind": "composition_export",
                    "composition_schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                    "orientation_policy": "bake",
                    "video_orientation": video_orientation,
                    "source_file_ids": summary.source_file_ids,
                    "source_rotation_degrees": source_rotation_degrees,
                    "audio": {
                        "policy": composition.policy.as_str(),
                        "tracks": audio_tracks_json,
                        "mix": audio_mix_result,
                        "encode": audio_encode_result,
                    },
                    "video": video_result,
                    "mux": mux_result,
                })
                .to_string();
                let record = MediaFileCacheRecord {
                    file_id: output_file_id.clone(),
                    server_file_id: None,
                    bucket: DEFAULT_HTTP_FILE_BUCKET.to_string(),
                    domain: "derived_media".to_string(),
                    scene_key: Some(format!(
                        "media_composition:{}:{}",
                        composition.video.file_id, audio_ids
                    )),
                    mime_type: Some("video/mp4".to_string()),
                    md5: Some(format!("{:x}", md5::compute(&encoded))),
                    encrypt_type: 0,
                    encryption_key: None,
                    content_type: None,
                    file_size: encoded.len() as i64,
                    local_path: output_path.to_string_lossy().to_string(),
                    status: "completed".to_string(),
                    source: "composition_export".to_string(),
                    created_at: now,
                    updated_at: now,
                    last_accessed_at: now,
                    source_file_id: Some(composition.video.file_id.clone()),
                    media_metadata_json: Some(media_metadata_json),
                    ..MediaFileCacheRecord::default()
                };
                self.upsert_disk_cache_index(&record).await?;
                let output_json = Self::composition_output_json(
                    &output_file_id,
                    &record.local_path,
                    summary,
                    composition.video.duration_ms.unwrap_or(summary.duration_ms),
                    &video_result,
                    record.file_size,
                );
                let result_json = serde_json::json!({
                    "schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                    "composition_schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                    "media_kind": "composition_export",
                    "engine": {
                        "name": "ffmpeg-linked",
                        "fallback_used": false,
                    },
                    "engine_policy": summary.engine_policy.as_str(),
                    "orientation_policy": "bake",
                    "source_file_ids": summary.source_file_ids,
                    "source_rotation_degrees": source_rotation_degrees,
                    "video": {
                        "file_id": composition.video.file_id,
                        "start_ms": composition.video.start_ms,
                        "source_start_ms": composition.video.source_start_ms,
                        "duration_ms": composition.video.duration_ms.unwrap_or(summary.duration_ms),
                        "orientation": video_orientation,
                    },
                    "audio": {
                        "policy": composition.policy.as_str(),
                        "audio_codec": "aac",
                        "tracks": audio_tracks_json,
                    },
                    "output": output_json,
                    "steps": {
                        "video": video_result,
                        "audio_decode": audio_step_results,
                        "audio_mix": audio_mix_result,
                        "audio_encode": audio_encode_result,
                        "mux": mux_result,
                    },
                })
                .to_string();
                Ok((output_file_id, record.local_path, result_json))
            }
            .await;

            let _ = std::fs::remove_dir_all(&temp_dir);
            if result.is_ok() {
                partial_output_guard.keep();
            }
            result
        }
    }

    /// Executes video with image overlay media composition.
    pub(super) async fn execute_video_with_image_overlay_media_composition(
        &self,
        _request: &MediaTaskRequest,
        summary: &crate::media::composition::CompositionRequestSummary,
        composition: &crate::media::composition::CompositionVideoWithImageOverlay,
        progress_listener: Option<&dyn ProgressCallback>,
        cancellation_token: &CancellationToken,
    ) -> SdkResult<(String, String, String)> {
        #[cfg(not(all(feature = "ffmpeg-linked", not(target_arch = "wasm32"))))]
        {
            let _ = summary;
            let _ = composition;
            let _ = progress_listener;
            let _ = cancellation_token;
            Err(SdkError::file_operation(
                "UnsupportedMediaCompositionEngine: video+image overlay composition requires ffmpeg-linked",
            ))
        }
        #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
        {
            Self::ensure_media_task_not_cancelled(cancellation_token)?;
            let output_filename =
                Self::generate_media_composition_output_filename(&summary.output_extension)?;
            let output_path = self.media_composition_output_local_path(
                summary.output_local_path.as_deref(),
                &output_filename,
                &summary.output_extension,
            )?;
            let mut partial_output_guard = MediaCompositionPartialOutputGuard::new(&output_path);
            let video_request = MediaTaskRequest {
                op: "transcode".to_string(),
                input: Some(crate::media::MediaTaskInput {
                    kind: "cached_file".to_string(),
                    file_id: Some(composition.video.file_id.clone()),
                    local_path: None,
                }),
                engine_policy: None,
                output: serde_json::Value::Null,
                timeline: serde_json::Value::Null,
                options: serde_json::Value::Null,
            };
            let image_request = MediaTaskRequest {
                op: "probe".to_string(),
                input: Some(crate::media::MediaTaskInput {
                    kind: "cached_file".to_string(),
                    file_id: Some(composition.overlay.file_id.clone()),
                    local_path: None,
                }),
                engine_policy: None,
                output: serde_json::Value::Null,
                timeline: serde_json::Value::Null,
                options: serde_json::Value::Null,
            };
            let (video_source_path, _, _) = self.resolve_media_task_source(&video_request).await?;
            let (overlay_source_path, _, _) =
                self.resolve_media_task_source(&image_request).await?;
            Self::ensure_media_task_not_cancelled(cancellation_token)?;
            let overlay_image = image::open(&overlay_source_path).map_err(|e| {
                SdkError::file_operation(format!(
                    "failed to decode composition image overlay {}: {e}",
                    overlay_source_path.display()
                ))
            })?;
            let overlay_rgba = overlay_image.to_rgba8();
            let overlay = crate::media::ffmpeg::StaticImageOverlay {
                rgba: overlay_rgba.as_raw().clone(),
                width: overlay_rgba.width(),
                height: overlay_rgba.height(),
                center_x: composition.overlay.transform.center_x,
                center_y: composition.overlay.transform.center_y,
                width_ratio: composition.overlay.transform.width,
                height_ratio: composition.overlay.transform.height,
                anchor_x: composition.overlay.transform.anchor_x,
                anchor_y: composition.overlay.transform.anchor_y,
                scale: composition.overlay.transform.scale,
                opacity: composition.overlay.transform.opacity,
                rotation_deg: composition.overlay.transform.rotation_deg,
                keyframes: Self::composition_overlay_keyframes(&composition.overlay),
                frame_duration_ms: Self::composition_frame_duration_ms(summary.fps),
            };
            let mut options = serde_json::json!({
                "container": summary.output_container,
                "video_codec": "h264",
                "audio_codec": "none",
                "start_ms": composition.video.source_start_ms,
                "duration_ms": composition.video.duration_ms.unwrap_or(summary.duration_ms),
                "output_local_path": output_path,
            });
            if let Some(preset) = summary.resolution_preset.as_deref() {
                options["resolution_preset"] = serde_json::json!(preset);
            }
            if let Some(fps) = summary.fps {
                options["fps"] = serde_json::json!(fps);
            }
            if let Some(quality) = summary.quality.as_deref() {
                options["quality"] = serde_json::json!(quality);
            }
            let overlay_result_json =
                crate::media::ffmpeg::export_video_with_static_image_overlay_mp4(
                    &video_source_path,
                    overlay,
                    &output_path,
                    &options,
                    progress_listener,
                    Some(cancellation_token),
                )?;
            Self::ensure_media_task_not_cancelled(cancellation_token)?;
            let overlay_result: serde_json::Value =
                serde_json::from_str(&overlay_result_json).unwrap_or(serde_json::Value::Null);
            let source_rotation_degrees = Self::composition_source_rotation_degrees_json(
                &composition.video.file_id,
                &overlay_result,
            );
            let video_orientation = Self::composition_video_orientation_json(&composition.video);
            let encoded = std::fs::read(&output_path).map_err(|e| {
                SdkError::file_operation(format!(
                    "failed to read video+image overlay composition output: {e}"
                ))
            })?;
            let output_file_id = format!(
                "composition_video_image_{}",
                Self::stable_u64_hash(&format!(
                    "{}:{}:{}:{}",
                    composition.video.file_id,
                    composition.overlay.file_id,
                    output_path.to_string_lossy(),
                    format!("{:x}", md5::compute(&encoded))
                ))
            );
            let now = chrono::Utc::now().timestamp();
            let overlay_transform_json = serde_json::json!({
                "center_x": composition.overlay.transform.center_x,
                "center_y": composition.overlay.transform.center_y,
                "width": composition.overlay.transform.width,
                "height": composition.overlay.transform.height,
                "anchor_x": composition.overlay.transform.anchor_x,
                "anchor_y": composition.overlay.transform.anchor_y,
                "rotation_deg": composition.overlay.transform.rotation_deg,
                "scale": composition.overlay.transform.scale,
                "opacity": composition.overlay.transform.opacity,
                "z_index": composition.overlay.transform.z_index,
                "keyframes": Self::composition_overlay_keyframes_json(&composition.overlay),
            });
            let media_metadata_json = serde_json::json!({
                "media_kind": "composition_export",
                "composition_schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                "orientation_policy": "bake",
                "video_orientation": video_orientation,
                "source_file_ids": summary.source_file_ids,
                "source_rotation_degrees": source_rotation_degrees,
                "overlay": {
                    "kind": composition.overlay.kind,
                    "file_id": composition.overlay.file_id,
                    "transform": overlay_transform_json,
                },
                "ffmpeg": overlay_result,
            })
            .to_string();
            let record = MediaFileCacheRecord {
                file_id: output_file_id.clone(),
                server_file_id: None,
                bucket: DEFAULT_HTTP_FILE_BUCKET.to_string(),
                domain: "derived_media".to_string(),
                scene_key: Some(format!(
                    "media_composition:{}:{}",
                    composition.video.file_id, composition.overlay.file_id
                )),
                mime_type: Some("video/mp4".to_string()),
                md5: Some(format!("{:x}", md5::compute(&encoded))),
                encrypt_type: 0,
                encryption_key: None,
                content_type: None,
                file_size: encoded.len() as i64,
                local_path: output_path.to_string_lossy().to_string(),
                status: "completed".to_string(),
                source: "composition_export".to_string(),
                created_at: now,
                updated_at: now,
                last_accessed_at: now,
                source_file_id: Some(composition.video.file_id.clone()),
                media_metadata_json: Some(media_metadata_json),
                ..MediaFileCacheRecord::default()
            };
            self.upsert_disk_cache_index(&record).await?;
            let output_json = Self::composition_output_json(
                &output_file_id,
                &record.local_path,
                summary,
                composition.video.duration_ms.unwrap_or(summary.duration_ms),
                &overlay_result,
                record.file_size,
            );
            let result_json = serde_json::json!({
                "schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                "composition_schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                "media_kind": "composition_export",
                "engine": {
                    "name": "ffmpeg-linked",
                    "fallback_used": false,
                },
                "engine_policy": summary.engine_policy.as_str(),
                "orientation_policy": "bake",
                "source_file_ids": summary.source_file_ids,
                "source_rotation_degrees": source_rotation_degrees,
                "video": {
                    "file_id": composition.video.file_id,
                    "start_ms": composition.video.start_ms,
                    "source_start_ms": composition.video.source_start_ms,
                    "duration_ms": composition.video.duration_ms.unwrap_or(summary.duration_ms),
                    "orientation": video_orientation,
                },
                "overlay": {
                    "id": composition.overlay.id,
                    "kind": composition.overlay.kind,
                    "file_id": composition.overlay.file_id,
                    "start_ms": composition.overlay.start_ms,
                    "source_start_ms": composition.overlay.source_start_ms,
                    "duration_ms": composition.overlay.duration_ms.unwrap_or(summary.duration_ms),
                    "transform": overlay_transform_json,
                },
                "output": output_json,
                "steps": {
                    "overlay": overlay_result,
                },
            })
            .to_string();
            partial_output_guard.keep();
            Ok((output_file_id, record.local_path, result_json))
        }
    }

    /// Executes video with webm overlay media composition.
    pub(super) async fn execute_video_with_webm_overlay_media_composition(
        &self,
        _request: &MediaTaskRequest,
        summary: &crate::media::composition::CompositionRequestSummary,
        composition: &crate::media::composition::CompositionVideoWithWebmOverlay,
        progress_listener: Option<&dyn ProgressCallback>,
        cancellation_token: &CancellationToken,
    ) -> SdkResult<(String, String, String)> {
        #[cfg(not(all(feature = "ffmpeg-linked", not(target_arch = "wasm32"))))]
        {
            let _ = summary;
            let _ = composition;
            let _ = progress_listener;
            let _ = cancellation_token;
            Err(SdkError::file_operation(
                "UnsupportedMediaCompositionEngine: video+webm overlay composition requires ffmpeg-linked",
            ))
        }
        #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
        {
            Self::ensure_media_task_not_cancelled(cancellation_token)?;
            let output_filename =
                Self::generate_media_composition_output_filename(&summary.output_extension)?;
            let output_path = self.media_composition_output_local_path(
                summary.output_local_path.as_deref(),
                &output_filename,
                &summary.output_extension,
            )?;
            let mut partial_output_guard = MediaCompositionPartialOutputGuard::new(&output_path);
            let temp_dir = output_path
                .parent()
                .map(|parent| parent.join(".mp-media-composition-tmp"))
                .unwrap_or_else(|| self.disk_cache_dir.join(".mp-media-composition-tmp"));
            let frames_dir = temp_dir.join(format!(
                "{}.webm-rgba-frames",
                output_filename.trim_end_matches(".mp4")
            ));
            std::fs::create_dir_all(&frames_dir).map_err(|e| {
                SdkError::file_operation(format!(
                    "failed to create webm overlay frame temp directory: {e}"
                ))
            })?;
            let result = async {
                let video_request = MediaTaskRequest {
                    op: "transcode".to_string(),
                    input: Some(crate::media::MediaTaskInput {
                        kind: "cached_file".to_string(),
                        file_id: Some(composition.video.file_id.clone()),
                        local_path: None,
                    }),
                    engine_policy: None,
                    output: serde_json::Value::Null,
                    timeline: serde_json::Value::Null,
                    options: serde_json::Value::Null,
                };
                let webm_request = MediaTaskRequest {
                    op: "probe".to_string(),
                    input: Some(crate::media::MediaTaskInput {
                        kind: "cached_file".to_string(),
                        file_id: Some(composition.overlay.file_id.clone()),
                        local_path: None,
                    }),
                    engine_policy: None,
                    output: serde_json::Value::Null,
                    timeline: serde_json::Value::Null,
                    options: serde_json::Value::Null,
                };
                let (video_source_path, _, _) = self.resolve_media_task_source(&video_request).await?;
                let (webm_source_path, _, _) = self.resolve_media_task_source(&webm_request).await?;
                Self::ensure_media_task_not_cancelled(cancellation_token)?;
                let (frame_duration_ms, frame_records) =
                    crate::media::ffmpeg::decode_webm_frame_sequence_rgba(
                        &webm_source_path,
                        &frames_dir,
                        120,
                    )?;
                let mut frames = Vec::with_capacity(frame_records.len());
                for frame in frame_records {
                    Self::ensure_media_task_not_cancelled(cancellation_token)?;
                    let rgba = std::fs::read(frames_dir.join(&frame.filename)).map_err(|e| {
                        SdkError::file_operation(format!(
                            "failed to read decoded webm overlay frame {}: {e}",
                            frame.filename
                        ))
                    })?;
                    frames.push(crate::media::ffmpeg::AnimatedRgbaOverlayFrame {
                        rgba,
                        width: frame.width,
                        height: frame.height,
                    });
                }
                let overlay = crate::media::ffmpeg::AnimatedRgbaOverlay {
                    kind: "webm".to_string(),
                    frames,
                    frame_duration_ms,
                    center_x: composition.overlay.transform.center_x,
                    center_y: composition.overlay.transform.center_y,
                    width_ratio: composition.overlay.transform.width,
                    height_ratio: composition.overlay.transform.height,
                    anchor_x: composition.overlay.transform.anchor_x,
                    anchor_y: composition.overlay.transform.anchor_y,
                    scale: composition.overlay.transform.scale,
                    opacity: composition.overlay.transform.opacity,
                    rotation_deg: composition.overlay.transform.rotation_deg,
                    keyframes: Self::composition_overlay_keyframes(&composition.overlay),
                    timeline_frame_duration_ms: Self::composition_frame_duration_ms(summary.fps),
                };
                let mut options = serde_json::json!({
                    "container": summary.output_container,
                    "video_codec": "h264",
                    "audio_codec": "none",
                    "start_ms": composition.video.source_start_ms,
                    "duration_ms": composition.video.duration_ms.unwrap_or(summary.duration_ms),
                    "output_local_path": output_path,
                });
                if let Some(preset) = summary.resolution_preset.as_deref() {
                    options["resolution_preset"] = serde_json::json!(preset);
                }
                if let Some(fps) = summary.fps {
                    options["fps"] = serde_json::json!(fps);
                }
                if let Some(quality) = summary.quality.as_deref() {
                    options["quality"] = serde_json::json!(quality);
                }
                let overlay_result_json =
                    crate::media::ffmpeg::export_video_with_animated_rgba_overlay_mp4(
                        &video_source_path,
                        overlay,
                        &output_path,
                        &options,
                        progress_listener,
                        Some(cancellation_token),
                    )?;
                Self::ensure_media_task_not_cancelled(cancellation_token)?;
                let overlay_result: serde_json::Value =
                    serde_json::from_str(&overlay_result_json).unwrap_or(serde_json::Value::Null);
                let source_rotation_degrees = Self::composition_source_rotation_degrees_json(
                    &composition.video.file_id,
                    &overlay_result,
                );
                let video_orientation =
                    Self::composition_video_orientation_json(&composition.video);
                let encoded = std::fs::read(&output_path).map_err(|e| {
                    SdkError::file_operation(format!(
                        "failed to read video+webm overlay composition output: {e}"
                    ))
                })?;
                let output_file_id = format!(
                    "composition_video_webm_{}",
                    Self::stable_u64_hash(&format!(
                        "{}:{}:{}:{}",
                        composition.video.file_id,
                        composition.overlay.file_id,
                        output_path.to_string_lossy(),
                        format!("{:x}", md5::compute(&encoded))
                    ))
                );
                let now = chrono::Utc::now().timestamp();
                let overlay_transform_json = serde_json::json!({
                    "center_x": composition.overlay.transform.center_x,
                    "center_y": composition.overlay.transform.center_y,
                    "width": composition.overlay.transform.width,
                    "height": composition.overlay.transform.height,
                    "anchor_x": composition.overlay.transform.anchor_x,
                    "anchor_y": composition.overlay.transform.anchor_y,
                    "rotation_deg": composition.overlay.transform.rotation_deg,
                    "scale": composition.overlay.transform.scale,
                    "opacity": composition.overlay.transform.opacity,
                    "z_index": composition.overlay.transform.z_index,
                    "keyframes": Self::composition_overlay_keyframes_json(&composition.overlay),
                });
                let overlay_render_json = serde_json::json!({
                    "loop": composition.overlay.render_loop,
                    "background": composition.overlay.render_background,
                });
                let record = MediaFileCacheRecord {
                    file_id: output_file_id.clone(),
                    server_file_id: None,
                    bucket: DEFAULT_HTTP_FILE_BUCKET.to_string(),
                    domain: "derived_media".to_string(),
                    scene_key: Some(format!(
                        "media_composition:{}:{}",
                        composition.video.file_id, composition.overlay.file_id
                    )),
                    mime_type: Some("video/mp4".to_string()),
                    md5: Some(format!("{:x}", md5::compute(&encoded))),
                    encrypt_type: 0,
                    encryption_key: None,
                    content_type: None,
                    file_size: encoded.len() as i64,
                    local_path: output_path.to_string_lossy().to_string(),
                    status: "completed".to_string(),
                    source: "composition_export".to_string(),
                    created_at: now,
                    updated_at: now,
                    last_accessed_at: now,
                    source_file_id: Some(composition.video.file_id.clone()),
                    media_metadata_json: Some(
                        serde_json::json!({
                            "media_kind": "composition_export",
                            "composition_schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                            "orientation_policy": "bake",
                            "video_orientation": video_orientation,
                            "source_file_ids": summary.source_file_ids,
                            "source_rotation_degrees": source_rotation_degrees,
                            "overlay": {
                                "kind": composition.overlay.kind,
                                "file_id": composition.overlay.file_id,
                                "render": overlay_render_json,
                                "transform": overlay_transform_json,
                            },
                            "ffmpeg": overlay_result,
                        })
                        .to_string(),
                    ),
                    ..MediaFileCacheRecord::default()
                };
                self.upsert_disk_cache_index(&record).await?;
                let output_json = Self::composition_output_json(
                    &output_file_id,
                    &record.local_path,
                    summary,
                    composition.video.duration_ms.unwrap_or(summary.duration_ms),
                    &overlay_result,
                    record.file_size,
                );
                let result_json = serde_json::json!({
                    "schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                    "composition_schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                    "media_kind": "composition_export",
                    "engine": {
                        "name": "ffmpeg-linked",
                        "fallback_used": false,
                    },
                    "engine_policy": summary.engine_policy.as_str(),
                    "orientation_policy": "bake",
                    "source_file_ids": summary.source_file_ids,
                    "source_rotation_degrees": source_rotation_degrees,
                    "video": {
                        "file_id": composition.video.file_id,
                        "start_ms": composition.video.start_ms,
                        "source_start_ms": composition.video.source_start_ms,
                        "duration_ms": composition.video.duration_ms.unwrap_or(summary.duration_ms),
                        "orientation": video_orientation,
                    },
                    "overlay": {
                        "id": composition.overlay.id,
                        "kind": composition.overlay.kind,
                        "file_id": composition.overlay.file_id,
                        "start_ms": composition.overlay.start_ms,
                        "source_start_ms": composition.overlay.source_start_ms,
                        "duration_ms": composition.overlay.duration_ms.unwrap_or(summary.duration_ms),
                        "frame_duration_ms": frame_duration_ms,
                        "render": overlay_render_json,
                        "transform": overlay_transform_json,
                    },
                    "output": output_json,
                    "steps": {
                        "overlay": overlay_result,
                    },
                })
                .to_string();
                Ok((output_file_id, record.local_path, result_json))
            }
            .await;

            let _ = std::fs::remove_dir_all(&frames_dir);
            if result.is_ok() {
                partial_output_guard.keep();
            }
            result
        }
    }

    /// Executes video with tgs overlay media composition.
    pub(super) async fn execute_video_with_tgs_overlay_media_composition(
        &self,
        _request: &MediaTaskRequest,
        summary: &crate::media::composition::CompositionRequestSummary,
        composition: &crate::media::composition::CompositionVideoWithTgsOverlay,
        progress_listener: Option<&dyn ProgressCallback>,
        cancellation_token: &CancellationToken,
    ) -> SdkResult<(String, String, String)> {
        {
            let _ = summary;
            let _ = composition;
            let _ = progress_listener;
            let _ = cancellation_token;
            Err(SdkError::file_operation(
                "UnsupportedMediaCompositionEngine: video+tgs overlay composition requires ffmpeg-linked and animation-rlottie",
            ))
        }
    }

    /// Executes video with overlays media composition.
    pub(super) async fn execute_video_with_overlays_media_composition(
        &self,
        _request: &MediaTaskRequest,
        summary: &crate::media::composition::CompositionRequestSummary,
        composition: &crate::media::composition::CompositionVideoWithOverlays,
        progress_listener: Option<&dyn ProgressCallback>,
        cancellation_token: &CancellationToken,
    ) -> SdkResult<(String, String, String)> {
        #[cfg(not(all(feature = "ffmpeg-linked", not(target_arch = "wasm32"))))]
        {
            let _ = summary;
            let _ = composition;
            let _ = progress_listener;
            let _ = cancellation_token;
            Err(SdkError::file_operation(
                "UnsupportedMediaCompositionEngine: video+multi-overlay composition requires ffmpeg-linked",
            ))
        }
        #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
        {
            Self::ensure_media_task_not_cancelled(cancellation_token)?;
            let output_filename =
                Self::generate_media_composition_output_filename(&summary.output_extension)?;
            let output_path = self.media_composition_output_local_path(
                summary.output_local_path.as_deref(),
                &output_filename,
                &summary.output_extension,
            )?;
            let mut partial_output_guard = MediaCompositionPartialOutputGuard::new(&output_path);
            let temp_dir = output_path
                .parent()
                .map(|parent| parent.join(".mp-media-composition-tmp"))
                .unwrap_or_else(|| self.disk_cache_dir.join(".mp-media-composition-tmp"));
            std::fs::create_dir_all(&temp_dir).map_err(|e| {
                SdkError::file_operation(format!(
                    "failed to create media composition temp directory: {e}"
                ))
            })?;
            let temp_stem = output_filename.trim_end_matches(".mp4");

            let result = async {
                let video_request = MediaTaskRequest {
                    op: "transcode".to_string(),
                    input: Some(crate::media::MediaTaskInput {
                        kind: "cached_file".to_string(),
                        file_id: Some(composition.video.file_id.clone()),
                        local_path: None,
                    }),
                    engine_policy: None,
                    output: serde_json::Value::Null,
                    timeline: serde_json::Value::Null,
                    options: serde_json::Value::Null,
                };
                let (video_source_path, _, _) = self.resolve_media_task_source(&video_request).await?;
                let mut current_input_path = video_source_path;
                let mut overlay_steps = Vec::new();
                let mut overlay_descriptors = Vec::new();
                let mut cleanup_paths = Vec::new();
                let mut final_overlay_result = serde_json::Value::Null;

                for (index, overlay_track) in composition.overlays.iter().enumerate() {
                    Self::ensure_media_task_not_cancelled(cancellation_token)?;
                    let is_last = index + 1 == composition.overlays.len();
                    let stage_output_path = if is_last {
                        output_path.clone()
                    } else {
                        temp_dir.join(format!("{temp_stem}.overlay-stage-{index}.mp4"))
                    };
                    let overlay_result = self.execute_composition_overlay_stage(
                        &current_input_path,
                        overlay_track,
                        &stage_output_path,
                        summary,
                        &composition.video,
                        progress_listener,
                        cancellation_token,
                    ).await?;
                    if !is_last {
                        cleanup_paths.push(stage_output_path.clone());
                    }
                    overlay_steps.push(overlay_result.clone());
                    overlay_descriptors.push(Self::composition_overlay_descriptor_json(
                        overlay_track,
                        &overlay_result,
                    ));
                    final_overlay_result = overlay_result;
                    current_input_path = stage_output_path;
                }

                Self::ensure_media_task_not_cancelled(cancellation_token)?;
                let source_rotation_degrees = Self::composition_source_rotation_degrees_json(
                    &composition.video.file_id,
                    &final_overlay_result,
                );
                let video_orientation =
                    Self::composition_video_orientation_json(&composition.video);
                let encoded = std::fs::read(&output_path).map_err(|e| {
                    SdkError::file_operation(format!(
                        "failed to read video+multi-overlay composition output: {e}"
                    ))
                })?;
                let overlay_ids = composition
                    .overlays
                    .iter()
                    .map(|overlay| overlay.file_id.as_str())
                    .collect::<Vec<_>>()
                    .join(":");
                let output_file_id = format!(
                    "composition_video_overlays_{}",
                    Self::stable_u64_hash(&format!(
                        "{}:{}:{}:{}",
                        composition.video.file_id,
                        overlay_ids,
                        output_path.to_string_lossy(),
                        format!("{:x}", md5::compute(&encoded))
                    ))
                );
                let now = chrono::Utc::now().timestamp();
                let media_metadata_json = serde_json::json!({
                    "media_kind": "composition_export",
                    "composition_schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                    "orientation_policy": "bake",
                    "video_orientation": video_orientation,
                    "source_file_ids": summary.source_file_ids,
                    "source_rotation_degrees": source_rotation_degrees,
                    "overlays": overlay_descriptors,
                    "ffmpeg": {
                        "overlays": overlay_steps,
                    },
                })
                .to_string();
                let record = MediaFileCacheRecord {
                    file_id: output_file_id.clone(),
                    server_file_id: None,
                    bucket: DEFAULT_HTTP_FILE_BUCKET.to_string(),
                    domain: "derived_media".to_string(),
                    scene_key: Some(format!(
                        "media_composition:{}:{}",
                        composition.video.file_id, overlay_ids
                    )),
                    mime_type: Some("video/mp4".to_string()),
                    md5: Some(format!("{:x}", md5::compute(&encoded))),
                    encrypt_type: 0,
                    encryption_key: None,
                    content_type: None,
                    file_size: encoded.len() as i64,
                    local_path: output_path.to_string_lossy().to_string(),
                    status: "completed".to_string(),
                    source: "composition_export".to_string(),
                    created_at: now,
                    updated_at: now,
                    last_accessed_at: now,
                    source_file_id: Some(composition.video.file_id.clone()),
                    media_metadata_json: Some(media_metadata_json),
                    ..MediaFileCacheRecord::default()
                };
                self.upsert_disk_cache_index(&record).await?;
                let output_json = Self::composition_output_json(
                    &output_file_id,
                    &record.local_path,
                    summary,
                    composition.video.duration_ms.unwrap_or(summary.duration_ms),
                    &final_overlay_result,
                    record.file_size,
                );
                let result_json = serde_json::json!({
                    "schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                    "composition_schema_version": crate::media::composition::COMPOSITION_SCHEMA_VERSION,
                    "media_kind": "composition_export",
                    "engine": {
                        "name": "ffmpeg-linked",
                        "fallback_used": false,
                    },
                    "engine_policy": summary.engine_policy.as_str(),
                    "orientation_policy": "bake",
                    "source_file_ids": summary.source_file_ids,
                    "source_rotation_degrees": source_rotation_degrees,
                    "video": {
                        "file_id": composition.video.file_id,
                        "start_ms": composition.video.start_ms,
                        "source_start_ms": composition.video.source_start_ms,
                        "duration_ms": composition.video.duration_ms.unwrap_or(summary.duration_ms),
                        "orientation": video_orientation,
                    },
                    "overlays": overlay_descriptors,
                    "output": output_json,
                    "steps": {
                        "overlays": overlay_steps,
                    },
                })
                .to_string();
                for path in cleanup_paths {
                    let _ = std::fs::remove_file(path);
                }
                Ok((output_file_id, record.local_path, result_json))
            }
            .await;

            let _ = std::fs::remove_dir_all(&temp_dir);
            if result.is_ok() {
                partial_output_guard.keep();
            }
            result
        }
    }

    /// Executes composition overlay stage.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) async fn execute_composition_overlay_stage(
        &self,
        input_video_path: &Path,
        overlay_track: &crate::media::composition::CompositionVisualOverlayTrack,
        output_path: &Path,
        summary: &crate::media::composition::CompositionRequestSummary,
        video: &crate::media::composition::CompositionSingleVideo,
        progress_listener: Option<&dyn ProgressCallback>,
        cancellation_token: &CancellationToken,
    ) -> SdkResult<serde_json::Value> {
        Self::ensure_media_task_not_cancelled(cancellation_token)?;
        let overlay_request = MediaTaskRequest {
            op: "probe".to_string(),
            input: Some(crate::media::MediaTaskInput {
                kind: "cached_file".to_string(),
                file_id: Some(overlay_track.file_id.clone()),
                local_path: None,
            }),
            engine_policy: None,
            output: serde_json::Value::Null,
            timeline: serde_json::Value::Null,
            options: serde_json::Value::Null,
        };
        let (overlay_source_path, _, _) = self.resolve_media_task_source(&overlay_request).await?;
        let options = Self::composition_video_options_json(summary, video, output_path);
        let result_json = match overlay_track.kind.as_str() {
            "image" => {
                let overlay_image = image::open(&overlay_source_path).map_err(|e| {
                    SdkError::file_operation(format!(
                        "failed to decode composition image overlay {}: {e}",
                        overlay_source_path.display()
                    ))
                })?;
                let overlay_rgba = overlay_image.to_rgba8();
                let overlay = crate::media::ffmpeg::StaticImageOverlay {
                    rgba: overlay_rgba.as_raw().clone(),
                    width: overlay_rgba.width(),
                    height: overlay_rgba.height(),
                    center_x: overlay_track.transform.center_x,
                    center_y: overlay_track.transform.center_y,
                    width_ratio: overlay_track.transform.width,
                    height_ratio: overlay_track.transform.height,
                    anchor_x: overlay_track.transform.anchor_x,
                    anchor_y: overlay_track.transform.anchor_y,
                    scale: overlay_track.transform.scale,
                    opacity: overlay_track.transform.opacity,
                    rotation_deg: overlay_track.transform.rotation_deg,
                    keyframes: Self::composition_overlay_keyframes(overlay_track),
                    frame_duration_ms: Self::composition_frame_duration_ms(summary.fps),
                };
                crate::media::ffmpeg::export_video_with_static_image_overlay_mp4(
                    input_video_path,
                    overlay,
                    output_path,
                    &options,
                    progress_listener,
                    Some(cancellation_token),
                )?
            }
            "webm" => {
                let frames_dir = output_path.with_extension("webm-rgba-frames");
                std::fs::create_dir_all(&frames_dir).map_err(|e| {
                    SdkError::file_operation(format!(
                        "failed to create webm overlay frame temp directory: {e}"
                    ))
                })?;
                let result = (|| {
                    let (frame_duration_ms, frame_records) =
                        crate::media::ffmpeg::decode_webm_frame_sequence_rgba(
                            &overlay_source_path,
                            &frames_dir,
                            120,
                        )?;
                    let mut frames = Vec::with_capacity(frame_records.len());
                    for frame in frame_records {
                        Self::ensure_media_task_not_cancelled(cancellation_token)?;
                        let rgba =
                            std::fs::read(frames_dir.join(&frame.filename)).map_err(|e| {
                                SdkError::file_operation(format!(
                                    "failed to read decoded webm overlay frame {}: {e}",
                                    frame.filename
                                ))
                            })?;
                        frames.push(crate::media::ffmpeg::AnimatedRgbaOverlayFrame {
                            rgba,
                            width: frame.width,
                            height: frame.height,
                        });
                    }
                    let overlay = crate::media::ffmpeg::AnimatedRgbaOverlay {
                        kind: "webm".to_string(),
                        frames,
                        frame_duration_ms,
                        center_x: overlay_track.transform.center_x,
                        center_y: overlay_track.transform.center_y,
                        width_ratio: overlay_track.transform.width,
                        height_ratio: overlay_track.transform.height,
                        anchor_x: overlay_track.transform.anchor_x,
                        anchor_y: overlay_track.transform.anchor_y,
                        scale: overlay_track.transform.scale,
                        opacity: overlay_track.transform.opacity,
                        rotation_deg: overlay_track.transform.rotation_deg,
                        keyframes: Self::composition_overlay_keyframes(overlay_track),
                        timeline_frame_duration_ms: Self::composition_frame_duration_ms(
                            summary.fps,
                        ),
                    };
                    crate::media::ffmpeg::export_video_with_animated_rgba_overlay_mp4(
                        input_video_path,
                        overlay,
                        output_path,
                        &options,
                        progress_listener,
                        Some(cancellation_token),
                    )
                })();
                let _ = std::fs::remove_dir_all(&frames_dir);
                result?
            }
            other => {
                return Err(SdkError::file_operation(format!(
                    "UnsupportedMediaCompositionEngine: multi-overlay stage kind={other} requires a supported SDK FFmpeg overlay renderer"
                )));
            }
        };
        serde_json::from_str(&result_json).map_err(|e| {
            SdkError::file_operation(format!(
                "parse {} composition overlay stage result: {e}",
                overlay_track.kind
            ))
        })
    }

    /// Edits media on a blocking worker and publishes the completed file and cache entry.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn execute_video_editor_media_task(
        &self,
        request: &MediaTaskRequest,
        progress_listener: Option<&dyn ProgressCallback>,
        cancellation_token: Option<&CancellationToken>,
    ) -> SdkResult<(String, String, String)> {
        #[cfg(not(feature = "ffmpeg-linked"))]
        {
            let _ = (request, progress_listener, cancellation_token);
            Err(SdkError::file_operation(crate::media::unsupported_message()))
        }
        #[cfg(feature = "ffmpeg-linked")]
        {
            let cancellation = cancellation_token
                .map(CancellationToken::child_token)
                .unwrap_or_default();
            let _cancel_if_dropped = cancellation.clone().drop_guard();
            Self::ensure_media_task_not_cancelled(&cancellation)?;
            let (source_path, source_entry, source_key) =
                self.resolve_media_task_source(request).await?;
            let extension =
                crate::media::ffmpeg::video_editor_output_extension(&request.op, &request.options)?;
            let output_file_id = format!(
                "{}__{}",
                source_key,
                self.video_editor_derivative_suffix(&request.op, extension)
            );
            let manager = self.clone();
            let request = request.clone();
            let worker_cancellation = cancellation.clone();
            let (mut pending, output_path, record, result_json) =
                Self::run_native_media_with_progress(progress_listener, move |progress| {
                    Self::ensure_media_task_not_cancelled(&worker_cancellation)?;
                    let output_path = manager.media_task_output_local_path(
                        &request.options,
                        &output_file_id,
                        extension,
                    )?;
                    let mut pending = PendingMediaFile::new(&output_path);
                    let prepared = (|| {
                        let result = crate::media::ffmpeg::run_video_editor_task_with_progress(
                            &request.op,
                            &source_path,
                            pending.path(),
                            &request.options,
                            progress,
                            Some(&worker_cancellation),
                        )?;
                        Self::ensure_media_task_not_cancelled(&worker_cancellation)?;
                        let mut result: serde_json::Value =
                            serde_json::from_str(&result).map_err(|error| {
                                SdkError::file_operation(format!(
                                    "invalid media editor result: {error}"
                                ))
                            })?;
                        let output = result
                            .get_mut("output")
                            .and_then(serde_json::Value::as_object_mut)
                            .ok_or_else(|| {
                                SdkError::file_operation("media editor result has no output")
                            })?;
                        let local_path = output_path.to_string_lossy().into_owned();
                        output.insert(
                            "local_path".to_owned(),
                            serde_json::Value::String(local_path.clone()),
                        );

                        let mut file = std::fs::File::open(pending.path()).map_err(|error| {
                            SdkError::file_operation(format!(
                                "failed to open media editor output: {error}"
                            ))
                        })?;
                        let mut hash = md5::Context::new();
                        let size = std::io::copy(&mut file, &mut hash).map_err(|error| {
                            SdkError::file_operation(format!(
                                "failed to read media editor output: {error}"
                            ))
                        })?;
                        Self::ensure_media_task_not_cancelled(&worker_cancellation)?;
                        let now = chrono::Utc::now().timestamp();
                        let record = MediaFileCacheRecord {
                            file_id: output_file_id,
                            server_file_id: None,
                            bucket: source_entry
                                .as_ref()
                                .map(|entry| entry.bucket.clone())
                                .unwrap_or_else(|| DEFAULT_HTTP_FILE_BUCKET.to_string()),
                            domain: "derived_media".to_string(),
                            scene_key: Some(format!("media_editor:{}:{}", request.op, source_key)),
                            mime_type: Some(media_mime_for_extension(extension).to_string()),
                            md5: Some(format!("{:x}", hash.compute())),
                            encrypt_type: source_entry
                                .as_ref()
                                .map(|entry| entry.encrypt_type)
                                .unwrap_or(0),
                            encryption_key: source_entry
                                .as_ref()
                                .and_then(|entry| entry.encryption_key.clone()),
                            content_type: source_entry
                                .as_ref()
                                .and_then(|entry| entry.content_type),
                            file_size: i64::try_from(size).map_err(|_| {
                                SdkError::file_operation("media editor output size overflow")
                            })?,
                            local_path,
                            status: "completed".to_string(),
                            source: format!("derived_media_editor_{}", request.op),
                            created_at: now,
                            updated_at: now,
                            last_accessed_at: now,
                            ..MediaFileCacheRecord::default()
                        };
                        Ok((record, result.to_string()))
                    })();
                    match prepared {
                        Ok((record, result)) => Ok((pending, output_path, record, result)),
                        Err(error) => {
                            pending.discard_on_worker();
                            Err(error)
                        }
                    }
                })
                .await?;

            self.with_native_cache(move |cache| {
                let publish = Self::ensure_media_task_not_cancelled(&cancellation)
                    .and_then(|()| pending.publish(&output_path));
                if publish.is_err() {
                    pending.discard_on_worker();
                }
                publish?;
                cache.upsert_disk_cache_index_sync(&record)?;
                Ok((record.file_id, record.local_path, result_json))
            })
            .await
        }
    }
}
